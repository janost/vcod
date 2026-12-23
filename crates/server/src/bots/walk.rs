//! The walk: the wander brain's movement, steering, stalls and unsticking, headings and ladders.

use super::*;

/// A live grenade this near is run from: a frag's blast is 350 across,
/// and a bot that followed its enemy after a throw, or stood where the
/// frag rolled back to, took its own blast.
pub(crate) const FLEE_REACH: f32 = 400.0;
pub(crate) const FLEE_HEIGHT: f32 = 160.0;
/// A point goal on a live frag's side of the bot waits within this of it,
/// past [`FLEE_REACH`]: walked on, the bot came into the reach, ran, left
/// it and turned back, every tick or two.
pub(crate) const FLEE_WAIT: f32 = FLEE_REACH + 128.0;
/// The move keys' share a bot spacing out behind a teammate keeps
/// (`Bot::spaced`): pmove scales the pace by the key, so about half.
const EASE_KEY: f32 = 0.5;
/// A guard on its post looks this far either side of its objective, degrees.
pub(super) const WATCH_DEG: i32 = 60;
/// A guard's look that meets a wall within this many units
/// ([`BotView::watch_walls`]) is drawn again, up to [`WATCH_DRAWS`] draws
/// in all; then it takes the post's look.
pub const WATCH_WALL: f32 = 128.0;
const WATCH_DRAWS: u32 = 3;
/// On patrol a guard watches its post's look this many ticks (least,
/// most: 2 to 6 s), and glances instead on [`GLANCE_PER_MILLE`] of the
/// draws, for [`GLANCE_TICKS`] (1 to 2.5 s): glances fill about 30% of
/// its time on the post, the watch the other 70%.
const PATROL_WATCH_TICKS: (u32, u32) = (40, 120);
const GLANCE_PER_MILLE: i32 = 500;
const GLANCE_TICKS: (u32, u32) = (20, 50);
/// A glance behind turns this far either side of straight back, degrees.
const BEHIND_DEG: i32 = 45;

/// A patrolling guard's look on its post `post` ([`super::Patrol::post`], the
/// node): the yaw it turns to, the ticks left, and whether it is a glance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Watch {
    pub post: [f32; 3],
    pub yaw: f32,
    pub ticks: u32,
    pub glance: bool,
}
/// A walk's move keys: forward, right, up and `wbuttons`.
pub(super) type WalkKeys = (i8, i8, i8, u8);
/// Ticks a bot stands for a held room's frag before it goes in without.
const ROOM_WAIT_TICKS: u32 = 20;
/// A pre-aim spot is tested on the slot's grid of this many ticks
/// ([`Bot::reads_preaim`]).
const PREAIM_EVERY: u32 = 2;
/// A pre-aim look holds a hash of the spot and the tick of these ticks,
/// least and most ([`Bot::track_preaim`]).
const PREAIM_HOLD_TICKS: (u32, u32) = (40, 80);
/// A pre-aim spot a probe found shut is skipped this many ticks, so the
/// probe tests the next ([`Bot::reads_preaim`]).
const PREAIM_SHUT_TICKS: u32 = 10;
/// Salts the hold's draw apart from the other `posts::draw`s.
const PREAIM_SALT: u32 = 0x7072_6561;
/// A quiet life crosses this last stretch to any site crouched, units
/// ([`Bot::quiet_stretch`]).
const QUIET_NEAR: f32 = 600.0;
/// No enemy in view and no hit for this long before the quiet stretch, ms.
const QUIET_CALM_MS: i32 = 5000;
/// Salts the quiet life's draw apart from the other `posts::draw`s.
const QUIET_SALT: u32 = 0x7175_6965;

/// `bot_match`'s `sd step-src`: an S&D attacker's last think against the
/// quiet stretch's terms ([`Bot::quiet_stretch`]), for the steps the other
/// side heard of it (`BotDriver::test_heard_steps`).
#[cfg(any(test, feature = "testing"))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StepSrc {
    /// An S&D attacker before the plant; the rest is empty off one.
    pub attacker: bool,
    /// A bit per [`StepSrc::TERMS`] entry that held the stretch shut.
    pub shut: u16,
    /// The think's cmd crouched (`up` below 0).
    pub crouched: bool,
    /// It held a recall of a heard spot only.
    pub heard: bool,
}

/// The terms that hold the quiet stretch shut ([`Bot::quiet_shut`]), in
/// the order a step is classed by its first: every site past
/// [`QUIET_NEAR`], at its objective, an enemy in view or a hit (the gate's
/// whole calm test outside a testing build), within [`QUIET_CALM_MS`] of
/// one, a loud life, a deaf other side.
#[cfg_attr(not(any(test, feature = "testing")), allow(dead_code))]
pub(crate) const QUIET_TERMS: [&str; 6] =
    ["far", "objective", "fight", "after-fight", "loud", "deaf"];

#[cfg(any(test, feature = "testing"))]
impl StepSrc {
    /// [`QUIET_TERMS`], for `bot_match`.
    pub const TERMS: [&'static str; 6] = QUIET_TERMS;

    /// The first term that held the stretch shut; `None` with it open.
    pub fn first(&self) -> Option<usize> {
        (self.shut != 0).then(|| self.shut.trailing_zeros() as usize)
    }
}

/// A pre-aim look under way ([`super::BotView::preaim`]): the spot, the
/// bot's clock it ends at, and whether the walk turned to it yet.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct PreaimLook {
    pub at: [f32; 3],
    pub until: u32,
    pub turned: bool,
}

impl Bot {
    /// Held in the air, off the rungs, unlinked and off a mounted gun,
    /// without moving for [`WEDGE_TICKS`]: a crease that holds a body at
    /// rest under any key. A player there has `kill` left (CoD4's team
    /// menu, `BotWorld::respawn`), and so does the bot, once per wait.
    /// Or [`BotView::stranded`] for [`STRAND_TICKS`]: the wander keeps off
    /// the fall, and the graph has no way on. Counts [`Self::held`]'s ticks
    /// too.
    pub(super) fn wedged(&mut self, view: &BotView) -> bool {
        let still = glam::Vec3::from(view.velocity).length_squared() < HELD_SPEED * HELD_SPEED;
        // A gunner rides the gun: pmove holds it off the ground at rest
        // (`EF_TURRET`), and a CoD2 gunner on a target killed itself there.
        let riding = view.on_ground || view.on_ladder || view.linked || view.mounted;
        self.held_ticks = if still && !riding {
            self.held_ticks + 1
        } else {
            0
        };
        // Off the floor the pit test reads no node: the count holds on the
        // rungs and in the air.
        self.strand_ticks = if view.stranded {
            self.strand_ticks + 1
        } else if view.on_ladder || !view.on_ground {
            self.strand_ticks
        } else {
            0
        };
        if self.strand_ticks >= STRAND_TICKS {
            self.strand_ticks = 0;
            return true;
        }
        if riding || dist_sq(view.origin, self.wedge_at) > WEDGE_SLACK * WEDGE_SLACK {
            self.wedge_at = view.origin;
            self.wedge_ticks = 0;
            return false;
        }
        self.wedge_ticks += 1;
        if self.wedge_ticks < WEDGE_TICKS {
            return false;
        }
        self.wedge_ticks = 0;
        true
    }

    /// At rest in the air for [`HELD_SPLIT_TICKS`]: the tick goes out as
    /// a climber's cmds (`nav::tick_times`). mp_rocket's crease at (9499.2,
    /// 1955.0, 280.3) holds a body at rest, retail's too; in 50 ms cmds no
    /// key frees it, split a third of the headings do. A slow slide is no hold: split, one on mp_rhinevalley's
    /// slope ran down it off its way.
    pub(crate) fn held(&self) -> bool {
        self.held_ticks >= HELD_SPLIT_TICKS
    }

    /// The bot eases to a walk behind a teammate just ahead
    /// ([`BotView::mate_ahead`]): out of a fight and a retreat, not
    /// carrying, not with a bomb down (a defuse or its guard is a race).
    fn spaced(&self, view: &BotView) -> bool {
        view.mate_ahead
            && self.team_play
            && self.squad
            && view.enemy.is_none()
            && self.retreat.is_none()
            && !self.carrying(view)
            && view.sd.as_ref().is_none_or(|sd| sd.bomb.is_none())
    }

    /// The live frag the bot runs from: one near, but for a bot on its
    /// bipod, held by a link or in a plant or defuse.
    fn runs_from(&self, view: &BotView) -> Option<[f32; 3]> {
        (view.frag_near).filter(|_| !view.deployed && !view.linked && !self.objective_busy(view))
    }

    /// The bot runs from a frag it has only by sight ([`LiveFrag::known`]),
    /// where the walk does not need the view for itself.
    fn watches_frag(&self, view: &BotView) -> bool {
        let seen = view.frags.iter().filter(|f| !f.known);
        self.runs_from(view).is_some()
            && !(view.mantle || view.jump || view.run_off || view.narrow || view.on_ladder)
            && frag_near(view.origin.into(), seen, FLEE_REACH).is_some()
    }

    /// A live grenade near: the keys run from it whatever the fight wants,
    /// the view stays where `yaw` (the cmd's own) has it. They run the way
    /// out of its reach ([`Goal::Clear`]): `path`, the walk's own keys and
    /// their yaw, or with none (a throw under way) straight at the
    /// waypoint. With no way out they run straight from the frag, or stand
    /// where every blast spares the bot already: run straight throughout, a
    /// bot in a corner pressed at the wall beside the frag until it went off.
    pub(super) fn flee(
        &mut self,
        view: &BotView,
        cmd: &mut UserCmd,
        yaw: f32,
        path: Option<(WalkKeys, f32)>,
    ) {
        let Some(f) = self.runs_from(view) else {
            return;
        };
        self.stand(cmd);
        cmd.wbuttons &= !(msg::WBUTTON_LEAN_LEFT | msg::WBUTTON_LEAN_RIGHT);
        // On the sights a body moves at under half its pace. In a throw the
        // button starts UO's fuse.
        if path.is_some() {
            cmd.buttons &= !msg::BUTTON_ADS;
        }
        // Every blast spares it where it stands, so it stands with no way
        // out but through one, and for a tick when stuck on its way: a
        // spell's heading can run it into one. No stall there, whose spell
        // would take the keys of the next run.
        let o = view.origin;
        let spared = |f: &LiveFrag| Goal::spared(f.at, f.blast, o.into());
        if (view.waypoint.is_none() || self.unstick_ticks > 0)
            && !view.frags.is_empty()
            && view.frags.iter().all(spared)
        {
            (cmd.forward, cmd.right) = (0, 0);
            self.restart_stall(o);
            self.unstick_ticks = 0;
            return;
        }
        if let Some(((forward, right, up, _), from)) = path.filter(|_| view.waypoint.is_some()) {
            (cmd.forward, cmd.right) = if view.whole_keys && (forward, right) != (0, 0) {
                let way = from - f32::from(right).atan2(f32::from(forward)).to_degrees();
                eyes::whole_keys(way, yaw)
            } else {
                rekey(forward, right, from, yaw)
            };
            cmd.up = up.max(0);
            // The spot is left: held on, it read the run's stalls as meant
            // and kept a mantle's jump key up ([`Bot::keys_off`]).
            self.cover.let_go();
            return;
        }
        let run = match view.waypoint {
            Some(w) => (w[1] - o[1]).atan2(w[0] - o[0]),
            None => (o[1] - f[1]).atan2(o[0] - f[0]),
        };
        (cmd.forward, cmd.right) = full_keys(yaw_diff(run.to_degrees(), yaw).to_radians());
    }

    /// A look that is not the walk's holds the view this think: nothing
    /// hands back, and a side watch it took the view from is over.
    pub(super) fn take_view(&mut self) {
        self.view_owned = true;
        self.handing_back = false;
        self.openings.end();
        self.preaim_turned = false;
        self.contact_turned = false;
    }

    /// The bot means to stay put: at its objective, on a bipod, holding
    /// cover, held at the start, waiting on a frag ahead, held behind its
    /// leader, or held at its way in for a teammate's entry; never with a
    /// live frag to run from. The wander's
    /// `standing`, and the gate of a still bot's look ([`BotView::contact`]).
    pub(crate) fn stands(&self, view: &BotView) -> bool {
        self.runs_from(view).is_none()
            && (self.objective_standing(view)
                || view.deployed
                || self.holding_cover(view)
                || self.start_held(view)
                || self.waits_on_frag(view)
                || self.escort_holding(view)
                || (self.entry_holds(view) && self.goal_any(view) == Goal::Hold))
    }

    /// The bot walks to its post or along its lane to its objective, the
    /// goal it follows this tick: the walking contact look's states
    /// ([`Bot::walk_look_yaw`]).
    pub(crate) fn walks_in(&self, view: &BotView) -> bool {
        let Some(t) = self.objective_target(view) else {
            return false;
        };
        let to = match view.lane.filter(|_| self.lane_target(view)) {
            Some(l) => l,
            None => match self.post(view, &t).filter(|p| !Self::on_post(view, p)) {
                Some(p) => p.at,
                None => return false,
            },
        };
        self.goal_any(view) == Goal::To(to)
    }

    /// The bot reads its side's contact for a look ([`BotView::contact`]):
    /// it stands, or walks in ([`Self::walks_in`]).
    pub(crate) fn reads_contact(&self, view: &BotView) -> bool {
        self.stands(view) || self.walks_in(view)
    }

    pub(super) fn think_wander(&mut self, view: &BotView, mut cmd: UserCmd) -> UserCmd {
        #[cfg(any(test, feature = "testing"))]
        {
            self.retake_block = FragBlock::Objective;
        }
        if let Some(cmd) = self.think_objective(view, cmd) {
            // An objective's look ends a side watch.
            self.openings.end();
            self.preaim_turned = false;
            self.contact_turned = false;
            return cmd;
        }
        // A frag goes at an enemy the gun cannot reach ([`Bot::throw_spot`])
        // once the cooldown is spent and the server found a clear lob with
        // no teammate by the landing, from a body at rest: one that started
        // on the run slid on through the switch to where a wall over the
        // eye stopped every lob, and the hold let go into it. The switch
        // itself is the stage machine below.
        self.grenade_cooldown = self.grenade_cooldown.saturating_sub(1);
        #[cfg(any(test, feature = "testing"))]
        {
            self.retake_block = self.retake_block_of(view);
        }
        if self.shoot
            && self.grenade_cooldown == 0
            && self.switch_to.is_none()
            && super::grenade::at_rest_to_throw(view)
            && view.lob.is_some()
            && let (Some(g), Some(at)) = (view.grenade, self.throw_spot(view))
        {
            self.grenade_cooldown = GRENADE_COOLDOWN_TICKS;
            // The hands are empty through a climb and on the way down from
            // it: the gun put away for it is the one to go back to.
            self.rifle = if view.weapon != 0 {
                view.weapon
            } else {
                self.armed
            };
            self.stage = Stage::ToGrenade;
            if self.room_frag(view) == Some(at) {
                self.room_thrown = Some(at);
            }
            if self.retake_frag(view) == Some(at) {
                self.retake_thrown = Some(at);
            }
            // The start tick aims as the stages do: a cmd left at null
            // angles turned the view onto `delta_angles`, off the enemy,
            // and a target never recorded left the release no lob.
            self.throw_at = Some(at);
            self.throw_for = view
                .enemy
                .map_or(ThrowFor::Spot, |e| ThrowFor::Enemy(e.slot));
            cmd.angles = self.lob_angles(view);
            cmd.weapon = g;
            self.take_view();
            return cmd;
        }
        // A held room's frag waits on a body at rest: with a lob found the
        // bot stops in range for at most [`ROOM_WAIT_TICKS`], then goes in
        // without it.
        if self.shoot
            && self.grenade_cooldown == 0
            && self.switch_to.is_none()
            && view.grenade.is_some()
            && view.lob.is_some()
            && !view.on_ladder
            && let Some(at) = self.room_frag(view)
            && dist_sq(view.origin, at) < GRENADE_RANGE * GRENADE_RANGE
            && dist_sq(view.origin, at) > GRENADE_MIN * GRENADE_MIN
        {
            self.room_wait += 1;
            if self.room_wait > ROOM_WAIT_TICKS {
                self.room_thrown = Some(at);
            }
            cmd.angles = self.lob_angles(view);
            self.take_view();
            return cmd;
        }

        // A body that has not left a 15-unit circle in ten ticks (2 units
        // creeping) is stuck, path or not, and takes a random heading for a spell. One standing
        // at its objective, or held by a link, means to stay put.
        self.lmg_rest = self.lmg_rest.saturating_sub(1);
        self.lmg_linger = self.lmg_linger.saturating_sub(1);
        let standing = self.stands(view);
        // Only the standing arm reads these two.
        let escort_holding = standing && self.escort_holding(view);
        let entry_holding = standing && self.entry_holds(view) && self.goal_any(view) == Goal::Hold;
        // On its post: it watches the objective, or its way in
        // ([`GuardPost::watched`]), and crouches where that hides it from
        // the ways in.
        let target = self.objective_target(view);
        let post = target.and_then(|t| self.post(view, &t));
        let posted = post.filter(|p| standing && Self::unlinked_on_post(view, p));
        // A way in to watch came or went (`GuardPost::approach`): the
        // watch is drawn again toward what it watches now.
        if let Some(p) = posted
            && p.approach != self.watched_way
        {
            self.watched_way = p.approach;
            self.heading_ticks = 0;
            self.watch = None;
        }
        let watching = posted.filter(|p| Self::patrols(view, p));
        self.stall_ticks += 1;
        self.stall_reach = self
            .stall_reach
            .max(dist_sq(view.origin, self.stall_origin));
        self.rungs_ago = if view.on_ladder {
            0
        } else {
            self.rungs_ago.saturating_add(1)
        };
        // Coming to rest at a leap's foot is not being stuck either, nor
        // keys off the path on purpose.
        if standing || view.stop || view.climbing || self.keys_off() || self.at_goal(view) {
            self.restart_stall(view.origin);
            self.unstick_ticks = 0;
        } else if (view.unpin.is_some() || view.detour) && self.unstick_ticks == 0 {
            // A pin with a heading out of it gets its run aside first, and
            // a body in the way the plan round it.
            self.restart_stall(view.origin);
        } else if self.stall_ticks >= STALL_TICKS {
            // A creep covers about 8 units in ten ticks and is stuck only
            // when it stops: a back down over a thin ladder's top creeps 20
            // and more (mp_depot's at (-2750, -1217)).
            let radius = if self.creep.creeping() {
                2.0
            } else {
                STALL_RADIUS
            };
            // Left the circle and came back is no stall: a body that flew
            // past a node down mp_ship's crow's nest spar walked back up to
            // it and on, and the spell's heading ran it off the spar's side.
            if self.stall_reach < radius * radius
                && !self.closes_in(view, self.stall_origin)
                && !self.topping(view)
            {
                // Pinned mid-spell: another heading, but the spell still
                // ends on time. Chained spells never handed the body back
                // to its waypoint (mp_ship's hold ladder head).
                if self.unstick_ticks == 0 {
                    // Stuck again where the last spell started: a pocket a
                    // drop is the only way out of (mp_ship's rim at (4223,
                    // 345, 276)).
                    let again = dist_sq(view.origin, self.unstick_at) < CORNER * CORNER;
                    self.unstick_tries = if again { self.unstick_tries + 1 } else { 0 };
                    self.unstick_at = view.origin;
                    self.unstick_ticks = UNSTICK_TICKS;
                    self.rung_spell = self.rungs_ago <= RUNG_GRACE;
                    self.stuck = true;
                    // A creep's held heading belongs to where it began.
                    self.creep = Default::default();
                }
                self.pick_heading(view);
            } else {
                self.restart_stall(view.origin);
            }
        }
        let spell = self.unstick_ticks > 0;
        let steering = !standing && view.waypoint.is_some() && self.unstick_ticks == 0;
        // A leap's foot is slowed onto only on its floor: one at a ladder's
        // head is climbed to at the full rate first.
        let foot = view.waypoint.filter(|w| {
            steering && view.stop && !view.on_ladder && (w[2] - view.origin[2]).abs() < CLIMB_HEIGHT
        });
        // The walk took the view at once for its own need ([`Bot::path_view`]).
        let mut path_need = false;
        let (mut pitch, mut yaw, mut forward) = match view.waypoint {
            // On guard: look about, feet still. On patrol the watch holds
            // its own yaw: the heading stays the walk's. A near miss's look
            // outranks it, then a heard step's, then the still look at its
            // side's contact, as they do the standing watch.
            _ if watching.is_some() => {
                let yaw = watching.map_or(self.heading, |p| self.patrol_watch(view, &p));
                let heard = (self.duck_watch())
                    .or_else(|| self.step_yaw(view))
                    .or_else(|| self.still_yaw(view));
                let yaw = heard.map_or(yaw, |d| self.stand_turn(view, d));
                (self.pitch_turn(view, 0.0), yaw, 0)
            }
            _ if standing => {
                // An escort held behind its leader watches his back.
                let escort = (view.follow)
                    .filter(|_| escort_holding)
                    .map(|f| f.watch_yaw);
                // One held for an entry watches the nearest pre-aim spot.
                let entry = (view.preaim.iter())
                    .filter(|_| entry_holding)
                    .min_by(|a, b| dist_sq(view.origin, **a).total_cmp(&dist_sq(view.origin, **b)))
                    .map(|at| aim_angles(view, *at).1);
                if escort.is_none() && entry.is_none() {
                    if self.heading_ticks == 0 {
                        match (posted, target) {
                            (Some(p), _) => self.watch_heading(view, p.watched()),
                            // A retaker at its gather watches the bomb.
                            (None, Some(ObjTarget::Gather { look, .. })) => {
                                self.watch_heading(view, look)
                            }
                            // Off a post, with the look on, toward where
                            // the enemy comes from.
                            _ => match view.enemy_from.filter(|_| self.from_probed) {
                                Some(from) => self.watch_heading(view, from),
                                None => self.pick_heading(view),
                            },
                        }
                    } else {
                        self.heading_ticks -= 1;
                    }
                }
                let want = (self.duck_watch())
                    .or_else(|| self.step_yaw(view))
                    .or(escort)
                    .or(entry)
                    .or_else(|| self.still_yaw(view))
                    .unwrap_or(self.heading);
                (self.pitch_turn(view, 0.0), self.stand_turn(view, want), 0)
            }
            Some(w) if self.unstick_ticks == 0 => {
                let (pitch, yaw, forward, right) = self.steer(view, w);
                if view.rungs_hold && view.on_ladder {
                    // No key: the rungs hold the body where it is.
                    (pitch, yaw, 0)
                } else {
                    cmd.right = right;
                    (pitch, yaw, forward)
                }
            }
            // On a ladder with no way to steer, or pinned on it: down.
            // The heading is nothing to a body on a ladder, and the level
            // view of a wander climbs at under two thirds of the rate, which
            // held bots under a spar on mp_ship's ladders for good.
            _ if view.on_ladder => {
                self.unstick_ticks = self.unstick_ticks.saturating_sub(1);
                path_need = true;
                (crate::nav::LADDER_PITCH, self.heading, 127)
            }
            // Just off the rungs, a spell or a wait for a plan holds still:
            // a climb that bobs under a ladder's top lets go and grabs again,
            // and a heading taken there, on the head's plate or in the air
            // over it, ran bots off mp_ship's crow's nest plate down its
            // hatch.
            _ if (self.rung_spell && self.unstick_ticks > 0)
                || (self.unstick_ticks == 0 && !view.on_ground && self.rungs_ago <= RUNG_GRACE) =>
            {
                self.unstick_ticks = self.unstick_ticks.saturating_sub(1);
                path_need = true;
                (0.0, self.heading, 0)
            }
            _ => {
                self.unstick_ticks = self.unstick_ticks.saturating_sub(1);
                if self.heading_ticks == 0
                    || self.shuns(view, self.heading)
                    || self.sliding_off(view)
                {
                    self.pick_heading(view);
                } else {
                    self.heading_ticks -= 1;
                }
                // A wander's view comes round to a new heading at the
                // walking rate, the keys on the heading meanwhile. A stuck
                // spell takes its heading at once: turned keys back and
                // strafe at retail's 0.7 and 0.8, and mp_arnhem's stair
                // foot at (4, 2044) held a spell under them.
                if spell {
                    path_need = true;
                    (0.0, self.heading, 127)
                } else {
                    let (forward, right, yaw) = self.walk_turn(view, self.heading);
                    cmd.right = right;
                    (self.pitch_turn(view, 0.0), yaw, forward)
                }
            }
        };
        // A spell's end starts the stall window afresh: one straddling the
        // turn back to the waypoint reads the way out and the way back as
        // standing still (mp_ship's ladder at x 3792, backed down a spell
        // at a time).
        if spell && self.unstick_ticks == 0 {
            self.restart_stall(view.origin);
        }
        let careful = self.careful(view).filter(|_| steering);
        // The gate of the step look, the escort's watch, the pre-aim and the
        // side watch: `walk_turn`'s as this tick will read it, so never on a
        // jump, a leap's or a creep's foot, a run off, the rungs, a mantle
        // edge, a seat, a push off, an unpin, a careful crouch or a sprint
        // leg; and at a run, as a recall look, the turned keys sliding a
        // slow body along a wall. Never on narrow footing
        // ([`BotView::narrow`]): the turned keys drift the body a few units
        // off the line the walk holds. Read before the recall look, which
        // leaves `pitch`, `forward` and the keys as they are when it does
        // not run.
        let turn_free = steering
            && !view.narrow
            && view.speed >= RECALL_PACE
            && view.on_ground
            && !view.on_ladder
            && pitch == 0.0
            && forward == 127
            && cmd.right == 0
            && cmd.up == 0
            && foot.is_none()
            && !view.stop
            && !view.jump
            && !view.run_off
            && !view.mantle
            && view.seat.is_none()
            && view.push_off.is_none()
            && view.unpin.is_none()
            && self.unpin.is_none_or(|(_, n)| n == 0)
            && !self.creep.creeping()
            && !sprint_ahead(view)
            && !careful
                .is_some_and(|at| dist_sq(view.origin, at) < CAREFUL_CROUCH * CAREFUL_CROUCH);
        let cap = eyes::glance_cap(self.skill.fov_deg);
        // A pushing attacker's look at a spot a defender may hold
        // ([`Bot::track_preaim`]) under the same gate, within the glance cap
        // and on a whole-key game by [`eyes::whole_look`], as the step look.
        // Read before the recall look: near the site it outranks a heard
        // noise's, and takes the view from one under way.
        let near_site = !view.preaim.is_empty();
        let heard_look = near_site
            && self
                .recall
                .is_some_and(|r| !r.seen && r.look.is_some_and(|n| n > 0));
        let preaim_look = self
            .preaim
            .filter(|_| {
                view.enemy.is_none()
                    && turn_free
                    && (self.preaim_turned || heard_look || !(self.view_owned || self.handing_back))
            })
            .map(|l| <[f32; 2]>::from(aim_angles(view, l.at)))
            .filter(|[_, ty]| yaw_diff(*ty, yaw).abs() <= cap)
            .and_then(|[tp, ty]| {
                if view.whole_keys {
                    eyes::whole_look(yaw, ty, cap).map(|ty| [tp, ty])
                } else {
                    Some([tp, ty])
                }
            });
        // On level ground with a remembered spot in range, the view turns
        // toward it while the keys keep the path, so a returning enemy is
        // already near the crosshair. The reaction delay is `track`'s
        // business either way.
        // A bot with the breath to sprint a straight that ends short of
        // the spot runs it looking along the path: turned to the spot, the
        // keys leave the line and the sprint never starts, and in a game of
        // running fights that left 64 sprinted leg-ticks in 90 s (seed 19).
        let sprints_on = |r: &Recall| {
            sprint_breath(view)
                && view.sprint_room >= SPRINT_ROOM
                && dist_sq(view.origin, r.at) > view.sprint_room * view.sprint_room
        };
        // Not on a mantle edge or narrow footing. Not from under
        // `RECALL_PACE` either: a turned key backs and strafes at retail's
        // 0.7 and 0.8 scales, and a body against a wall slides along it
        // only at the run the graph proved, as at mp_ship's deck corner
        // at (3564, 8, 352).
        let mut recall_look = false;
        // A glance at another fight ([`Bot::glance_at`]) goes before the
        // look at the held one: a heard spot past its turn's delay. Not on
        // a jump or a run off, whose edge its turned keys would break.
        let glance = self
            .glancing(self.clock)
            .filter(|_| !view.jump && !view.run_off)
            .map(|at| Recall {
                at,
                eye: at,
                ticks: 0,
                seen: false,
                look: Some(1),
            });
        if self.shoot
            && view.enemy.is_none()
            && !view.mantle
            && !view.narrow
            && view.speed >= RECALL_PACE
            && pitch == 0.0
            && forward == 127
            && let Some(r) = glance.or(self.recall)
            && r.look != Some(0)
            && (r.seen || !near_site || preaim_look.is_none())
            && (r.seen
                || self.skill.noise_ticks.saturating_sub(r.ticks) >= self.skill.noise_turn_ticks)
            && dist_sq(view.origin, r.at) < SHOOT_RANGE * SHOOT_RANGE
            && !sprints_on(&r)
        {
            // The look lasts a draw of [`RECALL_LOOK_TICKS`], not the
            // memory: `remember` runs it down.
            if r.look.is_none() {
                let (lo, hi) = RECALL_LOOK_TICKS;
                let n = lo + self.rand() as u32 % (hi - lo + 1);
                self.recall = Some(Recall { look: Some(n), ..r });
            }
            // On a whole-key game the view stands where whole keys run the
            // path ([`eyes::octant_look`]).
            let (tp, ty) = aim_angles(view, r.eye);
            let ty = if view.whole_keys {
                eyes::octant_look(yaw, ty)
            } else {
                ty
            };
            let look = self.turn_toward(view, [tp, ty]);
            // The path heading relative to the view, counter-clockwise.
            (forward, cmd.right) = if view.whole_keys {
                eyes::whole_keys(yaw, look[1])
            } else {
                full_keys(yaw_diff(yaw, look[1]).to_radians())
            };
            [pitch, yaw] = look;
            recall_look = true;
        }
        let side = self.side_watch(view);
        // A heard step ([`Bot::hear_step`]) within the glance cap of the
        // path: the view turns toward it at the bot's turn rate while the
        // keys keep the path, as a recall does, under `turn_free`. On a
        // whole-key game the view stands where whole keys run the path
        // ([`eyes::whole_look`]).
        if !recall_look
            && view.enemy.is_none()
            && turn_free
            && let Some(ty) = self.step_yaw(view)
            && yaw_diff(ty, yaw).abs() <= cap
            && let Some(ty) = if view.whole_keys {
                eyes::whole_look(yaw, ty, cap)
            } else {
                Some(ty)
            }
        {
            let look = self.turn_toward(view, [0.0, ty]);
            (forward, cmd.right) = if view.whole_keys {
                eyes::whole_keys(yaw, look[1])
            } else {
                rekey(forward, cmd.right, yaw, look[1])
            };
            [pitch, yaw] = look;
            recall_look = true;
        }
        // An escort's watch away from its leader's view
        // ([`super::FollowView::watch_yaw`]) under the same gate and rule as
        // the side watch below, which it outranks.
        let mut escorted = false;
        if !recall_look
            && view.enemy.is_none()
            && turn_free
            && (self.escort_turned || !(self.view_owned || self.handing_back))
            && let Some(ty) = view
                .follow
                .and_then(|f| self.watch_yaw(view, yaw, f.watch_yaw))
        {
            let look = self.turn_toward(view, [0.0, ty]);
            (forward, cmd.right) = if view.whole_keys {
                eyes::whole_keys(yaw, look[1])
            } else {
                rekey(forward, cmd.right, yaw, look[1])
            };
            [pitch, yaw] = look;
            recall_look = true;
            escorted = true;
        }
        // The pre-aim look (`preaim_look`, above); it outranks the side
        // watch.
        let mut preaimed = false;
        if !recall_look && let Some([tp, ty]) = preaim_look {
            let look = self.turn_toward(view, [tp, ty]);
            (forward, cmd.right) = if view.whole_keys {
                eyes::whole_keys(yaw, look[1])
            } else {
                rekey(forward, cmd.right, yaw, look[1])
            };
            [pitch, yaw] = look;
            recall_look = true;
            preaimed = true;
        }
        // A look the walk could not turn to on its first tick never
        // started: the spot stays unchecked for a later test.
        match self.preaim.as_mut() {
            Some(l) if preaimed => l.turned = true,
            Some(l) if !l.turned => self.preaim = None,
            _ => {}
        }
        // A side watch ([`eyes::Openings`]) under the same gate, within the
        // glance cap; on a whole-key game exactly
        // [`eyes::WHOLE_WATCH_DEG`] off, and none where the cap is less.
        // The plan's "not `view_owned`" is stale since the hand-back: the
        // walk gate no longer reads it, and the watch owns the view itself,
        // so the literal test ends it after one tick. Its intent stands: no
        // watch starts while another look's view comes back (last think's
        // owner, or its hand-back), and another owner ends a watch it takes
        // the view from ([`eyes::Openings::end`], below and in
        // [`Bot::take_view`]).
        let mut watched = false;
        if !recall_look
            && view.enemy.is_none()
            && turn_free
            && (self.openings.turned || !(self.view_owned || self.handing_back))
            && let Some(ty) = side.and_then(|ty| self.watch_yaw(view, yaw, ty))
        {
            let look = self.turn_toward(view, [0.0, ty]);
            (forward, cmd.right) = if view.whole_keys {
                eyes::whole_keys(yaw, look[1])
            } else {
                rekey(forward, cmd.right, yaw, look[1])
            };
            self.side_ahead = Some(yaw);
            [pitch, yaw] = look;
            recall_look = true;
            watched = true;
        }
        // Pulled back to its objective, a guard walks the last stretch in
        // looking at it while the keys keep the path, as a recall does; not
        // on narrow footing.
        if !recall_look
            && view.enemy.is_none()
            && !view.mantle
            && !view.narrow
            && view.on_ground
            && !view.on_ladder
            && pitch == 0.0
            && forward == 127
            && let Some(at) = careful
        {
            let (_, ty) = aim_angles(view, at);
            let look = self.turn_toward(view, [0.0, ty]);
            (forward, cmd.right) = full_keys(yaw_diff(yaw, look[1]).to_radians());
            [pitch, yaw] = look;
            recall_look = true;
        }
        // Walking to its post or along its lane, a glance toward its side's
        // contact, else where the enemy comes from ([`Bot::walk_look_yaw`]),
        // under the side watch's gate and rule. Last of the walk's looks: a
        // recall, a heard step, an escort's watch, a pre-aim, a side watch
        // or a careful walk in already under way keeps the view.
        let mut contacted = false;
        let glance = |ty: f32| {
            if yaw_diff(ty, yaw).abs() > cap {
                None
            } else if view.whole_keys {
                eyes::whole_look(yaw, ty, cap)
            } else {
                Some(ty)
            }
        };
        if !recall_look
            && view.enemy.is_none()
            && turn_free
            && (self.contact_turned || !(self.view_owned || self.handing_back))
            && self.sees(eyes::Part::Look)
            && self.walks_in(view)
            && let Some(ty) = self.walk_look_yaw(view, glance)
        {
            let look = self.turn_toward(view, [0.0, ty]);
            (forward, cmd.right) = if view.whole_keys {
                eyes::whole_keys(yaw, look[1])
            } else {
                rekey(forward, cmd.right, yaw, look[1])
            };
            [pitch, yaw] = look;
            recall_look = true;
            contacted = true;
        }
        // Slowing onto a leap's foot, then standing on it. Under a recall
        // look the keys are turned off the view, so both scale: a forward
        // key set along the view walked mp_carentan's bots away from their
        // stop into a corner.
        if let Some(w) = foot {
            let flat = (w[0] - view.origin[0]).hypot(w[1] - view.origin[1]);
            // A jump's foot is closed on to the node at a creep's least key:
            // let go 6 short, the body came to rest 5 to 6 off it, where a
            // jump up mp_pavlov's slope fell that the node's walk made.
            let (band, least) = if view.stop_on {
                (FOOT_ON, FOOT_KEY / 127.0)
            } else {
                (crate::nav::LEAP_FOOT * 0.5, 0.0)
            };
            let slow = if flat < band {
                0.0
            } else {
                (flat / LEAP_SLOW).clamp(least, 1.0)
            };
            if recall_look {
                forward = (f32::from(forward) * slow) as i8;
                cmd.right = (f32::from(cmd.right) * slow) as i8;
            } else {
                forward = (slow * 127.0) as i8;
            }
        }
        // Engaging overrides all of this: `footwork` owns the move keys and
        // the aim owns the view.
        cmd.forward = forward;
        if steering
            && view.jump
            && let Some(w) = view.waypoint
        {
            let flat = (w[0] - view.origin[0]).hypot(w[1] - view.origin[1]);
            let rise = w[2] - view.origin[2];
            let cue = if view.leap {
                crate::nav::leap_cue(view.lip, flat, rise)
            } else {
                // The walk that proved the edge held its key at the top
                // every tick: a tick counts as pinned only with the key held
                // at this waypoint, closing on it under the pinned pace (the
                // walk, straight at the top, closes as far as it moves), and
                // not in the air off a jump. A body set off from rest on a
                // foot has not yet held its key (`nav::Follower::jump_wait`).
                // No room test ahead: the edge was proved again by this rule
                // (`nav::NavGraph::reprove_jumps`). Read off the distance
                // moved instead, a bot sliding along the rail over mp_ship's
                // stair drop at (5402, 321, 344) jumped late, past it, into
                // the crease at (5445, 355, 292). On the ground the body has to
                // be slow too, as the walk measures it: one that struck the
                // slanted face of mp_ship's crate at (6207, -74, 80) and slid
                // along it at 2.6 a tick jumped where the walk slid on to the
                // corner, and came down on the crate beside it (seed 661);
                // read so off the ground as well, bots sliding on the hull's
                // curve at (2200, -300, -45) never jumped and stuck in its
                // crease.
                let held = self.pressed == Some(w);
                if !held {
                    self.pin = crate::nav::PinJump::default();
                }
                self.pin_air &= !(view.on_ground || view.on_ladder);
                let armed = !crate::nav::on_jump_top(flat, rise);
                let climbed = self.pin_from.map_or(0.0, |p| view.origin[2] - p[2]);
                let under = crate::nav::jump_under(flat, rise, climbed);
                let to = glam::Vec2::new(w[0] - view.origin[0], w[1] - view.origin[1]);
                let v = glam::Vec2::new(view.velocity[0], view.velocity[1]);
                let closing = v.dot(to.normalize_or_zero()) * (FRAME_MS as f32 / 1000.0);
                let moved = self.pin_from.map_or(f32::INFINITY, |p| {
                    glam::Vec3::from(p).distance(glam::Vec3::from(view.origin))
                });
                let slow = closing < crate::nav::PINNED
                    && !(view.on_ground && moved >= crate::nav::PINNED);
                let stalled = held && slow && !self.pin_air;
                self.pin.before(armed, view.on_ground, under, || true)
                    || self
                        .pin
                        // No pinned jump under a ceiling it cannot rise past:
                        // held up by a body in mp_rocket's gap under the 442
                        // ceiling, a bot jumped there, fell back and spent
                        // its jump.
                        .after(armed, stalled, view.on_ground, view.sliding, true, || {
                            !view.capped
                        })
                        == crate::nav::PinTick::Jump
            };
            cmd.up = crate::nav::jump_key(view.on_ground, cue, self.jump_held);
            self.pin_air |= cmd.up > 0;
        } else {
            self.pin = crate::nav::PinJump::default();
            self.pin_air = false;
        }
        self.pin_from = Some(view.origin);
        // A crouched jump edge: `PM_CheckJump` refuses a crouched body, so
        // the crouch starts on the cmd after the jump's and is held, as a
        // retail client holds it, until the body is on the ground again.
        self.crouch_air &= !view.on_ground;
        if self.crouch_air {
            cmd.wbuttons |= msg::WBUTTON_CROUCH;
            cmd.up = -127;
        }
        self.crouch_air |= view.crouch_jump && cmd.up > 0;
        if posted.is_some_and(|p| p.crouch) && view.enemy.is_none() {
            cmd.wbuttons |= msg::WBUTTON_CROUCH;
            cmd.up = -127;
        }
        // The last of a careful walk in, crouched.
        if careful.is_some_and(|at| dist_sq(view.origin, at) < CAREFUL_CROUCH * CAREFUL_CROUCH)
            && view.enemy.is_none()
            && view.on_ground
            && !view.on_ladder
            && !view.jump
            && !view.mantle
        {
            cmd.wbuttons |= msg::WBUTTON_CROUCH;
            cmd.up = -127;
        }
        // Off the rungs backwards onto a floor behind: jump facing the
        // rungs, which reflects the jump out, then brake facing the same
        // way until the body lands, as `nav::push_off` proved it.
        if view.on_ground || (view.on_ladder && view.push_off.is_none()) {
            self.pushed_off = None;
        }
        if let Some(y) = view.push_off.filter(|_| steering) {
            (pitch, yaw, forward) = (0.0, y, 0);
            cmd.right = 0;
            cmd.up = if self.jump_held { 0 } else { 127 };
            self.pushed_off = Some(y);
        } else if let Some(y) = self.pushed_off {
            (pitch, yaw, forward) = (0.0, y, 127);
            cmd.right = 0;
        }
        // Pinned in a crease: run aside for a few ticks, then at the
        // waypoint again with the pace that slides through.
        if let Some(y) = view.unpin.filter(|_| steering) {
            self.unpin = Some((y, crate::nav::UNPIN_TICKS));
        }
        match self.unpin.as_mut() {
            Some((y, n)) if *n > 0 && steering && view.on_ground => {
                (pitch, yaw, forward) = (0.0, *y, 127);
                cmd.right = 0;
                *n -= 1;
            }
            _ => self.unpin = None,
        }
        // A plain run on the ground: the view comes round to the path's
        // heading at `walk_turn_deg` a tick, and level at its pitch rate
        // ([`Self::pitch_turn`]), and the keys keep the body on the heading
        // meanwhile. A climb, a back down, a jump, a run off a
        // drop and a leap's or a creep's foot keep the view the walk that
        // proved them had. A view an owner let go (a fight, a look at a
        // spot, a throw) comes round the same way (`handing_back`); taken
        // in one tick, the crosshair jumped off the enemy onto the path.
        // On a mantle edge, a UO or CoD4 sprint leg or narrow footing
        // ([`BotView::narrow`]) it takes the heading at once: pmove offers
        // the climb only to a view on the wall, turned keys never start the
        // sprint, and a look under way when the footing turns narrow hands
        // back on keys that drift the body off a beam. Under `RECALL_PACE`, where the recall
        // look gives way, the hand-back still turns: taken at once from rest,
        // it raised deaths over kills and stalls on the objective sets.
        self.handing_back |= self.view_owned;
        // A plain run behind a teammate just ahead eases to a walk
        // (`Bot::spaced`): a team in single file opens out to a blast's
        // width apart instead of falling to one burst or frag.
        // A patrol's hop on to its next post is walked while no enemy is known.
        let patrol_walk = post.is_some_and(|p| p.patrol.is_some_and(|x| x.walk))
            && view.enemy.is_none()
            && self.recall.is_none();
        let ease = (self.spaced(view)
            || patrol_walk
            || careful
                .is_some_and(|at| dist_sq(view.origin, at) >= CAREFUL_CROUCH * CAREFUL_CROUCH))
            && steering
            && view.frag_near.is_none()
            && view.on_ground
            && !view.on_ladder
            && cmd.up == 0
            && foot.is_none()
            && !view.stop
            && !view.jump
            && !view.run_off
            && !view.mantle
            && self.pushed_off.is_none()
            && self.unpin.is_none()
            && !self.creep.creeping();
        let flees = self.flees(view);
        let plain = !ease && steering && foot.is_none();
        let sprint_ready = sprint_breath(view)
            && self.is_sprint_leg(
                view,
                Stride {
                    forward,
                    right: cmd.right,
                    up: cmd.up,
                    plain,
                    flees,
                },
            );
        let path_now = self.handing_back && (view.mantle || sprint_ready || view.narrow);
        let plain_run = steering
            && view.on_ground
            && !view.on_ladder
            && pitch == 0.0
            && forward == 127
            && cmd.right == 0
            && cmd.up == 0
            && foot.is_none()
            && !view.stop
            && !view.jump
            && !view.run_off
            && self.pushed_off.is_none()
            && self.unpin.is_none()
            && !self.creep.creeping();
        if watched {
            // The watch turned the view at its own rate and keyed the path.
        } else if plain_run && !path_now {
            let want = [pitch, yaw];
            (forward, cmd.right, yaw) = self.walk_turn(view, yaw);
            // A hand-back on a whole-key game keeps the path: rekeyed,
            // (127, -4) went out as a full strafe.
            if view.whole_keys && self.handing_back {
                (forward, cmd.right) = eyes::whole_keys(want[1], yaw);
            }
            pitch = self.pitch_turn(view, pitch);
            self.handing_back &= [pitch, yaw] != want;
        } else {
            // The keys turn nothing up or down: off a mantle edge the
            // pitch comes level at its rate still.
            if plain_run && !view.mantle {
                pitch = self.pitch_turn(view, pitch);
            }
            self.handing_back = false;
            // A climb, a jump, a leap, a run off, the air, a run aside, a
            // mantle edge or a sprint leg: the view the walk needs.
            path_need |= steering;
        }
        self.openings.turned = watched || (self.openings.turned && self.handing_back);
        self.escort_turned = escorted || (self.escort_turned && self.handing_back);
        self.preaim_turned = preaimed || (self.preaim_turned && self.handing_back);
        self.contact_turned = contacted || (self.contact_turned && self.handing_back);
        let walked = [pitch, yaw];
        // On the ground the keys are cut to the graph's pace: its walks ran
        // at 190 units/s, and a light weapon's 215 to 228 flies a run off
        // mp_ship's mast platform at (3564, -127, 896) over the narrow ledge
        // at 760 it lands on. The air and
        // ladder moves take no weapon scale, and a jump's tick moves in
        // the air.
        // On UO and CoD4 a long level leg (`Bot::is_sprint_leg`) is
        // sprinted while there is breath for it; the sprint leaves the
        // weapon's scale out (coduo-movement.md 2-4). CoD4's key is worked
        // in `bots::cod4::sprint_key`.
        self.sprint_leg = self.is_sprint_leg(
            view,
            Stride {
                forward,
                right: cmd.right,
                up: cmd.up,
                plain,
                flees,
            },
        );
        let fresh = sprint_breath(view);
        let sprint = self.sprint_leg && fresh;
        self.sprint_run =
            (forward == 127 && view.on_ground && view.enemy.is_none() && fresh).then_some(sprint);
        if sprint {
            cmd.buttons |= msg::BUTTON_SPRINT_V22;
        } else if view.on_ground && !view.on_ladder && cmd.up == 0 {
            forward = crate::nav::paced_key(forward, view.move_scale);
            cmd.right = crate::nav::paced_key(cmd.right, view.move_scale);
        }
        if ease {
            forward = (f32::from(forward) * EASE_KEY) as i8;
            cmd.right = (f32::from(cmd.right) * EASE_KEY) as i8;
        }
        #[cfg(any(test, feature = "testing"))]
        if STILL_BY.load(std::sync::atomic::Ordering::Relaxed) {
            self.gate_read = Some(self.gate_terms(view));
        }
        // Quiet stretch: crouched, so no pmove raises a step (0.65 of the
        // pace, the ADS walk 0.4); stands for the edges below, gives way to
        // a sprint.
        if !sprint
            && steering
            && foot.is_none()
            && !view.stop
            && view.on_ground
            && !view.on_ladder
            && !view.jump
            && !view.mantle
            && !view.run_off
            && view.seat.is_none()
            && view.push_off.is_none()
            && self.pushed_off.is_none()
            && self.unpin.is_none()
            && cmd.up == 0
            && self.quiet_stretch(view)
        {
            cmd.wbuttons |= msg::WBUTTON_CROUCH;
            cmd.up = -127;
        }
        cmd.forward = forward;
        // Held at rest in the air with a climb offered: the jump takes it.
        // mp_citystreets' curb pin holds a body under every move key, on
        // retail too, and lets it go only up the climb.
        if self.held() && view.climb_offered {
            cmd.up = 127;
        }
        self.jump_held = cmd.up > 0;
        self.pressed = view.waypoint.filter(|_| forward != 0);
        // A `bas` charge about to go: the keys keep running the graph's way
        // out whatever the fight wants, and no bipod goes down. A planter
        // and a defender fighting in the charge room both stood in the
        // blast to the end (seed 5). A retrieval carrier runs on the same
        // way (`team`'s `carrying`), and so does a bot by a burning hull.
        let clearing = Self::blast_near(view).is_some()
            || wreck_near(&view.wrecks, view.origin).is_some()
            || self.carrying(view);
        let path = ((cmd.forward, cmd.right, cmd.up, cmd.wbuttons), yaw);
        // The rungs hold the hands empty: no fight, cover
        // or look round takes the climb's keys or view there. Fighting, a
        // climber hung 90 up mp_ship's hold ladder and held the bots under it.
        let rungs = view.on_ladder && !view.on_ground;
        if rungs {
            self.cover.let_go();
        }
        if self.shoot {
            self.track(view);
            let keys = (cmd.forward, cmd.right, cmd.up, cmd.wbuttons);
            if rungs {
                // Nothing in hand to fight with.
            } else if !clearing && let Some(aim) = self.think_armor(view, &mut cmd, yaw) {
                [pitch, yaw] = aim;
            } else if let Some(e) = view.enemy
                && !(clearing && view.lmg)
                && !flees
                && let Some(aim) = self.engage(view, e, &mut cmd)
            {
                #[cfg(any(test, feature = "testing"))]
                {
                    self.aimed = true;
                }
                self.fight_left = (!clearing).then_some((cmd.forward, cmd.right));
                if clearing {
                    (cmd.forward, cmd.right) = rekey(keys.0, keys.1, yaw, aim[1]);
                    (cmd.up, cmd.wbuttons) = (keys.2, keys.3);
                    cmd.buttons &= !msg::BUTTON_ADS;
                }
                [pitch, yaw] = aim;
            } else if let Some(p) = view.sidestep.filter(|_| {
                view.friend_in_line
                    && !view.lmg
                    && !clearing
                    && !flees
                    && view
                        .enemy
                        .is_some_and(|e| self.target.as_ref().is_some_and(|t| t.slot == e.slot))
            }) {
                // Reacting to a target behind a teammate: the step aside
                // starts on the walk's view, the aim waits on the delay.
                let toward = (p[1] - view.origin[1])
                    .atan2(p[0] - view.origin[0])
                    .to_degrees();
                (cmd.forward, cmd.right) = full_keys(yaw_diff(toward, yaw).to_radians());
                self.stand(&mut cmd);
            } else if view.lmg && view.deployed && self.lmg_linger > 0 && !clearing {
                // The bipod stays down a while for the target to show again.
                cmd.buttons |= msg::BUTTON_ADS;
                cmd.forward = 0;
                cmd.right = 0;
                [pitch, yaw] = [yaw_diff(view.view[0], 0.0), view.view[1]];
            } else if view.enemy.is_none()
                && !clearing
                && let Some(look) = self.face_hurt(view, &mut cmd, yaw)
            {
                [pitch, yaw] = look;
            } else if view.enemy.is_none()
                && !clearing
                && let Some(look) = self.cover_unseen(view, &mut cmd)
            {
                [pitch, yaw] = look;
            }
        }
        [pitch, yaw] = self.retreat_keys(view, &mut cmd, path.0, path.1, [pitch, yaw]);
        // Another's frag is run from only while in view: the walk's view,
        // turned along the way out, lost it, and the bot walked back in.
        if yaw == path.1 && self.watches_frag(view) {
            yaw = view.view[1];
        }
        self.flee(view, &mut cmd, yaw, Some(path));
        // In the air off a drop the keys are the landing's, whatever a fight,
        // cover, a retreat, a frag or a plan under way made of them: strafing
        // on, bots flew past mp_ship's ledges into the hold.
        if let Some(to) = view.down_on.filter(|_| !view.on_ground && !view.on_ladder) {
            let (heading, key) = drop_keys(view, to);
            (cmd.forward, cmd.right) = rekey(key, 0, heading, yaw);
        }
        // A switch ends when it lands, or when the weapon is gone (dropped,
        // or swapped at a pickup) and the byte would read as a holster for
        // good.
        if let Some(w) = self.switch_to
            && (view.weapon == w
                || view
                    .weapons_held
                    .checked_shr(u32::from(w))
                    .is_none_or(|m| m & 1 == 0))
        {
            self.switch_to = None;
        }
        if self.shoot {
            self.off_launcher(view);
            self.off_dry(view);
            self.sidearm(view);
        }
        if let Some(w) = self.switch_to {
            cmd.weapon = w;
        }
        // A clip under half: not the pistol, which goes back by then, nor
        // a grenade.
        let short = view.clip > 0
            && 2 * view.clip < view.survive.clip_size
            && view.pistol != Some(view.weapon)
            && view.grenade != Some(view.weapon);
        // A slip: the clip dropping under half is reloaded where the bot
        // stands, mid-fight, rolled once per clip.
        if !short {
            self.open_reload = None;
        } else if self.quiet_ticks < QUIET_RELOAD_TICKS && self.open_reload.is_none() {
            self.open_reload = Some(self.slips(self.skill.open_reload));
        }
        let tactical = short && self.quiet_ticks >= QUIET_RELOAD_TICKS;
        let in_the_open = short && self.open_reload == Some(true);
        // A dry clip reloads, and so does one under half once no enemy has
        // been in sight for [`QUIET_RELOAD_TICKS`], unless a switch is
        // putting it away or there is nothing to load; the tap is
        // suppressed while the machine is busy so a held bit cannot restart
        // the reload it started.
        if (view.clip == 0 || tactical || in_the_open)
            && view.busy_ms == 0
            && self.switch_to.is_none()
            && view.loaded >> view.weapon.min(63) & 1 == 1
        {
            cmd.wbuttons |= msg::WBUTTON_RELOAD;
        }
        self.retreat_update(view);
        self.walking = steering && view.on_ground && !view.on_ladder && !self.engaged();
        self.view_owned = recall_look || [pitch, yaw] != walked;
        // Another owner's view ends the watch: it does not go on through
        // that view's hand-back.
        if self.view_owned && !(watched && [pitch, yaw] == walked) {
            self.openings.end();
        }
        if self.view_owned && !(escorted && [pitch, yaw] == walked) {
            self.escort_turned = false;
        }
        if self.view_owned && !(preaimed && [pitch, yaw] == walked) {
            self.preaim_turned = false;
        }
        if self.view_owned && !(contacted && [pitch, yaw] == walked) {
            self.contact_turned = false;
        }
        // Only the walk hands its view back: a fight that holds it is not.
        self.handing_back &= !self.view_owned;
        self.path_view = path_need && !self.view_owned;
        cmd.angles = cmd_angles(view, [pitch, yaw]);
        cmd
    }

    /// The body has closed on its waypoint by [`CLOSING`] since `from`,
    /// across plus up or down: the measure the follower's own give-up runs
    /// on (`nav::Follower::waypoint`). A slow way on is no stall. On
    /// mp_ship's crow's nest a bot backing for the deck slid along the
    /// hatch's rim at under a unit a tick, one climbing bobbed under the
    /// head's lip, one turned onto the head off its exit; each read as
    /// stuck, and the spell ran it down the hatch past the rungs.
    fn closes_in(&self, view: &BotView, from: [f32; 3]) -> bool {
        let Some(w) = view.waypoint else {
            return false;
        };
        let left = |p: [f32; 3]| (w[0] - p[0]).hypot(w[1] - p[1]) + (w[2] - p[2]).abs();
        left(from) - left(view.origin) >= CLOSING
    }

    /// On the ground on the last point of a walked-out plan: the body has
    /// arrived and is not stuck. Its keys jiggle it a few units about the
    /// point, which the stall circle read as stuck; the spell's heading ran
    /// a bot at its goal on mp_ship's crow's nest head down the hatch.
    fn at_goal(&self, view: &BotView) -> bool {
        let Some(w) = view.waypoint.filter(|_| self.walked_out) else {
            return false;
        };
        let o = view.origin;
        view.on_ground
            && !view.on_ladder
            && (w[0] - o[0]).hypot(w[1] - o[1]) < STALL_RADIUS
            && (w[2] - o[2]).abs() < vcod_common::pmove::STEPSIZE
    }

    /// On or just off the rungs right under a waypoint over them: a climb
    /// that bobs under the ladder's top, let go 8 under it, falling back
    /// and grabbing again until a step-up clears the lip. It steps on in
    /// about ten ticks; the stall circle read it as stuck and the spell
    /// climbed down, again and again under mp_ship's crow's nest plate.
    fn topping(&self, view: &BotView) -> bool {
        let Some(w) = view.waypoint else {
            return false;
        };
        let rise = w[2] - view.origin[2];
        self.rungs_ago <= RUNG_GRACE
            && rise > 0.0
            && rise < vcod_common::pmove::JUMP_HEIGHT
            && (w[0] - view.origin[0]).hypot(w[1] - view.origin[1]) < TOPPING_REACH
    }

    /// (pitch, yaw, forward) that take the body toward waypoint `to`. A
    /// waypoint well above, or the body on a ladder with the waypoint above,
    /// is climbed looking up; one well below, or below while on a ladder, is
    /// backed toward facing away, creeping at the lip. That is how the
    /// graph's walks proved the edge (`crate::nav`).
    pub(super) fn steer(&mut self, view: &BotView, to: [f32; 3]) -> (f32, f32, i8, i8) {
        let from = view.origin;
        self.recentring = self.recentring.filter(|_| view.on_ladder);
        let yaw = (to[1] - from[1]).atan2(to[0] - from[0]).to_degrees();
        let dz = to[2] - from[2];
        // A head a step below on a lip just across the face, within a body's
        // half-width of the rungs, is climbed over: backing off the rungs
        // there pushed the body off the face and short of mp_ship's hold
        // ladder lip at (4332, -87, 615). Farther across, the back off
        // stays: two bots side by side over the top of the ladder at
        // x 3792 pinned each other there. Rungs that let go only past their
        // top (`BotView::tops_out`) are climbed on for any head across:
        // backed down once level with the floor 77 across mp_matmata's
        // ladder at (5025, 6749), a CoD2 bot went up and down to the end.
        // Only a head over the rungs, not a floor off along the face: on
        // mp_ship's ladder at (3454, 340) from the deck at 352 a body
        // grabbed at the foot with the deck's next node 75 along climbed
        // and backed about a step over the deck for 2 s.
        let n = view.ladder_normal;
        let across = (to[0] - from[0]) * n[0] + (to[1] - from[1]) * n[1];
        let along = (to[0] - from[0]) * n[1] - (to[1] - from[1]) * n[0];
        // Over a rail there the body stands up to a jump above that head.
        let over_top = (across < -1.0 && view.tops_out && dz > -vcod_common::pmove::JUMP_HEIGHT)
            || (dz > -vcod_common::pmove::STEPSIZE
                && (-vcod_common::pmove::HALF_WIDTH..-1.0).contains(&across)
                && along.abs() < OVER_TOP_ALONG);
        // Down a drop a run flies past, at the pace that lands on its floor.
        // In the air the view stays on the way there, and `think_wander` keys
        // the landing last. A run from a live frag has no time for the pace.
        let runs = view.on_ground && self.runs_from(view).is_some();
        if let Some(to) = view.down_on.filter(|_| !view.on_ladder && !runs) {
            self.creep.hold(127, yaw);
            if !view.on_ground {
                return (0.0, view.view[1], 0, 0);
            }
            let (heading, key) = drop_keys(view, to);
            return (0.0, heading, key, 0);
        }
        // A jump edge was proved by a forward run whatever its drop: backed
        // off mp_ship's stair at (5402, 321, 344) for the floor 140 under
        // it, a bot jumped backwards onto the stair and slid down it
        // (seed 1275). A drop deeper than a
        // jump that the graph's run misses was backed down, and is backed
        // here too (`BotView::back_drop`).
        let backs = (dz < -BACK_DOWN_HEIGHT || view.back_drop) && !view.run_off && !view.jump;
        if backs || (view.on_ladder && dz < 0.0 && !over_top) {
            let flat = (to[0] - from[0]).hypot(to[1] - from[1]);
            let forward = crate::nav::back_move(flat, view.on_ladder);
            // Off the head of a ladder whose fall kills, the creep faces
            // the rungs and strafes to their middle: backed toward the
            // foot from a few units off the line, bots slid past mp_ship's
            // crow's nest rungs down the hatch.
            if !view.on_ladder
                && forward == -crate::nav::CREEP
                && let Some((face, middle)) = view.back_face
            {
                let yaw = self.creep.hold(forward, face);
                let right = along_face(yaw, from, middle).clamp(forward, -forward);
                return (-crate::nav::LADDER_PITCH, yaw, forward, right);
            }
            let yaw = self.creep.hold(forward, yaw_diff(yaw + 180.0, 0.0));
            // On the rungs only the strafe moves a body along the face, and
            // only facing it: square into it, sliding toward the waypoint,
            // or a floor beside the ladder is passed under its lip
            // (mp_ship's hold ladder at z 304).
            if view.on_ladder
                && let Some(yaw) = crate::nav::climb_yaw(view.ladder_normal.into())
            {
                let right = along_face(yaw, from, [to[0], to[1]]);
                return (-crate::nav::LADDER_PITCH, yaw, forward, right);
            }
            return (-crate::nav::LADDER_PITCH, yaw, forward, 0);
        }
        self.creep.hold(127, yaw);
        if view.on_ladder && dz > vcod_common::pmove::STEPSIZE {
            // Square into the face, strafing toward the climb's line, until
            // level with the waypoint: a ledge beside the rungs is stepped
            // onto facing it.
            let yaw = crate::nav::climb_yaw(view.ladder_normal.into()).unwrap_or(yaw);
            let middle = view.ladder_middle.filter(|_| dz > STRAFE_STOP);
            let right = middle.map_or(0, |m| along_face(yaw, from, m));
            // Far off the middle on a face slanted off the grab's normal,
            // CoD2's and 1.7's press into the face drives a slide along it:
            // the climb pauses while the strafe takes the body back to the
            // middle. Held where it is (a corner, another body), it climbs on.
            let (s, c) = yaw.to_radians().sin_cos();
            let side = view.velocity[0] * s - view.velocity[1] * c;
            let off = middle.map_or(0.0, |m| face_off(yaw, from, m).abs());
            let far = off > LADDER_SLIDE || (self.recentring.is_some() && off >= LADDER_CENTRED);
            self.recentring = (view.tops_out && far).then(|| match self.recentring {
                Some(n) if n >= LADDER_HELD_TICKS || side.abs() < 1.0 => n + 1,
                _ => 0,
            });
            if self.recentring.is_some_and(|n| n < LADDER_HELD_TICKS) {
                return (-crate::nav::LADDER_PITCH, yaw, 0, right);
            }
            // Released while the body still slides the other way: under a
            // full-rate climb the strafe's accelerate adds nothing to a pace
            // the grab carried in, and only a released key bleeds it
            // (`pmove::ladder_move`). Held, a climber that grabbed mp_depot's
            // ladder at (-417, 1112) running west slid off its edge.
            let right = if side * f32::from(right) < 0.0 && side.abs() > 1.0 {
                0
            } else {
                right
            };
            (-crate::nav::LADDER_PITCH, yaw, 127, right)
        } else if dz > CLIMB_HEIGHT || view.on_ladder {
            (-crate::nav::LADDER_PITCH, yaw, 127, 0)
        } else {
            (0.0, yaw, 127, 0)
        }
    }

    /// The walking view one tick on toward the path's heading `want`, at
    /// most [`Skill::walk_turn_deg`], and the (forward, right) keys that run
    /// the body along `want` from it ([`rekey`]'s turn), scaled so the
    /// larger is 127: `PM_CmdScale` then gives the run's full speed.
    fn walk_turn(&self, view: &BotView, want: f32) -> (i8, i8, f32) {
        let cur = view.view[1];
        let d = yaw_diff(want, cur);
        let most = self.skill.walk_turn_deg;
        if d.abs() <= most {
            return (127, 0, want);
        }
        let look = cur + d.clamp(-most, most);
        let off = yaw_diff(want, look).to_radians();
        let (f, r) = (off.cos(), -off.sin());
        let m = f.abs().max(r.abs());
        let key = |k: f32| (k / m * 127.0).round().clamp(-127.0, 127.0) as i8;
        (key(f), key(r), look)
    }

    /// The walking view's pitch one tick on toward `want`, at most
    /// [`PITCH_TURN_SHARE`] of [`Skill::walk_turn_deg`]: a fight's or a
    /// ladder's pitch comes level, not in one tick. pmove flattens the
    /// forward on the ground and in the air, so the keys stand as they are.
    fn pitch_turn(&self, view: &BotView, want: f32) -> f32 {
        let d = yaw_diff(want, view.view[0]);
        let most = self.skill.walk_turn_deg * PITCH_TURN_SHARE;
        want - (d - d.clamp(-most, most))
    }

    /// A new stall window from `at`.
    pub(super) fn restart_stall(&mut self, at: [f32; 3]) {
        self.stall_origin = at;
        self.stall_ticks = 0;
        self.stall_reach = 0.0;
    }

    /// Whether this tick's [`Self::think`] can read [`BotView::drop_ahead`]:
    /// only a heading picked or kept off the waypoint does ([`Self::shuns`]),
    /// with no waypoint, on a spell, on guard, or on a stall window's last
    /// tick with the body still in its circle. The probe is the view's
    /// dearest part, so the server runs it only then.
    pub(crate) fn reads_drops(&self, view: &BotView) -> bool {
        let reach = self
            .stall_reach
            .max(dist_sq(view.origin, self.stall_origin));
        view.waypoint.is_none()
            || self.unstick_ticks > 0
            || (self.stall_ticks + 1 >= STALL_TICKS && reach < STALL_RADIUS * STALL_RADIUS)
            || self.objective_standing(view)
    }

    /// Whether this tick's [`Self::think`] can pick a wander heading, the
    /// one reader of [`BotView::wall_ahead`]: a tick [`Self::reads_drops`]
    /// names, or one on guard behind a bipod or at a cover spot (taken
    /// without asking whether a retreat holds it, which the think may
    /// start). Eight box traces a bot, so the server feels for walls only
    /// then.
    pub(crate) fn reads_walls(&self, view: &BotView) -> bool {
        self.reads_drops(view)
            || view.deployed
            || view
                .survive
                .cover
                .is_some_and(|c| retreat::at_cover(view.origin, c))
    }

    /// Whether this tick's [`Self::think`] can draw a guard's look
    /// ([`Self::watch_heading`]), the one reader of
    /// [`BotView::watch_walls`]: a guard on its post, not patrolling it, or
    /// a retaker at its gather, with the held heading run out, or the
    /// post's way in changed (the think draws again then). Taken whether
    /// or not it stands there (a give-way behind a bipod or at cover still
    /// does). With the look on, also a bot standing off a post with the
    /// held heading run out: it watches where the enemy comes from.
    pub(crate) fn reads_watch_walls(&self, view: &BotView) -> bool {
        let due = self.heading_ticks == 0;
        if !due
            && view
                .guard_post
                .is_none_or(|p| p.approach == self.watched_way)
        {
            return false;
        }
        let t = self.objective_target(view);
        match (t.and_then(|t| self.post(view, &t)), t) {
            (Some(p), _) if Self::unlinked_on_post(view, &p) => {
                (due || p.approach != self.watched_way) && !Self::patrols(view, &p)
            }
            (None, Some(t @ ObjTarget::Gather { .. })) => due && Self::at_objective(view, &t),
            _ => {
                due && self.sees(eyes::Part::Look) && view.enemy_from.is_some() && self.stands(view)
            }
        }
    }

    /// On its post `p` and not planting or defusing: [`Self::think_wander`]'s
    /// posted guard once it also holds still there.
    fn unlinked_on_post(view: &BotView, p: &GuardPost) -> bool {
        !view.linked && Self::on_post(view, p)
    }

    /// On patrol, on its post `p` with its hands and feet free: the guard
    /// watches ([`Self::patrol_watch`]) and draws no heading.
    fn patrols(view: &BotView, p: &GuardPost) -> bool {
        p.patrol.is_some() && !view.deployed && !view.on_ladder && !view.mantle
    }

    /// Whether the driver casts this tick's side rays ([`BotView::sides`]),
    /// the one reader being [`Self::side_watch`]: with [`Bot::eyes`]' sides on, for
    /// a walker at [`RECALL_PACE`] or more with no enemy and no recall look,
    /// on the slot's grid of [`eyes::SIDE_EVERY`] ticks once
    /// [`eyes::Openings::every`] have passed since the last probe
    /// ([`eyes::Openings::due`]). Two shot traces a probe.
    pub(crate) fn reads_sides(&self, view: &BotView, slot: usize) -> bool {
        self.sees(eyes::Part::Sides)
            && self.walking
            && view.waypoint.is_some()
            && view.seat.is_none()
            && view.enemy.is_none()
            && view.speed >= RECALL_PACE
            && !self.recall.is_some_and(|r| r.look.is_some_and(|n| n > 0))
            && (self.clock.wrapping_add(1).wrapping_add(slot as u32))
                .is_multiple_of(eyes::SIDE_EVERY)
            && self.openings.due(self.clock.wrapping_add(1))
    }

    /// With [`Bot::push`] and [`Bot::push_aim`] on, the pre-aim spot the
    /// driver tests this tick ([`BotView::preaim_clear`]), on the slot's
    /// grid of [`PREAIM_EVERY`] ticks for a walker with spots and no enemy:
    /// the held look's spot, else the first in [`BotView::preaim`] not yet
    /// looked at this life, nor found shut in the last
    /// [`PREAIM_SHUT_TICKS`], within the glance cap of the path. A walker is
    /// on the ground off the rungs at [`RECALL_PACE`] or more, not held
    /// for an entry. One shot trace.
    pub(crate) fn reads_preaim(&self, view: &BotView, slot: usize) -> Option<[f32; 3]> {
        if !(self.push && self.push_aim)
            || view.preaim.is_empty()
            || view.enemy.is_some()
            || view.seat.is_some()
            || !view.on_ground
            || view.on_ladder
            || view.speed < RECALL_PACE
            || self.entry_holds(view)
            || !(self.clock.wrapping_add(1).wrapping_add(slot as u32)).is_multiple_of(PREAIM_EVERY)
        {
            return None;
        }
        let path = super::path_yaw(view)?;
        if let Some(l) = self.preaim {
            return Some(l.at);
        }
        let tick = self.clock.wrapping_add(1);
        let shut = |at: &[f32; 3]| (self.preaim_shut.iter()).any(|(s, t)| s == at && *t > tick);
        (view.preaim.iter())
            .find(|at| {
                !self.preaim_checked.contains(at) && !shut(at) && self.in_glance(view, path, **at)
            })
            .copied()
    }

    /// `at` lies within the glance cap of a path at `path`, from the eye.
    fn in_glance(&self, view: &BotView, path: f32, at: [f32; 3]) -> bool {
        let (_, ty) = aim_angles(view, at);
        yaw_diff(ty, path).abs() <= eyes::glance_cap(self.skill.fov_deg)
    }

    /// Ahead of the brain, the pre-aim look ([`PreaimLook`]): a spot tested
    /// clear ([`BotView::preaim_clear`]), not looked at this life and within
    /// the glance cap starts one, held a hash of [`PREAIM_HOLD_TICKS`], if
    /// the walk turns to it this think (else it is dropped, unchecked). It
    /// ends once that runs out, the spot leaves the cap or a test finds the
    /// line closed, and the spot is looked at for this life. A spot tested
    /// shut with no look on it is skipped [`PREAIM_SHUT_TICKS`]. The arm
    /// off, death or the spectator ends it.
    pub(super) fn track_preaim(&mut self, view: &BotView) {
        if !(self.push && self.push_aim) || !view.playing || view.dead {
            self.preaim = None;
            return;
        }
        let clock = self.clock;
        self.preaim_shut.retain(|(_, t)| *t > clock);
        // One the walk never ran on (a think that did not walk).
        if self.preaim.is_some_and(|l| !l.turned) {
            self.preaim = None;
        }
        let path = super::path_yaw(view);
        if let Some(l) = self.preaim {
            let closed = view.preaim_clear == Some((l.at, false));
            let left = path.is_some_and(|p| !self.in_glance(view, p, l.at));
            if self.clock >= l.until || closed || left {
                self.preaim_checked.push(l.at);
                self.preaim = None;
            }
            return;
        }
        if let Some((at, false)) = view.preaim_clear {
            self.preaim_shut.push((at, clock + PREAIM_SHUT_TICKS));
        }
        if let Some((at, true)) = view.preaim_clear
            && view.enemy.is_none()
            && !self.preaim_checked.contains(&at)
            && path.is_some_and(|p| self.in_glance(view, p, at))
        {
            let (lo, hi) = PREAIM_HOLD_TICKS;
            let key = (at[0].to_bits()
                ^ at[1].to_bits().rotate_left(11)
                ^ at[2].to_bits().rotate_left(22)) as usize;
            let n =
                lo + (posts::draw(key, self.clock, PREAIM_SALT) % u64::from(hi - lo + 1)) as u32;
            self.preaim = Some(PreaimLook {
                at,
                until: self.clock + n,
                turned: false,
            });
        }
    }

    /// With [`Bot::quiet`] on in a quiet life ([`Self::draws_quiet_life`]),
    /// an S&D attacker within [`QUIET_NEAR`] of any site, before the plant
    /// and off its objective, while the other side hears steps
    /// ([`BotView::enemy_hears`]): no enemy in view and no hit for
    /// [`QUIET_CALM_MS`]. The walk crouches it there, the bomb carrier too.
    /// A recall, seen or heard, keeps the crouch: the bot sneaks on it.
    pub(crate) fn quiet_stretch(&self, view: &BotView) -> bool {
        self.quiet && self.quiet_shut(view) == Some(0)
    }

    /// The terms that hold [`Self::quiet_stretch`] shut, a bit per
    /// [`QUIET_TERMS`] entry; `None` off an S&D attacker before the plant.
    /// A testing build splits the calm bit two ways (`sd step-src`).
    pub(crate) fn quiet_shut(&self, view: &BotView) -> Option<u16> {
        let sd = (view.sd.as_ref()).filter(|sd| sd.role == ObjRole::Attack && sd.bomb.is_none())?;
        let calm = (QUIET_CALM_MS / crate::server::FRAME_MS) as u32;
        let near =
            (sd.sites.iter()).any(|s| dist_sq(view.origin, s.stand) < QUIET_NEAR * QUIET_NEAR);
        #[cfg_attr(not(any(test, feature = "testing")), allow(unused_mut))]
        let mut terms = [
            !near,
            self.on_objective,
            view.enemy.is_some() || self.since_fight < calm,
            false,
            !self.quiet_life,
            !view.enemy_hears,
        ];
        // The gate reads only whether the calm bit is set; the split names
        // a fight now or the calm count after one.
        #[cfg(any(test, feature = "testing"))]
        if terms[2] {
            let fight = view.enemy.is_some() || view.hurt.is_some();
            terms[2..4].copy_from_slice(&[fight, !fight]);
        }
        Some((terms.iter().enumerate()).fold(0, |m, (i, &t)| m | (u16::from(t) << i)))
    }

    /// `bot_match`'s `sd step-src`: what held this think's quiet stretch
    /// shut, read as if [`Bot::quiet`] were on, for the steps the other side
    /// heard of it. Default off an S&D attacker before the plant. It takes
    /// the terms the walk's gate read ([`Bot::gate_read`]): the think moves
    /// the recall and the objective after the gate. A think whose walk never
    /// reached the gate reads them at its end.
    #[cfg(any(test, feature = "testing"))]
    pub(super) fn step_src_of(&self, view: &BotView, cmd: &UserCmd) -> StepSrc {
        let (shut, heard) = self.gate_read.unwrap_or_else(|| self.gate_terms(view));
        StepSrc {
            attacker: shut.is_some(),
            shut: shut.unwrap_or(0),
            crouched: cmd.up < 0 && shut.is_some(),
            heard: heard && shut.is_some(),
        }
    }

    /// The quiet-stretch terms and a heard-only recall held, now.
    #[cfg(any(test, feature = "testing"))]
    pub(super) fn gate_terms(&self, view: &BotView) -> (Option<u16>, bool) {
        (self.quiet_shut(view), self.recall.is_some_and(|r| !r.seen))
    }

    /// Whether the life just begun crosses quietly: a hash of the slot and
    /// the lives begun (each round's among them) under
    /// [`Skill::quiet_in`], never a draw on the bot's rng.
    pub(super) fn draws_quiet_life(&self) -> bool {
        let d = posts::draw(self.slot, self.lives, QUIET_SALT);
        ((d >> 40) as f32 / (1u64 << 24) as f32) < self.skill.quiet_in
    }

    /// Whether the driver feels the footing this tick ([`BotView::narrow`]),
    /// the one reader being the looks that turn a walker's keys off its
    /// path: the recall look, a heard step's, an escort's watch, a pre-aim,
    /// the side watch and a careful walk in, and the hand-back of any view,
    /// which takes the path at once there. A walker on the ground, off a
    /// mantle edge, with no enemy in view and one of them to hand; at
    /// [`RECALL_PACE`] or more but for the walk in and a hand-back, and the
    /// step look, the escort's watch, the pre-aim and the side watch off a
    /// sprint leg, as their gate is. A pre-aim counts on the tick its spot
    /// is tested ([`BotView::preaim_clear`]) and while its look is held. A
    /// remembered spot counts once the recall look could turn to it this
    /// tick, read before [`Self::remember`] runs it down a tick, and so does
    /// a glance ([`Bot::glance_at`]). Up to eleven point traces.
    pub(crate) fn reads_footing(&self, view: &BotView) -> bool {
        let recall = self.recall.is_some_and(|r| {
            r.look != Some(0)
                && (r.seen
                    || self
                        .skill
                        .noise_ticks
                        .saturating_sub(r.ticks.saturating_sub(1))
                        >= self.skill.noise_turn_ticks)
                && dist_sq(view.origin, r.at) < SHOOT_RANGE * SHOOT_RANGE
        });
        view.on_ground
            && !view.on_ladder
            && !view.mantle
            && view.waypoint.is_some()
            && view.seat.is_none()
            && view.enemy.is_none()
            && ((view.speed >= RECALL_PACE
                && ((self.shoot
                    && (recall
                        || view.noise.is_some()
                        || self.glancing(self.clock + 1).is_some()))
                    || (!sprint_ahead(view)
                        && (self.step_look.is_some()
                            || view.step.is_some()
                            || self.sees(eyes::Part::Sides)
                            || (self.sees(eyes::Part::Look) && self.walks_in(view))
                            || view.follow.is_some()
                            || (self.push
                                && self.push_aim
                                && (self.preaim.is_some() || view.preaim_clear.is_some()))))))
                || (view.guard_post.is_some_and(|p| p.careful.is_some())
                    && self.careful(view).is_some())
                || self.view_owned
                || self.handing_back)
    }

    /// The side watch's yaw this tick, unclamped ([`eyes::Openings::update`]):
    /// the probe, if any, read against the last; in open ground the last
    /// seen enemy, else where the enemy comes from.
    fn side_watch(&mut self, view: &BotView) -> Option<f32> {
        if !self.sees(eyes::Part::Sides) {
            self.openings = Default::default();
            return None;
        }
        let path = super::path_yaw(view)?;
        let eye = [
            view.origin[0],
            view.origin[1],
            view.origin[2] + view.eye_height,
        ];
        let draw = if view.sides.is_some() {
            self.rand() as u32
        } else {
            0
        };
        let contact = (self.recall.filter(|r| r.seen).map(|r| r.eye)).or(view.enemy_from);
        let sides = view.sides.map(|d| (d, view.side_deg));
        self.openings
            .update(sides, eye, path, self.clock, draw, contact)
    }

    /// The view yaw a side watch toward `ty` takes from a path at `path`:
    /// within the glance cap, or on a whole-key game exactly
    /// [`eyes::WHOLE_WATCH_DEG`] off toward it, none where the cap is less.
    fn watch_yaw(&self, view: &BotView, path: f32, ty: f32) -> Option<f32> {
        let cap = eyes::glance_cap(self.skill.fov_deg);
        let off = yaw_diff(ty, path);
        if !view.whole_keys {
            return Some(path + off.clamp(-cap, cap));
        }
        (cap >= eyes::WHOLE_WATCH_DEG).then(|| path + eyes::WHOLE_WATCH_DEG.copysign(off))
    }

    /// A guard's look from its post: toward `look`, the objective or its
    /// way in ([`GuardPost::watched`]), up to
    /// [`WATCH_DEG`] either side, held as a wander heading is. One into a
    /// wall is drawn again; after [`WATCH_DRAWS`] it is `look` itself.
    fn watch_heading(&mut self, view: &BotView, look: [f32; 3]) {
        let toward = (look[1] - view.origin[1])
            .atan2(look[0] - view.origin[0])
            .to_degrees();
        let mut heading = toward;
        for _ in 0..WATCH_DRAWS {
            let off = (self.rand() % (2 * WATCH_DEG + 1)) as f32 - WATCH_DEG as f32;
            if !view.watch_walls[octant(toward + off)] {
                heading = toward + off;
                break;
            }
        }
        self.heading = heading.rem_euclid(360.0);
        self.heading_ticks = 40 + (self.rand() % 40) as u32;
        self.restart_stall(view.origin);
    }

    /// The yaw a patrolling guard on its post `p` turns to this tick, at
    /// most [`Skill::walk_turn_deg`] from the view: its [`Watch`], drawn
    /// again once it runs out or the post changes. A watch looks at the
    /// post's way in, else its look ([`GuardPost::watched`]); a glance
    /// at [`super::Patrol::glance`] or behind, half each where there is
    /// another lane's look. Draws off the bot's own generator, never
    /// writes [`Self::heading`]. A corner's step out is the same post: its
    /// watch holds across the step.
    pub(super) fn patrol_watch(&mut self, view: &BotView, p: &GuardPost) -> f32 {
        let post = p.patrol.map_or(p.at, |x| x.post);
        let w = match self.watch.filter(|w| w.post == post && w.ticks > 0) {
            Some(w) => Watch {
                ticks: w.ticks - 1,
                ..w
            },
            None => {
                let bearing = |at: [f32; 3]| {
                    (at[1] - view.origin[1])
                        .atan2(at[0] - view.origin[0])
                        .to_degrees()
                };
                let toward = bearing(p.watched());
                let glance = self.rand() % 1000 < GLANCE_PER_MILLE;
                let (yaw, (lo, hi)) = if glance {
                    let other = p.patrol.and_then(|x| x.glance);
                    let yaw = match other {
                        Some(at) if self.rand() % 2 == 0 => bearing(at),
                        _ => {
                            let off = self.rand() % (2 * BEHIND_DEG + 1) - BEHIND_DEG;
                            toward + 180.0 + off as f32
                        }
                    };
                    (yaw, GLANCE_TICKS)
                } else {
                    (toward, PATROL_WATCH_TICKS)
                };
                Watch {
                    post,
                    yaw: yaw.rem_euclid(360.0),
                    // Held this tick and `ticks` more: `lo` to `hi` in all.
                    ticks: lo - 1 + self.rand() as u32 % (hi - lo + 1),
                    glance,
                }
            }
        };
        self.watch = Some(w);
        self.stand_turn(view, w.yaw)
    }

    /// A standing view one tick on toward `want`, at most
    /// [`Skill::walk_turn_deg`]: a new heading or watch is turned to, not
    /// taken in one tick.
    fn stand_turn(&self, view: &BotView, want: f32) -> f32 {
        let cur = view.view[1];
        let most = self.skill.walk_turn_deg;
        (cur + yaw_diff(want, cur).clamp(-most, most)).rem_euclid(360.0)
    }

    /// A fresh wander heading, and a new stall baseline to measure it by.
    fn pick_heading(&mut self, view: &BotView) {
        self.heading = (self.rand() % 360) as f32;
        // Turned a step at a time off a hazard or a drop, beside the
        // heading too where it can (a heading into a wall slides along it:
        // on mp_ship's deck one 30 degrees off the drop slid a bot off it),
        // then off a hazard alone; boxed in by hazards, it goes anyway. A
        // heading into a wall goes nowhere, and reads as no drop, so it
        // comes after every open one (mp_ship's hold ladder head).
        let start = self.heading;
        let turn = |ok: &dyn Fn(f32) -> bool| {
            (0..8)
                .map(|i| (start + 45.0 * i as f32) % 360.0)
                .find(|h| ok(*h))
        };
        let wide = |h: f32| [-45.0, 0.0, 45.0].iter().all(|d| !self.shuns(view, h + d));
        let open = |h: f32| !view.wall_ahead[octant(h)];
        let heading = turn(&|h| open(h) && wide(h))
            .or_else(|| turn(&|h| open(h) && !self.shuns(view, h)))
            .or_else(|| turn(&wide))
            .or_else(|| turn(&|h| !self.shuns(view, h)))
            .or_else(|| turn(&|h| !view.hazard_ahead[octant(h)]))
            .unwrap_or(start);
        // With a drop or hazard beside it, the heading keeps to its
        // octant's own line, the one the drop probe felt: 18 degrees off
        // it, a spell from the top of mp_ship's crow's nest spar at (4920,
        // 61, 1218) ran off the spar's side.
        self.heading = if wide(heading) {
            heading
        } else {
            octant(heading) as f32 * 45.0
        };
        self.heading_ticks = 40 + (self.rand() % 40) as u32;
        self.restart_stall(view.origin);
    }

    /// A hazard, or a drop, lies along `yaw`'s octant. A drop is fine to
    /// a cornered bot, and to one whose path drops: its waypoint lies more
    /// than a jump below. Neither takes one that hurts, unless the path
    /// drops as far: a back down onto a ladder is no licence to leave the
    /// roof (mp_depot's at (-2750, -1217)).
    fn shuns(&self, view: &BotView, yaw: f32) -> bool {
        let o = octant(yaw);
        let jump = vcod_common::pmove::JUMP_HEIGHT;
        let path_drop = view.waypoint.map_or(0.0, |w| view.origin[2] - w[2]);
        let path_drops = path_drop > jump;
        // Past `bg_fallDamageMinHeight` the fall hurts. mp_ship's 280 off
        // the 216 floor at x 2010 took a bot's health with it.
        let hurts = crate::nav::falls().min;
        let shun = |depth: f32| {
            if path_drops {
                depth > hurts && depth > path_drop + jump
            } else {
                self.unstick_tries < CORNERED || depth > hurts
            }
        };
        view.hazard_ahead[o] || view.drop_ahead[o].is_some_and(shun)
    }

    /// Whether this tick's walk is a leg a bot sprints on United Offensive
    /// or CoD4, breath aside: the full forward key alone on the ground, eased, crept
    /// and pushed off by nothing, no jump, drop or stop ahead, no enemy in
    /// view unless it flees, and the straight's room ahead
    /// (`nav::Follower::straight_run`): [`SPRINT_ROOM`] to start,
    /// [`SPRINT_TAIL`] to carry on. The one place the decision lives.
    fn is_sprint_leg(&self, view: &BotView, s: Stride) -> bool {
        view.breath.is_some()
            && s.plain
            && s.forward == 127
            && s.right == 0
            && s.up == 0
            && !self.creep.creeping()
            && !view.stop
            && !view.jump
            && !view.run_off
            && self.pushed_off.is_none()
            && self.unpin.is_none()
            && (view.enemy.is_none() || s.flees)
            && view.on_ground
            && !view.on_ladder
            && view.sprint_room
                >= if view.sprinting {
                    SPRINT_TAIL
                } else {
                    SPRINT_ROOM
                }
    }

    /// The body moves toward a drop it shuns, whatever its heading: one
    /// pushed into a wall slides along it.
    fn sliding_off(&self, view: &BotView) -> bool {
        let [x, y, _] = view.velocity;
        x.hypot(y) > 1.0 && self.shuns(view, y.atan2(x).to_degrees())
    }
}

/// How far ahead of a wandering bot [`BotView::hazard_ahead`] looks.
pub const HAZARD_LOOK: f32 = 64.0;

/// The compass octant of a yaw in degrees, as [`BotView::hazard_ahead`]
/// indexes them.
pub fn octant(yaw: f32) -> usize {
    ((yaw.rem_euclid(360.0) + 22.5) / 45.0) as usize % 8
}

/// A climb this near the middle of the rungs along the face stops strafing.
const LADDER_CENTRED: f32 = 2.0;
/// A climb on a pressing ladder (`BotView::tops_out`) this far off the
/// middle of the rungs pauses and strafes back to it.
const LADDER_SLIDE: f32 = 8.0;
/// Ticks in a row a paused climb's strafe may leave the body where it is
/// before the climb goes on off the middle.
const LADDER_HELD_TICKS: u32 = 5;
/// How far along the face a head climbed over from the rungs lies at most
/// (`Bot::steer`). The graph drops a ladder's foot at most 16 off the face's
/// middle (`nav::build::rung`) and a climber strafes to that middle
/// (`BotView::ladder_middle`), so a head lies about 18 or less along: 30
/// keeps 12 to spare.
const OVER_TOP_ALONG: f32 = 2.0 * vcod_common::pmove::HALF_WIDTH;
/// A climb this near under its waypoint stops strafing: a body still
/// moving along the face when the step-up over the top comes has the step
/// reverted (`PM_StepSlideMove` keeps the plain slide when it got as far
/// along the velocity), and hangs under the lip once the ladder lets go 8
/// under its top. Two steps leave the bleed a fifth of a second.
const STRAFE_STOP: f32 = 2.0 * vcod_common::pmove::STEPSIZE;
/// Ticks a stuck bot spends on a random heading before its waypoint again.
const UNSTICK_TICKS: u32 = 15;
/// The ticks of a stall window, and the circle a body that stays in it is
/// stuck in ([`Bot::think`]).
const STALL_TICKS: u32 = 10;
const STALL_RADIUS: f32 = 15.0;
/// A spell that starts this many ticks or fewer after the body was on the
/// rungs climbs down on them and holds still off them.
const RUNG_GRACE: u32 = 10;
/// How near a ladder's head, flat, a climb bobbing under it is not stuck
/// (`Bot::topping`).
const TOPPING_REACH: f32 = 24.0;
/// Five seconds held off the ground within a unit of one spot.
const WEDGE_TICKS: u32 = 100;
/// A fifth of a second at rest: no jump's top holds that long.
const HELD_SPLIT_TICKS: u32 = 4;
/// Units/s under which a body off the ground is at rest.
const HELD_SPEED: f32 = 1.0;
/// Ten seconds nearest a node with no way on.
pub(super) const STRAND_TICKS: u32 = 200;
pub(super) const WEDGE_SLACK: f32 = 1.0;
/// Unstick spells that start within [`CORNER`] units of the one before;
/// from this many on, the bot is cornered and a drop is a way out.
const CORNERED: u32 = 3;
const CORNER: f32 = 96.0;
/// Inside this of a leap's foot, flat, the run slows in proportion.
const LEAP_SLOW: f32 = 48.0;
/// How near a jump's foot, flat, the body is let go to rest on it
/// ([`BotView::stop_on`]), and the least key it closes on it at: a tick at
/// that key moves about a unit from rest.
const FOOT_ON: f32 = 1.0;
const FOOT_KEY: f32 = 24.0;
/// Under this pace, units/s, the keys keep the path's own run: no
/// pre-aim turns them.
const RECALL_PACE: f32 = 66.0;
/// The walking view turns up and down at this share of its rate across: a
/// tick's pitch move past 20 degrees reads as a jump where a yaw's past 30
/// does.
const PITCH_TURN_SHARE: f32 = 2.0 / 3.0;
/// A waypoint this far above the feet is up a ladder: look up, where
/// `ladder_move` climbs at full rate.
const CLIMB_HEIGHT: f32 = 48.0;
/// A waypoint this far below is down a ladder or off a ledge: back onto it
/// facing the way it came, which is the side a ladder's grab traces toward
/// (the graph proved the edge the same way, `crate::nav`), unless a run off
/// arrives (`BotView::run_off`).
pub const BACK_DOWN_HEIGHT: f32 = 64.0;
/// The least a body closes on its waypoint in the stall window to count
/// as moving ([`Bot::closes_in`]).
const CLOSING: f32 = 2.0;
/// Ticks between one throw's start and the next's.
const GRENADE_COOLDOWN_TICKS: u32 = 200;
/// A throw starts from a body slower than this, units/s.
pub(super) const THROW_SPEED: f32 = 60.0;
/// Ticks with no enemy in sight before a clip under half reloads.
pub(super) const QUIET_RELOAD_TICKS: u32 = 20;
/// A sprint starts with this much straight path ahead and this much of the
/// fatigue bar left, and stops this far from the straight's end, a tick or
/// two of friction back to the graph's pace.
const SPRINT_ROOM: f32 = 320.0;
const SPRINT_FRESH: f32 = 0.5;
const SPRINT_TAIL: f32 = 128.0;

/// The walk's keys and what it decided this tick, as [`Bot::is_sprint_leg`]
/// reads them. `plain`: not eased, steering along the path, not slowing
/// onto a leap's foot.
#[derive(Clone, Copy)]
struct Stride {
    forward: i8,
    right: i8,
    up: i8,
    plain: bool,
    flees: bool,
}

/// Sprinting, or a sprint leg's breath and room ([`Bot::is_sprint_leg`]),
/// eased or not: the step look and the side watch hold off, their turned
/// keys would never start the sprint.
fn sprint_ahead(view: &BotView) -> bool {
    view.sprinting || (sprint_breath(view) && view.sprint_room >= SPRINT_ROOM)
}

/// The breath to sprint: a sprint under way, or a UO bar fresh enough to
/// start one, or a CoD4 meter pmove would start one on.
fn sprint_breath(view: &BotView) -> bool {
    view.breath.is_some_and(|b| {
        view.sprinting
            || match b {
                Breath::Fatigue(f) => f >= SPRINT_FRESH,
                Breath::Ready(r) => r,
            }
    })
}

/// How far `m` lies to the right of a body at `from` facing `yaw`.
fn face_off(yaw: f32, from: [f32; 3], m: [f32; 2]) -> f32 {
    let (s, c) = yaw.to_radians().sin_cos();
    (m[0] - from[0]) * s - (m[1] - from[1]) * c
}

/// The strafe key that slides a body on a ladder, facing it at `yaw`,
/// toward `m` along the face; none once within [`LADDER_CENTRED`].
pub(crate) fn along_face(yaw: f32, from: [f32; 3], m: [f32; 2]) -> i8 {
    let off = face_off(yaw, from, m);
    if off.abs() < LADDER_CENTRED {
        0
    } else {
        (off * 16.0).clamp(-64.0, 64.0) as i8
    }
}

/// The forward and right keys that move the body the way `forward` and
/// `right` did under a view at `from` (degrees), with the view at `to`,
/// at the same speed: the larger key keeps the larger of the two given
/// ([`full_keys`]). Turned on their circle, (127, 0) ran a diagonal at
/// 0.71 of the speed.
pub(crate) fn rekey(forward: i8, right: i8, from: f32, to: f32) -> (i8, i8) {
    let d = yaw_diff(from, to).to_radians();
    let (f, r) = (forward as f32, right as f32);
    let (tf, tr) = (f * d.cos() + r * d.sin(), r * d.cos() - f * d.sin());
    let top = tf.abs().max(tr.abs());
    if top == 0.0 {
        return (0, 0);
    }
    let s = f.abs().max(r.abs()) / top;
    let key = |k: f32| (k * s).round().clamp(-127.0, 127.0) as i8;
    (key(tf), key(tr))
}

/// [`crate::nav::drop_move`] for the body in `view` onto `to`.
fn drop_keys(view: &BotView, to: [f32; 3]) -> (f32, i8) {
    crate::nav::drop_move(
        view.origin.into(),
        view.velocity.into(),
        view.on_ground,
        to.into(),
    )
}

/// (forward, right) that walk the body `d` radians counter-clockwise off
/// the view at full speed: the larger key at 127. `PM_CmdScale` scales a
/// move by its largest key over its length, so keys on a circle of 127 run
/// a diagonal at as little as 0.71 of the speed.
pub(crate) fn full_keys(d: f32) -> (i8, i8) {
    let (f, r) = (d.cos(), -d.sin());
    let m = f.abs().max(r.abs());
    let key = |k: f32| (k / m * 127.0).round() as i8;
    (key(f), key(r))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bots::tests::*;

    #[test]
    fn a_wandering_bot_runs_forward_carrying_the_held_weapon() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        let mut cmd = bot.think(&v);
        // Turned round to the heading, the keys run straight ahead. The
        // body runs on: no stall picks another.
        for _ in 0..10 {
            v.view[1] = cmd.angles[1] as f32 / ANGLE2SHORT;
            bot.restart_stall(v.origin);
            cmd = bot.think(&v);
        }
        assert_eq!(cmd.forward, 127, "the wander holds forward");
        assert_eq!(cmd.weapon, 10, "the cmd carries the held weapon byte");
        assert_eq!(cmd.buttons, 0, "nothing is pressed without an enemy");
        assert_eq!(cmd.right, 0);
    }

    #[test]
    fn a_stalled_heading_is_swapped_for_a_new_one() {
        let mut bot = Bot::new("allies", false, 1);
        let v = view();
        bot.think(&v);
        let first = bot.heading;
        // Grinding into a wall: ten ticks without moving off the stall spot.
        for _ in 0..21 {
            bot.think(&v);
        }
        let after = bot.heading;
        assert_ne!(first, after, "a bot that cannot move keeps one heading");
        // And the new heading eventually turns again too.
        for _ in 0..41 {
            bot.think(&v);
        }
        assert_ne!(after, bot.heading, "the stall swap is not once");
    }

    #[test]
    fn the_view_turns_toward_a_remembered_spot_while_the_keys_keep_the_path() {
        let (mut bot, mut v) = lost([0.0, 500.0, 124.0], [0.0; 3]);
        v.view = [0.0, 0.0, 0.0];
        v.waypoint = Some([500.0, 0.0, 64.0]);
        v.speed = vcod_common::pmove::SPEED_RUN;
        let cmd = bot.think(&v);
        let yaw = cmd.angles[1] as f32 / ANGLE2SHORT;
        assert!((yaw - bot.skill.turn_deg).abs() < 0.1, "yaw {yaw}");
        // The path runs along +x, right of a view turned 15 degrees left.
        assert!(cmd.forward > 120 && cmd.right > 30, "{cmd:?}");
    }

    /// With no path a bot wanders on a random heading; it never takes one
    /// into a minefield, and turns off one it walks up to.
    #[test]
    fn a_wandering_bot_keeps_out_of_hazards() {
        for seed in 1..20 {
            let mut bot = Bot::new("allies", false, seed);
            let mut v = view();
            // Everywhere but -y (octant 6) is a minefield.
            v.hazard_ahead = [true; 8];
            v.hazard_ahead[6] = false;
            let cmd = bot.think(&v);
            assert_eq!(
                octant(bot.heading),
                6,
                "seed {seed}: heading {}",
                bot.heading
            );
            assert_eq!(
                cmd.forward.unsigned_abs().max(cmd.right.unsigned_abs()),
                127
            );
            // A hazard turns up in front: the next tick picks again.
            v.hazard_ahead = [false; 8];
            v.hazard_ahead[6] = true;
            bot.think(&v);
            assert_ne!(octant(bot.heading), 6, "seed {seed}: kept walking in");
        }
    }

    #[test]
    fn octants_run_counter_clockwise_from_plus_x() {
        assert_eq!(octant(0.0), 0);
        assert_eq!(octant(22.0), 0);
        assert_eq!(octant(23.0), 1);
        assert_eq!(octant(90.0), 2);
        assert_eq!(octant(-90.0), 6);
        assert_eq!(octant(350.0), 0);
    }

    #[test]
    fn a_bot_runs_at_its_waypoint() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.waypoint = Some([0.0, 100.0, 64.0]);
        let cmd = bot.think(&v);
        assert_eq!(cmd.forward, 127);
        assert_eq!(cmd.angles, [0, deg_short(90.0), 0], "level, facing +y");
    }

    /// A waypoint off the walking view's heading: the view comes round at
    /// `walk_turn_deg` a tick while the keys, full, run the body at the
    /// waypoint all along.
    #[test]
    fn the_walking_view_comes_round_while_the_keys_keep_the_path() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.waypoint = Some([100.0, 0.0, 64.0]);
        let most = bot.skill.walk_turn_deg;
        let mut ticks = 0;
        loop {
            let cmd = bot.think(&v);
            let yaw = cmd.angles[1] as f32 / ANGLE2SHORT;
            let turn = yaw_diff(yaw, v.view[1]);
            assert!(turn.abs() <= most + 0.01, "turned {turn}");
            let way = yaw + (-(cmd.right as f32)).atan2(cmd.forward as f32).to_degrees();
            assert!(yaw_diff(way, 0.0).abs() < 1.0, "keys run at {way}");
            assert_eq!(
                cmd.forward.unsigned_abs().max(cmd.right.unsigned_abs()),
                127
            );
            v.view[1] = yaw;
            ticks += 1;
            if yaw_diff(yaw, 0.0).abs() < 0.01 {
                assert_eq!((cmd.forward, cmd.right), (127, 0));
                break;
            }
            assert!(ticks < 10);
        }
        assert_eq!(ticks, (90.0 / most).ceil() as i32);
    }

    /// A shooting bot that fought an enemy east with its waypoint north,
    /// the enemy then out of sight and mind so nothing else owns the view.
    /// It runs at the graph's pace.
    fn released() -> (Bot, BotView) {
        let (mut bot, mut v) = engaged(1);
        v.waypoint = Some([0.0, 100.0, 64.0]);
        v.speed = 190.0;
        bot.think(&v);
        bot.think(&v);
        v.enemy = None;
        bot.skill.forget_ticks = 0;
        bot.disengage();
        bot.prior = None;
        bot.recall = None;
        (bot, v)
    }

    /// A view a fight let go comes back to the path at `walk_turn_deg` a
    /// tick, the keys running the path all along, and the hand-back ends
    /// once the view faces it.
    #[test]
    fn a_released_view_turns_back_at_the_walk_rate() {
        let (mut bot, mut v) = released();
        let most = bot.skill.walk_turn_deg;
        let yaw = |c: &UserCmd| c.angles[1] as f32 / ANGLE2SHORT;
        let mut ticks = 0;
        loop {
            let cmd = bot.think(&v);
            let turn = yaw_diff(yaw(&cmd), v.view[1]);
            assert!(turn.abs() <= most + 0.01, "turned {turn}");
            let way = yaw(&cmd) + (-(cmd.right as f32)).atan2(cmd.forward as f32).to_degrees();
            assert!(yaw_diff(way, 90.0).abs() < 1.0, "keys run at {way}");
            v.view[1] = yaw(&cmd);
            ticks += 1;
            if yaw_diff(yaw(&cmd), 90.0).abs() < 0.01 {
                assert!(!bot.handing_back);
                break;
            }
            assert!(bot.handing_back, "tick {ticks}");
            assert!(!bot.path_view(), "a turned view is not the path's at once");
            assert!(ticks < 10);
        }
        assert_eq!(ticks, (90.0 / most).ceil() as i32);
    }

    /// On a jump edge the walk needs the view on its path: a released view
    /// takes it at once.
    #[test]
    fn a_jump_edge_takes_the_path_view_at_once() {
        let (mut bot, mut v) = released();
        v.jump = true;
        let cmd = bot.think(&v);
        let yaw = cmd.angles[1] as f32 / ANGLE2SHORT;
        assert!(yaw_diff(yaw, 90.0).abs() < 0.01, "yaw {yaw}");
        assert!(!bot.handing_back);
        assert!(bot.path_view(), "the jump's view is the path's");
    }

    /// A pitch a fight let go comes level at `PITCH_TURN_SHARE` of the
    /// walking rate, the keys running the path all along.
    #[test]
    fn a_released_pitch_comes_level_at_its_rate() {
        let (mut bot, mut v) = released();
        v.view[0] = -45.0;
        let most = bot.skill.walk_turn_deg * PITCH_TURN_SHARE;
        let angle = |c: &UserCmd, i: usize| yaw_diff(c.angles[i] as f32 / ANGLE2SHORT, 0.0);
        let mut ticks = 0;
        loop {
            let cmd = bot.think(&v);
            let turn = angle(&cmd, 0) - v.view[0];
            assert!(turn.abs() <= most + 0.01, "pitched {turn}");
            let way = angle(&cmd, 1) + (-(cmd.right as f32)).atan2(cmd.forward as f32).to_degrees();
            assert!(yaw_diff(way, 90.0).abs() < 1.0, "keys run at {way}");
            v.view = [angle(&cmd, 0), angle(&cmd, 1), 0.0];
            ticks += 1;
            if angle(&cmd, 0).abs() < 0.01 {
                break;
            }
            assert!(ticks < 10);
        }
        assert_eq!(ticks, (45.0 / most).ceil() as i32);
    }

    /// `handing_back` reads false while a fight holds the view and over a
    /// death: only the walk hands a view back.
    #[test]
    fn the_hand_back_is_off_mid_fight_and_over_a_death() {
        let (mut bot, mut v) = engaged(1);
        v.waypoint = Some([0.0, 100.0, 64.0]);
        v.speed = 190.0;
        for _ in 0..3 {
            bot.think(&v);
            assert!(bot.view_owned && !bot.handing_back);
        }
        let (mut bot, mut v) = released();
        bot.think(&v);
        assert!(bot.handing_back);
        v.dead = true;
        bot.think(&v);
        assert!(!bot.handing_back && !bot.view_owned);
    }

    /// A standing bot's pitch comes level at its rate, not in one tick.
    #[test]
    fn a_standing_pitch_comes_level_at_its_rate() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.deployed = true;
        v.view[0] = 40.0;
        let most = bot.skill.walk_turn_deg * PITCH_TURN_SHARE;
        let mut ticks = 0;
        while v.view[0].abs() > 0.01 {
            let cmd = bot.think(&v);
            let pitch = yaw_diff(cmd.angles[0] as f32 / ANGLE2SHORT, 0.0);
            assert!(
                (pitch - v.view[0]).abs() <= most + 0.01,
                "pitched to {pitch}"
            );
            v.view = [pitch, cmd.angles[1] as f32 / ANGLE2SHORT, 0.0];
            ticks += 1;
            assert!(ticks < 10);
        }
        assert_eq!(ticks, (40.0 / most).ceil() as i32);
    }

    /// The guard's watch-wall probe runs only for a guard on its post: a
    /// wander's draw never reads it.
    #[test]
    fn a_wander_draw_reads_no_watch_walls() {
        let bot = Bot::new("allies", false, 1);
        let v = view();
        assert!(bot.reads_walls(&v), "a bot with no waypoint reads walls");
        assert!(!bot.reads_watch_walls(&v));
    }

    /// Only a guard still on its post draws a look off the watch walls: a
    /// patrolling one watches ([`Bot::patrol_watch`]) and a linked one
    /// plants or defuses, so neither probes them. One giving way behind a
    /// bipod still stands and draws.
    #[test]
    fn only_a_still_guard_on_its_post_reads_watch_walls() {
        let at = [-150.0, 60.0, 64.0];
        let mut v = sd_view(ObjRole::Defend);
        v.origin = at;
        v.guard_post = Some(patrol_post(at, false, None));
        let mut bot = Bot::new("axis", true, 7);
        bot.think(&v);
        assert!(bot.watch.is_some(), "on patrol");
        assert_eq!(bot.heading_ticks, 0);
        assert!(!bot.reads_watch_walls(&v), "a patrolling guard");
        v.deployed = true;
        assert!(bot.reads_watch_walls(&v), "a patrol post behind a bipod");
        v.deployed = false;
        v.linked = true;
        assert!(!bot.reads_watch_walls(&v), "a linked bot");
        v.linked = false;
        let mut still = patrol_post(at, false, None);
        still.patrol = None;
        v.guard_post = Some(still);
        assert!(
            Bot::new("axis", true, 7).reads_watch_walls(&v),
            "a still guard"
        );
        v.give_way = Some([0.0, 150.0, 64.0]);
        v.deployed = true;
        assert!(
            Bot::new("axis", true, 7).reads_watch_walls(&v),
            "a guard giving way behind a bipod"
        );
    }

    /// A post's way in changes mid-hold: the think draws the watch again
    /// that tick ([`Bot::watch_heading`]), so the driver probes the watch
    /// walls for it though the held heading has not run out.
    #[test]
    fn an_approach_change_reads_the_watch_walls() {
        let at = [-150.0, 60.0, 64.0];
        let mut v = sd_view(ObjRole::Defend);
        v.origin = at;
        let mut post = patrol_post(at, false, None);
        post.patrol = None;
        v.guard_post = Some(post);
        let mut bot = Bot::new("axis", true, 7);
        bot.think(&v);
        bot.heading_ticks = 30;
        assert!(!bot.reads_watch_walls(&v), "the held heading runs");
        post.approach = Some([-900.0, 60.0, 64.0]);
        v.guard_post = Some(post);
        assert!(bot.reads_watch_walls(&v), "a new way in");
    }

    /// A standing bot turns to a new heading at `walk_turn_deg` a tick.
    #[test]
    fn a_new_standing_heading_is_turned_to() {
        let mut far = 0;
        for seed in 1..=20 {
            let mut bot = Bot::new("allies", false, seed);
            let mut v = view();
            v.deployed = true;
            let most = bot.skill.walk_turn_deg;
            let mut ticks = 0;
            loop {
                let yaw = bot.think(&v).angles[1] as f32 / ANGLE2SHORT;
                let turn = yaw_diff(yaw, v.view[1]);
                assert!(turn.abs() <= most + 0.01, "seed {seed}: turned {turn}");
                v.view[1] = yaw;
                ticks += 1;
                if yaw_diff(yaw, bot.heading).abs() < 0.01 {
                    break;
                }
                assert!(ticks < 10, "seed {seed}");
            }
            far += u32::from(ticks > 1);
        }
        assert!(
            far > 10,
            "only {far} of 20 headings were past a tick's turn"
        );
    }

    /// A wander's new heading is turned to at the walking rate while the
    /// keys run the body along it from the first tick.
    #[test]
    fn a_new_wander_heading_is_walked_round_to() {
        let mut far = 0;
        for seed in 1..=20 {
            let mut bot = Bot::new("allies", false, seed);
            let mut v = view();
            let most = bot.skill.walk_turn_deg;
            let mut ticks = 0;
            loop {
                let cmd = bot.think(&v);
                let yaw = cmd.angles[1] as f32 / ANGLE2SHORT;
                let turn = yaw_diff(yaw, v.view[1]);
                assert!(turn.abs() <= most + 0.01, "seed {seed}: turned {turn}");
                // The keys' heading, counter-clockwise off the view.
                let keys = (-f32::from(cmd.right)).atan2(f32::from(cmd.forward));
                let run = yaw + keys.to_degrees();
                assert!(
                    yaw_diff(run, bot.heading).abs() < 1.0,
                    "seed {seed}: runs {run}, heading {}",
                    bot.heading
                );
                v.view[1] = yaw;
                ticks += 1;
                if yaw_diff(yaw, bot.heading).abs() < 0.01 {
                    break;
                }
                assert!(ticks < 10, "seed {seed}");
            }
            far += u32::from(ticks > 1);
        }
        assert!(
            far > 10,
            "only {far} of 20 headings were past a tick's turn"
        );
    }

    /// A guard's look drawn into a wall within [`WATCH_WALL`] is drawn
    /// again, and boxed in by walls it takes the post's look.
    #[test]
    fn a_watch_heading_into_a_wall_is_drawn_again() {
        let look = [500.0, 0.0, 64.0];
        let mut redrawn = 0;
        for seed in 1..=40 {
            let mut v = view();
            v.watch_walls[1] = true;
            v.watch_walls[7] = true;
            let mut bot = Bot::new("allies", false, seed);
            bot.watch_heading(&v, look);
            assert_eq!(octant(bot.heading), 0, "seed {seed}: {}", bot.heading);
            let mut open = Bot::new("allies", false, seed);
            open.watch_heading(&view(), look);
            redrawn += u32::from(octant(open.heading) != 0);
            v.watch_walls = [true; 8];
            let mut boxed = Bot::new("allies", false, seed);
            boxed.watch_heading(&v, look);
            assert_eq!(boxed.heading, 0.0, "seed {seed}");
        }
        assert!(redrawn > 10, "only {redrawn} of 40 first draws met a wall");
    }

    /// On UO a bot sprints a long straight leg with breath to spare, at
    /// the full key (the sprint takes no weapon scale), and stops short of
    /// the leg's end, with an enemy in sight and once the bar runs low.
    #[test]
    fn a_uo_bot_sprints_a_long_straight_leg() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.waypoint = Some([0.0, 100.0, 64.0]);
        v.move_scale = 1.2;
        v.sprint_room = 600.0;
        let sprints = |c: &UserCmd| c.buttons & msg::BUTTON_SPRINT_V22 != 0;
        assert!(!sprints(&bot.think(&v)), "no sprint off UO");
        v.breath = Some(Breath::Fatigue(1.0));
        let cmd = bot.think(&v);
        assert!(sprints(&cmd));
        assert_eq!(cmd.forward, 127, "the full key");
        v.sprint_room = SPRINT_ROOM - 1.0;
        assert!(
            !sprints(&bot.think(&v)),
            "no fresh sprint short of the room"
        );
        v.sprinting = true;
        v.sprint_room = SPRINT_TAIL + 1.0;
        assert!(sprints(&bot.think(&v)), "carries on to the tail");
        v.sprint_room = SPRINT_TAIL - 1.0;
        assert!(!sprints(&bot.think(&v)), "stops short of the end");
        v.sprinting = false;
        v.sprint_room = 600.0;
        v.breath = Some(Breath::Fatigue(0.3));
        assert!(!sprints(&bot.think(&v)), "no fresh sprint on a low bar");
        v.breath = Some(Breath::Fatigue(1.0));
        v.jump = true;
        assert!(!sprints(&bot.think(&v)), "not onto a jump edge");
    }

    /// A remembered spot past the end of a straight the bot has the breath
    /// to sprint is run at along the path; one short of it turns the view
    /// (seed 19 of `uo_bots_fight_and_sprint_in_tdm`).
    #[test]
    fn a_uo_bot_sprints_toward_a_spot_past_the_straight() {
        let sprints = |c: &UserCmd| c.buttons & msg::BUTTON_SPRINT_V22 != 0;
        let mut v = view();
        v.waypoint = Some([0.0, 100.0, 64.0]);
        v.sprint_room = 600.0;
        v.breath = Some(Breath::Fatigue(1.0));
        v.speed = vcod_common::pmove::SPEED_RUN;
        let think = |at: [f32; 3]| {
            let mut bot = Bot::new("allies", true, 1);
            bot.recall = Some(Recall {
                at,
                eye: at,
                ticks: 100,
                seen: true,
                look: None,
            });
            bot.think(&v)
        };
        let cmd = think([400.0, 1200.0, 64.0]);
        assert!(sprints(&cmd), "far spot");
        assert_eq!((cmd.forward, cmd.right), (127, 0));
        assert!(
            !sprints(&think([300.0, 300.0, 64.0])),
            "spot short of the end"
        );
    }

    /// Whether a bot at `level` turns its view to a noise heard `age` ticks
    /// ago, off a path that runs the other way.
    fn turns_to_noise(level: u8, age: u32) -> bool {
        let mut v = view();
        v.waypoint = Some([0.0, 100.0, 64.0]);
        v.speed = vcod_common::pmove::SPEED_RUN;
        let mut bot = Bot::new("allies", true, 1);
        bot.skill = Skill::level(level);
        bot.recall = Some(Recall {
            at: [300.0, -300.0, 64.0],
            eye: [300.0, -300.0, 64.0],
            // `remember` ages the spot a tick before the walk reads it.
            ticks: bot.skill.noise_ticks - age + 1,
            seen: false,
            look: None,
        });
        bot.think(&v).right != 0
    }

    #[test]
    fn a_level_one_bot_turns_to_a_noise_at_once() {
        assert!(turns_to_noise(1, 0));
    }

    #[test]
    fn a_level_zero_bot_turns_late_to_a_noise() {
        let late = Skill::level(0).noise_turn_ticks;
        assert!(!turns_to_noise(0, 0));
        assert!(!turns_to_noise(0, late - 1));
        assert!(turns_to_noise(0, late));
    }

    /// A remembered spot to the side turns the view off the path, but not
    /// on a CoD2 mantle edge: pmove offers the climb only to a view on the
    /// wall.
    #[test]
    fn a_recall_look_keeps_off_a_mantle_edge() {
        let mut v = view();
        v.waypoint = Some([0.0, 100.0, 64.0]);
        v.speed = vcod_common::pmove::SPEED_RUN;
        let think = |v: &BotView| {
            let mut bot = Bot::new("allies", true, 1);
            bot.recall = Some(Recall {
                at: [300.0, -300.0, 64.0],
                eye: [300.0, -300.0, 64.0],
                ticks: 100,
                seen: true,
                look: None,
            });
            bot.think(v)
        };
        assert_ne!(think(&v).right, 0, "the plain run turns to the spot");
        v.mantle = true;
        assert_eq!(think(&v).right, 0, "a mantle edge keeps the view");
    }

    /// Under [`RECALL_PACE`] the keys keep the path's run: turned off it,
    /// a back key and a strafe at retail's 0.7 and 0.8 scales left a body
    /// against mp_ship's deck corner at (3564, 8, 352) sliding along it at
    /// a few units a tick.
    #[test]
    fn a_slow_body_keeps_the_path_under_a_recall() {
        let mut v = view();
        v.waypoint = Some([0.0, 100.0, 64.0]);
        let think = |v: &BotView| {
            let mut bot = Bot::new("allies", true, 1);
            bot.recall = Some(Recall {
                at: [300.0, -300.0, 64.0],
                eye: [300.0, -300.0, 64.0],
                ticks: 100,
                seen: true,
                look: None,
            });
            bot.think(v)
        };
        v.speed = RECALL_PACE - 1.0;
        assert_eq!(think(&v).right, 0, "slow: the path's own keys");
        v.speed = vcod_common::pmove::SPEED_RUN;
        assert_ne!(think(&v).right, 0, "at a run: turned to the spot");
    }

    /// Slowing onto a stop under a recall look scales the turned keys, so
    /// the body still heads for the stop.
    #[test]
    fn a_recall_look_slows_onto_a_stop_along_the_path() {
        let mut v = view();
        v.waypoint = Some([0.0, 24.0, 64.0]);
        v.stop = true;
        v.speed = vcod_common::pmove::SPEED_RUN;
        // Already turned to the spot.
        v.view = [0.0, -45.0, 0.0];
        let mut bot = Bot::new("allies", true, 1);
        bot.recall = Some(Recall {
            at: [300.0, -300.0, 64.0],
            eye: [300.0, -300.0, 64.0],
            ticks: 100,
            seen: true,
            look: None,
        });
        let cmd = bot.think(&v);
        // The keys in the world: the view's yaw turned by the keys' angle.
        let yaw = f32::from(cmd.angles[1] as i16) * 360.0 / 65536.0;
        let keys = f32::from(-cmd.right)
            .atan2(f32::from(cmd.forward))
            .to_degrees();
        let heading = yaw + keys;
        assert!(
            yaw_diff(heading, 90.0).abs() < 10.0,
            "heads for the stop: view {yaw}, keys ({}, {})",
            cmd.forward,
            cmd.right
        );
    }

    /// A light weapon's keys are cut to the graph's 190 units/s on the
    /// ground, and left whole on the rungs, where the climb takes no
    /// weapon scale.
    #[test]
    fn a_light_weapon_follows_at_the_graphs_pace() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.waypoint = Some([0.0, 100.0, 64.0]);
        v.move_scale = 1.2;
        assert_eq!(bot.think(&v).forward, 106, "127 / 1.2");
        v.move_scale = 0.9;
        assert_eq!(bot.think(&v).forward, 127, "a heavy one keeps the key");
        v.move_scale = 1.2;
        v.on_ground = false;
        v.on_ladder = true;
        v.waypoint = Some([0.0, 0.0, 300.0]);
        assert_eq!(bot.think(&v).forward, 127, "on the rungs");
    }

    /// Pinned at a ledge's face on a jump edge, as the graph's walk was
    /// (two ticks moved under 2 units with the key held at the top): jump,
    /// release the key the next tick (a held key never jumps again), then
    /// jump again after two more pinned ticks.
    #[test]
    fn a_bot_jumps_a_jump_edge_and_releases_the_key() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.waypoint = Some([30.0, 0.0, 96.0]);
        assert_eq!(bot.think(&v).up, 0, "a plain edge");
        v.jump = true;
        let ups: Vec<i8> = (0..4).map(|_| bot.think(&v).up).collect();
        assert_eq!(ups, [0, 127, 0, 127]);
    }

    /// Not closing on the top for one tick is no jump; the walk's second
    /// pinned tick is. Jumping on the first, a bot in mp_depot's pit at
    /// (-1569, 2087, 212) carried back off each landing jumped at the step
    /// at (-1533, 2112, 239) again and again (seed 1145).
    #[test]
    fn a_bot_jumps_on_its_second_tick_not_closing_on_the_top() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.jump = true;
        v.waypoint = Some([60.0, 0.0, 96.0]);
        v.velocity = [190.0, 0.0, 0.0];
        assert_eq!(bot.think(&v).up, 0, "running at it");
        // Carried away from the top by a landing, 4 units a tick.
        v.velocity = [-80.0, 0.0, 0.0];
        let ups: Vec<i8> = (0..2).map(|_| bot.think(&v).up).collect();
        assert_eq!(ups, [0, 127]);
    }

    /// Sliding along a ledge's face on the ground at a run, across the
    /// way to the top, is no pin, as the graph's walk measures it: the bot
    /// slides on to where it comes to rest and jumps there, where the walk
    /// jumped.
    #[test]
    fn a_bot_sliding_along_a_ledges_face_jumps_where_it_comes_to_rest() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.jump = true;
        v.waypoint = Some([20.0, 10.0, 96.0]);
        v.velocity = [0.0, 190.0, 0.0];
        let ups: Vec<i8> = [0.0, 9.5, 19.0, 28.5, 29.0, 29.0]
            .into_iter()
            .map(|y| {
                v.origin = [0.0, y, 64.0];
                bot.think(&v).up
            })
            .collect();
        assert_eq!(ups, [0, 0, 0, 0, 0, 127]);
    }

    /// Sliding along a face too steep to stand on, across the way to the
    /// top, the bot is not closing on it: two such ticks start the walk's
    /// bob, and it jumps on its next tick on the ground.
    #[test]
    fn a_bot_sliding_along_a_steep_face_jumps_out_of_the_bob() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.jump = true;
        v.waypoint = Some([40.0, 0.0, 96.0]);
        bot.think(&v);
        v.on_ground = false;
        v.sliding = true;
        v.velocity = [0.0, 100.0, 0.0];
        for i in 1..4 {
            v.origin = [0.0, 5.0 * i as f32, 64.0];
            assert_eq!(bot.think(&v).up, 0, "in the air");
        }
        v.on_ground = true;
        v.sliding = false;
        v.origin = [0.0, 20.0, 64.0];
        assert_eq!(bot.think(&v).up, 127, "out of the bob");
    }

    /// Set off from rest on a jump edge's foot (`nav::Follower::jump_wait`),
    /// the body moves little on its first tick: no jump until the key has
    /// been held against the waypoint for two ticks.
    #[test]
    fn a_bot_set_off_from_rest_is_not_pinned() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.stop = true;
        v.waypoint = Some([2.0, 0.0, 64.0]);
        assert_eq!(bot.think(&v).forward, 0, "at rest on the foot");
        v.stop = false;
        v.jump = true;
        v.waypoint = Some([30.0, 0.0, 84.0]);
        let ups: Vec<i8> = (0..3).map(|_| bot.think(&v).up).collect();
        assert_eq!(ups, [0, 0, 127]);
    }

    /// On a crouched jump edge the cmd after the jump holds crouch, with
    /// `upmove` -127, through the air, and lets it go on the ground.
    #[test]
    fn a_bot_on_a_crouched_jump_edge_crouches_in_the_air() {
        use vcod_common::net::msg::WBUTTON_CROUCH;
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.stop = true;
        v.waypoint = Some([2.0, 0.0, 64.0]);
        bot.think(&v);
        v.stop = false;
        v.jump = true;
        v.crouch_jump = true;
        v.waypoint = Some([30.0, 0.0, 84.0]);
        bot.think(&v);
        bot.think(&v);
        let jump = bot.think(&v);
        assert_eq!((jump.up, jump.wbuttons & WBUTTON_CROUCH), (127, 0));
        v.on_ground = false;
        for _ in 0..3 {
            let air = bot.think(&v);
            assert_eq!(
                (air.up, air.wbuttons & WBUTTON_CROUCH),
                (-127, WBUTTON_CROUCH)
            );
        }
        v.on_ground = true;
        v.jump = false;
        v.crouch_jump = false;
        assert_eq!(bot.think(&v).wbuttons & WBUTTON_CROUCH, 0, "landed");
    }

    /// A jump edge whose top is more than a jump below, the body still
    /// slowing from the last waypoint's pace: pinned only after two cmds
    /// with the key held at the new waypoint, as the graph's walk stalled.
    /// Read as pinned at once, a bot jumped off mp_ship's shelf at (5403,
    /// -160, 396) where the walk ran off its lip.
    #[test]
    fn a_bot_turning_for_a_top_below_is_not_pinned() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.waypoint = Some([-60.0, 0.0, 64.0]);
        assert_eq!(bot.think(&v).up, 0, "a plain edge west");
        // Slowing west, the jump edge's top east and 140 below.
        v.velocity = [-30.0, 0.0, 0.0];
        v.speed = 30.0;
        v.jump = true;
        v.waypoint = Some([60.0, -40.0, -76.0]);
        let ups: Vec<i8> = (0..3).map(|_| bot.think(&v).up).collect();
        assert_eq!(ups, [0, 0, 127], "the third cmd against the key jumps");
    }

    /// On a jump edge's foot held for the jump (`BotView::stop_on`) the body
    /// closes on the node itself: let go 6 short, as on a leap's foot, it
    /// came to rest 5 to 6 off it on mp_pavlov's slope, where the jump from
    /// there fell.
    #[test]
    fn a_bot_held_for_a_jump_closes_on_the_foot() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.stop = true;
        v.waypoint = Some([4.0, 0.0, 64.0]);
        assert_eq!(bot.think(&v).forward, 0, "a leap's foot");
        v.stop_on = true;
        assert_eq!(bot.think(&v).forward, FOOT_KEY as i8);
        v.waypoint = Some([0.5, 0.0, 64.0]);
        assert_eq!(bot.think(&v).forward, 0, "on the node");
    }

    /// At a leap's foot the run slows and stops on it; the leap itself
    /// jumps only at the lip.
    #[test]
    fn a_bot_stops_at_a_leaps_foot_and_leaps_at_the_lip() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.stop = true;
        v.waypoint = Some([100.0, 0.0, 64.0]);
        assert_eq!(bot.think(&v).forward, 127);
        v.waypoint = Some([24.0, 0.0, 64.0]);
        assert_eq!(bot.think(&v).forward, 63);
        v.waypoint = Some([4.0, 0.0, 64.0]);
        assert_eq!(bot.think(&v).forward, 0);
        v.stop = false;
        v.jump = true;
        v.leap = true;
        v.waypoint = Some([60.0, 0.0, 96.0]);
        assert_eq!(bot.think(&v).up, 0, "at rest, no lip");
        v.lip = true;
        assert_eq!(bot.think(&v).up, 127);
    }

    #[test]
    fn a_waypoint_up_a_ladder_looks_up_and_one_below_is_backed_onto() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.waypoint = Some([32.0, 0.0, 200.0]);
        let up = bot.think(&v);
        assert_eq!(
            (up.forward, up.angles[0]),
            (127, deg_short(-crate::nav::LADDER_PITCH))
        );
        v.waypoint = Some([32.0, 0.0, -100.0]);
        let down = bot.think(&v);
        assert_eq!(down.forward, -127, "backs off the ledge");
        assert_eq!(
            down.angles[1],
            deg_short(-180.0),
            "facing away from the waypoint"
        );
    }

    #[test]
    fn a_climb_looks_up_to_the_top_and_a_descent_backs_all_the_way_down() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.on_ladder = true;
        // Near the top: the head is only 20 above, still looking up.
        v.waypoint = Some([16.0, 0.0, 84.0]);
        let up = bot.think(&v);
        assert_eq!(
            (up.forward, up.angles[0]),
            (127, deg_short(-crate::nav::LADDER_PITCH))
        );
        // Near the bottom of a descent: the foot is 20 below, still backing.
        v.waypoint = Some([16.0, 0.0, 44.0]);
        assert_eq!(bot.think(&v).forward, -127);
    }

    /// A ladder whose rungs let go only past its top (CoD2's): a head a
    /// few units under the body and far across the face is climbed on to,
    /// where CoD1's rungs, which step off onto it, back down.
    #[test]
    fn a_far_head_over_a_ladder_that_tops_out_is_climbed_on_to() {
        let mut v = view();
        v.on_ladder = true;
        v.ladder_normal = [1.0, 0.0, 0.0];
        v.waypoint = Some([v.origin[0] - 77.0, v.origin[1] - 11.0, v.origin[2] - 7.0]);
        let backs = Bot::new("allies", false, 1).think(&v);
        assert!(backs.forward < 0, "CoD1's backs down: {}", backs.forward);
        v.tops_out = true;
        let climbs = Bot::new("allies", false, 1).think(&v);
        assert_eq!(
            (climbs.forward, climbs.angles[0]),
            (127, deg_short(-crate::nav::LADDER_PITCH))
        );
    }

    /// The rungs hold the hands empty: an enemy seen from them, a cover spot
    /// at hand, and a cover spot held from the foot take neither the climb's
    /// keys nor its view. Fighting, climbers hung 90 up mp_ship's hold
    /// ladder.
    #[test]
    fn a_fight_seen_from_the_rungs_leaves_the_climb_its_keys() {
        use crate::bots::cover::{Peek, Spot};
        let climb = (127, deg_short(-crate::nav::LADDER_PITCH));
        let (mut bot, mut v) = engaged(1);
        v.enemy.as_mut().unwrap().origin = [600.0, 0.0, 124.0];
        v.cover = Some(Spot::new(v.origin, Peek::Stand));
        // At the foot the fight holds the spot.
        bot.think(&v);
        assert!(bot.holds_cover());
        v.on_ladder = true;
        v.on_ground = false;
        v.waypoint = Some([16.0, 0.0, 300.0]);
        for _ in 0..10 {
            let cmd = bot.think(&v);
            assert_eq!((cmd.forward, cmd.angles[0]), climb);
            assert!(!bot.holds_cover());
            v.origin[2] += 5.0;
        }
        v.enemy = None;
        let cmd = bot.think(&v);
        assert_eq!((cmd.forward, cmd.angles[0]), climb);
    }

    #[test]
    fn a_leaps_foot_at_a_ladders_head_is_climbed_to_at_full_rate() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.stop = true;
        v.on_ladder = true;
        v.waypoint = Some([4.0, 0.0, 600.0]);
        let climb = bot.think(&v);
        assert_eq!(
            (climb.forward, climb.angles[0]),
            (127, deg_short(-crate::nav::LADDER_PITCH))
        );
    }

    /// Up a ladder the climb faces square into it, whatever the waypoint's
    /// bearing, and strafes toward the middle of the rungs.
    #[test]
    fn a_climb_faces_the_ladder_and_strafes_to_its_middle() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.on_ladder = true;
        v.ladder_normal = [-1.0, 0.0, 0.0];
        v.waypoint = Some([40.0, -60.0, 300.0]);
        v.ladder_middle = Some([v.origin[0], v.origin[1] - 8.0]);
        let cmd = bot.think(&v);
        assert_eq!(cmd.angles[1], deg_short(0.0), "square into the face");
        assert_eq!(cmd.forward, 127);
        assert!(
            cmd.right > 0,
            "facing +x, the middle at -y is to the right: {}",
            cmd.right
        );
        v.ladder_middle = Some([v.origin[0], v.origin[1]]);
        assert_eq!(bot.think(&v).right, 0, "centred");
    }

    /// A strafe held under a full-rate climb never turns the pace the grab
    /// carried in, and keeps the bleed off it: the key comes up until the
    /// body no longer slides away from the middle.
    #[test]
    fn a_climber_sliding_away_from_the_middle_lets_the_strafe_go() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.on_ladder = true;
        v.ladder_normal = [-1.0, 0.0, 0.0];
        v.waypoint = Some([40.0, -60.0, 300.0]);
        v.ladder_middle = Some([v.origin[0], v.origin[1] - 8.0]);
        v.velocity = [0.0, 30.0, 95.0];
        assert_eq!(bot.think(&v).right, 0, "sliding +y, the middle at -y");
        v.velocity = [0.0, -30.0, 95.0];
        assert!(bot.think(&v).right > 0, "sliding toward the middle");
        v.velocity = [0.0, 0.5, 95.0];
        assert!(bot.think(&v).right > 0, "all but still");
    }

    /// CoD4 mp_creek's ladder at (-3289, 5591) is slanted off the normal a
    /// grab took, and the climb's press slid the body off its edge: far off
    /// the middle the climb pauses and strafes back to it. A ladder with no press climbs on.
    #[test]
    fn a_climb_far_off_the_middle_of_a_pressing_ladder_pauses_to_strafe_back() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.on_ladder = true;
        v.tops_out = true;
        v.ladder_normal = [-1.0, 0.0, 0.0];
        v.waypoint = Some([40.0, -60.0, 300.0]);
        v.ladder_middle = Some([v.origin[0], v.origin[1] - 20.0]);
        v.velocity = [0.0, 40.0, 95.0];
        let cmd = bot.think(&v);
        assert_eq!(
            (cmd.forward, cmd.right > 0),
            (0, true),
            "paused, strafing back"
        );
        let at =
            |v: &mut BotView, off: f32| v.ladder_middle = Some([v.origin[0], v.origin[1] - off]);
        at(&mut v, 6.0);
        assert_eq!(bot.think(&v).forward, 0, "on its way back");
        at(&mut v, 1.0);
        assert_eq!(bot.think(&v).forward, 127, "back at the middle");
        at(&mut v, 6.0);
        assert_eq!(bot.think(&v).forward, 127, "near the middle");
        v.tops_out = false;
        v.ladder_middle = Some([v.origin[0], v.origin[1] - 20.0]);
        assert_eq!(bot.think(&v).forward, 127, "no press");
    }

    /// mp_railyard's four turned ladders: the grab takes the rungs' side in
    /// a corner, 10 off the middle, and no strafe moves the body. Paused
    /// there for good, a CoD2 bot never got up any of them. Held off the
    /// middle, it climbs on with the strafe down.
    #[test]
    fn a_climb_that_cannot_strafe_to_the_middle_climbs_on() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        (v.on_ladder, v.tops_out) = (true, true);
        v.ladder_normal = [-1.0, 0.0, 0.0];
        v.waypoint = Some([40.0, -60.0, 300.0]);
        v.ladder_middle = Some([v.origin[0], v.origin[1] - 10.0]);
        assert_eq!(bot.think(&v).forward, 0, "paused");
        let n = (1..40).find(|_| bot.think(&v).forward == 127);
        assert!(n.is_some_and(|n| n <= 10), "still paused: {n:?}");
        v.velocity[2] = 95.0;
        for _ in 0..20 {
            v.origin[2] += 5.0;
            let cmd = bot.think(&v);
            assert_eq!((cmd.forward, cmd.right > 0), (127, true), "climbs on");
        }
    }

    /// Over a rail at the top of a ladder that tops out, the body stands up
    /// to a jump over the head's floor across it: it climbs on over, not
    /// back down. On mp_matmata a CoD2 bot stood on the rail 21 over the
    /// head, backed off it and fell to the foot, again and again. A foot
    /// across the face, far below, is still backed down to.
    #[test]
    fn a_rail_over_the_head_is_climbed_over() {
        let mut v = view();
        (v.on_ladder, v.tops_out) = (true, true);
        v.ladder_normal = [-1.0, 0.0, 0.0];
        let to = |v: &BotView, dz: f32| {
            Some([v.origin[0] + 111.0, v.origin[1] + 28.0, v.origin[2] + dz])
        };
        v.waypoint = to(&v, -21.0);
        let mut bot = Bot::new("allies", false, 1);
        assert_eq!(bot.think(&v).forward, 127, "over the rail");
        v.waypoint = to(&v, -60.0);
        assert!(bot.think(&v).forward < 0, "back down");
    }

    #[test]
    fn a_bot_on_a_ladder_with_no_waypoint_or_pinned_climbs_down() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.on_ladder = true;
        let down = (127, deg_short(crate::nav::LADDER_PITCH));
        let cmd = bot.think(&v);
        assert_eq!((cmd.forward, cmd.angles[0]), down, "no waypoint");
        // Pinned under something on the way up: the unstick goes down too.
        v.waypoint = Some([16.0, 0.0, 200.0]);
        let unstuck = (0..25)
            .map(|_| bot.think(&v))
            .any(|c| (c.forward, c.angles[0]) == down);
        assert!(unstuck, "a pinned climber kept pushing up");
    }

    #[test]
    fn a_bot_creeps_backward_over_a_lip_and_keeps_facing_the_ladder() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        // The foot is 300 below, 20 ahead in +x: back toward it facing -x.
        v.waypoint = Some([20.0, 0.0, -236.0]);
        let first = bot.think(&v);
        assert_eq!(first.forward, -crate::nav::CREEP);
        assert_eq!(first.angles[1], deg_short(-180.0));
        // Over the lip and past the foot's column: same heading.
        v.origin[0] = 21.0;
        let past = bot.think(&v);
        assert_eq!(
            (past.forward, past.angles[1]),
            (first.forward, first.angles[1])
        );
    }

    /// A waypoint 50 under the feet is run at, unless the graph's run off
    /// that drop missed: then it is backed toward, as the graph proved it
    /// (`BotView::back_drop`). A body on the rungs told to hold presses no
    /// key (`BotView::rungs_hold`).
    #[test]
    fn a_drop_the_graph_backed_down_is_backed_and_a_held_climber_presses_nothing() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        // 50 under the feet at 64.
        v.waypoint = Some([20.0, 0.0, 14.0]);
        assert!(bot.think(&v).forward > 0, "run at");
        v.back_drop = true;
        assert!(bot.think(&v).forward < 0, "backed toward");
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.on_ladder = true;
        v.waypoint = Some([0.0, 0.0, 200.0]);
        assert_ne!(bot.think(&v).forward, 0, "climbs");
        v.rungs_hold = true;
        v.stop = true;
        let cmd = bot.think(&v);
        assert_eq!((cmd.forward, cmd.right), (0, 0), "holds");
    }

    /// mp_ship's crow's nest: backed toward the foot from a few units off
    /// the rungs' line, bots slid past the rungs down the hatch (seeds
    /// 1919, 3941, 4161, 4545). Off the head of a ladder whose fall kills
    /// the creep faces the rungs and strafes to their middle.
    #[test]
    fn a_creep_off_a_deadly_head_faces_the_rungs_and_strafes_to_them() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        // The rungs face -x at x 4975, y 59 to 69; the body is 8 south.
        v.origin = [4963.9, 56.0, 1219.125];
        v.waypoint = Some([4959.0, 64.0, 692.125]);
        v.back_face = Some((0.0, [4959.0, 64.0]));
        let cmd = bot.think(&v);
        assert_eq!(cmd.forward, -crate::nav::CREEP);
        assert_eq!(cmd.angles[1], deg_short(0.0));
        // Facing +x, the middle at +y is to the left.
        assert!(
            cmd.right < 0 && cmd.right >= -crate::nav::CREEP,
            "{}",
            cmd.right
        );
        v.origin[1] = 64.0;
        assert_eq!(bot.think(&v).right, 0, "on the line");
    }

    #[test]
    fn a_stuck_bot_leaves_its_waypoint_for_a_spell() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.waypoint = Some([0.0, 100.0, 64.0]);
        let toward = bot.think(&v).angles[1];
        // Pinned: the origin never moves, and the stall reads within two
        // ten-tick windows.
        let turned = (0..25).any(|_| bot.think(&v).angles[1] != toward);
        assert!(turned, "a pinned bot kept pushing at its waypoint");
        // The random heading gets it moving again.
        for _ in 0..UNSTICK_TICKS {
            v.origin[0] += 5.0;
            v.waypoint = Some([v.origin[0], 100.0, 64.0]);
            bot.think(&v);
        }
        assert_eq!(bot.think(&v).angles[1], toward, "and goes back to it after");
    }

    /// A spell's heading is taken at once for the walk's own need, so its
    /// ticks are path views; the ticks before it, on the waypoint, are not.
    #[test]
    fn a_stuck_spell_takes_its_heading_as_a_path_view() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.waypoint = Some([0.0, 100.0, 64.0]);
        let toward = bot.think(&v).angles[1];
        assert!(!bot.path_view(), "the walk along its path turns nothing");
        let spell = (0..25).find(|_| bot.think(&v).angles[1] != toward);
        assert!(spell.is_some(), "a pinned bot kept pushing at its waypoint");
        assert!(bot.path_view(), "the spell's heading is the path's");
    }

    /// A creep onto a ladder below a lip covers under a unit a tick, short
    /// of the 15-unit stall circle in ten: mp_depot's back down over the
    /// 1-unit ladder at (-2750, -1217, 504) read as stuck, and the spell
    /// walked off the roof. A creep that stops
    /// is stuck all the same.
    #[test]
    fn a_creep_is_not_stuck_until_it_stops() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.waypoint = Some([20.0, 0.0, -236.0]);
        for _ in 0..30 {
            let cmd = bot.think(&v);
            assert_eq!(cmd.forward, -crate::nav::CREEP);
            assert!(!bot.unsticking(), "creeping at {:?}", v.origin);
            v.origin[0] += 0.7;
        }
        let stuck = (0..12).any(|_| {
            bot.think(&v);
            bot.unsticking()
        });
        assert!(stuck, "a creep held still never unsticks");
    }

    /// mp_ship's crow's nest: a bot backing from the platform for the deck
    /// 527 below pins on the hatch's rim and slides along it at under a
    /// unit a tick before it drops through onto the rungs. That gains on
    /// the waypoint and is no stall; backing in place is.
    #[test]
    fn a_back_down_sliding_along_a_rim_is_not_stuck() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.origin = [4954.1, 92.0, 1219.125];
        v.waypoint = Some([4929.0, 68.0, 692.125]);
        for _ in 0..30 {
            let cmd = bot.think(&v);
            assert_eq!(cmd.forward, -127);
            assert!(!bot.unsticking(), "sliding at {:?}", v.origin);
            v.origin[1] -= 0.6;
        }
        let stuck = (0..12).any(|i| {
            v.origin[0] += if i % 2 == 0 { 0.5 } else { -0.5 };
            bot.think(&v);
            bot.unsticking()
        });
        assert!(stuck, "a back down held on the rim never unsticks");
    }

    /// mp_ship's crow's nest head (4964, 36, 1219): a bot that walked its
    /// plan out to its goal there jiggles a few units about the point. That
    /// is arrival, not a stall; the spell's heading ran it down the hatch.
    /// The same jiggle short of a plan's end is a stall.
    #[test]
    fn a_bot_jiggling_on_its_goal_is_not_stuck() {
        let goal = [4964.0, 36.0, 1219.125];
        let jiggle = |walked: bool| {
            let mut bot = Bot::new("allies", false, 1);
            let mut v = view();
            v.waypoint = Some(goal);
            (0..60).any(|i| {
                v.origin = [goal[0] + [3.0, -3.0, 1.0][i % 3], goal[1], goal[2]];
                bot.walked_to = walked.then_some(goal);
                bot.think(&v);
                bot.unsticking()
            })
        };
        assert!(!jiggle(true), "a bot on its goal unsticks");
        assert!(
            jiggle(false),
            "a jiggle short of the plan's end never unsticks"
        );
    }

    /// On the rungs a head across the face just below is climbed over, a
    /// floor on the climber's side below is backed down to
    /// (`tests/bots.rs`, `a_bot_climbs_over_mp_ships_hold_ladder_top`).
    #[test]
    fn a_head_across_the_face_is_climbed_over() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.on_ladder = true;
        v.on_ground = false;
        // The face at y 15, its normal toward the climber.
        v.ladder_normal = [0.0, -1.0, 0.0];
        v.waypoint = Some([v.origin[0], v.origin[1] + 6.0, v.origin[2] - 2.0]);
        assert_eq!(bot.think(&v).forward, 127);
        v.waypoint = Some([v.origin[0], v.origin[1] - 1.0, v.origin[2] - 2.0]);
        assert_eq!(bot.think(&v).forward, -127);
    }

    /// A head pinned at the lip just across the face is climbed over off
    /// the middle of the rungs too, as far along as a foot dropped 16 aside
    /// and a climber short of the middle put it.
    #[test]
    fn a_head_across_the_face_off_along_is_climbed_over() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.on_ladder = true;
        v.on_ground = false;
        v.ladder_normal = [0.0, -1.0, 0.0];
        for along in [-20.0, -16.0, 16.0, 20.0] {
            v.waypoint = Some([v.origin[0] + along, v.origin[1] + 6.0, v.origin[2] - 2.0]);
            assert_eq!(bot.think(&v).forward, 127, "{along} along");
        }
    }

    /// Grabbed at a ladder's foot, a floor node off along the face a few
    /// units below and toward the face is backed down to, not climbed for:
    /// mp_ship's ladder at (3454, 340) held bots on its bottom rungs over
    /// the deck at 352 for 2 s, climbing and backing a step either way.
    #[test]
    fn a_floor_off_along_the_face_at_the_foot_is_backed_down_to() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.on_ladder = true;
        v.on_ground = false;
        v.ladder_normal = [1.0, 0.0, 0.0];
        for dz in [-6.0, -15.0] {
            v.waypoint = Some([v.origin[0] - 9.0, v.origin[1] + 75.0, v.origin[2] + dz]);
            assert_eq!(bot.think(&v).forward, -127, "{dz} below");
        }
    }

    /// A path that drops licenses a drop as deep as its own, not a fall
    /// that hurts below it: mp_depot's bots backing down the ladder from
    /// the roof at 508 to its foot at 326 took unstick headings off the
    /// roof's edge to the yard at -24 and died.
    #[test]
    fn a_path_down_licenses_no_deeper_fall() {
        let bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.waypoint = Some([20.0, 0.0, v.origin[2] - 180.0]);
        v.drop_ahead[0] = Some(150.0);
        v.drop_ahead[2] = Some(f32::INFINITY);
        v.drop_ahead[4] = Some(500.0);
        assert!(!bot.shuns(&v, 0.0), "a drop the path takes anyway");
        assert!(bot.shuns(&v, 90.0), "a fall that hurts");
        assert!(bot.shuns(&v, 180.0), "a fall that hurts");
        v.waypoint = Some([20.0, 0.0, v.origin[2] - 600.0]);
        assert!(!bot.shuns(&v, 180.0), "a path that drops as far");
    }

    /// The server feels for drops and walls only on the ticks
    /// [`Bot::reads_drops`] and [`Bot::reads_walls`] name: a bot fed them
    /// every tick and one fed them only then press the same keys, stuck
    /// on the way to a waypoint, on its spells and wandering with none.
    #[test]
    fn drops_are_felt_only_when_the_brain_reads_them() {
        let mut drops = [Some(100.0); 8];
        drops[2] = None;
        let walls = [true, false, true, true, false, true, false, true];
        for seed in 1..20 {
            let (mut every, mut lazy) = (
                Bot::new("allies", false, seed),
                Bot::new("allies", false, seed),
            );
            let mut v = view();
            let mut skipped = 0;
            for tick in 0..120 {
                v.waypoint = (tick < 60).then_some([0.0, 100.0, 64.0]);
                v.drop_ahead = drops;
                v.wall_ahead = walls;
                let want = every.think(&v);
                if !lazy.reads_drops(&v) {
                    v.drop_ahead = [None; 8];
                    skipped += 1;
                }
                if !lazy.reads_walls(&v) {
                    v.wall_ahead = [false; 8];
                }
                assert_eq!(lazy.think(&v), want, "seed {seed} tick {tick}");
            }
            assert!(skipped > 10, "seed {seed}: felt every tick");
        }
    }

    /// A bot pinned by a deck's edge takes its unstick heading along the
    /// deck, never off it, and turns off a drop it walks up to. Seed 5 on
    /// mp_ship walked one off the deck at (3288, -460, 56) to the hull.
    #[test]
    fn a_stuck_bot_unsticks_away_from_a_drop() {
        for seed in 1..20 {
            let mut bot = Bot::new("allies", false, seed);
            let mut v = view();
            v.waypoint = Some([0.0, 100.0, 64.0]);
            // A drop everywhere but +y (octant 2), a minefield at -y.
            v.drop_ahead = [Some(100.0); 8];
            v.drop_ahead[2] = None;
            v.hazard_ahead[6] = true;
            let unstuck = (0..25).find(|_| {
                bot.think(&v);
                bot.unsticking()
            });
            assert!(unstuck.is_some(), "seed {seed}: never unstuck");
            assert_eq!(octant(bot.heading), 2, "seed {seed}: {}", bot.heading);
            // Boxed in by drops: off the hazard still.
            v.drop_ahead = [Some(100.0); 8];
            bot.pick_heading(&v);
            assert_ne!(octant(bot.heading), 6, "seed {seed}: into the minefield");
            // A drop turns up ahead mid-spell: the next tick picks again.
            v.drop_ahead = [None; 8];
            v.hazard_ahead = [false; 8];
            bot.heading = 90.0;
            v.drop_ahead[2] = Some(100.0);
            bot.think(&v);
            assert_ne!(octant(bot.heading), 2, "seed {seed}: kept walking off");
        }
    }

    /// A climb that bobs under a ladder's top lets go of the rungs and
    /// stands on the head's plate in the stall window: the spell holds still
    /// there, where a heading ran bots down mp_ship's crow's nest hatch. So
    /// does a body in the air just off the rungs with no waypoint.
    #[test]
    fn a_spell_just_off_the_rungs_holds_still() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.waypoint = Some([0.0, 100.0, 64.0]);
        v.on_ground = false;
        v.on_ladder = true;
        bot.think(&v);
        v.on_ground = true;
        v.on_ladder = false;
        let mut keys = Vec::new();
        for _ in 0..12 {
            bot.think(&v);
        }
        v.on_ground = false;
        v.on_ladder = true;
        bot.think(&v);
        v.on_ground = true;
        v.on_ladder = false;
        for _ in 0..12 {
            let cmd = bot.think(&v);
            if bot.unstick_ticks > 0 {
                keys.push(cmd.forward);
            }
        }
        assert!(!keys.is_empty() && keys.iter().all(|&k| k == 0), "{keys:?}");
        // Off the ground with no waypoint, the same.
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.on_ground = false;
        v.on_ladder = true;
        bot.think(&v);
        v.on_ladder = false;
        assert_eq!(bot.think(&v).forward, 0);
        // Away from the rungs a spell walks.
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.waypoint = Some([0.0, 100.0, 64.0]);
        let walked = (0..30).any(|_| {
            let cmd = bot.think(&v);
            bot.unstick_ticks > 0 && cmd.forward != 0
        });
        assert!(walked);
    }

    /// A body that runs 20 units out and back within the ten ticks left
    /// the stall circle: no spell. One that never left it gets one.
    #[test]
    fn out_and_back_is_no_stall() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.waypoint = Some([0.0, 300.0, 64.0]);
        for tick in 0..60 {
            let x = [0.0, 10.0, 20.0, 10.0, 0.0][tick % 5];
            v.origin = [x, 0.0, 64.0];
            bot.think(&v);
            assert_eq!(bot.unstick_ticks, 0, "tick {tick}");
        }
        v.origin = [0.0, 0.0, 64.0];
        assert!((0..30).any(|_| {
            bot.think(&v);
            bot.unstick_ticks > 0
        }));
    }

    /// A corner guard walking between its post's node and a step out 40
    /// units off (an exact post, `posts::peek`), holding each in turn, is
    /// never stuck: no spell, and it reaches both spots every time.
    #[test]
    fn a_guard_stepping_out_and_back_is_not_stuck() {
        let mut bot = Bot::new("axis", true, 1);
        let mut v = sd_view(ObjRole::Defend);
        let (node, step) = ([-150.0, 60.0, 64.0], [-150.0, 100.0, 64.0]);
        v.origin = node;
        v.on_ground = true;
        v.move_scale = 1.0;
        let mut reached = [0u32; 2];
        let mut last = None;
        for tick in 0..400 {
            // Out for 30 ticks, then back for 50.
            let out = tick % 80 < 30;
            let at = if out { step } else { node };
            v.guard_post = Some(GuardPost {
                at,
                crouch: false,
                look: [0.0, 0.0, 64.0],
                careful: None,
                exact: true,
                patrol: None,
                approach: None,
            });
            v.waypoint = Some(at);
            let cmd = bot.think(&v);
            assert_eq!(bot.unstick_ticks, 0, "tick {tick}");
            // The body runs at the graph's pace while a key is down.
            let d = glam::Vec2::new(at[0] - v.origin[0], at[1] - v.origin[1]);
            if cmd.forward != 0 || cmd.right != 0 {
                let m = d.normalize_or_zero() * d.length().min(9.5);
                v.origin = [v.origin[0] + m.x, v.origin[1] + m.y, 64.0];
            } else if d.length() < posts::ON_NODE && last != Some(out) {
                reached[usize::from(out)] += 1;
                last = Some(out);
            }
        }
        assert_eq!(reached, [5, 5], "back and out each spell");
    }

    /// With the cover deal and patrol both on, a corner guard steps out
    /// and back (`driver::guard_post`, `posts::peek`) on the same watch:
    /// the step out is the same post, so the watch is drawn again only once
    /// it runs out, out or back.
    #[test]
    fn a_corner_guards_watch_holds_across_its_step_out() {
        use glam::Vec3;
        use posts::{Held, Post, PostClass};
        let (node, step_out) = (
            Vec3::new(-150.0, 60.0, 64.0),
            Vec3::new(-150.0, 100.0, 64.0),
        );
        let post = Post {
            at: node,
            score: 1.0,
            crouch: false,
            look: Vec3::new(0.0, 0.0, 64.0),
            lane: posts::NO_LANE,
            class: Some(PostClass::Corner { step_out }),
        };
        let mut held = Held {
            key: Default::default(),
            post,
            since: 0,
            reached: Some(0),
            hold: i32::MAX,
            turn: 0,
            spread: 0.0,
            burnt: None,
            peek: Default::default(),
            hop: false,
            glance: Some(Vec3::new(-150.0, 900.0, 64.0)),
            waits: false,
            approach: None,
        };
        let mut bot = Bot::new("axis", true, 7);
        let mut v = sd_view(ObjRole::Defend);
        v.origin = node.into();
        v.on_ground = true;
        v.move_scale = 1.0;
        let (mut steps, mut was, mut out_watched, mut redrawn) = (0, node, 0, Vec::new());
        for tick in 0..2000 {
            let feet = Vec3::from(v.origin);
            let arms = (true, true);
            let p = crate::bots::driver::guard_post(
                &post,
                Some(&mut held),
                arms,
                None,
                3,
                1,
                feet,
                tick * 50,
            );
            assert!(p.exact && p.patrol.is_some());
            if Vec3::from(p.at) != was {
                (steps, was) = (steps + 1, p.at.into());
            }
            v.guard_post = Some(p);
            v.waypoint = Some(p.at);
            let before = bot.watch;
            let cmd = bot.think(&v);
            if let (Some(b), Some(a)) = (before, bot.watch)
                && a != b
            {
                let held_on = a
                    == Watch {
                        ticks: b.ticks.wrapping_sub(1),
                        ..b
                    };
                if b.ticks > 0 && !held_on {
                    redrawn.push(tick);
                }
                if held_on && feet.distance(step_out) < posts::ON_NODE {
                    out_watched += 1;
                }
            }
            let d = glam::Vec2::new(p.at[0] - v.origin[0], p.at[1] - v.origin[1]);
            if cmd.forward != 0 || cmd.right != 0 {
                let m = d.normalize_or_zero() * d.length().min(9.5);
                v.origin = [v.origin[0] + m.x, v.origin[1] + m.y, 64.0];
            }
        }
        assert!(steps >= 20, "{steps} steps out and back");
        assert!(out_watched > 0, "watching while stepped out");
        assert!(
            redrawn.is_empty(),
            "drawn again mid-watch on ticks {redrawn:?}"
        );
    }

    /// A guard on its post with a way in (`GuardPost::approach`) watches
    /// it, and hands the look back to its post's look the tick the way
    /// goes; feet still, no move key sent (a game that sends keys whole
    /// would walk it off). On patrol each watch drawn off the way looks at
    /// it, and the watch is drawn again at the change.
    #[test]
    fn a_posted_guard_watches_its_way_in_and_hands_it_back() {
        // The way in lies due west of the post, the objective due east.
        let (at, way) = ([-150.0, 0.0, 64.0], [-900.0, 0.0, 64.0]);
        // The way goes at `BACK`: long enough for a watch past the glances.
        const BACK: u32 = 150;
        const TICKS: u32 = 300;
        for patrol in [false, true] {
            let mut bot = Bot::new("axis", true, 3);
            let mut v = sd_view(ObjRole::Defend);
            (v.origin, v.on_ground, v.move_scale, v.whole_keys) = (at, true, 1.0, true);
            let mut post = GuardPost {
                at,
                crouch: false,
                look: [0.0, 0.0, 64.0],
                careful: None,
                exact: false,
                patrol: patrol.then_some(crate::bots::Patrol {
                    post: at,
                    walk: false,
                    glance: None,
                }),
                approach: Some(way),
            };
            let (mut watched, mut redrawn) = ([0; 2], 0);
            for tick in 0..TICKS {
                if tick == BACK {
                    post.approach = None;
                }
                let toward = if post.approach.is_some() { 180.0 } else { 0.0 };
                v.guard_post = Some(post);
                let before = bot.watch;
                let cmd = bot.think(&v);
                assert_eq!((cmd.forward, cmd.right), (0, 0), "tick {tick}");
                v.view[1] = cmd.angles[1] as f32 / ANGLE2SHORT;
                let off = yaw_diff(toward, v.view[1]).abs();
                if patrol {
                    let w = bot.watch.expect("a watch");
                    if tick == BACK && before.is_some_and(|b| b.ticks > 0) {
                        redrawn += usize::from(
                            Some(w)
                                != before.map(|b| Watch {
                                    ticks: b.ticks - 1,
                                    ..b
                                }),
                        );
                    }
                    if !w.glance {
                        assert!(yaw_diff(toward, w.yaw).abs() < 1.0, "tick {tick}: {w:?}");
                        watched[usize::from(tick >= BACK)] += 1;
                    }
                } else if (BACK - 10..BACK).contains(&tick) || tick >= BACK + 12 {
                    let most = WATCH_DEG as f32 + 1.0;
                    assert!(off <= most, "tick {tick}: {off} off");
                    watched[usize::from(tick >= BACK)] += 1;
                }
            }
            assert!(watched.iter().all(|n| *n > 0), "{watched:?}");
            if patrol {
                assert_eq!(redrawn, 1, "drawn again at the change");
            }
        }
    }

    /// A patrolling guard's post at `at`, watching the site's middle.
    fn patrol_post(at: [f32; 3], walk: bool, glance: Option<[f32; 3]>) -> GuardPost {
        GuardPost {
            at,
            crouch: false,
            look: [0.0, 0.0, 64.0],
            careful: None,
            exact: false,
            patrol: Some(Patrol {
                post: at,
                walk,
                glance,
            }),
            approach: None,
        }
    }

    /// On its post a patrolling guard watches the post's look, and spends
    /// 25 to 35% of its ticks glancing at another lane's look point or
    /// behind instead: the view only, never the walk's heading, with the
    /// feet still and no spell.
    #[test]
    fn a_patrolling_guard_glances_a_quarter_to_a_third_of_its_ticks() {
        let mut bot = Bot::new("axis", true, 7);
        let mut v = sd_view(ObjRole::Defend);
        let (at, other) = ([-150.0, 60.0, 64.0], [-150.0, 900.0, 64.0]);
        v.origin = at;
        v.guard_post = Some(patrol_post(at, false, Some(other)));
        let bearing = |p: [f32; 3]| (p[1] - at[1]).atan2(p[0] - at[0]).to_degrees();
        let (toward, side) = (bearing([0.0, 0.0, 64.0]), bearing(other));
        let heading = bot.heading;
        let (mut draws, mut glances, mut glance_ticks, mut sides) = (0u32, 0u32, 0u32, 0u32);
        let ticks = 20_000;
        for tick in 0..ticks {
            let fresh = bot.watch.is_none_or(|w| w.ticks == 0);
            let cmd = bot.think(&v);
            let w = bot.watch.expect("watching on patrol");
            assert_eq!((cmd.forward, cmd.right), (0, 0), "tick {tick}");
            assert_eq!(bot.heading, heading, "tick {tick}: the walk's heading");
            assert_eq!(bot.unstick_ticks, 0, "tick {tick}");
            glance_ticks += u32::from(w.glance);
            if !fresh {
                continue;
            }
            draws += 1;
            if w.glance {
                glances += 1;
                let at_side = yaw_diff(w.yaw, side).abs() < 0.5;
                sides += u32::from(at_side);
                assert!(at_side || yaw_diff(w.yaw, toward + 180.0).abs() <= 45.5);
                assert!((20..=50).contains(&(w.ticks + 1)));
            } else {
                assert!(yaw_diff(w.yaw, toward).abs() < 0.5);
                assert!((40..=120).contains(&(w.ticks + 1)));
            }
        }
        let share = glance_ticks as f32 / ticks as f32;
        eprintln!(
            "draws {draws} glances {glances} at another lane {sides} glance ticks {share:.3}"
        );
        assert!((0.25..=0.35).contains(&share), "{share}");
        assert!(sides > 0 && sides < glances, "both kinds of glance");
    }

    /// A near miss turns a patrolling guard's view to the shooter, over
    /// its watch or glance (`Bot::duck_watch`).
    #[test]
    fn a_near_miss_turns_a_patrolling_guard_to_the_shooter() {
        let mut bot = Bot::new("axis", true, 7);
        bot.duck = true;
        let mut v = sd_view(ObjRole::Defend);
        let at = [-150.0, 60.0, 64.0];
        v.origin = at;
        v.guard_post = Some(patrol_post(at, false, None));
        v.near_miss = Some([-150.0, 900.0, 124.0]);
        let cmd = bot.think(&v);
        assert!(bot.watch.is_some(), "on patrol");
        let yaw = (cmd.angles[1] + v.delta_angles[1]) as f32 / ANGLE2SHORT;
        assert!((yaw.rem_euclid(360.0) - 90.0).abs() < 1.0, "{yaw}");
    }

    /// A heard step turns a patrolling guard's watch to it, after a near
    /// miss's look and over its own watch or glance.
    #[test]
    fn a_heard_step_turns_a_patrolling_guards_watch() {
        let at = [-150.0, 60.0, 64.0];
        let think = |near_miss: bool| {
            let mut bot = Bot::new("axis", true, 7);
            (bot.steps, bot.duck) = (true, true);
            let mut v = sd_view(ObjRole::Defend);
            v.origin = at;
            v.guard_post = Some(patrol_post(at, false, None));
            v.step = Some([-150.0, -900.0, 124.0]);
            v.near_miss = near_miss.then_some([-150.0, 900.0, 124.0]);
            // The watch turns at `walk_turn_deg` a tick.
            for _ in 0..10 {
                let cmd = bot.think(&v);
                v.view[1] = (cmd.angles[1] + v.delta_angles[1]) as f32 / ANGLE2SHORT;
            }
            assert!(bot.watch.is_some() && bot.listens(), "on patrol, listening");
            v.view[1].rem_euclid(360.0)
        };
        let yaw = think(false);
        assert!((yaw - 270.0).abs() < 1.0, "the step: {yaw}");
        let yaw = think(true);
        assert!((yaw - 90.0).abs() < 1.0, "the near miss first: {yaw}");
    }

    /// A walker heading north (yaw 90) at a run, its view on the path, that
    /// hears a step `off` degrees off it to the right at `level`.
    fn walker_hears(off: f32, level: u8) -> (Bot, BotView) {
        let mut bot = Bot::new("allies", true, 1);
        bot.skill = Skill::level(level);
        bot.steps = true;
        let mut v = view();
        v.waypoint = Some([0.0, 500.0, 64.0]);
        v.speed = vcod_common::pmove::SPEED_RUN;
        let b = (90.0 - off).to_radians();
        v.step = Some([300.0 * b.cos(), 300.0 * b.sin(), 124.0]);
        (bot, v)
    }

    /// The yaw a cmd's view takes and the way its keys move the body.
    fn look_and_way(cmd: &UserCmd) -> (f32, f32) {
        let look = cmd.angles[1] as f32 / ANGLE2SHORT;
        let off = (-f32::from(cmd.right))
            .atan2(f32::from(cmd.forward))
            .to_degrees();
        (look, look + off)
    }

    /// In the air off a drop the keys set the body down on its floor whatever
    /// else wants them: a fight, a frag, a waypoint planned in the air behind
    /// the body, or none. The fight still has the view.
    #[test]
    fn in_the_air_off_a_drop_the_keys_set_the_body_down() {
        let falling = |v: &mut BotView| {
            v.origin = [20.0, 0.0, 560.0];
            v.velocity = [190.0, 0.0, -200.0];
            v.on_ground = false;
            v.run_off = true;
            v.down_on = Some([32.0, 0.0, 400.0]);
        };
        let back = |cmd: &UserCmd, case: &str| {
            let (_, way) = look_and_way(cmd);
            assert_ne!((cmd.forward, cmd.right), (0, 0), "{case}");
            assert!(yaw_diff(way, 180.0).abs() < 1.0, "{case}: keys at {way}");
        };
        let (mut bot, mut v) = engaged(7);
        falling(&mut v);
        v.enemy.as_mut().unwrap().origin = [20.0, 300.0, 560.0];
        v.waypoint = Some([-60.0, 80.0, 600.0]);
        for _ in 0..20 {
            let cmd = bot.think(&v);
            back(&cmd, "a fight");
            v.view[1] = cmd.angles[1] as f32 / ANGLE2SHORT;
        }
        assert!(yaw_diff(v.view[1], 90.0).abs() < 20.0, "on the enemy");
        let mut bot = Bot::new("allies", true, 1);
        let mut v = view();
        falling(&mut v);
        back(&bot.think(&v), "no waypoint");
        v.frag_near = Some([-100.0, 0.0, 560.0]);
        back(&bot.think(&v), "a frag");
    }

    /// On the top of such a drop the body closes on the lip at the pace that
    /// carries it to the floor over the fall, not at the run.
    #[test]
    fn a_bot_comes_to_a_drops_lip_at_the_pace_that_lands_on_its_floor() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.origin = [-16.0, 0.0, 600.0];
        v.view = [0.0; 3];
        v.waypoint = Some([32.0, 0.0, 400.0]);
        v.run_off = true;
        assert_eq!(bot.think(&v).forward, 127, "a plain run off");
        v.down_on = v.waypoint;
        // 48 across in the 0.71 s of a 200 fall: 68 units/s of 190.
        let cmd = bot.think(&v);
        assert_eq!((cmd.forward, cmd.right), (45, 0));
    }

    /// A run from a live frag takes such a drop at the full pace, and the
    /// brake at the lip leaves its keys alone. In the air they are the
    /// landing's still, as in a fight.
    #[test]
    fn a_run_from_a_frag_over_a_drop_is_not_slowed() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.origin = [-16.0, 0.0, 600.0];
        v.view = [0.0; 3];
        v.waypoint = Some([32.0, 0.0, 400.0]);
        (v.run_off, v.down_on) = (true, v.waypoint);
        v.frag_near = Some([-116.0, 0.0, 600.0]);
        let cmd = bot.think(&v);
        assert_eq!((cmd.forward, cmd.right), (127, 0));
        let yaw = cmd.angles[1] as f32 / ANGLE2SHORT;
        let run = vcod_common::pmove::SPEED_RUN;
        let braked = fight::brake_at_drop(yaw, (127, 0), [run, 0.0], run, |_, _| false);
        assert_eq!(braked, None);
    }

    /// Within the glance cap the view turns toward the step at the bot's
    /// turn rate, and the keys still run the body up the path.
    #[test]
    fn a_walker_turns_to_a_step_and_keeps_its_path_keys() {
        let (mut bot, mut v) = walker_hears(30.0, 1);
        let mut looks = Vec::new();
        for _ in 0..8 {
            let cmd = bot.think(&v);
            let (look, way) = look_and_way(&cmd);
            assert!(yaw_diff(way, 90.0).abs() < 1.0, "the path: {way}");
            looks.push(look);
            v.view[1] = look;
        }
        assert!(looks[0] < 90.0 && looks[0] > 60.0, "{looks:?}");
        assert!((looks[7] - 60.0).abs() < 1.0, "on the step: {looks:?}");
        assert!(bot.view_owned, "the hand-back follows");
    }

    /// A step past the glance cap (45 degrees at level 1, 65 at level 3) is
    /// not looked at: the view stays on the path.
    #[test]
    fn a_walker_ignores_a_step_past_its_glance_cap() {
        for (off, level, turns) in [(50.0, 1, false), (40.0, 1, true), (60.0, 3, true)] {
            let (mut bot, v) = walker_hears(off, level);
            let cmd = bot.think(&v);
            assert!(bot.listens());
            assert_eq!(cmd.right != 0, turns, "{off} at level {level}");
        }
    }

    /// On a whole-key game a step look's view stands where whole keys run
    /// the path: exactly 45 off for a step past 22.5 off, on the path for
    /// one nearer, none where the glance cap is under 45 (level 0). Every
    /// key is whole, out, held and back: the forward key alone under 22.5
    /// off, else both, which run the path at 45. The body runs north at
    /// 9.5 units a tick, the step heard 3000 off for 20 ticks.
    #[test]
    fn a_whole_key_step_look_keeps_the_path() {
        for (off, level, most) in [(30.0, 1, 45.0), (10.0, 1, 0.0), (30.0, 0, 0.0)] {
            let (mut bot, mut v) = walker_hears(off, level);
            v.whole_keys = true;
            v.waypoint = Some([0.0, 5000.0, 64.0]);
            let b = (90.0 - off).to_radians();
            let mut offs = Vec::new();
            for tick in 0..200 {
                let o = v.origin;
                v.step =
                    (tick < 20).then(|| [o[0] + 3000.0 * b.cos(), o[1] + 3000.0 * b.sin(), 124.0]);
                let cmd = bot.think(&v);
                let (look, way) = look_and_way(&cmd);
                let o = yaw_diff(look, 90.0);
                let right = if o.abs() < eyes::WHOLE_FORWARD_DEG {
                    0
                } else {
                    127
                };
                let at = format!("{off} level {level} tick {tick}: {o} {offs:?}");
                assert_eq!((cmd.forward, cmd.right.abs()), (127, right), "{at}");
                assert!(yaw_diff(way, 90.0).abs() <= eyes::WHOLE_FORWARD_DEG, "{at}");
                if (o.abs() - 45.0).abs() < 0.01 {
                    assert!(yaw_diff(way, 90.0).abs() < 0.01, "on the path: {way}");
                }
                offs.push(o.abs());
                v.view[1] = look;
                v.origin[1] += 9.5;
            }
            let held = offs.iter().copied().fold(0.0, f32::max);
            assert!((held - most).abs() < 0.01, "{off} level {level}: {offs:?}");
            assert_eq!(offs.last(), Some(&0.0), "back on the path: {offs:?}");
        }
    }

    /// Thinks `ticks` times for a whole-key walker running north at 9.5
    /// units a tick, its view following each cmd: every key is whole and
    /// runs the body within 22.5 of the path, on it exactly where the view
    /// stands a multiple of 45 off. The view's offsets off the path.
    fn whole_key_walk(case: &str, bot: &mut Bot, v: &mut BotView, ticks: u32) -> Vec<f32> {
        (0..ticks)
            .map(|t| {
                let cmd = bot.think(v);
                let (look, way) = look_and_way(&cmd);
                let at = format!("{case} tick {t}: {cmd:?}");
                assert!(
                    [cmd.forward, cmd.right]
                        .iter()
                        .all(|k| [-127, 0, 127].contains(k)),
                    "{at}"
                );
                assert!(yaw_diff(way, 90.0).abs() <= eyes::WHOLE_FORWARD_DEG, "{at}");
                let o = yaw_diff(look, 90.0);
                if (o / 45.0 - (o / 45.0).round()).abs() < 1e-4 {
                    assert!(yaw_diff(way, 90.0).abs() < 0.01, "on the path: {at}");
                }
                v.view[1] = look;
                v.origin[1] += 9.5;
                o
            })
            .collect()
    }

    /// On a whole-key game a view an owner lets go 120 off the path comes
    /// round on whole keys: rekeyed, (127, -4) went out as a full strafe.
    #[test]
    fn a_whole_key_hand_back_keeps_the_path() {
        let mut bot = Bot::new("allies", true, 1);
        let mut v = view();
        v.waypoint = Some([0.0, 5000.0, 64.0]);
        v.speed = vcod_common::pmove::SPEED_RUN;
        v.whole_keys = true;
        v.view[1] = 210.0;
        bot.view_owned = true;
        let offs = whole_key_walk("hand-back", &mut bot, &mut v, 12);
        assert_eq!(offs.last(), Some(&0.0), "back on the path: {offs:?}");
    }

    /// On a whole-key game the recall look's view stands a multiple of 45
    /// off the path, the nearest to the spot (135 off for one behind on the
    /// right), and every key on the way out and there is whole.
    #[test]
    fn a_whole_key_recall_look_keeps_the_path() {
        let mut bot = Bot::new("allies", true, 1);
        bot.recall = Some(Recall {
            at: [300.0, -300.0, 64.0],
            eye: [300.0, -300.0, 64.0],
            ticks: 100,
            seen: true,
            look: None,
        });
        let mut v = view();
        v.waypoint = Some([0.0, 5000.0, 64.0]);
        v.speed = vcod_common::pmove::SPEED_RUN;
        v.whole_keys = true;
        let offs = whole_key_walk("recall", &mut bot, &mut v, 30);
        assert!(offs.iter().any(|o| (o + 135.0).abs() < 0.01), "{offs:?}");
    }

    /// The walk's own views keep the step look off: a jump edge, a run
    /// off, a leap's foot, the rungs, a mantle edge, a push off, an unpin
    /// and a UO sprint leg each think as if no step were heard.
    #[test]
    fn no_step_look_on_the_walks_own_views() {
        type Case = (&'static str, fn(&mut BotView));
        let cases: [Case; 9] = [
            ("jump", |v| v.jump = true),
            ("leap", |v| (v.jump, v.leap) = (true, true)),
            ("run off", |v| v.run_off = true),
            ("stop", |v| {
                (v.stop, v.waypoint) = (true, Some([0.0, 40.0, 64.0]))
            }),
            ("ladder", |v| (v.on_ladder, v.on_ground) = (true, false)),
            ("mantle", |v| v.mantle = true),
            ("push off", |v| v.push_off = Some(270.0)),
            ("unpin", |v| v.unpin = Some(45.0)),
            ("sprint leg", |v| {
                (v.breath, v.sprint_room) = (Some(Breath::Fatigue(1.0)), 2.0 * SPRINT_ROOM)
            }),
        ];
        for (case, set) in cases {
            let (mut heard, mut v) = walker_hears(30.0, 1);
            set(&mut v);
            let mut deaf = Bot::new("allies", true, 1);
            (deaf.steps, deaf.skill) = (true, Skill::level(1));
            let mut quiet = v.clone();
            quiet.step = None;
            for tick in 0..5 {
                assert_eq!(heard.think(&v), deaf.think(&quiet), "{case} tick {tick}");
            }
        }
        let (mut bot, mut v) = walker_hears(30.0, 1);
        v.sprinting = true;
        v.breath = Some(Breath::Fatigue(1.0));
        assert_eq!(bot.think(&v).right, 0, "sprinting");
    }

    /// On narrow footing (`BotView::narrow`) a walker takes no step look:
    /// it thinks as one that heard nothing. Turned keys walked a bot off
    /// mp_ship's crow's nest rail.
    #[test]
    fn no_step_look_on_narrow_footing() {
        let (mut wide, mut v) = walker_hears(30.0, 1);
        assert_ne!(wide.think(&v).right, 0, "wide footing: the look");
        let (mut heard, _) = walker_hears(30.0, 1);
        v.narrow = true;
        let mut deaf = Bot::new("allies", true, 1);
        (deaf.steps, deaf.skill) = (true, Skill::level(1));
        let mut quiet = v.clone();
        quiet.step = None;
        for tick in 0..5 {
            assert_eq!(heard.think(&v), deaf.think(&quiet), "tick {tick}");
        }
    }

    /// The driver feels the footing on the views where each look fires: a
    /// heard step, a seen spot to the side, a guard's careful walk in. The
    /// look tests set `narrow` themselves.
    #[test]
    fn reads_footing_on_each_looks_view() {
        let (bot, v) = walker_hears(30.0, 1);
        assert!(bot.reads_footing(&v), "a heard step");
        let mut bot = Bot::new("allies", true, 1);
        bot.eyes = false;
        bot.recall = Some(Recall {
            at: [300.0, -300.0, 64.0],
            eye: [300.0, -300.0, 64.0],
            ticks: 100,
            seen: true,
            look: None,
        });
        let mut v = view();
        v.waypoint = Some([0.0, 100.0, 64.0]);
        v.speed = vcod_common::pmove::SPEED_RUN;
        assert!(bot.reads_footing(&v), "a seen spot");
        bot.recall = bot.recall.map(|r| Recall { look: Some(0), ..r });
        assert!(!bot.reads_footing(&v), "the recall's look spent");
        let bot = Bot::new("axis", false, 1);
        let mut v = sd_view(ObjRole::Defend);
        v.origin = [-500.0, 0.0, 64.0];
        v.waypoint = Some([-500.0, 400.0, 64.0]);
        v.on_ground = true;
        v.guard_post = Some(GuardPost {
            at: [100.0, 60.0, 64.0],
            crouch: false,
            look: [0.0, 0.0, 64.0],
            careful: Some([0.0, 0.0, 64.0]),
            exact: false,
            patrol: None,
            approach: None,
        });
        assert!(bot.reads_footing(&v), "a careful walk in");
        let (mut bot, v) = escort_walker(1);
        bot.eyes = false;
        assert!(bot.reads_footing(&v), "an escort's watch");
        let mut v = v;
        v.follow = None;
        assert!(!bot.reads_footing(&v), "no leader");
        bot.handing_back = true;
        assert!(bot.reads_footing(&v), "a hand-back");
        let (mut bot, mut v) = preaim_walker(1, PREAIM_SPOT);
        bot.eyes = false;
        assert!(!bot.reads_footing(&v), "a pre-aim spot off its tick");
        v.preaim_clear = Some((PREAIM_SPOT, true));
        assert!(bot.reads_footing(&v), "a pre-aim's tick");
        bot.think(&v);
        v.preaim_clear = None;
        assert!(
            bot.preaim.is_some() && bot.reads_footing(&v),
            "a pre-aim held"
        );
        bot.push_aim = false;
        assert!(bot.reads_footing(&v), "the pre-aim's hand-back");
        bot.view_owned = false;
        assert!(!bot.reads_footing(&v), "the pre-aim off");
    }

    /// No footing is felt where every look refuses: on a mantle edge, nor
    /// for a heard step or the side watch on a sprint leg. A seen spot
    /// still is there: its look refuses only a spot past the leg.
    #[test]
    fn no_footing_read_where_every_look_refuses() {
        let (bot, mut v) = walker_hears(30.0, 1);
        v.mantle = true;
        assert!(!bot.reads_footing(&v), "a mantle edge");
        v.mantle = false;
        (v.breath, v.sprint_room) = (Some(Breath::Fatigue(1.0)), SPRINT_ROOM);
        assert!(!bot.reads_footing(&v), "a heard step on a sprint leg");
        v.step = None;
        let mut eyes = Bot::new("allies", true, 1);
        eyes.eyes = true;
        assert!(!eyes.reads_footing(&v), "the side watch on a sprint leg");
        v.sprint_room = SPRINT_ROOM - 1.0;
        assert!(eyes.reads_footing(&v), "short of a sprint leg");
        let mut bot = Bot::new("allies", true, 1);
        bot.recall = Some(Recall {
            at: [300.0, -300.0, 64.0],
            eye: [300.0, -300.0, 64.0],
            ticks: 100,
            seen: true,
            look: None,
        });
        v.sprint_room = SPRINT_ROOM;
        assert!(bot.reads_footing(&v), "a seen spot on a sprint leg");
    }

    /// On narrow footing a remembered spot to the side turns no view.
    #[test]
    fn no_recall_look_on_narrow_footing() {
        let mut v = view();
        v.waypoint = Some([0.0, 100.0, 64.0]);
        v.speed = vcod_common::pmove::SPEED_RUN;
        let think = |v: &BotView| {
            let mut bot = Bot::new("allies", true, 1);
            bot.recall = Some(Recall {
                at: [300.0, -300.0, 64.0],
                eye: [300.0, -300.0, 64.0],
                ticks: 100,
                seen: true,
                look: None,
            });
            bot.think(v)
        };
        assert_ne!(think(&v).right, 0, "wide footing: turned to the spot");
        v.narrow = true;
        assert_eq!(think(&v).right, 0, "narrow footing keeps the view");
    }

    /// Walks `bot` north at 9.5 units a tick, its view following each cmd
    /// and `set` run before each think (1-based tick), until a look turns
    /// the view off the path on wide ground by more than the walk turns in
    /// a tick. Then the footing turns narrow and the next think's view
    /// takes the path at once, the forward key alone: a hand-back on
    /// rekeyed keys drifts the body off a beam.
    fn narrow_ends_the_look(
        case: &str,
        bot: &mut Bot,
        v: &mut BotView,
        set: fn(u32, &Bot, &mut BotView),
    ) {
        let most = bot.skill.walk_turn_deg + 1.0;
        let turned = (1..=40).any(|t| {
            set(t, bot, v);
            let cmd = bot.think(v);
            v.view[1] = cmd.angles[1] as f32 / ANGLE2SHORT;
            v.origin[1] += 9.5;
            yaw_diff(v.view[1], 90.0).abs() > most
        });
        assert!(turned, "{case}: the look turns the view on wide ground");
        v.narrow = true;
        let cmd = bot.think(v);
        let (look, _) = look_and_way(&cmd);
        assert!(cmd.forward > 0 && cmd.right == 0, "{case}: {cmd:?}");
        assert!(yaw_diff(look, 90.0).abs() < 0.01, "{case}: {look}");
    }

    /// Every walker look started on wide ground ends at once where the
    /// footing turns narrow, and its view comes back on the path's keys.
    #[test]
    fn narrow_footing_ends_a_look_under_way() {
        let (mut bot, mut v) = walker_hears(40.0, 1);
        narrow_ends_the_look("step", &mut bot, &mut v, |_, _, _| {});
        let mut bot = Bot::new("allies", true, 1);
        bot.recall = Some(Recall {
            at: [300.0, -300.0, 64.0],
            eye: [300.0, -300.0, 64.0],
            ticks: 100,
            seen: true,
            look: None,
        });
        let mut v = view();
        v.waypoint = Some([0.0, 2000.0, 64.0]);
        v.speed = vcod_common::pmove::SPEED_RUN;
        narrow_ends_the_look("recall", &mut bot, &mut v, |_, _, _| {});
        let (mut bot, mut v) = side_walker(1);
        narrow_ends_the_look("side watch", &mut bot, &mut v, |t, _, v| {
            v.sides = t.is_multiple_of(eyes::SIDE_EVERY).then(|| left_opens(t));
        });
        let (mut bot, mut v) = escort_walker(1);
        narrow_ends_the_look("escort", &mut bot, &mut v, |_, _, _| {});
        let (mut bot, mut v) = preaim_walker(1, PREAIM_SPOT);
        narrow_ends_the_look("pre-aim", &mut bot, &mut v, |_, b, v| {
            v.preaim_clear = b.reads_preaim(v, PREAIM_SLOT).map(|s| (s, true));
        });
        let mut bot = Bot::new("axis", false, 1);
        let mut v = sd_view(ObjRole::Defend);
        v.origin = [-500.0, 0.0, 64.0];
        v.view = [0.0, 90.0, 0.0];
        v.waypoint = Some([-500.0, 2000.0, 64.0]);
        v.on_ground = true;
        v.move_scale = 1.0;
        v.guard_post = Some(GuardPost {
            at: [100.0, 60.0, 64.0],
            crouch: false,
            look: [0.0, 0.0, 64.0],
            careful: Some([0.0, 0.0, 64.0]),
            exact: false,
            patrol: None,
            approach: None,
        });
        narrow_ends_the_look("careful", &mut bot, &mut v, |_, _, _| {});
    }

    /// A guard dead, in a seat or on the rungs keeps no watch, and one that
    /// dies drops the watch it held.
    #[test]
    fn a_dead_or_seated_guard_does_not_glance() {
        let at = [-150.0, 60.0, 64.0];
        for case in ["dead", "seated", "ladder"] {
            let mut bot = Bot::new("axis", true, 7);
            let mut v = sd_view(ObjRole::Defend);
            v.origin = at;
            v.guard_post = Some(patrol_post(at, false, None));
            for _ in 0..50 {
                bot.think(&v);
            }
            assert!(bot.watch.is_some(), "{case}: watching first");
            match case {
                "dead" => v.dead = true,
                "seated" => {
                    v.seat = Some(SeatView {
                        seat: 2,
                        tank: false,
                        origin: at,
                        yaw: 0.0,
                        speed: 0.0,
                        gun_yaw: Some(0.0),
                        driven: false,
                        boarding: false,
                        gun_speed: 0.0,
                        crowd: Crowd::default(),
                        room_behind: false,
                        contact_ms: 0,
                        level_ms: 0,
                        sight: None,
                        shell_on: true,
                        loaded: true,
                        traverse: true,
                        capturing: false,
                        short: false,
                        off: false,
                    });
                    bot.watch = None;
                }
                _ => {
                    (v.on_ladder, v.on_ground) = (true, false);
                    bot.watch = None;
                }
            }
            for tick in 0..200 {
                bot.think(&v);
                assert!(bot.watch.is_none(), "{case}: tick {tick}");
            }
        }
    }

    /// A patrol's hop on to its next post is walked at half keys and never
    /// read as stuck, nor is the hold on the post; off patrol the same hop
    /// runs.
    #[test]
    fn a_patrolling_guard_walks_its_hop_and_is_not_stuck() {
        let (from, to) = ([-150.0, -100.0, 64.0], [-150.0, 60.0, 64.0]);
        for walk in [true, false] {
            let mut bot = Bot::new("axis", true, 7);
            let mut v = sd_view(ObjRole::Defend);
            v.origin = from;
            v.guard_post = Some(patrol_post(to, walk, None));
            v.waypoint = Some(to);
            let mut keys = Vec::new();
            for tick in 0..300 {
                let cmd = bot.think(&v);
                assert_eq!(bot.unstick_ticks, 0, "walk {walk} tick {tick}");
                if cmd.forward != 0 || cmd.right != 0 {
                    keys.push(cmd.forward.max(cmd.right));
                    // Walk pace, or the graph's run.
                    let step = if walk { 4.75 } else { 9.5 };
                    let d = glam::Vec2::new(to[0] - v.origin[0], to[1] - v.origin[1]);
                    let m = d.normalize_or_zero() * d.length().min(step);
                    v.origin = [v.origin[0] + m.x, v.origin[1] + m.y, 64.0];
                }
            }
            assert!(
                Bot::on_post(&v, &v.guard_post.unwrap()),
                "walk {walk}: arrived"
            );
            let most = keys.iter().copied().max().unwrap_or(0);
            assert_eq!(most, if walk { 63 } else { 127 }, "walk {walk}: {keys:?}");
        }
    }

    /// A body held still by pmove's climb (`BotView::climbing`) gets no
    /// spell: one fired mid-climb dropped the plan, and the plan from there
    /// walked the bot back off mp_crash's ledge.
    #[test]
    fn a_body_mid_climb_is_not_stuck() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.waypoint = Some([0.0, 300.0, 64.0]);
        v.climbing = true;
        for tick in 0..40 {
            bot.think(&v);
            assert_eq!(bot.unstick_ticks, 0, "tick {tick}");
        }
        v.climbing = false;
        assert!((0..30).any(|_| {
            bot.think(&v);
            bot.unstick_ticks > 0
        }));
    }

    /// A climb bobbing under a ladder's top, on and off the rungs right
    /// under its waypoint, is not stuck: no spell.
    #[test]
    fn a_climb_bobbing_under_the_top_is_not_stuck() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.waypoint = Some([4.0, 0.0, 84.0]);
        v.on_ground = false;
        for tick in 0..40 {
            v.on_ladder = tick % 6 < 3;
            bot.think(&v);
            assert_eq!(bot.unstick_ticks, 0, "tick {tick}");
        }
        // Far under it, pinned under a spar, it is.
        v.waypoint = Some([4.0, 0.0, 164.0]);
        assert!((0..40).any(|tick| {
            v.on_ladder = tick % 6 < 3;
            bot.think(&v);
            bot.unstick_ticks > 0
        }));
    }

    /// Stuck spell after spell in one spot with only drops open (mp_ship's
    /// rim at (4223, 345, 276), under a ramp), a bot is cornered and takes
    /// a drop out.
    #[test]
    fn a_cornered_bot_takes_a_drop_out() {
        let mut dropped = 0;
        for seed in 1..20 {
            let mut bot = Bot::new("allies", false, seed);
            let mut v = view();
            v.waypoint = Some([0.0, 100.0, 64.0]);
            // +y (octant 2) is the wall it is pinned against.
            v.drop_ahead = [Some(100.0); 8];
            v.drop_ahead[2] = None;
            let mut spells = Vec::new();
            for _ in 0..200 {
                bot.think(&v);
                // A spell starts at UNSTICK_TICKS and its first tick spends one.
                if bot.unstick_ticks == UNSTICK_TICKS - 1 {
                    spells.push(octant(bot.heading));
                }
            }
            let first = CORNERED as usize;
            assert!(spells.len() > first, "seed {seed}: {spells:?}");
            assert!(
                spells[..first].iter().all(|o| *o == 2),
                "seed {seed}: {spells:?}"
            );
            dropped += usize::from(spells[first..].iter().any(|o| *o != 2));
        }
        assert!(dropped > 10, "only {dropped} of 19 seeds took a drop out");
        // A drop that hurts stays off even cornered.
        for seed in 1..20 {
            let mut bot = Bot::new("allies", false, seed);
            let mut v = view();
            v.waypoint = Some([0.0, 100.0, 64.0]);
            v.drop_ahead = [Some(f32::INFINITY); 8];
            v.drop_ahead[2] = None;
            for _ in 0..200 {
                bot.think(&v);
                if bot.unstick_ticks == UNSTICK_TICKS - 1 {
                    assert_eq!(octant(bot.heading), 2, "seed {seed}: off a deep drop");
                }
            }
        }
    }

    /// mp_ship's hold ladder head, seed 149: walls north and east, the
    /// shaft south. A heading into a wall reads as no drop, and the bot
    /// stood pinned on one spell after spell; the open one west comes
    /// first.
    #[test]
    fn a_stuck_bot_takes_a_heading_into_a_wall_last() {
        for seed in 1..20 {
            let mut bot = Bot::new("allies", false, seed);
            let mut v = view();
            v.wall_ahead = [true, true, true, true, false, false, false, true];
            v.drop_ahead = [
                None,
                None,
                None,
                None,
                None,
                Some(500.0),
                Some(500.0),
                Some(500.0),
            ];
            bot.pick_heading(&v);
            assert_eq!(octant(bot.heading), 4, "seed {seed}: {}", bot.heading);
            // Walled in but for drops: a wall it is.
            v.wall_ahead[4] = true;
            bot.pick_heading(&v);
            assert!(octant(bot.heading) < 5, "seed {seed}: {}", bot.heading);
        }
    }

    /// On a beam along x, deep drops either side, every heading's
    /// neighbours drop: the heading taken runs along the beam's own line,
    /// not up to 22 degrees off it (mp_ship's crow's nest spar).
    #[test]
    fn a_heading_on_a_beam_keeps_to_its_line() {
        for seed in 1..40 {
            let mut bot = Bot::new("allies", false, seed);
            let mut v = view();
            v.drop_ahead = [
                None,
                Some(500.0),
                Some(500.0),
                Some(500.0),
                None,
                Some(500.0),
                Some(500.0),
                Some(500.0),
            ];
            bot.pick_heading(&v);
            assert!(
                bot.heading == 0.0 || bot.heading == 180.0,
                "seed {seed}: {}",
                bot.heading
            );
        }
    }

    /// A push-off jumps facing the rungs, then brakes facing the same way
    /// until the body lands (`nav::push_off`).
    #[test]
    fn a_push_off_jumps_then_brakes_until_it_lands() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.on_ladder = true;
        v.on_ground = false;
        v.ladder_normal = [0.0, -1.0, 0.0];
        v.origin = [2146.5, -214.1, 103.0];
        v.waypoint = Some([2144.7, -229.9, 104.1]);
        v.push_off = Some(90.0);
        let out = cmd_angles(&v, [0.0, 90.0]);
        let cmd = bot.think(&v);
        assert_eq!((cmd.up, cmd.forward, cmd.angles), (127, 0, out));
        v.on_ladder = false;
        v.push_off = None;
        v.origin = [2146.5, -230.0, 120.0];
        for _ in 0..5 {
            let cmd = bot.think(&v);
            assert_eq!((cmd.up, cmd.forward, cmd.angles), (0, 127, out));
        }
        // Landed facing the waypoint, it runs on.
        v.on_ground = true;
        v.view[1] = (-229.9f32 + 230.0).atan2(2144.7 - 2146.5).to_degrees();
        assert_eq!(bot.think(&v).forward, 127);
    }

    /// An unpinning heading is held for its ticks, then the bot heads at
    /// the waypoint again.
    #[test]
    fn an_unpinning_heading_is_held_for_its_ticks() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.waypoint = Some([0.0, 100.0, 64.0]);
        let toward = bot.think(&v).angles;
        v.unpin = Some(180.0);
        let aside = cmd_angles(&v, [0.0, 180.0]);
        assert_eq!(bot.think(&v).angles, aside);
        v.unpin = None;
        for _ in 1..crate::nav::UNPIN_TICKS {
            assert_eq!(bot.think(&v).angles, aside);
        }
        assert_eq!(bot.think(&v).angles, toward);
    }

    /// Held still off the ground (mp_hurtgen's crease at (437, 2824, -97))
    /// for [`WEDGE_TICKS`], the bot asks for a `kill`; on the ground, on
    /// the rungs or moving, never.
    #[test]
    fn a_body_held_in_the_air_asks_for_a_kill() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.waypoint = Some([0.0, 100.0, 64.0]);
        let ticks = |bot: &mut Bot, v: &BotView| {
            (1..=2 * WEDGE_TICKS).find(|_| {
                bot.think(v);
                bot.take_kill() == Some(Respawn::Stuck)
            })
        };
        assert_eq!(ticks(&mut bot, &v), None, "on the ground");
        v.on_ground = false;
        v.on_ladder = true;
        assert_eq!(ticks(&mut bot, &v), None, "on the rungs");
        v.on_ladder = false;
        assert_eq!(ticks(&mut bot, &v), Some(WEDGE_TICKS));
        assert!(bot.take_kill().is_none(), "asked once");
        for _ in 0..2 * WEDGE_TICKS {
            v.origin[2] -= 2.0;
            bot.think(&v);
            assert!(bot.take_kill().is_none(), "falling");
        }
        // A round's one life is worth more than the crease costs.
        v.one_life = true;
        assert_eq!(ticks(&mut bot, &v), None, "one life a round");
    }

    /// On a mounted gun pmove holds the body off the ground at rest
    /// (`EF_TURRET`): a CoD2 gunner on mp_burgundy's window gun at (350,
    /// 2285, 184) asked for a `kill` there while it fired.
    #[test]
    fn a_gunner_at_rest_on_its_gun_asks_for_no_kill() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        (v.on_ground, v.velocity, v.mounted) = (false, [0.0; 3], true);
        for _ in 0..2 * WEDGE_TICKS {
            bot.think(&v);
            assert!(bot.take_kill().is_none(), "on the gun");
            assert!(!bot.held(), "no split cmds on the gun");
        }
    }

    /// A body at rest in the air sends its tick split from its
    /// [`HELD_SPLIT_TICKS`]th tick there, the climber's cmds that free it
    /// from mp_rocket's crease; sliding, or on
    /// the ground, one cmd.
    #[test]
    fn a_body_held_in_the_air_splits_its_cmds() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.waypoint = Some([0.0, 100.0, 64.0]);
        let held_after = |bot: &mut Bot, v: &BotView| {
            (1..=2 * HELD_SPLIT_TICKS).find(|_| {
                bot.think(v);
                bot.held()
            })
        };
        assert_eq!(held_after(&mut bot, &v), None, "on the ground");
        v.on_ground = false;
        v.velocity = [0.0, -3.0, -1.0];
        assert_eq!(held_after(&mut bot, &v), None, "sliding");
        v.velocity = [0.0; 3];
        assert_eq!(held_after(&mut bot, &v), Some(HELD_SPLIT_TICKS));
        v.on_ground = true;
        bot.think(&v);
        assert!(!bot.held(), "landed");
    }

    /// Held at rest in the air, a body jumps into a climb pmove offers
    /// (mp_citystreets' curb pin); with none
    /// offered, or before it counts as held, no jump.
    #[test]
    fn a_body_held_in_the_air_jumps_into_an_offered_climb() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.waypoint = Some([0.0, 100.0, 64.0]);
        v.on_ground = false;
        v.velocity = [0.0; 3];
        let jumps =
            |bot: &mut Bot, v: &BotView| (1..=2 * HELD_SPLIT_TICKS).find(|_| bot.think(v).up > 0);
        assert_eq!(jumps(&mut bot, &v), None, "no climb offered");
        let mut bot = Bot::new("allies", false, 1);
        v.climb_offered = true;
        assert_eq!(jumps(&mut bot, &v), Some(HELD_SPLIT_TICKS));
    }

    /// mp_ship, seed 577: a bot slid off the bow roof into the gutter at
    /// (1955, 281, 312), whose nodes lead nowhere: north is a fall of 376,
    /// south the roof's slope it slides back down. The wander keeps off
    /// the fall for good, so the bot asks for a kill, as in a crease.
    #[test]
    fn a_body_stranded_off_the_graph_asks_for_a_kill() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.stranded = true;
        let ticks = |bot: &mut Bot, v: &BotView| {
            (1..=2 * STRAND_TICKS).find(|_| {
                bot.think(v);
                bot.take_kill() == Some(Respawn::Stuck)
            })
        };
        assert_eq!(ticks(&mut bot, &v), Some(STRAND_TICKS));
        v.one_life = true;
        assert_eq!(ticks(&mut bot, &v), None, "one life a round");
        v.one_life = false;
        v.stranded = false;
        assert_eq!(ticks(&mut bot, &v), None, "on the graph");
    }

    /// CoD4 mp_bloc's ladder at (-2812, -4766) has its ends to itself: a
    /// bot off the graph paced it, climbing and running off the head. On
    /// the rungs and in the air the pit test reads no node; the count holds
    /// there and the bot asks for its kill.
    #[test]
    fn a_strand_holds_its_count_up_the_rungs() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        let kill = |bot: &mut Bot, v: &BotView| {
            bot.think(v);
            bot.take_kill() == Some(Respawn::Stuck)
        };
        let mut asked = None;
        for t in 1..=2 * STRAND_TICKS {
            let climbing = t % 60 >= 30;
            (v.stranded, v.on_ladder, v.on_ground) = (!climbing, climbing, !climbing);
            if kill(&mut bot, &v) {
                asked = Some(t);
                break;
            }
        }
        assert!(asked.is_some_and(|t| t <= 2 * STRAND_TICKS), "never asked");
        (v.stranded, v.on_ladder, v.on_ground) = (true, false, true);
        (1..STRAND_TICKS).for_each(|_| assert!(!kill(&mut bot, &v)));
        v.stranded = false;
        assert!(!kill(&mut bot, &v), "on the graph");
        v.stranded = true;
        assert!(!kill(&mut bot, &v), "counted afresh");
    }

    /// Pinned through a spell, the bot picks a new heading but the spell
    /// still ends on time and the waypoint gets its turn. Chained spells
    /// held one on mp_ship's hold ladder head for the rest of the run
    /// while its waypoint lay a walk away.
    #[test]
    fn a_pinned_spell_hands_back_to_the_waypoint() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.waypoint = Some([0.0, 100.0, 64.0]);
        let toward = bot.think(&v).angles[1];
        let start = (0..25).find(|_| {
            bot.think(&v);
            bot.unsticking()
        });
        assert!(start.is_some(), "never unstuck");
        let back = (0..UNSTICK_TICKS + 1).any(|_| bot.think(&v).angles[1] == toward);
        assert!(back, "spell after spell, never the waypoint");
    }

    /// mp_ship's ladder at x 3792: a climb pinned under another bot takes
    /// a spell down the rungs, then climbs back. A stall window that
    /// straddles the turn reads the way down and the way back up as
    /// standing still, and spell followed spell down the ladder.
    #[test]
    fn a_spell_end_starts_the_stall_window_afresh() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.on_ladder = true;
        v.on_ground = false;
        v.ladder_normal = [-1.0, 0.0, 0.0];
        v.waypoint = Some([3783.0, 64.0, 623.0]);
        v.origin = [3808.0, 67.0, 511.0];
        let start = (0..25).find(|_| {
            bot.think(&v);
            bot.unsticking()
        });
        assert!(start.is_some(), "never unstuck");
        // Down the rungs for the spell at the climb's rate, then back up.
        while bot.unsticking() {
            v.origin[2] -= 2.67;
            bot.think(&v);
        }
        for tick in 0..UNSTICK_TICKS {
            v.origin[2] += 2.67;
            bot.think(&v);
            assert!(!bot.unsticking(), "a new spell {tick} ticks after the last");
        }
    }

    /// Behind a teammate just ahead (`BotView::mate_ahead`) a bot on its
    /// way eases its keys to half; not with an enemy in sight, a bomb down
    /// or `Bot::squad` off.
    #[test]
    fn a_bot_walks_behind_a_teammate_just_ahead() {
        let forward = |ahead: bool, enemy: bool, bomb: bool, on: bool| {
            let mut bot = Bot::new("allies", false, 1);
            bot.squad = on;
            let mut v = sd_view(ObjRole::Attack);
            v.origin = [1000.0, 0.0, 64.0];
            v.view = [0.0, 90.0, 0.0];
            v.waypoint = Some([1000.0, 400.0, 64.0]);
            v.on_ground = true;
            v.move_scale = 1.0;
            v.mate_ahead = ahead;
            if bomb && let Some(sd) = v.sd.as_mut() {
                sd.bomb = Some(BombView {
                    origin: [0.0; 3],
                    aim: [0.0; 3],
                });
            }
            if enemy {
                v.enemy = Some(EnemyView {
                    slot: 3,
                    origin: [3000.0, 3000.0, 64.0],
                    eye: [3000.0, 3000.0, 64.0],
                    velocity: [0.0; 3],
                    slow: 0,
                    beside: 0,
                });
            }
            bot.think(&v).forward
        };
        assert_eq!(forward(false, false, false, true), 127);
        assert_eq!(forward(true, false, false, true), 63);
        assert_eq!(forward(true, false, false, false), 127);
        assert_eq!(forward(true, false, true, true), 127);
        assert_eq!(
            forward(false, true, false, true),
            forward(true, true, false, true)
        );
    }

    /// Keys turned under a new view run the same way at the same speed:
    /// the larger keeps the larger given.
    #[test]
    fn rekeyed_keys_keep_their_speed() {
        assert_eq!(rekey(127, 0, 0.0, 45.0), (127, 127));
        assert_eq!(rekey(127, 0, 0.0, -30.0), (127, -73));
        assert_eq!(rekey(64, 0, 10.0, 100.0), (0, 64));
        assert_eq!(rekey(0, 0, 0.0, 45.0), (0, 0));
    }

    /// A live frag near, anyone's: the goal is away from it and the keys
    /// run that way, the view still on the fight.
    #[test]
    fn a_bot_runs_from_a_live_frag() {
        let (mut bot, mut v) = engaged(3);
        v.frag_near = Some([60.0, 0.0, 0.0]);
        assert!(matches!(bot.goal(&v), Goal::Clear(_)));
        let cmd = bot.think(&v);
        // The enemy is down +x, the frag too: the run is backwards.
        assert!(cmd.forward < -100, "{}", cmd.forward);
        let yaw = cmd.angles[1] as f32 / ANGLE2SHORT;
        assert!(yaw.abs() < 20.0, "the view stays on the enemy: {yaw}");
    }

    /// With a way out of the frag's reach the run keeps to it, round a
    /// corner and off the sights. A throw under way keeps its own buttons.
    #[test]
    fn a_run_from_a_frag_keeps_to_the_way_out() {
        for throwing in [false, true] {
            let (mut bot, mut v) = engaged(3);
            v.frag_near = Some([60.0, 0.0, 0.0]);
            // The way out is north (+y), across the line from the frag.
            v.waypoint = Some([0.0, 200.0, v.origin[2]]);
            if throwing {
                // The frag up, its fuse started by the sight button (UO).
                v.weapon = v.grenade.unwrap();
                bot.stage = Stage::Cook { left: 5, spoon: 9 };
                assert_eq!(bot.goal(&v), Goal::Clear([60.0, 0.0, 0.0]));
            }
            let cmd = bot.think(&v);
            let yaw = (cmd.angles[1] as f32 / ANGLE2SHORT).to_radians();
            let (f, r) = (f32::from(cmd.forward), f32::from(cmd.right));
            let run = [f * yaw.cos() + r * yaw.sin(), f * yaw.sin() - r * yaw.cos()];
            assert!(
                run[1] > 100.0 && run[0].abs() < 20.0,
                "throwing {throwing}: runs along {run:?}"
            );
            assert_eq!(cmd.buttons & msg::BUTTON_ADS != 0, throwing);
        }
    }

    /// Another's frag stays in view as the bot runs from it: turned along the
    /// way out, the view lost it, and the bot walked back into the blast. Its
    /// own it knows of. A mantle wants the view on it, and a jump the pace
    /// forward: on back keys a bot on mp_toujane fell short of one twice.
    #[test]
    fn a_run_keeps_its_view_on_anothers_frag() {
        for (known, mantle, jump, holds) in [
            (false, false, false, true),
            (true, false, false, false),
            (false, true, false, false),
            (false, false, true, false),
        ] {
            let mut bot = Bot::new("allies", false, 1);
            let mut v = view();
            let at = glam::Vec3::from(v.origin) + glam::Vec3::X * 150.0;
            v.frag_near = Some(at.into());
            v.frags = vec![LiveFrag {
                at,
                blast: 256.0,
                known,
            }];
            v.waypoint = Some([v.origin[0] - 300.0, v.origin[1] + 20.0, v.origin[2]]);
            (v.on_ground, v.move_scale) = (true, 1.0);
            (v.mantle, v.jump) = (mantle, jump);
            let cmd = bot.think(&v);
            let yaw = (cmd.angles[1] + v.delta_angles[1]) as f32 / ANGLE2SHORT;
            let held = yaw_diff(yaw, v.view[1]).abs() < 1.0;
            assert_eq!(
                held, holds,
                "known {known} mantle {mantle} jump {jump}: yaw {yaw}"
            );
            let (f, r) = (f32::from(cmd.forward), f32::from(cmd.right));
            let yaw = yaw.to_radians();
            assert!(f * yaw.cos() + r * yaw.sin() < -100.0, "{f} {r} at {yaw}");
        }
    }

    /// CoD4 sends whole keys: the ones that run nearest the way out, at most
    /// 22.5 degrees off it. Rekeyed, a view 5 degrees off the run sent it 40
    /// off.
    #[test]
    fn a_run_from_a_frag_keeps_its_way_on_whole_keys() {
        for off in [-60.0, -5.0, 0.0, 5.0, 30.0, 100.0] {
            let mut bot = Bot::new("allies", false, 1);
            let mut v = view();
            let o = glam::Vec3::from(v.origin);
            // The way out is west, the frag east, the view near either.
            v.view = [0.0, off, 0.0];
            let at = o + glam::Vec3::X * 150.0;
            v.frag_near = Some(at.into());
            v.frags = vec![LiveFrag {
                at,
                blast: 256.0,
                known: false,
            }];
            v.waypoint = Some((o - glam::Vec3::X * 300.0).into());
            (v.on_ground, v.move_scale, v.whole_keys) = (true, 1.0, true);
            let mut cmd = bot.think(&v);
            cmd.forward = cmd.forward.signum() * 127;
            cmd.right = cmd.right.signum() * 127;
            let (look, way) = look_and_way(&cmd);
            assert!(yaw_diff(look, off).abs() < 1.0, "the view holds: {look}");
            let err = yaw_diff(way, 180.0).abs();
            assert!(err <= 22.6, "view {off}: {err} off the way");
        }
    }

    /// Nor does it ease behind a teammate just ahead.
    #[test]
    fn a_run_from_a_frag_is_not_eased() {
        let forward = |frag: Option<[f32; 3]>| {
            let mut bot = Bot::new("allies", false, 1);
            let mut v = sd_view(ObjRole::Attack);
            v.origin = [1000.0, 0.0, 64.0];
            v.view = [0.0, 90.0, 0.0];
            v.waypoint = Some([1000.0, 400.0, 64.0]);
            (v.on_ground, v.mate_ahead, v.move_scale) = (true, true, 1.0);
            v.frag_near = frag;
            bot.think(&v).forward
        };
        let (eased, run) = (forward(None), forward(Some([1000.0, -100.0, 64.0])));
        assert!(run >= 2 * eased, "{run} from a frag, {eased} on its way");
    }

    /// Outside every blast with no way out but through one the bot stands:
    /// run straight from the nearest frag it went on into the next one's.
    /// Inside a blast it runs whether there is a way or not. The cover spot
    /// it held is let go as it runs along one.
    #[test]
    fn a_bot_outside_every_blast_stands_with_no_way_out() {
        use crate::bots::cover::{Peek, Spot};
        for (x, stands) in [(300.0, true), (200.0, false)] {
            let (mut bot, mut v) = engaged(3);
            let at = glam::Vec3::new(x, 0.0, 64.0);
            v.frag_near = Some(at.into());
            v.frags = vec![LiveFrag {
                at,
                blast: 256.0,
                known: false,
            }];
            for _ in 0..2 * STALL_TICKS {
                let cmd = bot.think(&v);
                let keys = cmd.forward.abs().max(cmd.right.abs());
                assert_eq!(keys == 0, stands, "{x} off: {keys}");
                assert!(!stands || !bot.unsticking());
            }
        }
        // Stuck on its way out, it takes no spell's heading either: one ran
        // it 130 units back into the blast (mp_toujane, seed 139).
        for seed in 1..9 {
            let (mut bot, mut v) = engaged(seed);
            let at = glam::Vec3::new(300.0, 0.0, 64.0);
            v.frag_near = Some(at.into());
            v.frags = vec![LiveFrag {
                at,
                blast: 256.0,
                known: false,
            }];
            v.waypoint = Some([-200.0, 0.0, 64.0]);
            for tick in 0..4 * STALL_TICKS {
                let cmd = bot.think(&v);
                let yaw = f32::to_radians((cmd.angles[1] + v.delta_angles[1]) as f32 / ANGLE2SHORT);
                let east = f32::from(cmd.forward) * yaw.cos() + f32::from(cmd.right) * yaw.sin();
                assert!(east < 1.0, "seed {seed} tick {tick}: {east} at the frag");
            }
        }
        let (mut bot, mut v) = engaged(1);
        v.enemy.as_mut().unwrap().origin = [600.0, 0.0, 124.0];
        v.cover = Some(Spot::new(v.origin, Peek::Stand));
        bot.think(&v);
        assert!(bot.holds_cover());
        v.frag_near = Some([60.0, 0.0, 64.0]);
        v.waypoint = Some([0.0, 200.0, 64.0]);
        bot.think(&v);
        assert!(!bot.holds_cover());
    }

    /// mp_cassino, seed 1: a frag thrown away from a close enemy came back
    /// off the wall and rolled to the thrower, who stood through the switch
    /// back to its rifle and took the blast. The keys run from it there too.
    #[test]
    fn a_bot_switching_back_from_a_throw_runs_from_a_live_frag() {
        let (mut bot, mut v) = engaged(3);
        v.frag_near = Some([60.0, 0.0, 0.0]);
        bot.stage = Stage::BackToRifle { weapon: 10 };
        let cmd = bot.think(&v);
        assert!(cmd.forward < -100, "{}", cmd.forward);
    }

    /// A walker heading north (yaw 90) at a run, its view on the path,
    /// eyes on at `level`, its side rays 60 off the path.
    fn side_walker(level: u8) -> (Bot, BotView) {
        let mut bot = Bot::new("allies", true, 1);
        bot.skill = Skill::level(level);
        bot.eyes = true;
        let mut v = view();
        v.waypoint = Some([0.0, 2000.0, 64.0]);
        v.speed = vcod_common::pmove::SPEED_RUN;
        v.side_deg = 60.0;
        (bot, v)
    }

    /// `ticks` thinks of a walker running north at 9.5 units a tick (190
    /// units/s), its view following each cmd; every `eyes::SIDE_EVERY`
    /// ticks a probe reads `sides` of the tick (the bot's clock).
    fn watch_walk(
        bot: &mut Bot,
        v: &mut BotView,
        ticks: u32,
        sides: impl Fn(u32) -> [f32; 2],
    ) -> Vec<UserCmd> {
        (1..=ticks)
            .map(|t| {
                v.sides = t.is_multiple_of(eyes::SIDE_EVERY).then(|| sides(t));
                let cmd = bot.think(v);
                v.view[1] = cmd.angles[1] as f32 / ANGLE2SHORT;
                v.origin[1] += 9.5;
                cmd
            })
            .collect()
    }

    /// The left side opens at tick 10, from 100 to the ray's end.
    fn left_opens(t: u32) -> [f32; 2] {
        if t < 10 {
            [100.0, 100.0]
        } else {
            [600.0, 100.0]
        }
    }

    /// The view's offsets off the path (north) over `cmds`, left positive.
    fn offsets(cmds: &[UserCmd]) -> Vec<f32> {
        cmds.iter()
            .map(|c| yaw_diff(look_and_way(c).0, 90.0))
            .collect()
    }

    /// A ray 75 off the path opens to 600: the point lies 75 off, past
    /// both caps, and the view stops at 35 degrees at level 0 and 65 at
    /// level 3.
    #[test]
    fn the_watch_stays_within_the_glance_cap() {
        for (level, cap) in [(0, 35.0), (3, 65.0)] {
            let (mut bot, mut v) = side_walker(level);
            v.side_deg = 75.0;
            let offs = offsets(&watch_walk(&mut bot, &mut v, 20, left_opens));
            let most = offs.iter().copied().fold(0.0, f32::max);
            assert!((most - cap).abs() < 0.01, "level {level}: {offs:?}");
            assert!(offs[..9].iter().all(|o| *o == 0.0), "{offs:?}");
        }
    }

    /// The watch's end hands the view back at `walk_turn_deg` a tick, the
    /// keys on the path all along.
    #[test]
    fn the_return_is_rate_limited() {
        let (mut bot, mut v) = side_walker(1);
        let cmds = watch_walk(&mut bot, &mut v, 40, left_opens);
        let offs = offsets(&cmds);
        let cap = eyes::glance_cap(bot.skill.fov_deg);
        let most = bot.skill.walk_turn_deg;
        let last = offs.iter().rposition(|o| (o - cap).abs() < 0.01).unwrap();
        let back = offs[last..].iter().position(|o| *o == 0.0).unwrap();
        assert_eq!(back as f32, (cap / most).ceil(), "{offs:?}");
        for w in offs[last..].windows(2) {
            assert!(w[0] - w[1] <= most + 0.01 && w[1] <= w[0], "{offs:?}");
        }
        for c in &cmds {
            assert!(yaw_diff(look_and_way(c).1, 90.0).abs() < 1.0, "{offs:?}");
        }
    }

    /// The keys run the path under a watch. On a whole-key game the view
    /// stands exactly 45 off, and the keys are the forward key alone under
    /// 22.5 off, else both at full; a level 0 bot there (cap 35) does not
    /// watch.
    #[test]
    fn the_keys_keep_the_path_while_watching() {
        let (mut bot, mut v) = side_walker(1);
        let cmds = watch_walk(&mut bot, &mut v, 30, left_opens);
        assert!(offsets(&cmds).iter().any(|o| *o > 40.0));
        for c in &cmds {
            let (_, way) = look_and_way(c);
            assert!(yaw_diff(way, 90.0).abs() < 1.0, "{way}");
            assert_eq!(c.forward.unsigned_abs().max(c.right.unsigned_abs()), 127);
        }
        let (mut bot, mut v) = side_walker(1);
        v.whole_keys = true;
        let cmds = watch_walk(&mut bot, &mut v, 30, left_opens);
        let offs = offsets(&cmds);
        assert!(offs.iter().any(|o| (o - 45.0).abs() < 0.01), "{offs:?}");
        assert!(offs.iter().all(|o| *o <= 45.01), "{offs:?}");
        for (c, o) in cmds.iter().zip(&offs) {
            if o.abs() < eyes::WHOLE_FORWARD_DEG {
                assert_eq!((c.forward, c.right), (127, 0), "{o}");
            } else {
                assert_eq!((c.forward, c.right), (127, 127), "{o}");
            }
            if (o - 45.0).abs() < 0.01 {
                assert!(
                    yaw_diff(look_and_way(c).1, 90.0).abs() < 0.01,
                    "on the path"
                );
            }
        }
        let (mut bot, mut v) = side_walker(0);
        v.whole_keys = true;
        let cmds = watch_walk(&mut bot, &mut v, 30, left_opens);
        assert!(offsets(&cmds).iter().all(|o| *o == 0.0));
    }

    /// The first watch tick of a walker from [`side_walker`] whose view is
    /// `off` degrees off the path then: the cmd, and the view one look's
    /// turn takes toward the watch at `ty`. No preset turns the walk slower
    /// than a look, so this walker's `walk_turn_deg` is under its
    /// `turn_deg`: a second turn by the walk would show.
    fn first_watch_tick(whole_keys: bool, side_deg: f32, off: f32, ty: f32) -> (UserCmd, f32) {
        let (mut bot, mut v) = side_walker(1);
        (v.whole_keys, v.side_deg) = (whole_keys, side_deg);
        bot.skill.walk_turn_deg = bot.skill.turn_deg - 5.0;
        let opens = (10..)
            .find(|t: &u32| t.is_multiple_of(eyes::SIDE_EVERY))
            .unwrap();
        watch_walk(&mut bot, &mut v, opens - 1, left_opens);
        v.sides = Some(left_opens(opens));
        v.view[1] = 90.0 - off;
        let look = bot.turn_toward(&v, [0.0, ty])[1];
        (bot.think(&v), look)
    }

    /// A whole-key watch 45 off reaches 15 off on its first tick: the
    /// forward key alone, and the walk does not turn the view again.
    #[test]
    fn a_cod4_watch_under_22_5_degrees_turns_once() {
        let (cmd, look) = first_watch_tick(true, 60.0, 0.0, 90.0 + eyes::WHOLE_WATCH_DEG);
        assert!((yaw_diff(look, 90.0) - 15.0).abs() < 0.01, "{look}");
        assert!(yaw_diff(look_and_way(&cmd).0, look).abs() < 0.01, "{cmd:?}");
        assert_eq!((cmd.forward, cmd.right), (127, 0));
    }

    /// A watch a tenth of a degree off the path, from a view 12 the other
    /// way: rekeyed, the keys stay (127, 0), and the walk does not turn the
    /// view again.
    #[test]
    fn a_plain_watch_off_whole_keys_turns_once() {
        let (cmd, look) = first_watch_tick(false, 0.1, 12.0, 90.1);
        assert!((look - 90.1).abs() < 0.01, "{look}");
        assert!(yaw_diff(look_and_way(&cmd).0, look).abs() < 0.01, "{cmd:?}");
        assert_eq!((cmd.forward, cmd.right), (127, 0));
    }

    /// Both rays clear to their end on two probes in a row: open ground.
    /// The watch looks toward where the enemy comes from, or the last seen
    /// enemy before that, within the cap; with neither, nothing. Probes
    /// there come every 20 ticks.
    #[test]
    fn open_ground_watches_the_enemy_side() {
        let open = |_| [eyes::SIDE_RAY; 2];
        let at = |deg: f32| {
            let (s, c) = deg.to_radians().sin_cos();
            [3000.0 * c, 3000.0 * s, 124.0]
        };
        let (mut bot, mut v) = side_walker(1);
        v.enemy_from = Some(at(60.0));
        let offs = offsets(&watch_walk(&mut bot, &mut v, 14, open));
        assert!(
            offs[..9].iter().all(|o| *o == 0.0),
            "one probe is not open ground"
        );
        assert!(offs.iter().any(|o| (o + 30.0).abs() < 0.01), "{offs:?}");
        assert_eq!(bot.openings.every(), eyes::OPEN_EVERY);
        // A seen enemy's spot, its look over, comes first.
        let (mut bot, mut v) = side_walker(1);
        v.enemy_from = Some(at(60.0));
        bot.recall = Some(Recall {
            at: at(120.0),
            eye: at(120.0),
            ticks: 1000,
            seen: true,
            look: Some(0),
        });
        let offs = offsets(&watch_walk(&mut bot, &mut v, 14, open));
        assert!(offs.iter().any(|o| (o - 30.0).abs() < 0.01), "{offs:?}");
        // Neither: the view keeps the path.
        let (mut bot, mut v) = side_walker(1);
        let offs = offsets(&watch_walk(&mut bot, &mut v, 30, open));
        assert!(offs.iter().all(|o| *o == 0.0), "{offs:?}");
    }

    /// Each case's walker thinks as one whose sides never open: the same
    /// draws, no watch.
    fn no_watch_when(case: &str, set: fn(&mut Bot, &mut BotView)) {
        let (mut seen, mut v) = side_walker(1);
        let (mut blind, _) = side_walker(1);
        set(&mut seen, &mut v);
        set(&mut blind, &mut v.clone());
        let mut w = v.clone();
        for t in 1..=20u32 {
            v.sides = t.is_multiple_of(eyes::SIDE_EVERY).then(|| left_opens(t));
            w.sides = t.is_multiple_of(eyes::SIDE_EVERY).then_some([100.0, 100.0]);
            assert_eq!(seen.think(&v), blind.think(&w), "{case} tick {t}");
        }
    }

    #[test]
    fn no_side_watch_on_a_jump_edge_a_run_off_a_leap_or_a_creep() {
        no_watch_when("jump", |_, v| v.jump = true);
        no_watch_when("leap", |_, v| (v.jump, v.leap) = (true, true));
        no_watch_when("run off", |_, v| v.run_off = true);
        no_watch_when("leap foot", |_, v| {
            (v.stop, v.waypoint) = (true, Some([0.0, 40.0, 64.0]))
        });
        // Backed toward a foot 300 under, 20 ahead: the creep.
        no_watch_when("creep", |_, v| v.waypoint = Some([0.0, 20.0, -236.0]));
        no_watch_when("slow", |_, v| v.speed = RECALL_PACE - 1.0);
    }

    #[test]
    fn no_side_watch_on_narrow_footing() {
        no_watch_when("narrow", |_, v| v.narrow = true);
    }

    #[test]
    fn no_side_watch_on_a_ladder_mantle_seat_or_sprint_leg() {
        no_watch_when("ladder", |_, v| (v.on_ladder, v.on_ground) = (true, false));
        no_watch_when("mantle", |_, v| v.mantle = true);
        no_watch_when("seat", |_, v| {
            v.seat = Some(SeatView {
                seat: 3,
                tank: false,
                origin: v.origin,
                yaw: 0.0,
                speed: 0.0,
                gun_yaw: None,
                driven: false,
                boarding: false,
                gun_speed: 0.0,
                crowd: Crowd::default(),
                room_behind: false,
                contact_ms: 0,
                level_ms: 0,
                sight: None,
                shell_on: true,
                loaded: true,
                traverse: true,
                capturing: false,
                short: false,
                off: false,
            })
        });
        no_watch_when("sprint leg", |_, v| {
            (v.breath, v.sprint_room) = (Some(Breath::Fatigue(1.0)), 2.0 * SPRINT_ROOM)
        });
        no_watch_when("sprinting", |_, v| {
            (v.sprinting, v.breath) = (true, Some(Breath::Fatigue(0.2)))
        });
        // The probe itself waits out an enemy, a recall look and a seat.
        let (mut bot, mut v) = side_walker(1);
        bot.think(&v);
        let probes = |bot: &Bot, v: &BotView| (0..20).filter(|s| bot.reads_sides(v, *s)).count();
        assert_eq!(probes(&bot, &v), 4, "one slot in five");
        v.seat = Some(SeatView {
            seat: 3,
            tank: false,
            origin: v.origin,
            yaw: 0.0,
            speed: 0.0,
            gun_yaw: None,
            driven: false,
            boarding: false,
            gun_speed: 0.0,
            crowd: Crowd::default(),
            room_behind: false,
            contact_ms: 0,
            level_ms: 0,
            sight: None,
            shell_on: true,
            loaded: true,
            traverse: true,
            capturing: false,
            short: false,
            off: false,
        });
        assert_eq!(probes(&bot, &v), 0, "seated");
        bot.eyes = false;
        v.seat = None;
        assert_eq!(probes(&bot, &v), 0, "eyes off");
    }

    /// The driver's cadence over open ground, `reads_sides` ahead of each
    /// think as the probe phase runs it: two probes 5 ticks apart find it,
    /// then one every 20, each read against the one before, and the watch
    /// keeps looking toward where the enemy comes from.
    #[test]
    fn open_ground_probes_every_twenty_ticks() {
        let (mut bot, mut v) = side_walker(1);
        let (s, c) = 60f32.to_radians().sin_cos();
        v.enemy_from = Some([3000.0 * c, 3000.0 * s, 124.0]);
        let slot = 2;
        let mut probed = Vec::new();
        let mut watched = 0;
        for _ in 0..120 {
            let probe = bot.reads_sides(&v, slot);
            v.sides = probe.then_some([eyes::SIDE_RAY; 2]);
            let cmd = bot.think(&v);
            if probe {
                probed.push(bot.clock);
                if probed.len() > 1 {
                    assert_eq!(bot.openings.every(), eyes::OPEN_EVERY, "{probed:?}");
                }
            }
            let (look, _) = look_and_way(&cmd);
            watched += usize::from(yaw_diff(look, 90.0).abs() > 1.0);
            v.view[1] = look;
            v.origin[1] += 9.5;
        }
        let gaps: Vec<u32> = probed.windows(2).map(|w| w[1] - w[0]).collect();
        assert_eq!(gaps[0], eyes::SIDE_EVERY, "{probed:?}");
        assert!(
            gaps[1..].iter().all(|g| *g == eyes::OPEN_EVERY),
            "{probed:?}"
        );
        assert!(gaps.len() >= 5, "{probed:?}");
        assert!(watched > 20, "the watch holds open ground: {watched} ticks");
    }

    /// No watch starts or resumes while another look's view comes back to
    /// the path: on CoD4 its whole keys would run the body off the path
    /// from that view. A fight let go with the view 90 off: the bot that
    /// sees an opening thinks as one that sees none until the view is back.
    #[test]
    fn no_side_watch_over_another_looks_hand_back() {
        let fought = || {
            let (mut bot, mut v) = engaged(1);
            bot.eyes = true;
            v.waypoint = Some([0.0, 2000.0, 64.0]);
            v.speed = vcod_common::pmove::SPEED_RUN;
            v.side_deg = 60.0;
            v.whole_keys = true;
            // Fight until the next think is a probe tick past the first.
            while bot.clock < 5 || !(bot.clock + 2).is_multiple_of(eyes::SIDE_EVERY) {
                v.sides = (bot.clock + 1)
                    .is_multiple_of(eyes::SIDE_EVERY)
                    .then_some([100.0, 100.0]);
                bot.think(&v);
            }
            v.sides = None;
            bot.think(&v);
            v.enemy = None;
            bot.skill.forget_ticks = 0;
            bot.disengage();
            bot.prior = None;
            bot.recall = None;
            (bot, v)
        };
        let (mut seen, mut v) = fought();
        let (mut blind, _) = fought();
        let mut w = v.clone();
        let mut back = None;
        let mut offs = Vec::new();
        for t in 0..14 {
            let probe = (seen.clock + 1).is_multiple_of(eyes::SIDE_EVERY);
            v.sides = probe.then_some([600.0, 100.0]);
            w.sides = probe.then_some([100.0, 100.0]);
            assert!(t > 0 || probe, "the opening lands on the release");
            let (a, b) = (seen.think(&v), blind.think(&w));
            let look = look_and_way(&a).0;
            if back.is_none() {
                assert_eq!(a, b, "tick {t}: the hand-back runs");
            }
            if back.is_none() && yaw_diff(look, 90.0).abs() < 0.01 {
                back = Some(t);
            }
            offs.push(yaw_diff(look, 90.0));
            (v.view[1], w.view[1]) = (look, look_and_way(&b).0);
            v.origin[1] += 9.5;
            w.origin[1] += 9.5;
        }
        assert!(back.is_some(), "{offs:?}");
        assert!(
            offs.iter().any(|o| *o > 1.0),
            "the watch resumes once back: {offs:?}"
        );
    }

    /// A fight that takes the view from a running watch ends it: let go
    /// far off the path, the view comes straight back at the walk's rate,
    /// and on whole keys the body keeps within 22.5 of the path meanwhile.
    #[test]
    fn a_fight_ends_the_watch_it_interrupts() {
        let mut far = 0.0f32;
        for fight in 3..=9 {
            let (mut bot, mut v) = side_walker(1);
            bot.skill.reaction_min = 0;
            bot.skill.reaction_spread = 0;
            v.whole_keys = true;
            let offs = offsets(&watch_walk(&mut bot, &mut v, 13, left_opens));
            assert!((offs[12] - 45.0).abs() < 0.01, "watching: {offs:?}");
            // An enemy 160 off the path on the watch's side.
            let (s, c) = 250.0f32.to_radians().sin_cos();
            let o = v.origin;
            v.enemy = Some(EnemyView {
                slot: 3,
                origin: [o[0] + 300.0 * c, o[1] + 300.0 * s, 124.0],
                eye: [o[0] + 300.0 * c, o[1] + 300.0 * s, 124.0],
                velocity: [0.0; 3],
                slow: 0,
                beside: 0,
            });
            v.sides = None;
            for _ in 0..fight {
                let cmd = bot.think(&v);
                v.view[1] = cmd.angles[1] as f32 / ANGLE2SHORT;
            }
            v.enemy = None;
            bot.skill.forget_ticks = 0;
            bot.disengage();
            bot.prior = None;
            bot.recall = None;
            let mut last = yaw_diff(v.view[1], 90.0).abs();
            far = far.max(last);
            for t in 0..20 {
                v.sides = (bot.clock + 1)
                    .is_multiple_of(eyes::SIDE_EVERY)
                    .then_some([600.0, 100.0]);
                let cmd = bot.think(&v);
                let (look, way) = look_and_way(&cmd);
                let off = yaw_diff(look, 90.0).abs();
                assert!(
                    off <= last + 0.01,
                    "fight {fight} tick {t}: {last} to {off}"
                );
                assert!(
                    yaw_diff(way, 90.0).abs() <= eyes::WHOLE_FORWARD_DEG,
                    "fight {fight} tick {t}: runs {way} from {off} off"
                );
                (last, v.view[1]) = (off, look);
                v.origin[1] += 9.5;
            }
            assert_eq!(last, 0.0, "fight {fight}: back on the path");
        }
        assert!(far > 100.0, "a fight lets go far off the path: {far}");
    }

    #[test]
    fn rearm_and_death_clear_the_openings() {
        let watching = || {
            let (mut bot, mut v) = side_walker(1);
            watch_walk(&mut bot, &mut v, 11, left_opens);
            assert_ne!(bot.openings, eyes::Openings::default());
            (bot, v)
        };
        let (mut bot, _) = watching();
        bot.rearm();
        assert_eq!(bot.openings, eyes::Openings::default(), "re-armed");
        assert_eq!(bot.side_ahead, None);
        let (mut bot, mut v) = watching();
        v.dead = true;
        bot.think(&v);
        assert_eq!(bot.openings, eyes::Openings::default(), "dead");
        // The arm off ends it too.
        let (mut bot, v) = watching();
        bot.eyes = false;
        bot.think(&v);
        assert_eq!(bot.openings, eyes::Openings::default(), "eyes off");
    }

    /// A walker running north at `level`, escorting a leader who looks
    /// north too: escort 0's watch, 45 degrees right of straight back.
    fn escort_walker(level: u8) -> (Bot, BotView) {
        let mut bot = Bot::new("allies", true, 1);
        bot.skill = Skill::level(level);
        bot.follow = true;
        let mut v = view();
        v.waypoint = Some([0.0, 2000.0, 64.0]);
        v.speed = vcod_common::pmove::SPEED_RUN;
        v.follow = Some(crate::bots::FollowView {
            leader: 0,
            behind: [0.0, 2000.0, 64.0],
            watch_yaw: 315.0,
            moving: true,
        });
        (bot, v)
    }

    /// `ticks` thinks of an escort walking north, its view following each
    /// cmd.
    fn escort_walk(bot: &mut Bot, v: &mut BotView, ticks: u32) -> Vec<UserCmd> {
        (0..ticks)
            .map(|_| {
                let cmd = bot.think(v);
                v.view[1] = cmd.angles[1] as f32 / ANGLE2SHORT;
                v.origin[1] += 9.5;
                cmd
            })
            .collect()
    }

    /// A walking escort turns its view toward its watch within the glance
    /// cap while the keys keep the path; on a whole-key game exactly 45
    /// degrees off, the keys whole and on the path there.
    #[test]
    fn a_whole_key_escort_watch_keeps_the_path() {
        let (mut bot, mut v) = escort_walker(1);
        let cap = eyes::glance_cap(bot.skill.fov_deg);
        let cmds = escort_walk(&mut bot, &mut v, 30);
        let offs = offsets(&cmds);
        assert!(offs.iter().any(|o| (o + cap).abs() < 0.01), "{offs:?}");
        assert!(
            offs.iter().all(|o| *o <= 0.01 && *o >= -cap - 0.01),
            "{offs:?}"
        );
        for c in &cmds {
            assert!(yaw_diff(look_and_way(c).1, 90.0).abs() < 1.0, "the path");
        }
        let (mut bot, mut v) = escort_walker(1);
        v.whole_keys = true;
        let cmds = escort_walk(&mut bot, &mut v, 30);
        let offs = offsets(&cmds);
        assert!(offs.iter().any(|o| (o + 45.0).abs() < 0.01), "{offs:?}");
        for (c, o) in cmds.iter().zip(&offs) {
            assert!(*o <= 0.01 && *o >= -45.01, "{offs:?}");
            if o.abs() < eyes::WHOLE_FORWARD_DEG {
                assert_eq!((c.forward, c.right), (127, 0), "{o}");
            } else {
                assert_eq!((c.forward, c.right), (127, -127), "{o}");
            }
            if (o + 45.0).abs() < 0.01 {
                assert!(
                    yaw_diff(look_and_way(c).1, 90.0).abs() < 0.01,
                    "on the path"
                );
            }
        }
        // Where the cap is under 45, a whole-key escort keeps the path view.
        let (mut bot, mut v) = escort_walker(0);
        v.whole_keys = true;
        assert!(eyes::glance_cap(bot.skill.fov_deg) < 45.0);
        let offs = offsets(&escort_walk(&mut bot, &mut v, 30));
        assert!(offs.iter().all(|o| *o == 0.0), "{offs:?}");
    }

    /// A jump edge, a run off, a leap, a ladder, a mantle edge, a sprint leg
    /// and narrow footing keep the escort's view on the path: each thinks as
    /// a walker with no leader would.
    #[test]
    fn no_escort_watch_on_a_jump_edge_ladder_mantle_or_narrow_footing() {
        type Case = (&'static str, fn(&mut BotView));
        let cases: [Case; 7] = [
            ("jump", |v| v.jump = true),
            ("leap", |v| (v.jump, v.leap) = (true, true)),
            ("run off", |v| v.run_off = true),
            ("ladder", |v| (v.on_ladder, v.on_ground) = (true, false)),
            ("mantle", |v| v.mantle = true),
            ("narrow", |v| v.narrow = true),
            ("sprint leg", |v| {
                (v.breath, v.sprint_room) = (Some(Breath::Fatigue(1.0)), 2.0 * SPRINT_ROOM)
            }),
        ];
        let (mut bot, v) = escort_walker(1);
        assert_ne!(bot.think(&v).right, 0, "the watch on open ground");
        for (case, set) in cases {
            let (mut escort, mut v) = escort_walker(1);
            set(&mut v);
            let mut plain = Bot::new("allies", true, 1);
            plain.skill = Skill::level(1);
            let mut quiet = v.clone();
            quiet.follow = None;
            for tick in 0..5 {
                assert_eq!(escort.think(&v), plain.think(&quiet), "{case} tick {tick}");
            }
        }
    }

    /// Held on its point behind a still leader, the escort turns to its
    /// watch at its walking turn rate, the keys still.
    #[test]
    fn a_holding_escort_turns_to_its_watch_at_the_walk_rate() {
        let (mut bot, mut v) = escort_walker(1);
        v.waypoint = None;
        v.speed = 0.0;
        v.follow = v.follow.map(|f| crate::bots::FollowView {
            behind: v.origin,
            moving: false,
            ..f
        });
        let most = bot.skill.walk_turn_deg;
        let mut yaw = v.view[1];
        for tick in 0..60 {
            let cmd = bot.think(&v);
            assert_eq!((cmd.forward, cmd.right), (0, 0), "tick {tick}");
            let now = cmd.angles[1] as f32 / ANGLE2SHORT;
            assert!(yaw_diff(now, yaw).abs() <= most + 0.01, "tick {tick}");
            (yaw, v.view[1]) = (now, now);
        }
        assert!(yaw_diff(315.0, yaw).abs() < 0.1, "{yaw}");
    }

    /// A holding escort holds only while the escort is its goal: a
    /// give-way or a heal outranks it, and it walks there.
    #[test]
    fn a_holding_escort_walks_to_a_give_way_or_a_heal() {
        let holding = || {
            let (bot, mut v) = escort_walker(1);
            v.follow = v.follow.map(|f| crate::bots::FollowView {
                behind: v.origin,
                moving: false,
                ..f
            });
            (bot, v)
        };
        let (mut bot, mut v) = holding();
        v.waypoint = None;
        assert!(bot.escort_holding(&v));
        let cmd = bot.think(&v);
        assert_eq!((cmd.forward, cmd.right), (0, 0), "it holds");
        let p = [0.0, 600.0, 64.0];
        let (mut bot, mut v) = holding();
        (v.give_way, v.waypoint) = (Some(p), Some(p));
        assert_eq!(bot.goal(&v), Goal::To(p));
        assert_ne!(bot.think(&v).forward, 0, "it gives way");
        assert!(!bot.escort_holding(&v));
        let (mut bot, mut v) = holding();
        (v.survive.heal, v.survive.health, v.waypoint) = (Some(p), 30, Some(p));
        assert_eq!(bot.goal(&v), Goal::To(p));
        assert_ne!(bot.think(&v).forward, 0, "it walks to the heal");
        assert!(!bot.escort_holding(&v));
    }

    /// The slot the pre-aim walkers test on: its grid tick is each
    /// bot's second think.
    const PREAIM_SLOT: usize = 3;
    /// A spot 30 degrees left of the path north, 1000 out, chest high.
    const PREAIM_SPOT: [f32; 3] = [-500.0, 866.0, 104.0];

    /// A pushing walker at `level` running north with one pre-aim spot.
    fn preaim_walker(level: u8, spot: [f32; 3]) -> (Bot, BotView) {
        let mut bot = Bot::new("allies", true, 1);
        bot.skill = Skill::level(level);
        bot.push = true;
        let mut v = view();
        v.waypoint = Some([0.0, 2000.0, 64.0]);
        v.speed = vcod_common::pmove::SPEED_RUN;
        v.preaim = vec![spot];
        (bot, v)
    }

    /// `ticks` thinks of a pushing walker running north, the driver's
    /// probe run as the tick asks ([`Bot::reads_preaim`]) with `clear` its
    /// verdict, and the view following each cmd.
    fn preaim_walk(
        bot: &mut Bot,
        v: &mut BotView,
        ticks: u32,
        clear: fn([f32; 3]) -> bool,
    ) -> Vec<UserCmd> {
        (0..ticks)
            .map(|_| {
                v.preaim_clear = bot.reads_preaim(v, PREAIM_SLOT).map(|s| (s, clear(s)));
                let cmd = bot.think(v);
                v.view[1] = cmd.angles[1] as f32 / ANGLE2SHORT;
                v.origin[1] += 9.5;
                cmd
            })
            .collect()
    }

    /// A spot within the glance cap with a clear line turns the view to it
    /// while the keys keep the path; a closed line or a spot past the cap
    /// turns nothing.
    #[test]
    fn a_preaim_look_needs_a_clear_line_and_the_cap() {
        let (mut bot, mut v) = preaim_walker(1, PREAIM_SPOT);
        let cap = eyes::glance_cap(bot.skill.fov_deg);
        let cmds = preaim_walk(&mut bot, &mut v, 20, |_| true);
        let offs = offsets(&cmds);
        assert!(offs.iter().any(|o| *o > 30.0), "{offs:?}");
        assert!(offs.iter().all(|o| *o >= 0.0 && *o <= cap), "{offs:?}");
        for c in &cmds {
            assert!(yaw_diff(look_and_way(c).1, 90.0).abs() < 1.0, "the path");
        }
        let (mut bot, mut v) = preaim_walker(1, PREAIM_SPOT);
        let offs = offsets(&preaim_walk(&mut bot, &mut v, 20, |_| false));
        assert!(offs.iter().all(|o| *o == 0.0), "a closed line: {offs:?}");
        assert_eq!(bot.preaim, None);
        // 60 degrees off, past level 1's 45.
        let (mut bot, mut v) = preaim_walker(1, [-866.0, 500.0, 104.0]);
        let offs = offsets(&preaim_walk(&mut bot, &mut v, 20, |_| true));
        assert!(offs.iter().all(|o| *o == 0.0), "past the cap: {offs:?}");
        // A line that closes mid-look ends it, and the view comes back.
        let (mut bot, mut v) = preaim_walker(1, PREAIM_SPOT);
        preaim_walk(&mut bot, &mut v, 3, |_| true);
        assert!(bot.preaim.is_some());
        let offs = offsets(&preaim_walk(&mut bot, &mut v, 30, |_| false));
        assert!(offs.last().is_some_and(|o| *o == 0.0), "{offs:?}");
        assert_eq!(bot.preaim_checked, [PREAIM_SPOT]);
    }

    /// The probe runs on the slot's grid of [`PREAIM_EVERY`] ticks only,
    /// and never with the arm or its aim off, no spot, an enemy in view, a
    /// seat, standing, off the ground, on a ladder or held for an entry.
    #[test]
    fn the_preaim_probe_runs_only_on_its_ticks() {
        let (mut bot, mut v) = preaim_walker(1, PREAIM_SPOT);
        let mut probed = Vec::new();
        for tick in 0..20u32 {
            if bot.reads_preaim(&v, PREAIM_SLOT).is_some() {
                probed.push(tick);
            }
            v.preaim_clear = None;
            bot.think(&v);
        }
        let grid: Vec<u32> = (0..20)
            .filter(|t| (t + 1 + PREAIM_SLOT as u32).is_multiple_of(PREAIM_EVERY))
            .collect();
        assert_eq!(probed, grid);
        let due = |bot: &Bot, v: &BotView| (0..5).any(|s| bot.reads_preaim(v, s).is_some());
        let (bot, v) = preaim_walker(1, PREAIM_SPOT);
        assert!(due(&bot, &v));
        type Refuse = (&'static str, fn(&mut Bot, &mut BotView));
        let refuse: [Refuse; 9] = [
            ("push off", |b, _| b.push = false),
            ("aim off", |b, _| b.push_aim = false),
            ("no spot", |_, v| v.preaim.clear()),
            ("standing", |_, v| v.speed = 0.0),
            ("in the air", |_, v| v.on_ground = false),
            ("a ladder", |_, v| v.on_ladder = true),
            ("an entry hold", |_, v| {
                v.entry_hold = Some([0.0, 200.0, 64.0]);
            }),
            ("a seat", |_, v| {
                v.seat = Some(SeatView {
                    seat: 2,
                    tank: false,
                    origin: v.origin,
                    yaw: 0.0,
                    speed: 0.0,
                    gun_yaw: Some(0.0),
                    driven: false,
                    boarding: false,
                    gun_speed: 0.0,
                    crowd: Crowd::default(),
                    room_behind: false,
                    contact_ms: 0,
                    level_ms: 0,
                    sight: None,
                    shell_on: true,
                    loaded: true,
                    traverse: true,
                    capturing: false,
                    short: false,
                    off: false,
                })
            }),
            ("an enemy", |_, v| {
                v.enemy = Some(EnemyView {
                    slot: 3,
                    origin: [0.0, 600.0, 64.0],
                    eye: [0.0, 600.0, 124.0],
                    velocity: [0.0; 3],
                    slow: 0,
                    beside: 0,
                })
            }),
        ];
        for (case, set) in refuse {
            let (mut bot, mut v) = preaim_walker(1, PREAIM_SPOT);
            set(&mut bot, &mut v);
            assert!(!due(&bot, &v), "{case}");
        }
    }

    /// On a whole-key game the view stands exactly 45 off toward the spot,
    /// the keys whole and on the path; a spot under 22.5 off keeps the path
    /// view, and so does a cap under 45.
    #[test]
    fn a_whole_key_preaim_keeps_the_path() {
        let (mut bot, mut v) = preaim_walker(1, PREAIM_SPOT);
        v.whole_keys = true;
        let cmds = preaim_walk(&mut bot, &mut v, 20, |_| true);
        let offs = offsets(&cmds);
        assert!(offs.iter().any(|o| (o - 45.0).abs() < 0.01), "{offs:?}");
        for (c, o) in cmds.iter().zip(&offs) {
            assert!(*o >= -0.01 && *o <= 45.01, "{offs:?}");
            if o.abs() < eyes::WHOLE_FORWARD_DEG {
                assert_eq!((c.forward, c.right), (127, 0), "{o}");
            } else {
                assert_eq!((c.forward, c.right), (127, 127), "{o}");
            }
            if (o - 45.0).abs() < 0.01 {
                assert!(
                    yaw_diff(look_and_way(c).1, 90.0).abs() < 0.01,
                    "on the path"
                );
            }
        }
        // 15 degrees off: the path view.
        let b = 105.0f32.to_radians();
        let (mut bot, mut v) = preaim_walker(1, [1000.0 * b.cos(), 1000.0 * b.sin(), 104.0]);
        v.whole_keys = true;
        let cmds = preaim_walk(&mut bot, &mut v, 20, |_| true);
        assert!(offsets(&cmds).iter().all(|o| *o == 0.0));
        assert!(cmds.iter().all(|c| (c.forward, c.right) == (127, 0)));
        let (mut bot, mut v) = preaim_walker(0, PREAIM_SPOT);
        v.whole_keys = true;
        assert!(eyes::glance_cap(bot.skill.fov_deg) < 45.0);
        let offs = offsets(&preaim_walk(&mut bot, &mut v, 20, |_| true));
        assert!(offs.iter().all(|o| *o == 0.0), "{offs:?}");
        // No look started, so none is held and the spot stays unchecked.
        assert_eq!(bot.preaim, None, "never turned to");
        assert!(bot.preaim_checked.is_empty());
    }

    /// A jump edge, a run off, a leap, a ladder, a mantle edge, a sprint
    /// leg and narrow footing keep the pushing walker's view on the path:
    /// each thinks as a walker with no spot would.
    #[test]
    fn no_preaim_on_a_jump_edge_ladder_mantle_narrow_footing_or_sprint_leg() {
        type Case = (&'static str, fn(&mut BotView));
        let cases: [Case; 7] = [
            ("jump", |v| v.jump = true),
            ("leap", |v| (v.jump, v.leap) = (true, true)),
            ("run off", |v| v.run_off = true),
            ("ladder", |v| (v.on_ladder, v.on_ground) = (true, false)),
            ("mantle", |v| v.mantle = true),
            ("narrow", |v| v.narrow = true),
            ("sprint leg", |v| {
                (v.breath, v.sprint_room) = (Some(Breath::Fatigue(1.0)), 2.0 * SPRINT_ROOM)
            }),
        ];
        let (mut bot, mut v) = preaim_walker(1, PREAIM_SPOT);
        let offs = offsets(&preaim_walk(&mut bot, &mut v, 8, |_| true));
        assert!(offs.iter().any(|o| *o > 0.0), "the look on open ground");
        for (case, set) in cases {
            let (mut pusher, mut v) = preaim_walker(1, PREAIM_SPOT);
            set(&mut v);
            let mut plain = Bot::new("allies", true, 1);
            plain.skill = Skill::level(1);
            for tick in 0..8 {
                v.preaim_clear = pusher.reads_preaim(&v, PREAIM_SLOT).map(|s| (s, true));
                let mut quiet = v.clone();
                (quiet.preaim, quiet.preaim_clear) = (Vec::new(), None);
                assert_eq!(pusher.think(&v), plain.think(&quiet), "{case} tick {tick}");
            }
            assert_eq!(pusher.preaim, None, "{case}: never turned to");
        }
    }

    /// A spot a probe finds shut is skipped [`PREAIM_SHUT_TICKS`]: the next
    /// probe tests the next spot, the shut one comes round again after, and
    /// a clear second spot gets the look.
    #[test]
    fn a_shut_spot_yields_the_probe_to_the_next() {
        let b = 70.0f32.to_radians();
        let second = [1000.0 * b.cos(), 1000.0 * b.sin(), 104.0];
        let (mut bot, mut v) = preaim_walker(1, PREAIM_SPOT);
        v.preaim.push(second);
        let mut named = Vec::new();
        for _ in 0..PREAIM_SHUT_TICKS + 2 * PREAIM_EVERY {
            v.preaim_clear = bot.reads_preaim(&v, PREAIM_SLOT).map(|s| (s, false));
            named.extend(v.preaim_clear.map(|c| c.0));
            bot.think(&v);
        }
        assert_eq!(named, [PREAIM_SPOT, second, PREAIM_SPOT, second]);
        assert!(bot.preaim_checked.is_empty() && bot.preaim.is_none());
        let (mut bot, mut v) = preaim_walker(1, PREAIM_SPOT);
        v.preaim.push(second);
        preaim_walk(&mut bot, &mut v, 2 * PREAIM_EVERY, |s| s != PREAIM_SPOT);
        assert!(bot.preaim.is_some_and(|l| l.at == second && l.turned));
    }

    /// Near the site a held pre-aim outranks the look at a heard noise,
    /// and takes the view from one under way; a seen enemy's recall keeps
    /// the view. Far from it (no spots) the noise's look runs.
    #[test]
    fn a_preaim_outranks_a_heard_recall_only() {
        // 30 degrees right of the path north, the pre-aim spot's mirror.
        let at = [300.0, 520.0, 64.0];
        let walk = |seen: bool, spots: bool| {
            let (mut bot, mut v) = preaim_walker(1, PREAIM_SPOT);
            if !spots {
                v.preaim.clear();
            }
            bot.recall = Some(Recall {
                at,
                eye: at,
                ticks: bot.skill.noise_ticks,
                seen,
                look: None,
            });
            // The recall's look starts a think before any spot is tested.
            let spots = std::mem::take(&mut v.preaim);
            let mut offs = offsets(&preaim_walk(&mut bot, &mut v, 1, |_| true));
            v.preaim = spots;
            offs.extend(offsets(&preaim_walk(&mut bot, &mut v, 20, |_| true)));
            (bot, offs)
        };
        let (bot, offs) = walk(false, true);
        assert!(offs[0] < 0.0, "the noise's look starts: {offs:?}");
        assert!(offs.iter().any(|o| *o > 20.0), "{offs:?}");
        assert!(bot.preaim.is_some_and(|l| l.turned));
        let (bot, offs) = walk(true, true);
        assert!(offs.iter().all(|o| *o <= 0.0), "{offs:?}");
        assert!(bot.preaim.is_none() && bot.preaim_checked.is_empty());
        let (_, offs) = walk(false, false);
        assert!(offs.iter().all(|o| *o <= 0.0), "{offs:?}");
        assert!(offs.iter().any(|o| *o < -20.0), "{offs:?}");
    }

    /// A spot looked at is checked for the life: once its look ends no
    /// probe names it again, and the next spot is looked at. Death and a
    /// re-arm forget the checked spots.
    #[test]
    fn a_checked_spot_is_not_looked_at_again_this_life() {
        let b = 70.0f32.to_radians();
        let second = [1000.0 * b.cos(), 1000.0 * b.sin(), 104.0];
        let (mut bot, mut v) = preaim_walker(1, PREAIM_SPOT);
        v.preaim.push(second);
        let mut named = Vec::new();
        for _ in 0..2 * PREAIM_HOLD_TICKS.1 + 20 {
            v.preaim_clear = bot.reads_preaim(&v, PREAIM_SLOT).map(|s| (s, true));
            named.extend(v.preaim_clear.map(|c| c.0));
            let cmd = bot.think(&v);
            v.view[1] = cmd.angles[1] as f32 / ANGLE2SHORT;
            v.origin[1] += 2.0;
        }
        assert_eq!(bot.preaim_checked, [PREAIM_SPOT, second]);
        let first_end = named.iter().rposition(|s| *s == PREAIM_SPOT).unwrap();
        assert!(
            named[first_end + 1..].iter().all(|s| *s == second),
            "{named:?}"
        );
        let probes = (2 * PREAIM_HOLD_TICKS.1 + 20).div_ceil(PREAIM_EVERY) as usize;
        assert!(named.len() < probes, "nothing left to probe: {named:?}");
        let offs = offsets(&preaim_walk(&mut bot, &mut v, 10, |_| true));
        assert!(offs.iter().all(|o| *o == 0.0), "{offs:?}");
        let (mut again, mut w) = preaim_walker(1, PREAIM_SPOT);
        preaim_walk(&mut again, &mut w, PREAIM_HOLD_TICKS.1 + 20, |_| true);
        assert_eq!(again.preaim_checked, [PREAIM_SPOT]);
        again.rearm();
        assert!(again.preaim_checked.is_empty(), "re-armed");
        v.dead = true;
        bot.think(&v);
        assert!(
            bot.preaim_checked.is_empty() && bot.preaim.is_none(),
            "dead"
        );
    }

    /// A quiet attacker 550 west of site A making for it at a run: a quiet
    /// life (`quiet_in` 1), long calm, the other side hearing steps.
    fn quiet_walker() -> (Bot, BotView) {
        let mut bot = Bot::new("allies", true, 1);
        bot.quiet = true;
        bot.skill.quiet_in = 1.0;
        bot.since_fight = 1000;
        let mut v = sd_view(ObjRole::Attack);
        v.origin = [-550.0, 0.0, 64.0];
        v.view = [0.0, 0.0, 0.0];
        v.waypoint = Some([0.0, 0.0, 64.0]);
        v.speed = vcod_common::pmove::SPEED_RUN;
        v.enemy_hears = true;
        (bot, v)
    }

    /// The cmd crouches.
    fn crouched(cmd: &UserCmd) -> bool {
        cmd.wbuttons & msg::WBUTTON_CROUCH != 0 && cmd.up < 0
    }

    /// The stretch runs only while the other side hears steps, within 600
    /// of a site, on the attack, in a quiet life.
    #[test]
    fn the_quiet_stretch_needs_an_enemy_that_hears() {
        let (mut bot, v) = quiet_walker();
        assert!(crouched(&bot.think(&v)));
        type Case = (&'static str, fn(&mut Bot, &mut BotView));
        let cases: [Case; 5] = [
            ("no enemy hears", |_, v| v.enemy_hears = false),
            ("past 600", |_, v| v.origin = [-700.0, 0.0, 64.0]),
            ("a defender", |_, v| {
                v.sd.as_mut().unwrap().role = ObjRole::Defend
            }),
            ("a loud life", |b, _| b.skill.quiet_in = 0.0),
            ("the arm off", |b, _| b.quiet = false),
        ];
        for (case, set) in cases {
            let (mut bot, mut v) = quiet_walker();
            set(&mut bot, &mut v);
            for _ in 0..3 {
                assert!(!crouched(&bot.think(&v)), "{case}");
            }
        }
    }

    /// An enemy in view holds the crouch off for 5 s after; so does a hit.
    /// The bomb down and the site reached end it.
    #[test]
    fn the_quiet_move_ends_on_contact_hit_and_plant() {
        let (mut bot, mut v) = quiet_walker();
        bot.skill.memory_ticks = 1000;
        assert!(crouched(&bot.think(&v)));
        v.enemy = Some(EnemyView {
            slot: 3,
            origin: [0.0, 600.0, 64.0],
            eye: [0.0, 600.0, 124.0],
            velocity: [0.0; 3],
            slow: 0,
            beside: 0,
        });
        assert!(!crouched(&bot.think(&v)), "an enemy");
        // Out of view: the crouch comes back 5 s on, the recall still held.
        v.enemy = None;
        let calm = (QUIET_CALM_MS / crate::server::FRAME_MS) as usize;
        for tick in 0..calm {
            bot.think(&v);
            assert_eq!(bot.quiet_stretch(&v), tick + 1 == calm, "{tick} ticks gone");
        }
        assert!(bot.recall.is_some_and(|r| r.seen), "still remembered");
        type Case = (&'static str, fn(&mut Bot, &mut BotView));
        let cases: [Case; 3] = [
            ("a hit", |_, v| {
                v.hurt = Some(Hurt {
                    slot: 4,
                    ago_ms: 1000,
                    dir: [1.0, 0.0, 0.0],
                })
            }),
            ("the plant", |_, v| {
                v.sd.as_mut().unwrap().bomb = Some(BombView {
                    origin: [0.0, 0.0, 64.0],
                    aim: [0.0, 0.0, 64.0],
                });
            }),
            ("the site", |_, v| v.origin = [-60.0, 0.0, 64.0]),
        ];
        for (case, set) in cases {
            let (mut bot, mut v) = quiet_walker();
            set(&mut bot, &mut v);
            assert!(!crouched(&bot.think(&v)), "{case}");
        }
        // A hit held 2 s, then gone: the stretch opens 5 s after it, and the
        // crouch follows once the walker has turned back from the hit to
        // steer.
        let (mut bot, mut v) = quiet_walker();
        v.hurt = Some(Hurt {
            slot: 4,
            ago_ms: 0,
            dir: [1.0, 0.0, 0.0],
        });
        for _ in 0..2000 / crate::server::FRAME_MS {
            assert!(!crouched(&bot.think(&v)), "a hit");
        }
        v.hurt = None;
        for tick in 0..calm {
            assert!(!crouched(&bot.think(&v)), "a hit {tick} ticks gone");
            assert_eq!(bot.quiet_stretch(&v), tick + 1 == calm, "{tick} ticks gone");
        }
        assert!((0..50).any(|_| crouched(&bot.think(&v))), "steering again");
    }

    /// `sd step-src` classes a think by the term that held the stretch
    /// shut, and none exactly when the stretch ran, with the arm off too.
    /// The bomb carried, a seen recall and the site it does not attack
    /// leave the stretch open.
    #[test]
    fn the_step_src_terms_hold_shut_what_the_quiet_stretch_does() {
        type Case = (Option<&'static str>, fn(&mut Bot, &mut BotView));
        let cases: [Case; 9] = [
            (None, |_, _| {}),
            (Some("far"), |_, v| v.origin = [-700.0, 0.0, 64.0]),
            (None, |_, v| {
                v.sd.as_mut().unwrap().key = Some(KeyBomb {
                    fetch: None,
                    mine: true,
                    carrier: None,
                    plant_ticks: 100,
                    defuse_ticks: 100,
                })
            }),
            (Some("fight"), |_, v| {
                v.hurt = Some(Hurt {
                    slot: 4,
                    ago_ms: 0,
                    dir: [1.0, 0.0, 0.0],
                })
            }),
            (Some("after-fight"), |b, _| b.since_fight = 10),
            (None, |b, _| {
                b.recall = Some(Recall {
                    at: [300.0, -300.0, 64.0],
                    eye: [300.0, -300.0, 124.0],
                    ticks: 100,
                    seen: true,
                    look: Some(0),
                })
            }),
            (None, |_, v| v.origin = [1450.0, 0.0, 64.0]),
            (Some("loud"), |b, _| b.skill.quiet_in = 0.0),
            (Some("deaf"), |_, v| v.enemy_hears = false),
        ];
        for (term, set) in cases {
            for quiet in [true, false] {
                let (mut bot, mut v) = quiet_walker();
                bot.quiet = quiet;
                set(&mut bot, &mut v);
                let cmd = bot.think(&v);
                // What the think records under `STILL_BY`, read at its end.
                let src = bot.step_src_of(&v, &cmd);
                assert!(src.attacker, "{term:?}");
                assert_eq!(src.first().map(|t| StepSrc::TERMS[t]), term, "{quiet}");
                assert!(src.shut.is_power_of_two() || term.is_none(), "{term:?}");
                assert_eq!(src.crouched, crouched(&cmd), "{term:?}");
                assert_eq!(bot.quiet_stretch(&v), quiet && term.is_none(), "{term:?}");
            }
        }
        let (mut bot, mut v) = quiet_walker();
        v.sd.as_mut().unwrap().role = ObjRole::Defend;
        let cmd = bot.think(&v);
        assert_eq!(bot.step_src_of(&v, &cmd), StepSrc::default(), "a defender");
    }

    /// A recall keeps the crouch, of a sound or of an enemy seen.
    #[test]
    fn a_recall_heard_or_seen_keeps_the_quiet_stretch() {
        for seen in [false, true] {
            let (mut bot, v) = quiet_walker();
            bot.recall = Some(Recall {
                at: [300.0, -300.0, 64.0],
                eye: [300.0, -300.0, 64.0],
                ticks: 100,
                seen,
                look: Some(0),
            });
            // Short of the unstick a body held in place sets off.
            for tick in 0..10 {
                assert!(crouched(&bot.think(&v)), "seen {seen} tick {tick}");
                assert!(bot.recall.is_some(), "seen {seen} tick {tick}");
            }
        }
    }

    /// A jump edge, a leap, a jump's foot, a mantle edge, a run off, a
    /// ladder, a push off and a sprint leg stand the quiet walker: each
    /// thinks as a walker with the arm off would.
    #[test]
    fn a_quiet_walker_stands_for_a_jump_edge_and_a_mantle() {
        type Case = (&'static str, fn(&mut BotView));
        let cases: [Case; 8] = [
            ("jump", |v| v.jump = true),
            ("leap", |v| (v.jump, v.leap) = (true, true)),
            ("a jump's foot", |v| (v.stop, v.stop_on) = (true, true)),
            ("mantle", |v| v.mantle = true),
            ("run off", |v| v.run_off = true),
            ("ladder", |v| (v.on_ladder, v.on_ground) = (true, false)),
            ("push off", |v| v.push_off = Some(0.0)),
            ("sprint leg", |v| {
                (v.breath, v.sprint_room) = (Some(Breath::Fatigue(1.0)), 2.0 * SPRINT_ROOM)
            }),
        ];
        for (case, set) in cases {
            let (mut quiet, mut v) = quiet_walker();
            set(&mut v);
            let mut plain = Bot::new("allies", true, 1);
            plain.since_fight = 1000;
            for tick in 0..4 {
                let cmd = quiet.think(&v);
                assert!(!crouched(&cmd), "{case} tick {tick}");
                assert_eq!(cmd, plain.think(&v), "{case} tick {tick}");
            }
        }
    }

    /// With the arm off, or with no enemy that hears, the walk is today's.
    #[test]
    fn quiet_off_is_todays_walk() {
        let (_, v) = quiet_walker();
        let mut deaf = v.clone();
        deaf.enemy_hears = false;
        // Both past the calm window, so only the arm or the hearing holds
        // the crouch off; the same bot with both on crouches.
        let quiet = || {
            let mut bot = Bot::new("allies", true, 7);
            (bot.quiet, bot.skill.quiet_in, bot.since_fight) = (true, 1.0, 1000);
            bot
        };
        assert!(crouched(&quiet().think(&v)));
        let mut off = quiet();
        off.quiet = false;
        for (case, mut bot, view) in [
            ("off", off, v.clone()),
            ("no enemy hears", quiet(), deaf.clone()),
        ] {
            let mut today = Bot::new("allies", true, 7);
            today.since_fight = 1000;
            for tick in 0..40 {
                let cmd = bot.think(&view);
                assert!(!crouched(&cmd), "{case} tick {tick}");
                assert_eq!(cmd, today.think(&deaf), "{case} tick {tick}");
            }
        }
    }

    /// Whether a life is quiet is a hash of slot and life: the bot's rng
    /// stands where it would with the arm off, the same slot and life
    /// draw alike, and over many lives about `quiet_in` are quiet.
    #[test]
    fn a_quiet_life_is_a_hash_not_a_draw() {
        let (_, v) = quiet_walker();
        let mut on = Bot::new("allies", true, 7);
        (on.quiet, on.skill.quiet_in) = (true, 1.0);
        let mut off = Bot::new("allies", true, 7);
        off.skill.quiet_in = 1.0;
        let mut crouches = 0;
        for _ in 0..140 {
            crouches += usize::from(crouched(&on.think(&v)));
            off.think(&v);
        }
        assert!(crouches > 0, "the stretch ran");
        assert_eq!(on.rand(), off.rand(), "the rng");
        let mut bot = Bot::new("allies", true, 1);
        bot.skill.quiet_in = 0.5;
        let lives = |bot: &mut Bot, slot: usize| -> Vec<bool> {
            bot.slot = slot;
            (0..400)
                .map(|n| {
                    bot.lives = n;
                    bot.draws_quiet_life()
                })
                .collect()
        };
        let a = lives(&mut bot, 3);
        assert_eq!(a, lives(&mut bot, 3));
        assert_ne!(a, lives(&mut bot, 4));
        let quiet = a.iter().filter(|q| **q).count();
        assert!((160..240).contains(&quiet), "{quiet}");
    }

    /// One engine's body on a level floor whose surface steps, run by
    /// the bot's cmds: its pmove, and the steps the server's listen hears.
    trait QuietBody {
        /// Runs one 50 ms cmd; whether it raised a step.
        fn step(&mut self, cmd: &UserCmd) -> bool;
        /// Origin, velocity and whether on the ground.
        fn read(&self) -> ([f32; 3], [f32; 3], bool);
        /// The weapon mid-reload, for the next cmd.
        fn reload(&mut self);
        /// The game sends its move keys whole.
        fn whole_keys(&self) -> bool {
            false
        }
    }

    /// The level floor every body walks, its surface a stepping one.
    fn stepping_floor() -> vcod_common::collision::CollisionWorld {
        vcod_common::collision::synthetic_world(
            &[(
                "textures/test/solid",
                vcod_common::collision::CONTENTS_SOLID,
                22 << 20,
            )],
            &[(0, [-1024.0, -1024.0, -16.0], [1024.0, 1024.0, 0.0])],
        )
    }

    /// CoD1's body (1.1 or United Offensive), as `client_think` steps it.
    struct Cod1Body {
        ps: vcod_common::pmove::PlayerState,
        delta: [i32; 3],
        ring: vcod_common::pmove::cmd::EventRing,
        world: vcod_common::collision::CollisionWorld,
    }

    impl Cod1Body {
        fn new(rules: vcod_common::pmove::MoveRules, at: [f32; 3]) -> Self {
            let mut ps = vcod_common::pmove::PlayerState::spawn(at.into(), 0.0);
            ps.rules = rules;
            Cod1Body {
                ps,
                delta: [0; 3],
                ring: Default::default(),
                world: stepping_floor(),
            }
        }
    }

    impl QuietBody for Cod1Body {
        fn step(&mut self, cmd: &UserCmd) -> bool {
            let mw = vcod_common::movetrace::MoveWorld::bare(&self.world);
            let st = vcod_common::pmove::cmd::player_step(
                &mut self.ps,
                &mut self.delta,
                &mut self.ring,
                cmd,
                0.05,
                &mw,
                &[],
            );
            (st.events.iter())
                .any(|e| crate::server::cod1_step_event(e.event, self.ps.sprinting).is_some())
        }

        fn read(&self) -> ([f32; 3], [f32; 3], bool) {
            (
                self.ps.origin.into(),
                self.ps.velocity.into(),
                self.ps.on_ground,
            )
        }

        fn reload(&mut self) {
            self.ps.weaponstate = vcod_common::pmove::weapon::WEAPON_RELOADING;
        }
    }

    /// CoD2's body, its cmd through `to_cmd2`.
    struct Cod2Body {
        ps: vcod_cod2::pmove::PlayerState,
        old: vcod_cod2::net::UserCmd2,
        world: vcod_common::collision::CollisionWorld,
        heard: std::collections::HashMap<usize, i32>,
    }

    impl Cod2Body {
        fn new(at: [f32; 3]) -> Self {
            let world = stepping_floor();
            world.set_arith(vcod_common::patch::Arith::Stored);
            let ps = vcod_cod2::pmove::PlayerState::spawn(at.into(), 0.0, 1000);
            Cod2Body {
                old: vcod_cod2::net::UserCmd2 {
                    server_time: ps.command_time,
                    ..Default::default()
                },
                ps,
                world,
                heard: Default::default(),
            }
        }
    }

    impl QuietBody for Cod2Body {
        fn step(&mut self, cmd: &UserCmd) -> bool {
            let mut c = super::super::cod2::to_cmd2(cmd);
            c.server_time = self.ps.command_time + 50;
            let mw = vcod_common::movetrace::MoveWorld::bare(&self.world);
            let rules = vcod_cod2::pmove::Rules::default();
            vcod_cod2::pmove::player_step(&mut self.ps, &c, &mut self.old, mw, rules, 1.0);
            let ps = &self.ps;
            let step = |e: &i32| super::super::cod2::step_event(*e);
            let (_, stepped) = super::super::sight::read_ring(
                &mut self.heard,
                0,
                ps.event_sequence,
                &ps.events,
                &[],
                step,
            );
            stepped.is_some()
        }

        fn read(&self) -> ([f32; 3], [f32; 3], bool) {
            (
                self.ps.origin.into(),
                self.ps.velocity.into(),
                self.ps.on_ground(),
            )
        }

        fn reload(&mut self) {
            self.ps.weapon_state = vcod_cod2::pmove::weapon::state::RELOADING;
        }
    }

    /// CoD4's body, its cmd through `to_cmd4`: the keys go whole.
    struct Cod4Body {
        ps: vcod_cod4::pmove::PlayerState,
        old: vcod_cod4::pmove::Cmd,
        heard: std::collections::HashMap<usize, i32>,
    }

    impl Cod4Body {
        fn new(at: [f32; 3]) -> Self {
            let mut ps = vcod_cod4::pmove::PlayerState::spawn(at.into(), 0.0, 1000);
            ps.speed = 190;
            ps.weapon = 1;
            Cod4Body {
                old: vcod_cod4::pmove::Cmd {
                    server_time: ps.command_time,
                    ..Default::default()
                },
                ps,
                heard: Default::default(),
            }
        }
    }

    impl QuietBody for Cod4Body {
        fn step(&mut self, cmd: &UserCmd) -> bool {
            let mut c = super::super::cod4::to_cmd4(cmd);
            c.server_time = self.ps.command_time + 50;
            let c = vcod_cod4::pmove::Cmd::from(&c);
            let weapon = vcod_cod4::pmove::WeaponMove {
                move_speed_scale: 1.0,
                ads_move_speed_scale: 1.0,
                sprint_duration_scale: 1.0,
            };
            let rules = vcod_cod4::pmove::Rules::default();
            let floor = vcod_cod4::pmove::testing::ASPHALT;
            vcod_cod4::pmove::player_step(&mut self.ps, &c, &mut self.old, &floor, rules, weapon);
            let ps = &self.ps;
            let step = |e: &u32| super::super::cod4::step_event(*e);
            let (_, stepped) = super::super::sight::read_ring(
                &mut self.heard,
                0,
                ps.event_sequence,
                &ps.events,
                &[],
                step,
            );
            stepped.is_some()
        }

        fn read(&self) -> ([f32; 3], [f32; 3], bool) {
            (
                self.ps.origin.into(),
                self.ps.velocity.into(),
                self.ps.on_ground(),
            )
        }

        fn reload(&mut self) {
            self.ps.weapon_state = vcod_cod4::pmove::weapon::state::RELOAD;
        }

        fn whole_keys(&self) -> bool {
            true
        }
    }

    /// What a run toward site A did over the 400 units from 550 west of
    /// it to 150 west.
    #[derive(Debug)]
    struct QuietRun {
        steps: usize,
        pace: f32,
        drift: f32,
        turned: bool,
    }

    /// A body starting 800 west of site A, run by an attacker's thinks
    /// toward it, `quiet` its arm: a step heard `step_off` degrees off the
    /// path (none past 90) for the stretch's first second, and with
    /// `reload` the weapon mid-reload on every cmd.
    fn quiet_run(body: &mut dyn QuietBody, quiet: bool, step_off: f32, reload: bool) -> QuietRun {
        let (mut bot, mut v) = quiet_walker();
        bot.quiet = quiet;
        v.whole_keys = body.whole_keys();
        let mut run = QuietRun {
            steps: 0,
            pace: 0.0,
            drift: 0.0,
            turned: false,
        };
        let (mut ticks, mut from) = (0, None);
        for _ in 0..400 {
            let (origin, velocity, on_ground) = body.read();
            if origin[0] >= -150.0 {
                break;
            }
            v.origin = origin;
            v.velocity = velocity;
            v.speed = velocity[0].hypot(velocity[1]);
            v.on_ground = on_ground;
            v.waypoint = Some([0.0, 0.0, origin[2]]);
            let window = origin[0] >= -550.0;
            let b = step_off.to_radians();
            v.step = (window && step_off <= 90.0 && ticks < 20).then(|| {
                [
                    origin[0] + 900.0 * b.cos(),
                    origin[1] - 900.0 * b.sin(),
                    60.0,
                ]
            });
            let cmd = bot.think(&v);
            v.view[1] = cmd.angles[1] as f32 / ANGLE2SHORT;
            if reload {
                body.reload();
            }
            let stepped = body.step(&cmd);
            if window {
                ticks += 1;
                from.get_or_insert(origin[0]);
                run.steps += usize::from(stepped);
                run.drift = run.drift.max(origin[1].abs());
                run.turned |= cmd.right != 0;
            }
        }
        let (end, _, _) = body.read();
        run.pace = (end[0] - from.unwrap()) / (ticks as f32 * 0.05);
        run
    }

    /// The four engines' bodies, 800 west of site A.
    fn quiet_bodies() -> Vec<(&'static str, Box<dyn QuietBody>)> {
        use vcod_common::pmove::MoveRules;
        let at = [-800.0, 0.0, 1.0];
        vec![
            ("1.1", Box::new(Cod1Body::new(MoveRules::V1_1, at))),
            ("1.5", Box::new(Cod1Body::new(MoveRules::V1_5, at))),
            ("uo", Box::new(Cod1Body::new(MoveRules::Uo, at))),
            ("cod2", Box::new(Cod2Body::new(at))),
            ("cod4", Box::new(Cod4Body::new(at))),
        ]
    }

    /// On each engine's pmove, 400 units of the quiet stretch on dry, level
    /// ground raise no step, at 66 units/s or more; the same stretch run
    /// with the arm off raises steps.
    #[test]
    fn the_quiet_stretch_makes_no_step_on_each_engine() {
        for ((game, mut quiet), (_, mut loud)) in quiet_bodies().into_iter().zip(quiet_bodies()) {
            let q = quiet_run(quiet.as_mut(), true, 180.0, false);
            let l = quiet_run(loud.as_mut(), false, 180.0, false);
            eprintln!("{game}: quiet {q:?}, loud {l:?}");
            assert_eq!(q.steps, 0, "{game}: {q:?}");
            assert!(q.pace >= RECALL_PACE, "{game}: {q:?}");
            assert!(l.steps > 4, "{game}: {l:?}");
        }
    }

    /// A reload in the stretch keeps the crouch and the silence.
    #[test]
    fn a_reload_does_not_bring_the_steps_back() {
        for (game, mut body) in quiet_bodies() {
            let q = quiet_run(body.as_mut(), true, 180.0, true);
            assert_eq!(q.steps, 0, "{game}: {q:?}");
        }
    }

    /// A heard step 30 off the path turns the quiet walker's view while its
    /// keys keep the path, at the quiet pace, on a game of fractional keys
    /// and on one of whole keys; still no step.
    #[test]
    fn a_quiet_walker_keeps_its_path_under_a_turned_look() {
        for (game, mut body) in quiet_bodies() {
            let q = quiet_run(body.as_mut(), true, 30.0, false);
            eprintln!("{game}: {q:?}");
            assert!(q.turned, "{game}: {q:?}");
            assert_eq!(q.steps, 0, "{game}: {q:?}");
            assert!(q.drift < 4.0, "{game}: {q:?}");
        }
    }

    /// Thinks once and turns the view to the cmd's, as the server does.
    fn think_turn(bot: &mut Bot, v: &mut BotView) -> UserCmd {
        let cmd = bot.think(v);
        for i in 0..2 {
            v.view[i] =
                ((cmd.angles[i] + v.delta_angles[i]) as f32 / ANGLE2SHORT).rem_euclid(360.0);
        }
        v.view[0] = yaw_diff(v.view[0], 0.0);
        cmd
    }

    /// North of [`still_guard`]'s post: 90 degrees off its watch.
    const NORTH: [f32; 3] = [-150.0, 900.0, 64.0];

    /// A still guard turns to a contact 90 degrees off its watch at its
    /// standing rate, on patrol or not.
    #[test]
    fn a_still_guard_turns_to_a_new_contact() {
        for patrol in [false, true] {
            let (mut bot, mut v) = still_guard(patrol);
            let most = bot.skill.walk_turn_deg;
            v.contact = Some(seen_contact(NORTH, 1000));
            let mut yaw: f32 = 0.0;
            for tick in 0..10 {
                think_turn(&mut bot, &mut v);
                let want = (yaw + most).min(90.0);
                assert!(
                    (v.view[1] - want).abs() < 0.01,
                    "patrol {patrol} tick {tick}: {} for {want}",
                    v.view[1]
                );
                yaw = v.view[1];
            }
        }
    }

    /// At level 1 the look holds 90 thinks, then the guard turns back to
    /// its post's watch; the contact it looked at starts no second look.
    #[test]
    fn the_contact_look_holds_by_skill_then_returns() {
        let (mut bot, mut v) = still_guard(false);
        bot.skill = Skill::level(1);
        v.contact = Some(seen_contact(NORTH, 1000));
        for tick in 0..90 {
            think_turn(&mut bot, &mut v);
            assert!(bot.still_looks(), "tick {tick}");
        }
        assert!((v.view[1] - 90.0).abs() < 0.01, "{}", v.view[1]);
        think_turn(&mut bot, &mut v);
        assert!(!bot.still_looks(), "over");
        for _ in 0..20 {
            think_turn(&mut bot, &mut v);
        }
        assert!(!bot.still_looks());
        assert!(yaw_diff(v.view[1], bot.heading).abs() < 0.01);
        assert!(yaw_diff(v.view[1], 0.0).abs() <= WATCH_DEG as f32 + 0.01);
    }

    /// The contact's spot moved past 256 units starts the look again; one
    /// moved less keeps it.
    #[test]
    fn a_moved_contact_restarts_the_look() {
        let (mut bot, mut v) = still_guard(false);
        v.contact = Some(seen_contact(NORTH, 1000));
        bot.think(&v);
        let first = bot.still_look.unwrap();
        for _ in 0..10 {
            bot.think(&v);
        }
        v.contact = Some(seen_contact([50.0, 900.0, 64.0], 1000));
        bot.think(&v);
        assert_eq!(bot.still_look, Some(first), "200 units");
        v.contact = Some(seen_contact([150.0, 900.0, 64.0], 1000));
        bot.think(&v);
        let moved = bot.still_look.unwrap();
        assert_eq!(moved.at, [150.0, 900.0, 64.0]);
        assert_eq!(moved.until, first.until + 12);
    }

    /// Once its look is over the same contact starts none; a contact
    /// written anew at the same spot does.
    #[test]
    fn an_old_contact_starts_none() {
        let (mut bot, mut v) = still_guard(false);
        v.contact = Some(seen_contact(NORTH, 1000));
        bot.think(&v);
        while bot.still_looks() {
            bot.think(&v);
        }
        let over = bot.still_look;
        for _ in 0..50 {
            bot.think(&v);
            assert!(!bot.still_looks());
        }
        assert_eq!(bot.still_look, over);
        v.contact = Some(seen_contact(NORTH, 9000));
        bot.think(&v);
        assert!(bot.still_looks(), "a new contact");
    }

    /// A near miss's look outranks a heard step's, and both the contact
    /// look, on patrol or not.
    #[test]
    fn a_heard_step_and_a_near_miss_outrank_the_contact_look() {
        for patrol in [false, true] {
            let run = |step: bool, near_miss: bool| {
                let (mut bot, mut v) = still_guard(patrol);
                (bot.steps, bot.duck) = (true, true);
                v.contact = Some(seen_contact(NORTH, 1000));
                v.step = step.then_some([-150.0, -900.0, 124.0]);
                v.near_miss = near_miss.then_some([-1000.0, 0.0, 124.0]);
                for _ in 0..30 {
                    think_turn(&mut bot, &mut v);
                }
                v.view[1]
            };
            for (step, near_miss, yaw) in [
                (false, false, 90.0),
                (true, false, 270.0),
                (true, true, 180.0),
            ] {
                let got = run(step, near_miss);
                assert!(
                    (got - yaw).abs() < 1.0,
                    "patrol {patrol} step {step} near miss {near_miss}: {got}"
                );
            }
        }
    }

    /// An enemy in view starts no still look and ends one held; the
    /// contact it ended starts none after.
    #[test]
    fn a_fighting_bot_takes_no_still_look() {
        let enemy = EnemyView {
            slot: 3,
            origin: [-150.0, 900.0, 124.0],
            eye: [-150.0, 900.0, 124.0],
            velocity: [0.0; 3],
            slow: 0,
            beside: 0,
        };
        let (mut bot, mut v) = still_guard(false);
        v.contact = Some(seen_contact(NORTH, 1000));
        let mut fight = v.clone();
        fight.enemy = Some(enemy);
        assert_eq!(bot.still_yaw(&fight), None);
        assert_eq!(bot.still_look, None, "none started");
        bot.think(&v);
        assert!(bot.still_looks());
        bot.think(&fight);
        assert!(!bot.still_looks(), "ended");
        bot.think(&v);
        assert!(!bot.still_looks(), "the same contact");
    }

    /// A plant or defuse under way ([`BotView::linked`]) stands the bot,
    /// but takes no still look.
    #[test]
    fn a_linked_bot_takes_no_still_look() {
        let (mut bot, mut v) = still_guard(false);
        v.contact = Some(seen_contact(NORTH, 1000));
        v.linked = true;
        assert!(bot.stands(&v));
        assert_eq!(bot.still_yaw(&v), None);
        bot.think(&v);
        assert!(!bot.still_looks());
    }

    /// A guard leaves the post it stands on for a live frag near: standing,
    /// the walk pressed no key along the way out, and the run kept to it.
    #[test]
    fn a_standing_guard_runs_from_a_live_frag() {
        let (mut bot, mut v) = still_guard(false);
        assert!(bot.stands(&v));
        let [x, y, z] = v.origin;
        v.frag_near = Some([x + 60.0, y, z]);
        v.waypoint = Some([x, y + 200.0, z]);
        assert!(!bot.stands(&v));
        // Nor does a near miss make it duck through the run.
        for _ in 0..5 {
            let cmd = bot.think(&v);
            assert_eq!(cmd.forward.abs().max(cmd.right.abs()), 127);
            assert_eq!((cmd.up, cmd.wbuttons & msg::WBUTTON_CROUCH), (0, 0));
        }
    }

    /// A guard off its post walking back to it keeps the look; one that
    /// neither stands nor walks in ends it.
    #[test]
    fn a_still_look_ends_when_the_bot_stops_standing() {
        let (mut bot, mut v) = still_guard(false);
        v.contact = Some(seen_contact(NORTH, 1000));
        bot.think(&v);
        assert!(bot.still_looks());
        v.origin = [-150.0, -600.0, 64.0];
        v.waypoint = Some([-150.0, 0.0, 64.0]);
        assert!(!bot.stands(&v) && bot.walks_in(&v));
        bot.think(&v);
        assert!(bot.still_looks(), "walking in");
        v.guard_post = None;
        assert!(!bot.reads_contact(&v));
        bot.think(&v);
        assert!(!bot.still_looks());
    }

    /// The look moves the view only: no move key, standing or on patrol,
    /// on a game of whole keys and of fractional ones.
    #[test]
    fn a_still_look_sends_no_keys() {
        for whole in [false, true] {
            for patrol in [false, true] {
                let (mut bot, mut v) = still_guard(patrol);
                v.whole_keys = whole;
                v.contact = Some(seen_contact(NORTH, 1000));
                for tick in 0..30 {
                    let cmd = think_turn(&mut bot, &mut v);
                    assert!(bot.still_looks());
                    assert_eq!(
                        (cmd.forward, cmd.right, cmd.up),
                        (0, 0, 0),
                        "whole {whole} patrol {patrol} tick {tick}"
                    );
                }
            }
        }
    }

    /// Held at the start off any post, with the look on, a bot's heading
    /// watches where the enemy comes from, and the driver probes the watch
    /// walls for its draw.
    #[test]
    fn a_standing_bot_off_post_watches_where_the_enemy_comes_from() {
        for seed in 1..=20 {
            let mut bot = Bot::new("allies", true, seed);
            (bot.eyes, bot.start_hold) = (true, 100);
            let mut v = view();
            assert!(!bot.reads_watch_walls(&v), "seed {seed}: no enemy_from");
            v.enemy_from = Some([1000.0, 1000.0, 64.0]);
            assert!(bot.reads_watch_walls(&v), "seed {seed}");
            bot.think(&v);
            let off = yaw_diff(bot.heading, 45.0).abs();
            assert!(off <= WATCH_DEG as f32 + 0.01, "seed {seed}: {off}");
            bot.eyes_parts.look = false;
            assert!(!bot.reads_watch_walls(&v), "seed {seed}: look off");
        }
    }

    /// With no `enemy_from` a standing bot off a post draws today's
    /// heading, look on or off.
    #[test]
    fn with_no_enemy_from_a_standing_bot_keeps_todays_heading() {
        for seed in 1..=20 {
            let heading = |eyes: bool| {
                let mut bot = Bot::new("allies", true, seed);
                (bot.eyes, bot.start_hold) = (eyes, 100);
                bot.think(&view());
                bot.heading
            };
            assert_eq!(heading(true), heading(false), "seed {seed}");
        }
    }

    /// With the look off, a contact and `enemy_from` change nothing: the
    /// cmds match a bot's with neither, on a post (on patrol or not) and
    /// held at the start off one.
    #[test]
    fn look_off_is_todays_look() {
        for scene in 0..3 {
            let run = |cues: bool| {
                let (mut bot, mut v) = if scene < 2 {
                    still_guard(scene == 1)
                } else {
                    let mut bot = Bot::new("allies", true, 7);
                    (bot.eyes, bot.start_hold) = (true, 300);
                    (bot, view())
                };
                bot.eyes_parts.look = false;
                let mut cmds = Vec::new();
                for tick in 0..200 {
                    if cues {
                        v.contact = Some(seen_contact(NORTH, 1000 + tick / 50 * 1000));
                        v.enemy_from = Some([1000.0, 1000.0, 64.0]);
                    }
                    cmds.push(think_turn(&mut bot, &mut v));
                }
                cmds
            };
            assert_eq!(run(true), run(false), "scene {scene}");
        }
    }

    /// A recall look under way ends the still look.
    #[test]
    fn a_recall_look_ends_the_still_look() {
        let (mut bot, mut v) = still_guard(false);
        v.contact = Some(seen_contact(NORTH, 1000));
        bot.think(&v);
        assert!(bot.still_looks());
        bot.recall = Some(Recall {
            at: NORTH,
            eye: NORTH,
            ticks: 100,
            seen: false,
            look: Some(20),
        });
        assert!(!bot.still_free(&v));
        bot.think(&v);
        assert!(!bot.still_looks());
    }

    /// The `enemy_from` draw follows the probe's decision taken at the
    /// think's start ([`Bot::reads_watch_walls`]): a draw the probe did not
    /// cover takes today's heading, never a watch on unprobed walls.
    #[test]
    fn the_enemy_from_draw_reads_the_probes_stand() {
        for seed in 1..=10 {
            let draw = |probed: bool, eyes: bool| {
                let mut bot = Bot::new("allies", true, seed);
                (bot.eyes, bot.start_hold) = (eyes, 100);
                let mut v = view();
                v.enemy_from = Some([1000.0, 1000.0, 64.0]);
                bot.from_probed = probed;
                bot.think_wander(&v, NULL_USERCMD);
                v.enemy_from = None;
                bot.heading
            };
            assert_eq!(draw(false, true), draw(false, false), "seed {seed}");
            let off = yaw_diff(draw(true, true), 45.0).abs();
            assert!(off <= WATCH_DEG as f32 + 0.01, "seed {seed}: {off}");
        }
    }

    /// A guard walking north (yaw 90) at a run to its post at (-150, 0) from
    /// 600 south of it, its view on the path, its look on, at level 1.
    fn walker_to_post() -> (Bot, BotView) {
        let (mut bot, mut v) = still_guard(false);
        bot.skill = Skill::level(1);
        v.origin = [-150.0, -600.0, 64.0];
        v.view = [0.0, 90.0, 0.0];
        v.waypoint = Some([-150.0, 0.0, 64.0]);
        v.speed = vcod_common::pmove::SPEED_RUN;
        (bot, v)
    }

    /// A point `off` degrees right of the walker's path, 1000 out, eye high.
    fn right_of_path(v: &BotView, off: f32) -> [f32; 3] {
        let b = (90.0 - off).to_radians();
        [
            v.origin[0] + 1000.0 * b.cos(),
            v.origin[1] + 1000.0 * b.sin(),
            64.0,
        ]
    }

    /// The view yaws of `n` thinks, each cmd's keys checked to run the path.
    fn walk_looks(bot: &mut Bot, v: &mut BotView, n: usize) -> Vec<f32> {
        let mut looks = Vec::new();
        for _ in 0..n {
            let cmd = bot.think(v);
            let (look, way) = look_and_way(&cmd);
            assert!(yaw_diff(way, 90.0).abs() < 1.0, "the path: {way}");
            looks.push(look);
            v.view[1] = look;
        }
        looks
    }

    /// Walking to its post, a guard turns its view toward its side's
    /// contact within the glance cap at its turn rate, and the keys keep
    /// the path.
    #[test]
    fn a_walker_to_its_post_glances_at_the_contact() {
        let (mut bot, mut v) = walker_to_post();
        assert!(bot.walks_in(&v) && bot.reads_contact(&v));
        v.contact = Some(seen_contact(right_of_path(&v, 30.0), 1000));
        let looks = walk_looks(&mut bot, &mut v, 8);
        assert!(looks[0] < 90.0 && looks[0] > 60.0, "{looks:?}");
        assert!((looks[7] - 60.0).abs() < 1.0, "on the contact: {looks:?}");
        assert!(bot.still_looks());
    }

    /// With no contact a walker to its post looks where the enemy comes
    /// from.
    #[test]
    fn a_walker_looks_where_the_enemy_comes_from() {
        let (mut bot, mut v) = walker_to_post();
        v.enemy_from = Some(right_of_path(&v, 30.0));
        let looks = walk_looks(&mut bot, &mut v, 8);
        assert!((looks[7] - 60.0).abs() < 1.0, "{looks:?}");
    }

    /// A contact past the glance cap (45 degrees at level 1) is not looked
    /// at: the view stays on the path.
    #[test]
    fn a_walker_glances_only_within_the_cap() {
        let (mut bot, mut v) = walker_to_post();
        v.contact = Some(seen_contact(right_of_path(&v, 60.0), 1000));
        let looks = walk_looks(&mut bot, &mut v, 8);
        assert!(looks.iter().all(|l| (l - 90.0).abs() < 0.01), "{looks:?}");
    }

    /// A contact behind a walker, past its glance cap, starts no look: on
    /// its post, after the hold a started look would have spent, the guard
    /// turns to it.
    #[test]
    fn a_contact_past_the_cap_is_looked_at_on_the_post() {
        let (mut bot, mut v) = walker_to_post();
        let at = right_of_path(&v, -120.0);
        v.contact = Some(seen_contact(at, 1000));
        walk_looks(&mut bot, &mut v, 8);
        assert!(!bot.still_looks(), "no look while walking");
        bot.clock += skill::by_level(&BOARD_LOOK_HOLD_TICKS, bot.skill.level);
        let (_, mut post) = still_guard(false);
        post.contact = v.contact;
        let want = flat_yaw(post.origin, at);
        for _ in 0..40 {
            think_turn(&mut bot, &mut post);
        }
        assert!(
            yaw_diff(post.view[1], want).abs() < 0.01,
            "{} for {want}",
            post.view[1]
        );
    }

    /// A heard step's look outranks the walking contact look.
    #[test]
    fn a_heard_step_outranks_the_walking_contact_look() {
        let (mut bot, mut v) = walker_to_post();
        bot.steps = true;
        v.contact = Some(seen_contact(right_of_path(&v, 30.0), 1000));
        let b = 120f32.to_radians();
        v.step = Some([
            v.origin[0] + 300.0 * b.cos(),
            v.origin[1] + 300.0 * b.sin(),
            124.0,
        ]);
        // Under the stall window: the test's body does not move.
        let looks = walk_looks(&mut bot, &mut v, 12);
        assert!((looks[11] - 120.0).abs() < 1.0, "{looks:?}");
    }

    /// On a game of whole keys the walking look stands exactly 45 off the
    /// path, where both keys run it.
    #[test]
    fn a_whole_key_walker_glances_45_off() {
        let (mut bot, mut v) = walker_to_post();
        v.whole_keys = true;
        v.contact = Some(seen_contact(right_of_path(&v, 30.0), 1000));
        let mut last = NULL_USERCMD;
        for _ in 0..8 {
            last = bot.think(&v);
            v.view[1] = last.angles[1] as f32 / ANGLE2SHORT;
        }
        assert!((v.view[1] - 45.0).abs() < 0.01, "{}", v.view[1]);
        assert_eq!((last.forward, last.right), eyes::whole_keys(90.0, 45.0));
    }

    /// Walking to a lane's way in an attacker takes the look too.
    #[test]
    fn a_lane_walker_takes_the_walking_look() {
        let mut bot = Bot::new("allies", true, 7);
        bot.eyes = true;
        let mut v = sd_view(ObjRole::Attack);
        v.origin = [-150.0, -600.0, 64.0];
        v.lane = Some([-150.0, -300.0, 64.0]);
        assert!(bot.walks_in(&v), "on a lane");
        v.lane = None;
        assert!(!bot.walks_in(&v), "no lane");
    }

    /// The walking contact look reads `view.narrow` itself, so the driver
    /// probes the footing for it with the side watch off.
    #[test]
    fn the_walking_look_reads_footing_without_the_side_watch() {
        let (mut bot, v) = walker_to_post();
        bot.eyes = true;
        bot.eyes_parts = eyes::Parts {
            sides: false,
            ..eyes::Parts::default()
        };
        assert!(bot.walks_in(&v) && !bot.sees(eyes::Part::Sides));
        assert!(bot.reads_footing(&v), "the look on");
        bot.eyes_parts.look = false;
        assert!(!bot.reads_footing(&v), "the look off");
    }

    /// A roaming walker takes no walking contact look.
    #[test]
    fn a_roaming_walker_takes_no_contact_look() {
        let mut bot = Bot::new("allies", true, 1);
        bot.eyes = true;
        let mut v = view();
        v.waypoint = Some([0.0, 500.0, 64.0]);
        v.speed = vcod_common::pmove::SPEED_RUN;
        v.contact = Some(seen_contact([300.0, 520.0, 64.0], 1000));
        v.enemy_from = Some([300.0, 520.0, 64.0]);
        assert!(!bot.walks_in(&v));
        let looks = walk_looks(&mut bot, &mut v, 8);
        assert!(looks.iter().all(|l| (l - 90.0).abs() < 0.01), "{looks:?}");
    }

    /// With the look off a walker's cmds match its cmds with no contact and
    /// no `enemy_from`.
    #[test]
    fn walking_look_off_is_todays_walk() {
        let run = |cues: bool| {
            let (mut bot, mut v) = walker_to_post();
            bot.eyes_parts.look = false;
            if cues {
                v.contact = Some(seen_contact(right_of_path(&v, 30.0), 1000));
                v.enemy_from = Some(right_of_path(&v, 20.0));
            }
            (0..40)
                .map(|_| {
                    let cmd = bot.think(&v);
                    v.view[1] = cmd.angles[1] as f32 / ANGLE2SHORT;
                    cmd
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(run(true), run(false));
    }
}
