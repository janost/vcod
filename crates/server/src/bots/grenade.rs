//! The grenade stage machine: when a frag goes, where it lobs, the cook and the switch back.

use super::*;
use vcod_common::fguard;

/// A frag goes at a target this close and no further, and no nearer than
/// `GRENADE_MIN`, inside which the 350-unit blast takes a third or more of
/// the thrower's health too; before a lob is probed the view turns
/// `LOB_DEG` over the line to it at the longest range.
pub(super) const GRENADE_RANGE: f32 = 800.0;
pub(super) const GRENADE_MIN: f32 = 250.0;
const LOB_DEG: f32 = 25.0;
/// A probed lob's frag goes off this near its target or is not thrown;
/// a throw is flown in full only when its arc, unhindered, comes down
/// this near the range (`Server::lob_probe`).
pub(crate) const LOB_MISS: f32 = 150.0;
pub(crate) const LOB_REACH_SLACK: f32 = 250.0;
/// A teammate is kept out of the blast for this many seconds of his pace,
/// and a body out of the throw's early arc by this much all round, as it
/// may step in before the release.
pub(crate) const MATE_LEAD_S: u32 = 2;
pub(crate) const LOB_BODY_GROW: f32 = 24.0;
/// A throw turned away from a close enemy with no clear lob found goes
/// this high (wire pitch, up). A release waits for a clear lob and the view
/// within `LOB_SLACK` of it, else within `AWAY_DEG` of the throw's yaw,
/// `AWAY_TICKS` at most (twice that for a CoD2 frag turned away).
const AWAY_PITCH: f32 = -30.0;
const AWAY_DEG: f32 = 30.0;
const AWAY_TICKS: u32 = 16;
/// Ticks past the hold a frag waits for its pin ([`BotView::grenade_ready`])
/// before it is put back: the raise and the pullback take 17 at most.
const PIN_WAIT_TICKS: u32 = 30;
/// A UO cook's hold: `COOK_TICKS` plus a draw under `COOK_SPREAD`, the
/// sight button down from `COOK_SPOON_AFTER` ticks in (`Bot::think_grenade`).
const COOK_TICKS: u32 = 24;
const COOK_SPREAD: u32 = 10;
const COOK_SPOON_AFTER: u32 = 4;
/// The most of a UO fuse a bot's cook burns before the release: the
/// longest spooned hold and the longest wait for the view after it.
pub(crate) const COOK_MOST_MS: i32 =
    ((COOK_TICKS + COOK_SPREAD - 1 - COOK_SPOON_AFTER + AWAY_TICKS) * FRAME_MS as u32) as i32;
/// What the spooned hold burns on the mean, the view already on the lob:
/// where the probe looks for the burst.
pub(crate) const COOK_MEAN_MS: i32 =
    ((COOK_TICKS + COOK_SPREAD / 2 - COOK_SPOON_AFTER) * FRAME_MS as u32) as i32;
/// A frag let go is reckoned live this many thinks, 4 s, past a 3.5 s
/// fuse: the thrower keeps off where it went.
pub(super) const OWN_FRAG_TICKS: u32 = 80;
/// The widest blast of a stock frag, units: CoD1's and UO's.
pub(super) const MOST_BLAST: f32 = 350.0;
/// A turned-away throw is probed at a spot this far off along its yaw.
const AWAY_REACH: f32 = 400.0;
/// A release on a probed lob waits until the view is this near it in
/// pitch and yaw, under a lob step of the probe.
pub(crate) const LOB_SLACK: f32 = 2.0;
/// A death this near a charge was in its room or the bunker over it: the
/// room is held ([`Bot::room_frag`]).
const BAS_ROOM: f32 = 300.0;
/// A held room's frag may go off this far off its charge across, and this
/// far up or down (`Server::lob_probe`): in the room, not on its roof.
pub(crate) const ROOM_MISS: f32 = BAS_ROOM;
pub(crate) const ROOM_DEPTH: f32 = 64.0;

/// Whether the body may start a throw: not deployed, on no ladder, under
/// `THROW_SPEED` and its eye settled.
pub(super) fn at_rest_to_throw(view: &BotView) -> bool {
    !view.deployed && !view.on_ladder && view.speed < super::walk::THROW_SPEED && view.eye_settled
}

/// A probed lob answers again for `LOB_KEEP_MS` while the thrower stays
/// within `LOB_KEEP_MOVE` of where it was probed from and the target within
/// `LOB_KEEP_TARGET` ([`Bot::kept_lob`]). A thrower that walks or slows
/// flew every pitch afresh each tick, the most costly ticks of a fight.
/// The stance and a room probe's waypoint are not in the key: a kept
/// failure only delays a throw, and a kept lob in hand only steers the view.
const LOB_KEEP_MS: i32 = 200;
const LOB_KEEP_MOVE: f32 = 8.0;
const LOB_KEEP_TARGET: f32 = 16.0;

/// What a lob was probed for and what it found ([`Bot::keep_lob`]).
#[derive(Clone, Copy)]
pub(super) struct ProbedLob {
    at_ms: i32,
    from: [f32; 3],
    target: [f32; 3],
    weapon: u8,
    room: bool,
    under_way: bool,
    lob: Option<[f32; 2]>,
}

/// Whom a throw under way goes at ([`Bot::throw_enemy`]).
#[derive(Clone, Copy)]
pub(super) enum ThrowFor {
    /// Any enemy in sight (a stage set by hand in a test).
    Any,
    /// The enemy in this slot while in sight, else where he was last seen.
    Enemy(usize),
    /// A lost enemy's spot, whoever comes into sight.
    Spot,
}

/// Where a retaker's retake frag ([`Bot::retake_frag`]) stands this life.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RetakeHand {
    /// No throw of it started.
    Ready,
    /// Its throw is under way: the frag is in the hand.
    Held,
    /// It left the hand.
    Out,
    /// Its throw was put back or cut short.
    Back,
}

/// Why a bot dealt a retake frag did not start its throw on a think, in
/// the order the throw's own checks run: the `sd retake-why` diagnosis.
#[cfg(any(test, feature = "testing"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FragBlock {
    /// The think never reached the throw (a throw under way, a death, a
    /// seat, the fight).
    Other,
    /// The objective's own think took the tick.
    Objective,
    /// Off its gather node.
    Away,
    /// An enemy in sight, or another throw spot came first.
    Fight,
    /// The point under `GRENADE_MIN` or past `GRENADE_RANGE`.
    Range,
    /// Cooldown, a switch, a bipod, a ladder, no frag, or not shooting.
    Busy,
    /// The body moving or its eye not settled.
    Rest,
    /// No clear lob from the room's probe.
    Lob,
    /// Nothing held it: the throw starts.
    Starts,
}

#[cfg(any(test, feature = "testing"))]
impl FragBlock {
    pub(crate) const ALL: [FragBlock; 9] = [
        FragBlock::Other,
        FragBlock::Objective,
        FragBlock::Away,
        FragBlock::Fight,
        FragBlock::Range,
        FragBlock::Busy,
        FragBlock::Rest,
        FragBlock::Lob,
        FragBlock::Starts,
    ];
}

pub(super) enum Stage {
    Wander,
    ToGrenade,
    /// The pullback held `left` more ticks; from `spoon` ticks left the
    /// sight button is held too, which starts a UO fuse.
    Cook {
        left: u32,
        spoon: u32,
    },
    /// The throw is let go; hold the rifle byte until `ps.weapon` follows
    /// and the frag has left the hand ([`BotView::grenade_leaving`]).
    BackToRifle {
        weapon: u8,
    },
}

impl Bot {
    /// Whether the server should probe [`BotView::lob`] this tick: a throw
    /// may start, or one is in hand and not yet out. Before one, only a
    /// body at rest ([`at_rest_to_throw`]) or a held room's wait reads the
    /// answer: a fight's strafing thrower flew every pitch each tick for
    /// nothing.
    pub(crate) fn wants_lob(&self, view: &BotView) -> bool {
        self.shoot
            && view.grenade.is_some()
            && self.throw_target(view).is_some()
            && match self.stage {
                Stage::Wander => {
                    self.grenade_cooldown <= 1
                        && (at_rest_to_throw(view) || self.room_frag(view).is_some())
                }
                Stage::ToGrenade | Stage::Cook { .. } => true,
                Stage::BackToRifle { .. } => false,
            }
    }

    /// The last probe's answer for a lob of `weapon` at `target` (by a
    /// room's probe when `room`) at `now`, while it still answers
    /// ([`LOB_KEEP_MS`]): before a throw only a failed one, so no throw
    /// starts on a kept lob; with a throw in hand any, but for the release,
    /// whose lob is always probed afresh.
    pub(crate) fn kept_lob(
        &self,
        view: &BotView,
        weapon: u8,
        target: [f32; 3],
        room: bool,
        now: i32,
    ) -> Option<Option<[f32; 2]>> {
        let k = self.probed_lob?;
        let under_way = !matches!(self.stage, Stage::Wander);
        let release = matches!(self.stage, Stage::Cook { left, .. } if left <= 1);
        (k.under_way == under_way
            && (under_way || k.lob.is_none())
            && !release
            && k.weapon == weapon
            && k.room == room
            && (0..LOB_KEEP_MS).contains(&(now - k.at_ms))
            && dist_sq(view.origin, k.from) <= LOB_KEEP_MOVE * LOB_KEEP_MOVE
            && dist_sq(target, k.target) <= LOB_KEEP_TARGET * LOB_KEEP_TARGET)
            .then_some(k.lob)
    }

    /// Records a probe's answer `lob` for [`Bot::kept_lob`]; a found one
    /// before a throw is never handed back, but ends an older failure.
    pub(crate) fn keep_lob(
        &mut self,
        view: &BotView,
        weapon: u8,
        target: [f32; 3],
        room: bool,
        now: i32,
        lob: Option<[f32; 2]>,
    ) {
        self.probed_lob = Some(ProbedLob {
            at_ms: now,
            from: view.origin,
            target,
            weapon,
            room,
            under_way: !matches!(self.stage, Stage::Wander),
            lob,
        });
    }

    /// What a throw goes at: a turned-away throw's spot `AWAY_REACH` off
    /// along its yaw; with a throw under way the enemy in sight, else
    /// where it was last seen; before one, [`Bot::throw_spot`]. A frag let
    /// go along the view once the enemy had stepped behind cover struck
    /// the cover and rolled back.
    pub(crate) fn throw_target(&self, view: &BotView) -> Option<[f32; 3]> {
        if let Some(yaw) = self.throw_away {
            let (s, c) = yaw.to_radians().sin_cos();
            let [x, y, z] = view.origin;
            return Some([x + c * AWAY_REACH, y + s * AWAY_REACH, z]);
        }
        if matches!(self.stage, Stage::Wander) {
            return self.throw_spot(view);
        }
        self.throw_enemy(view).map(|e| e.origin).or(self.throw_at)
    }

    /// The enemy in sight a throw under way follows: the one it started
    /// at, none for a lost enemy's spot. A frag held for one enemy that
    /// went at another who came into sight mid-hold left on the old view,
    /// off the new lob, and killed its thrower.
    pub(super) fn throw_enemy(&self, view: &BotView) -> Option<EnemyView> {
        view.enemy.filter(|e| match self.throw_for {
            ThrowFor::Any => true,
            ThrowFor::Enemy(slot) => e.slot == slot,
            ThrowFor::Spot => false,
        })
    }

    /// Where a throw would start for, between [`GRENADE_MIN`] and
    /// [`GRENADE_RANGE`] off: an enemy after [`COVER_THROW_TICKS`] in sight
    /// with the gun free to fire and no round gone at him (behind cover, or
    /// never lined up), else the spot a seen enemy was lost at within
    /// [`LOST_THROW_TICKS`], standing or slow ([`LOST_STILL`]).
    pub(super) fn throw_spot(&self, view: &BotView) -> Option<[f32; 3]> {
        let at = match view.enemy {
            Some(e) => self
                .gun_failed
                .is_some_and(|(slot, ticks)| slot == e.slot && ticks >= COVER_THROW_TICKS)
                .then_some(e.origin)?,
            None => self
                .recall
                .filter(|r| r.seen && self.seen_speed < LOST_STILL)
                .filter(|r| {
                    let lost = self.skill.memory_ticks.saturating_sub(r.ticks);
                    (LOST_THROW_MIN..=LOST_THROW_TICKS).contains(&lost)
                })
                .map(|r| r.at)
                .or_else(|| self.room_frag(view))
                .or_else(|| self.retake_frag(view))?,
        };
        let d = dist_sq(view.origin, at);
        (d > GRENADE_MIN * GRENADE_MIN && d < GRENADE_RANGE * GRENADE_RANGE).then_some(at)
    }

    /// The charge a `bas` bot makes for to plant or defuse, when a
    /// teammate died in its room of late ([`BotView::fallen`]) and this
    /// life has thrown no frag into it yet: a defender set in the room
    /// killed attackers arriving one at a time (mp_kursk), so the frag goes in before the bot does.
    pub(super) fn room_frag(&self, view: &BotView) -> Option<[f32; 3]> {
        if !matches!(view.uo, Some(UoView::Bas(_))) {
            return None;
        }
        let Some(ObjTarget::Defuse { bomb, .. }) = self.objective_target(view) else {
            return None;
        };
        let at = bomb.origin;
        (self.room_thrown != Some(at)
            && view
                .fallen
                .iter()
                .any(|f| dist_sq(*f, at) < BAS_ROOM * BAS_ROOM))
        .then_some(at)
    }

    /// The frag the S&D retake dealt this bot ([`RetakeView::frag`]),
    /// while it stands at its gather node and this life has started no
    /// throw of it.
    pub(super) fn retake_frag(&self, view: &BotView) -> Option<[f32; 3]> {
        let r = view.sd.as_ref().filter(|_| self.retake)?.retake?;
        let at = r.frag?;
        (self.retake_thrown.is_none() && objective::at_gather(view.origin, r.gather)).then_some(at)
    }

    /// The first of the throw's checks a dealt retake frag fails on `view`
    /// (`think_wander`'s start), as of the cooldown's step.
    #[cfg(any(test, feature = "testing"))]
    pub(super) fn retake_block_of(&self, view: &BotView) -> FragBlock {
        let Some(at) = self.retake_frag(view) else {
            return FragBlock::Away;
        };
        let d = dist_sq(view.origin, at);
        if view.enemy.is_some() {
            return FragBlock::Fight;
        }
        if d <= GRENADE_MIN * GRENADE_MIN || d >= GRENADE_RANGE * GRENADE_RANGE {
            return FragBlock::Range;
        }
        if self.throw_spot(view) != Some(at) {
            return FragBlock::Fight;
        }
        if !self.shoot
            || view.grenade.is_none()
            || self.grenade_cooldown != 0
            || self.switch_to.is_some()
            || view.deployed
            || view.on_ladder
        {
            return FragBlock::Busy;
        }
        if view.speed >= super::walk::THROW_SPEED || !view.eye_settled {
            return FragBlock::Rest;
        }
        match view.lob {
            None => FragBlock::Lob,
            Some(_) => FragBlock::Starts,
        }
    }

    /// What kept the last think from starting a dealt retake frag.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn retake_block(&self) -> FragBlock {
        self.retake_block
    }

    /// This life's retake frag, for the driver's hold of the thrower's go.
    pub(crate) fn retake_hand(&self) -> RetakeHand {
        match self.retake_thrown {
            None => RetakeHand::Ready,
            Some(_) if self.retake_out => RetakeHand::Out,
            at @ Some(_) if self.throw_at == at && self.in_throw() => RetakeHand::Held,
            Some(_) => RetakeHand::Back,
        }
    }

    /// Whether a throw at `at` is a held room's frag or a retake's, which
    /// the room's probe flies: one the bot would start, or the one under
    /// way.
    pub(crate) fn room_throw(&self, view: &BotView, at: [f32; 3]) -> bool {
        let under_way = !matches!(self.stage, Stage::Wander);
        self.room_frag(view) == Some(at)
            || self.retake_frag(view) == Some(at)
            || under_way && (self.room_thrown == Some(at) || self.retake_thrown == Some(at))
    }

    /// The view through a throw: up over the enemy in sight, or where it
    /// was last seen, by a lob that grows with the range, else held where
    /// it is. Zero angles here would throw the frag wherever `delta_angles`
    /// points, often into a wall at the thrower's feet. Once the frag is
    /// let go it is held too: a CoD4 frag leaves `fireDelay` (113 ms) after
    /// the release, along a later cmd's view (cod4-combat.md 10.1).
    pub(super) fn lob_angles(&self, view: &BotView) -> [i32; 3] {
        let aim = match self.throw_target(view) {
            _ if matches!(self.stage, Stage::BackToRifle { .. }) => {
                [yaw_diff(view.view[0], 0.0), view.view[1]]
            }
            // The throw leaves along the aim, the view and the gun's
            // offset off it, as a round does ([`BotView::gun_offset`]).
            Some(_) if let Some(aim) = view.lob => {
                let g = view.gun_offset;
                self.turn_toward(view, [aim[0] - g[0], aim[1] - g[1]])
            }
            // Turning away to throw it clear, no lob found yet: up and behind.
            _ if let Some(yaw) = self.throw_away => self.turn_toward(view, [AWAY_PITCH, yaw]),
            Some(at) => {
                let (pitch, yaw) = aim_angles(view, at);
                let range = dist_sq(view.origin, at).sqrt();
                let lob = fguard::clamp(range / GRENADE_RANGE * LOB_DEG, 5.0, LOB_DEG);
                self.turn_toward(view, [pitch - lob, yaw])
            }
            None => [yaw_diff(view.view[0], 0.0), view.view[1]],
        };
        cmd_angles(view, aim)
    }

    pub(super) fn think_grenade(&mut self, view: &BotView, mut cmd: UserCmd) -> UserCmd {
        if let Some(g) = view.grenade {
            cmd.weapon = g;
            if view.weapon == g {
                self.stage = if view.grenade_cooks {
                    // UO's fuse starts at the sight button's edge once the
                    // pullback runs (coduo-movement.md 12): pressed 200 ms
                    // in and held 1 to 1.5 s, which leaves 2.5 s of a 4 s
                    // fuse for the flight.
                    let left = COOK_TICKS + (self.rand() % COOK_SPREAD as i32) as u32;
                    Stage::Cook {
                        left,
                        spoon: left - COOK_SPOON_AFTER,
                    }
                } else {
                    // No cook exists in 1.1 (combat doc 1.11): the release
                    // throws, so the hold is only long enough to look like
                    // a throw, not a cook.
                    let left = 6 + (self.rand() % 8) as u32;
                    Stage::Cook { left, spoon: 0 }
                };
            }
            return cmd;
        }
        self.stage = Stage::Wander;
        cmd
    }

    pub(super) fn think_cook(
        &mut self,
        view: &BotView,
        mut cmd: UserCmd,
        left: u32,
        spoon: u32,
    ) -> UserCmd {
        if let Some(g) = view.grenade {
            cmd.weapon = g;
        }
        if view.weapon != cmd.weapon || !view.playing {
            return cmd;
        }
        // A frag that can neither go back nor go off in the hand (CoD2's).
        let keeps = !view.frag_put_back && !view.grenade_cooks;
        // An enemy closed inside the blast during the hold: the frag goes
        // the other way, high, once the view has come round. A UO frag
        // cooks on in the hand meanwhile, with 2.5 s and more left.
        let close = view
            .enemy
            .is_some_and(|e| dist_sq(view.origin, e.origin) < GRENADE_MIN * GRENADE_MIN);
        if left <= 1
            && self.throw_away.is_none()
            && let Some(e) = view.enemy.filter(|_| close)
        {
            self.throw_away = Some(aim_angles(view, e.origin).1 + 180.0);
            if keeps {
                self.held_over = 0;
            }
        }
        // The release waits for the view to come round onto the throw: a
        // new target late in the hold turns it at the usual rate, and a
        // frag let go on the old heading hit the wall beside the thrower.
        // A probed lob is waited for in pitch too: its flight is the only
        // one known clear, and one let go 16 degrees over it struck the
        // wall above the enemy and rolled back past the thrower.
        let target = self.throw_target(view);
        let lob = view.lob.filter(|_| target.is_some());
        let yaw = lob
            .map(|l| l[1])
            .or(self.throw_away)
            .or_else(|| target.map(|at| aim_angles(view, at).1));
        // No clear lob at the target yet: hold on for one.
        let blocked = target.is_some() && view.lob.is_none();
        let off = match lob {
            Some(l) => {
                let g = view.gun_offset;
                yaw_diff(l[0], yaw_diff(view.view[0] + g[0], 0.0)).abs() > LOB_SLACK
                    || yaw_diff(l[1], view.view[1] + g[1]).abs() > LOB_SLACK
            }
            None => yaw.is_some_and(|y| yaw_diff(y, view.view[1]).abs() > AWAY_DEG),
        };
        // The pin is not out yet, or the pullback's `holdFireTime` not run:
        // the trigger stays down. A release before it waits for the pin
        // in pmove, and the next tick's switch to the rifle cancelled the
        // throw: 1.1's hold of 6 to 13 ticks from the switch is shorter
        // than the 0.25 s raise and 0.6 s hold, and 30 of 31 frags never
        // left the hand.
        let pinned = left <= 1 && !view.grenade_ready;
        if pinned {
            self.pin_wait += 1;
        }
        // Turned away, a frag that keeps waits twice as long: the slowest
        // skill takes 19 ticks for half a turn, and one let go on the way
        // flies where nothing was probed.
        let wait = match self.throw_away {
            Some(_) if keeps => 2 * AWAY_TICKS,
            _ => AWAY_TICKS,
        };
        let turning = left <= 1 && !pinned && self.held_over < wait && (blocked || off);
        if turning {
            self.held_over += 1;
        }
        // Still no clear lob, or the view off it, once the wait is out: a
        // frag with no fuse running is put back, the switch cancelling the
        // pullback with the clip unspent (cod11-combat.md 1.14). One let go
        // anyway met the wall the probe saw and came back at the thrower.
        let mut put_back = if pinned {
            self.pin_wait > PIN_WAIT_TICKS
        } else {
            left <= 1 && !turning && (blocked || off) && !view.grenade_cooks
        };
        // A CoD2 frag cannot be put back: it turns away for one more wait,
        // to the throw [`away`] finds. A cooking one goes on the line
        // (traps.md, Bots).
        if put_back && !pinned && !view.frag_put_back {
            put_back = false;
            if self.throw_away.is_none() {
                let yaw = target.map_or(view.view[1], |at| aim_angles(view, at).1);
                self.throw_away = Some(yaw + 180.0);
                self.held_over = 0;
                cmd.buttons = msg::BUTTON_ATTACK;
                self.stage = Stage::Cook { left: 1, spoon };
                return cmd;
            }
        }
        if put_back {
            self.end_throw();
            cmd.weapon = self.rifle;
            self.stage = Stage::BackToRifle { weapon: self.rifle };
            return cmd;
        }
        if left > 1 || turning || pinned {
            cmd.buttons = msg::BUTTON_ATTACK;
            if left <= spoon {
                cmd.buttons |= msg::BUTTON_ADS;
            }
            self.stage = Stage::Cook {
                left: left.saturating_sub(1).max(1),
                spoon,
            };
        } else {
            if self.throw_at.is_some() && self.throw_at == self.room_thrown {
                self.room_throws += 1;
            }
            if self.throw_at.is_some() && self.throw_at == self.retake_thrown {
                self.retake_out = true;
            }
            // A frag that had to go left along its probe's yaw ([`away`]).
            if let (Some(yaw), Some(lob)) = (&mut self.throw_away, lob)
                && keeps
            {
                *yaw = lob[1];
            }
            self.own_frag = self.throw_target(view).map(|at| (at, OWN_FRAG_TICKS));
            self.end_throw();
            // The release; the next stage walks the byte back to the rifle.
            self.throws += 1;
            self.want_yell(yell::Yell::Grenade);
            log::debug!(
                "{} throws from {:?}, enemy {:?} at {:.0}, view {:?}",
                self.name,
                view.origin.map(|x| x.round()),
                view.enemy.map(|e| e.origin.map(|x| x.round())),
                view.enemy
                    .map_or(-1.0, |e| dist_sq(view.origin, e.origin).sqrt()),
                view.view.map(|x| x.round()),
            );
            self.stage = Stage::BackToRifle { weapon: self.rifle };
        }
        cmd
    }

    /// A throw is out, put back or cut short by a death: nothing of it
    /// carries over to the next.
    pub(super) fn end_throw(&mut self) {
        self.throw_away = None;
        self.held_over = 0;
        self.pin_wait = 0;
        self.throw_at = None;
        self.throw_for = ThrowFor::Any;
    }

    pub(super) fn think_back(&mut self, view: &BotView, mut cmd: UserCmd, weapon: u8) -> UserCmd {
        cmd.weapon = weapon;
        if view.weapon == weapon && !view.grenade_leaving {
            self.stage = Stage::Wander;
        }
        cmd
    }
}
/// An enemy in sight this many ticks the gun was free and sent no round is
/// thrown at; one lost from sight between these ticks ago is thrown at
/// where he went ([`Bot::throw_spot`]).
const COVER_THROW_TICKS: u32 = 20;
const LOST_THROW_MIN: u32 = 4;
const LOST_THROW_TICKS: u32 = 60;
/// ...if he was slower than this when lost, units/s: a frag at the spot a
/// runner left lands where he no longer is.
const LOST_STILL: f32 = 100.0;

/// A frag throw as CoD2's and CoD4's lob flies it ([`lob`]): from the eye
/// `from` at `projectileSpeed` along the view, `projectileSpeedUp` up and
/// CoD4's `projectileSpeedForward` along the view's flat heading, and the
/// part of the thrower's own `velocity` along that, which both engines add.
/// Its `explosionRadius`, the thrower's origin it must go
/// off that far from, and the other live bodies' boxes, grown by
/// [`LOB_BODY_GROW`] (their own size for [`away`]). It goes
/// off `fuse_ms` after the release, or as early as `fuse_early_ms` when the
/// hand burns the fuse (a CoD4 cook), and is flown `aim_ms` (its whole
/// fuse) for where it lands: a steep lob's cooked frag goes off in the air
/// over its target. It bounces off a surface of type `t`
/// by `bounce[t]` (`parallelBounce`, `perpendicularBounce`) and is gone on
/// one of the `gone` surface flags. A throw that `lands` (a smoke, whose
/// cloud a bot lays on the line however far it rolls on) is flown only to
/// where it first meets the world.
pub(crate) struct Lob {
    pub(crate) from: glam::Vec3,
    pub(crate) thrower: glam::Vec3,
    pub(crate) speed: f32,
    pub(crate) speed_up: f32,
    pub(crate) speed_forward: f32,
    pub(crate) velocity: glam::Vec3,
    pub(crate) fuse_ms: i32,
    pub(crate) fuse_early_ms: i32,
    pub(crate) aim_ms: i32,
    pub(crate) radius: f32,
    pub(crate) bodies: Vec<(glam::Vec3, glam::Vec3)>,
    pub(crate) bounce: [(f32, f32); 32],
    pub(crate) gone: u32,
    pub(crate) lands: bool,
}

/// The world a frag's flight meets from one point to the next, as the
/// engine's missile trace has it without the bodies.
pub(crate) type FragTrace<'a> =
    dyn Fn(glam::Vec3, glam::Vec3) -> vcod_common::collision::Trace + 'a;

/// A [`flight`]: where the frag stands after each frame, and where it
/// first met the world, if it did.
pub(crate) struct Flight {
    pub(crate) path: Vec<glam::Vec3>,
    pub(crate) landed: Option<glam::Vec3>,
}

/// A body met this early in a lob's flight, before it lands, turns it back
/// at the thrower.
const BODY_ARC_S: f32 = 1.5;
/// A bouncing frag whose step ends in the air or on a floor looks this far
/// down for the floor and rides this high over it (cod2-combat.md 9.4,
/// cod4-combat.md 10.2).
const FLOOR_SNAP: f32 = 1.5;

/// A server frame, s.
const STEP_S: f32 = FRAME_MS as f32 / 1000.0;

/// The last of `frames` in which the free arc from `from` at `velocity`,
/// stepped as [`flight`] steps it, comes within `reach` of `aim`.
fn last_by(
    from: glam::Vec3,
    velocity: glam::Vec3,
    frames: usize,
    aim: glam::Vec3,
    reach: f32,
) -> Option<usize> {
    let (mut at, mut v) = (from, velocity);
    let mut last = None;
    for i in 0..frames {
        let next = at + v * STEP_S - glam::Vec3::Z * 400.0 * STEP_S * STEP_S;
        let leg = next - at;
        let along = fguard::clamp(
            (aim - at).dot(leg) / leg.length_squared().max(1e-6),
            0.0,
            1.0,
        );
        if (at + leg * along).distance(aim) <= reach {
            last = Some(i);
        }
        (at, v.z) = (next, v.z - 800.0 * STEP_S);
    }
    last
}

/// Where a frag thrown from `from` at `velocity` stands after each server
/// frame of [`Lob::fuse_ms`], and on to [`Lob::aim_ms`] until it lands:
/// `G_RunMissile`'s step under
/// `TR_GRAVITY`'s 800 and `G_BounceMissile`'s bounce off the world, as
/// CoD2's (`Cod2Level::bounce_missile`) and CoD4's (`Cod4Level::bounce_missile`) run
/// them. Each step that ends in the air or on a floor is set onto a floor
/// within [`FLOOR_SNAP`] under it. A bounce mirrors the velocity at the
/// contact in the surface, scales it by the surface's factors mixed by how
/// squarely it struck, and starts the next step a tenth of the normal off
/// (never up); under 20 on a floor the frag lies there and the flight ends
/// early; one that [`Lob::lands`] ends where it first meets the world.
/// None when it meets a body before it lands, in its first [`BODY_ARC_S`],
/// goes out on a `gone` surface, or comes within [`Lob::radius`] of the
/// thrower on a frame of `clear` (a [`lob`]'s window, where that throw is
/// lost anyway); and with `aim`, as soon as it can only land farther than
/// [`LOB_MISS`] from it.
pub(crate) fn flight(
    trace: &FragTrace<'_>,
    throw: &Lob,
    from: glam::Vec3,
    velocity: glam::Vec3,
    clear: Option<std::ops::RangeInclusive<usize>>,
    aim: Option<glam::Vec3>,
) -> Option<Flight> {
    use glam::Vec3;
    let frames_of = |ms: i32| (ms.max(0) as u32).div_ceil(FRAME_MS as u32).max(1) as usize;
    let (fuse, frames) = (
        frames_of(throw.fuse_ms),
        frames_of(throw.fuse_ms.max(throw.aim_ms)),
    );
    // The frames in which the arc is by the aim, up to the last.
    let by_aim = match aim {
        Some(aim) => last_by(from, velocity, frames, aim, LOB_MISS + FLOOR_SNAP + 1.0)? + 1,
        None => frames,
    };
    let mut out = Vec::with_capacity(frames);
    let mut landed = None;
    let (mut at, mut v) = (from, velocity);
    let near = |i: usize, at: Vec3| {
        clear.as_ref().is_some_and(|w| w.contains(&i)) && at.distance(throw.thrower) <= throw.radius
    };
    for i in 0..frames {
        if let Some(&last) = out.last()
            && near(i - 1, last)
        {
            return None;
        }
        if i >= fuse && landed.is_some() {
            break;
        }
        // Off the aim for good, unless the frag went off by it in the air.
        if i >= by_aim && landed.is_none() {
            let burst = clear.as_ref().and_then(|w| out.get(*w.end()));
            if !burst
                .zip(aim)
                .is_some_and(|(b, aim)| aim.distance(*b) < LOB_MISS)
            {
                return None;
            }
        }
        let next = at + v * STEP_S - Vec3::Z * 400.0 * STEP_S * STEP_S;
        let mut tr = trace(at, next);
        let body = landed.is_none()
            && (i as f32 * STEP_S) < BODY_ARC_S
            && (throw.bodies.iter())
                .filter_map(|&(lo, hi)| crate::game::combat::ray_box(at, next, lo, hi))
                .any(|f| f < tr.fraction);
        if body {
            return None;
        }
        let mut stop = at.lerp(next, tr.fraction);
        if tr.fraction >= 1.0 || tr.normal.z > 0.7 {
            let below = stop - Vec3::Z * FLOOR_SNAP;
            let down = trace(stop, below);
            if down.fraction < 1.0 {
                stop = stop.lerp(below, down.fraction) + Vec3::Z * FLOOR_SNAP;
                tr = down;
            }
        }
        if tr.fraction >= 1.0 {
            v.z -= 800.0 * STEP_S;
            at = stop;
            out.push(at);
            continue;
        }
        if tr.surface_flags & throw.gone != 0 {
            return None;
        }
        if landed.is_none() && aim.is_some_and(|aim| stop.distance(aim) >= LOB_MISS) {
            return None;
        }
        landed.get_or_insert(stop);
        if throw.lands {
            out.push(stop);
            break;
        }
        // The velocity at the contact, read at the frame's time times the
        // trace's fraction (a floor snap's trace's own).
        let hit = Vec3::new(v.x, v.y, v.z - 800.0 * STEP_S * tr.fraction);
        let n = tr.normal;
        let dot = hit.dot(n);
        let mut mirrored = hit - n * (2.0 * dot);
        let speed = hit.length();
        if speed > 0.0 && dot <= 0.0 {
            let (along, across) = throw.bounce[((tr.surface_flags >> 20) & 0x1f) as usize];
            mirrored *= along + (across - along) * (dot / -speed);
        }
        if n.z > 0.7 && mirrored.length() < 20.0 {
            out.push(stop);
            break;
        }
        at = stop + Vec3::new(n.x, n.y, n.z.min(0.0)) * 0.1;
        v = mirrored;
        out.push(at);
    }
    if let Some(&last) = out.last()
        && near(out.len() - 1, last)
    {
        return None;
    }
    Some(Flight { path: out, landed })
}

/// When a frag of fuse `fuse_ms` goes off after its release, at the mean
/// and at the earliest ([`Lob::fuse_ms`], [`Lob::fuse_early_ms`]): one that
/// does not cook runs its whole fuse; one that cooks burns [`COOK_MEAN_MS`]
/// of it in the hand on the mean and [`COOK_MOST_MS`] at most, and once its
/// fuse runs in the hand (`left_ms`), what is left, less the longest wait
/// for the view.
pub(crate) fn fuse_window(fuse_ms: i32, cooks: bool, left_ms: i32) -> (i32, i32) {
    match () {
        _ if !cooks => (fuse_ms, fuse_ms),
        _ if left_ms > 0 => (left_ms, left_ms - (AWAY_TICKS * FRAME_MS as u32) as i32),
        _ => (fuse_ms - COOK_MEAN_MS, fuse_ms - COOK_MOST_MS),
    }
}

/// [`BotView::lob`] for `throw` at `target` on `trace`: of the throws from
/// 10 degrees down to 85 up, every 5, the one whose frag first lands
/// nearest `target` (goes off, if it lands after `aim_ms`), within [`LOB_MISS`],
/// with the same pitch [`LOB_SLACK`] either way also clear. A throw is
/// clear when its [`flight`] keeps it out of its radius of the thrower from
/// `fuse_early_ms` to `fuse_ms`, bounces and all, and it meets no body
/// before it lands in its first [`BODY_ARC_S`]: a CoD2 frag that struck a
/// body 100 units out came back and killed its thrower, and CoD4 frags
/// that struck cover short of their target rolled back onto theirs. As
/// (pitch, yaw), wire degrees.
pub(crate) fn lob(trace: &FragTrace<'_>, throw: &Lob, target: glam::Vec3) -> Option<[f32; 2]> {
    let to = target - throw.from;
    let yaw = to.y.atan2(to.x).to_degrees();
    let fly = |up: f32| landing(trace, throw, up, yaw, None);
    // The pitches within the miss, nearest first (the lower on a tie); the
    // first whose neighbours are clear too. Only those are flown.
    let mut near: Vec<(f32, f32)> = (-2..=17)
        .map(|i| i as f32 * 5.0)
        .filter_map(|up| {
            let at = landing(trace, throw, up, yaw, Some(target))?;
            Some((up, at.distance(target)))
        })
        .filter(|&(_, miss)| miss < LOB_MISS)
        .collect();
    near.sort_by(|a, b| a.1.total_cmp(&b.1));
    (near.into_iter())
        .find(|&(up, _)| fly(up - LOB_SLACK).is_some() && fly(up + LOB_SLACK).is_some())
        .map(|(up, _)| [-up, yaw])
}

/// [`lob`]'s answer with every pitch flown to its end, near `target` or
/// not: what the pruned search has to find.
#[cfg(test)]
pub(crate) fn lob_unpruned(
    trace: &FragTrace<'_>,
    throw: &Lob,
    target: glam::Vec3,
) -> Option<[f32; 2]> {
    let to = target - throw.from;
    let yaw = to.y.atan2(to.x).to_degrees();
    let fly = |up: f32| landing(trace, throw, up, yaw, None);
    let mut near: Vec<(f32, f32)> = (-2..=17)
        .map(|i| i as f32 * 5.0)
        .filter_map(|up| Some((fly(up)?.distance(target), up)))
        .filter(|n| n.0 < LOB_MISS && fly(n.1 - LOB_SLACK).is_some())
        .filter(|n| fly(n.1 + LOB_SLACK).is_some())
        .collect();
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    near.first().map(|n| [-n.1, yaw])
}

/// Where `throw`'s frag lands, let go `up` degrees over the flat along
/// `yaw`; None when it is not clear, or with `aim` too when it lands
/// outside [`LOB_MISS`] of it.
fn landing(
    trace: &FragTrace<'_>,
    throw: &Lob,
    up: f32,
    yaw: f32,
    aim: Option<glam::Vec3>,
) -> Option<glam::Vec3> {
    let (early, late) = window(throw);
    let v = launch(throw, up, yaw);
    let Flight { path, landed } = flight(trace, throw, throw.from, v, Some(early..=late), aim)?;
    let last = late.min(path.len() - 1);
    let clear = (early.min(last)..=last).all(|i| path[i].distance(throw.thrower) > throw.radius);
    clear.then_some(landed.unwrap_or(path[last]))
}

/// The first and the last frame `throw`'s frag may go off on, between which
/// it must be clear.
fn window(throw: &Lob) -> (usize, usize) {
    let frame = |ms: i32| (ms.max(0) / FRAME_MS).max(1) as usize - 1;
    (
        frame(throw.fuse_early_ms.min(throw.fuse_ms)),
        frame(throw.fuse_ms),
    )
}

/// What `throw` leaves the hand at, `up` degrees over the flat along `yaw`:
/// the toss, truncated, and the thrower's velocity along it
/// (`Cod2Level::grenade_fire`, CoD4's `thrower_push`).
fn launch(throw: &Lob, up: f32, yaw: f32) -> glam::Vec3 {
    let (sy, cy) = yaw.to_radians().sin_cos();
    let (sp, cp) = up.to_radians().sin_cos();
    let mut toss = glam::Vec3::new(cp * cy, cp * sy, sp) * throw.speed;
    toss.z += throw.speed_up;
    toss += glam::Vec3::new(cy, sy, 0.0) * throw.speed_forward;
    let along = toss.normalize_or_zero();
    toss.trunc() + along * throw.velocity.dot(along)
}

/// A throw turned away is looked for in a fan of this many degrees a step
/// about its yaw, at these degrees over the flat ([`away`]). At 163 spots on
/// three CoD2 maps where one straight behind found no lob, the fan held a
/// clear throw at every one (a flat one goes out by a door), in 1344 traces
/// at most.
const AWAY_STEP_DEG: f32 = 30.0;
const AWAY_UPS: [f32; 2] = [-AWAY_PITCH, 0.0];

/// [`BotView::lob`] for a frag that has to go and has no target: the throw
/// nearest `yaw` that is clear of the thrower as a [`lob`]'s is, let go
/// [`LOB_SLACK`] off it any way too, and does not burst where `by_mate` says
/// one stands; with none clear, one by no teammate if there is one, and of
/// those the one that goes off farthest from him.
/// Adds its traces to `traces`. As (pitch, yaw), wire degrees; None where
/// every throw meets a body.
pub(crate) fn away(
    trace: &FragTrace<'_>,
    throw: &Lob,
    yaw: f32,
    by_mate: &dyn Fn(glam::Vec3) -> bool,
    traces: &mut u32,
) -> Option<[f32; 2]> {
    let n = std::cell::Cell::new(0u32);
    let counted = |a, b| {
        n.set(n.get() + 1);
        trace(a, b)
    };
    let (early, late) = window(throw);
    // How near the thrower the frag may go off, and where it does.
    let fly = |up: f32, yaw: f32| {
        let path = flight(
            &counted,
            throw,
            throw.from,
            launch(throw, up, yaw),
            None,
            None,
        )?
        .path;
        let last = late.min(path.len() - 1);
        let near = (early.min(last)..=last)
            .map(|i| path[i].distance(throw.thrower))
            .fold(f32::INFINITY, f32::min);
        Some((near, path[last]))
    };
    let clear = |&(near, burst): &(f32, glam::Vec3)| near > throw.radius && !by_mate(burst);
    // The best of the unclear: by no teammate first, then the farthest off.
    let mut least: Option<((bool, f32), [f32; 2])> = None;
    let mut found = None;
    'fan: for k in 0..(360.0 / AWAY_STEP_DEG) as i32 {
        // 0, 1, -1, 2, -2, ... steps off the yaw.
        let step = (k + 1) / 2 * if k % 2 == 0 { -1 } else { 1 };
        let yaw = yaw + step as f32 * AWAY_STEP_DEG;
        for up in AWAY_UPS {
            let Some(f) = fly(up, yaw) else { continue };
            let slack = |d: [f32; 2]| fly(up + d[0], yaw + d[1]).is_some_and(|f| clear(&f));
            let off = [[-1.0, 0.0], [1.0, 0.0], [0.0, -1.0], [0.0, 1.0]];
            if clear(&f) && off.iter().all(|d| slack(d.map(|x| x * LOB_SLACK))) {
                found = Some([-up, yaw]);
                break 'fan;
            }
            let rank = (!by_mate(f.1), f.0);
            if least.is_none_or(|(best, _)| rank > best) {
                least = Some((rank, [-up, yaw]));
            }
        }
    }
    *traces += n.get();
    found.or(least.map(|(_, at)| at))
}

/// [`lob`], adding the traces it ran to `traces`.
pub(crate) fn lob_counted(
    trace: &FragTrace<'_>,
    throw: &Lob,
    target: glam::Vec3,
    traces: &mut u32,
) -> Option<[f32; 2]> {
    let n = std::cell::Cell::new(0u32);
    let counted = |a, b| {
        n.set(n.get() + 1);
        trace(a, b)
    };
    let lob = lob(&counted, throw, target);
    *traces += n.get();
    lob
}

/// Whether one of `mates` (team, origin) on `mine`'s side stands within
/// `radius` of `target`: with friendly fire on no frag goes there.
pub(crate) fn mate_in_blast(
    mine: Option<i32>,
    mates: impl IntoIterator<Item = (i32, glam::Vec3)>,
    target: glam::Vec3,
    radius: f32,
) -> bool {
    mates
        .into_iter()
        .any(|(t, at)| same_team(mine, Some(t)) && at.distance(target) < radius)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bots::tests::*;
    use vcod_common::net::msg::{BUTTON_ATTACK, BUTTON_USE};

    /// A throw started with the hands empty (on the way down from a CoD2
    /// climb) goes back to the gun put away: with the weapon byte left at 0
    /// the bot asked for the frag in hand from then on, and a CoD2 bot threw
    /// all it had, unaimed.
    #[test]
    fn a_throw_begun_with_empty_hands_goes_back_to_the_gun() {
        let (mut bot, mut v) = engaged(1);
        let gun = v.weapon;
        bot.think(&v);
        bot.gun_failed = Some((3, COVER_THROW_TICKS));
        bot.grenade_cooldown = 0;
        v.weapon = 0;
        v.enemy.as_mut().unwrap().origin = [500.0, 0.0, 64.0];
        v.lob = Some([-30.0, 0.0]);
        bot.think(&v);
        assert!(matches!(bot.stage, Stage::ToGrenade));
        assert_eq!(bot.rifle, gun);
    }

    /// A dead bot leaves the respawn alone until its own frag has gone off,
    /// one in the air or one it dropped live, killed with the pin out: the
    /// script may pick a spawn beside it. Any other death respawns as soon as
    /// it may, one on the way to a CoD1 frag too.
    #[test]
    fn a_dead_bot_respawns_after_its_own_frag() {
        let wait = |own: bool, stage: Stage, put_back: bool| {
            let mut bot = Bot::new("allies", true, 1);
            let mut v = view();
            v.frag_put_back = put_back;
            bot.think(&v);
            if own {
                bot.own_frag = Some(([500.0, 0.0, 64.0], OWN_FRAG_TICKS));
            }
            bot.stage = stage;
            // As CoD2 and CoD4 show a dead body: not playing either.
            (v.dead, v.playing) = (true, false);
            (1..200)
                .find(|_| bot.think(&v).buttons & BUTTON_USE != 0)
                .expect("no respawn")
        };
        let cook = |left, spoon| Stage::Cook { left, spoon };
        for (what, ticks) in [
            ("no frag", wait(false, Stage::Wander, true)),
            ("a switch to it", wait(false, Stage::ToGrenade, true)),
        ] {
            assert_eq!(ticks, RESPAWN_DELAY, "{what}");
        }
        for (what, ticks) in [
            ("in the air", wait(true, Stage::Wander, true)),
            ("1.1's hold", wait(false, cook(5, 0), true)),
            ("UO's, no fuse yet", wait(false, cook(24, 20), true)),
            ("UO's cook", wait(false, cook(10, 20), true)),
            ("CoD2's hold", wait(false, cook(5, 0), false)),
        ] {
            let late = OWN_FRAG_TICKS..OWN_FRAG_TICKS + 3;
            assert!(late.contains(&ticks), "{what}: {ticks}");
        }
    }

    /// An intermission or a spectator spell drops a throw under way, as a
    /// death does: the next level does not start on last level's frag
    /// (BUG-135).
    #[test]
    fn a_throw_under_way_ends_when_the_bot_stops_playing() {
        let mut bot = Bot::new("allies", true, 1);
        bot.stage = Stage::Cook { left: 5, spoon: 2 };
        bot.throw_at = Some([100.0, 0.0, 0.0]);
        let mut v = view();
        v.playing = false;
        bot.think(&v);
        assert!(matches!(bot.stage, Stage::Wander));
        assert_eq!(bot.throw_at, None);
    }

    /// UO's frag cooks: the sight button goes down a few ticks into the
    /// pullback, and the hold stays well inside the 4 s fuse.
    #[test]
    fn a_uo_frag_is_spooned_after_the_pullback() {
        let mut bot = Bot::new("allies", true, 7);
        let mut v = view();
        v.grenade_cooks = true;
        v.weapon = 6;
        bot.stage = Stage::ToGrenade;
        let mut ticks = Vec::new();
        for _ in 0..60 {
            let cmd = bot.think(&v);
            ticks.push(cmd.buttons);
            if matches!(bot.stage, Stage::BackToRifle { .. }) {
                break;
            }
        }
        let held = ticks
            .iter()
            .filter(|b| *b & msg::BUTTON_ATTACK != 0)
            .count();
        let spoon = ticks.iter().position(|b| b & msg::BUTTON_ADS != 0);
        assert!(
            spoon.is_some_and(|i| i >= 3),
            "spooned after the pullback: {ticks:?}"
        );
        assert!(held * 50 < 2000, "held {held} ticks");
    }

    #[test]
    fn a_bot_throw_switches_to_the_frag_cooks_and_throws() {
        let mut bot = Bot::new("allies", true, 0x1234_5678);
        let mut v = view();
        v.enemy = Some(EnemyView {
            slot: 3,
            origin: [300.0, 0.0, 40.0],
            eye: [300.0, 0.0, 40.0],
            velocity: [0.0; 3],
            slow: 0,
            beside: 0,
        });
        // The server's probe found the flight clear.
        v.lob = Some([-12.0, 0.0]);
        // Grind until the grenade machine starts; the cooldown is short with
        // a live enemy this close.
        let mut switched = None;
        let mut held = false;
        let mut released = false;
        for _ in 0..600 {
            let cmd = bot.think(&v);
            // The real sim follows the byte; the fake view does the same.
            v.weapon = cmd.weapon;
            if cmd.weapon == 6 {
                switched = Some(cmd.weapon);
                held |= cmd.buttons & BUTTON_ATTACK != 0;
            }
            if held && cmd.weapon == 6 && cmd.buttons & BUTTON_ATTACK == 0 {
                released = true;
            }
        }
        assert!(switched.is_some(), "the bot never switched to the frag");
        assert!(held, "the pullback never held the trigger");
        assert!(released, "the cooked throw never released");
    }

    /// The hold runs out before the raise and the pullback's
    /// `holdFireTime` have: the trigger stays down until the pin is out,
    /// and only then comes up. Let go early, the throw waited for the pin
    /// and the next tick's switch to the rifle cancelled it.
    #[test]
    fn a_frag_is_held_until_its_pin_is_out() {
        let mut bot = Bot::new("allies", true, 1);
        let mut v = view();
        v.weapon = 6;
        v.view = [-12.0, 0.0, 0.0];
        v.enemy = Some(EnemyView {
            slot: 3,
            origin: [300.0, 0.0, 40.0],
            eye: [300.0, 0.0, 40.0],
            velocity: [0.0; 3],
            slow: 0,
            beside: 0,
        });
        v.lob = Some([-12.0, 0.0]);
        v.grenade_ready = false;
        bot.stage = Stage::Cook { left: 1, spoon: 0 };
        for _ in 0..10 {
            let cmd = bot.think(&v);
            assert_ne!(cmd.buttons & BUTTON_ATTACK, 0, "let go on the pin");
            assert_eq!(cmd.weapon, 6);
        }
        v.grenade_ready = true;
        bot.take_yell();
        let cmd = bot.think(&v);
        assert_eq!(cmd.buttons & BUTTON_ATTACK, 0, "held past the pin");
        assert_eq!(bot.throws(), 1);
        assert_eq!(bot.take_yell(), Some(yell::Yell::Grenade));
    }

    /// The view on the lob with the gun kicked 17 degrees up off it (a
    /// blast's knock): the release waits until the view plus the offset is
    /// on the lob. UO mp_cassino seed 13 let go there, the frag went up
    /// at 87 degrees and came down on its thrower.
    #[test]
    fn a_throw_waits_for_the_aim_not_the_view() {
        let mut bot = Bot::new("allies", true, 1);
        let mut v = view();
        v.weapon = 6;
        v.view = [-70.0, 173.0, 0.0];
        v.gun_offset = [-17.0, 0.0];
        v.enemy = Some(EnemyView {
            slot: 3,
            origin: [-300.0, 40.0, 40.0],
            eye: [-300.0, 40.0, 40.0],
            velocity: [0.0; 3],
            slow: 0,
            beside: 0,
        });
        v.lob = Some([-70.0, 173.0]);
        bot.stage = Stage::Cook { left: 1, spoon: 0 };
        let cmd = bot.think(&v);
        assert_ne!(cmd.buttons & BUTTON_ATTACK, 0, "let go off the aim");
        let pitch = cmd.angles[0] as f32 / ANGLE2SHORT;
        assert!(pitch > -70.0, "the view goes down under the kick: {pitch}");
        v.view = [-53.0, 173.0, 0.0];
        let cmd = bot.think(&v);
        assert_eq!(cmd.buttons & BUTTON_ATTACK, 0, "held on the aim");
    }

    /// A pin that never comes out (the raise refused) puts the frag back.
    #[test]
    fn a_frag_whose_pin_never_comes_out_is_put_back() {
        let mut bot = Bot::new("allies", true, 1);
        bot.rifle = 10;
        let mut v = view();
        v.weapon = 6;
        v.view = [-12.0, 0.0, 0.0];
        v.enemy = Some(EnemyView {
            slot: 3,
            origin: [300.0, 0.0, 40.0],
            eye: [300.0, 0.0, 40.0],
            velocity: [0.0; 3],
            slow: 0,
            beside: 0,
        });
        v.lob = Some([-12.0, 0.0]);
        v.grenade_ready = false;
        bot.stage = Stage::Cook { left: 1, spoon: 0 };
        for _ in 0..=PIN_WAIT_TICKS + 1 {
            bot.think(&v);
        }
        assert!(matches!(bot.stage, Stage::BackToRifle { weapon: 10 }));
        assert_eq!(bot.throws(), 0);
    }

    /// Through the throw the view turns toward the enemy and up over it,
    /// never to the zero angles that threw the frag wherever
    /// `delta_angles` pointed.
    #[test]
    fn a_throw_lobs_over_the_enemy() {
        let mut bot = Bot::new("allies", true, 1);
        let mut v = view();
        v.weapon = 6;
        // The enemy 400 ahead at eye height, the view level on it: the
        // pitch rises over the line, a bounded step a tick.
        v.enemy = Some(EnemyView {
            slot: 3,
            origin: [0.0, 400.0, 64.0 + vcod_common::pmove::VIEW_STAND],
            eye: [0.0, 400.0, 64.0 + vcod_common::pmove::VIEW_STAND],
            velocity: [0.0; 3],
            slow: 0,
            beside: 0,
        });
        bot.stage = Stage::Cook { left: 20, spoon: 0 };
        let cmd = bot.think(&v);
        let pitch = cmd.angles[0] as f32 / ANGLE2SHORT;
        let yaw = cmd.angles[1] as f32 / ANGLE2SHORT;
        assert!(pitch < -10.0, "pitched up: {pitch}");
        assert!((yaw - 90.0).abs() < 1.0, "on the enemy: {yaw}");
    }

    /// An enemy that closed inside the blast during the hold: the release
    /// waits while the view comes round, then the frag goes the other way,
    /// high (the self-kills of).
    #[test]
    fn a_throw_turns_away_from_an_enemy_inside_the_blast() {
        let mut bot = Bot::new("allies", true, 1);
        let mut v = view();
        v.weapon = 6;
        v.view = [0.0, 90.0, 0.0];
        v.enemy = Some(EnemyView {
            slot: 3,
            origin: [0.0, 100.0, 64.0 + vcod_common::pmove::VIEW_STAND],
            eye: [0.0, 100.0, 64.0 + vcod_common::pmove::VIEW_STAND],
            velocity: [0.0; 3],
            slow: 0,
            beside: 0,
        });
        bot.stage = Stage::Cook { left: 1, spoon: 0 };
        let mut released = None;
        for tick in 0..30 {
            let cmd = bot.think(&v);
            v.view = [
                cmd.angles[0] as f32 / ANGLE2SHORT,
                cmd.angles[1] as f32 / ANGLE2SHORT,
                0.0,
            ];
            if cmd.buttons & BUTTON_ATTACK == 0 {
                released = Some((tick, v.view));
                break;
            }
        }
        let (tick, at) = released.expect("never thrown");
        assert!(tick > 5, "released at once, at the enemy: {at:?}");
        assert!(yaw_diff(at[1], -90.0).abs() <= AWAY_DEG + 1.0, "{at:?}");
        assert!(at[0] < -20.0, "high: {at:?}");
    }

    /// The view still high off an earlier lob when the hold runs out: the
    /// release waits for the probed lob's pitch, not only its yaw. mp_cassino
    /// on UO, a bot let go at -22 with the probe's lob at -5.75; the frag
    /// struck the wall above the enemy and its blast killed the thrower.
    #[test]
    fn a_throw_waits_for_the_lobs_pitch() {
        let mut bot = Bot::new("allies", true, 1);
        let mut v = view();
        v.weapon = 6;
        v.view = [-22.0, 6.0, 0.0];
        v.enemy = Some(EnemyView {
            slot: 3,
            origin: [270.0, -6.0, 40.0],
            eye: [270.0, -6.0, 40.0],
            velocity: [0.0; 3],
            slow: 0,
            beside: 0,
        });
        v.lob = Some([-5.75, -1.35]);
        bot.stage = Stage::Cook { left: 1, spoon: 0 };
        let mut released = None;
        for tick in 0..30 {
            let cmd = bot.think(&v);
            if cmd.buttons & BUTTON_ATTACK == 0 {
                released = Some((tick, v.view));
                break;
            }
            v.view = [
                cmd.angles[0] as f32 / ANGLE2SHORT,
                cmd.angles[1] as f32 / ANGLE2SHORT,
                0.0,
            ];
        }
        let (tick, at) = released.expect("never thrown");
        assert!(tick > 0, "let go on the old pitch: {at:?}");
        assert!(yaw_diff(at[0], -5.75).abs() <= LOB_SLACK, "{at:?}");
        assert!(yaw_diff(at[1], -1.35).abs() <= LOB_SLACK, "{at:?}");
    }

    /// The enemy steps out of sight during the hold: the frag still goes
    /// at where it was, and only by a probed lob, held until one is found.
    /// mp_cassino on UO, a bot let go along its view the tick its enemy
    /// left sight; the frag struck the cover and killed the thrower.
    #[test]
    fn a_throw_at_an_enemy_gone_from_sight_waits_for_a_lob() {
        let mut bot = Bot::new("allies", true, 1);
        let mut v = view();
        v.weapon = 6;
        v.enemy = Some(EnemyView {
            slot: 3,
            origin: [300.0, 0.0, 40.0],
            eye: [300.0, 0.0, 40.0],
            velocity: [0.0; 3],
            slow: 0,
            beside: 0,
        });
        v.lob = Some([-10.0, 0.0]);
        bot.stage = Stage::Cook { left: 3, spoon: 0 };
        bot.think(&v);
        v.enemy = None;
        v.lob = None;
        assert_eq!(bot.throw_target(&v), Some([300.0, 0.0, 40.0]));
        assert!(bot.wants_lob(&v), "the server stops probing");
        for tick in 0..4 {
            let cmd = bot.think(&v);
            assert!(cmd.buttons & BUTTON_ATTACK != 0, "let go blind at {tick}");
        }
        v.lob = Some([-10.0, 0.0]);
        v.view = [-10.0, 0.0, 0.0];
        let cmd = bot.think(&v);
        assert_eq!(cmd.buttons & BUTTON_ATTACK, 0, "never thrown on the lob");
        assert_eq!(bot.throw_target(&v), None);
    }

    /// A 1.1 frag with no clear lob once the wait is out is put back: the
    /// cmd that lets the trigger go asks for the rifle, which cancels the
    /// pullback. A UO frag, its fuse running, is let go.
    #[test]
    fn a_throw_with_no_lob_is_put_back() {
        for cooks in [false, true] {
            let mut bot = Bot::new("allies", true, 1);
            bot.rifle = 10;
            let mut v = view();
            v.weapon = 6;
            v.grenade_cooks = cooks;
            v.enemy = Some(EnemyView {
                slot: 3,
                origin: [300.0, 0.0, 40.0],
                eye: [300.0, 0.0, 40.0],
                velocity: [0.0; 3],
                slow: 0,
                beside: 0,
            });
            bot.stage = Stage::Cook { left: 1, spoon: 0 };
            let cmd = (0..=AWAY_TICKS)
                .map(|_| bot.think(&v))
                .find(|c| c.buttons & BUTTON_ATTACK == 0)
                .expect("held for good");
            assert_eq!(cmd.weapon, if cooks { 6 } else { 10 }, "cooks {cooks}");
            assert_eq!(bot.throws(), u32::from(cooks), "cooks {cooks}");
        }
    }

    /// A CoD2 frag with no clear lob once the wait is out cannot be put
    /// back: its key let go throws it. It turns round, high, away from the
    /// blocked line, and goes there after one more wait.
    #[test]
    fn a_frag_with_no_putting_back_is_turned_away_not_let_go_blind() {
        let mut bot = Bot::new("allies", true, 1);
        bot.rifle = 10;
        let mut v = view();
        v.weapon = 6;
        v.frag_put_back = false;
        v.enemy = Some(EnemyView {
            slot: 3,
            origin: [300.0, 0.0, 40.0],
            eye: [300.0, 0.0, 40.0],
            velocity: [0.0; 3],
            slow: 0,
            beside: 0,
        });
        bot.stage = Stage::Cook { left: 1, spoon: 0 };
        for tick in 0..AWAY_TICKS {
            let cmd = bot.think(&v);
            assert!(cmd.buttons & BUTTON_ATTACK != 0, "let go at {tick}");
        }
        let cmd = bot.think(&v);
        assert!(cmd.buttons & BUTTON_ATTACK != 0, "let go blind");
        assert_eq!(cmd.weapon, 6, "no putting back");
        let away = bot.throw_away.expect("turned away");
        assert!(
            yaw_diff(away, 0.0).abs() > 179.0,
            "away from the enemy: {away}"
        );
        // A clear throw off to the side: it goes there, and the bot keeps
        // off the frag along that yaw.
        v.lob = Some([0.0, 90.0]);
        v.view = [0.0, 90.0, 0.0];
        let cmd = (0..=AWAY_TICKS)
            .map(|_| bot.think(&v))
            .find(|c| c.buttons & BUTTON_ATTACK == 0)
            .expect("held for good");
        assert_eq!(cmd.weapon, 6);
        assert_eq!(bot.throws(), 1);
        let (at, _) = bot.own_frag.expect("its own frag");
        assert!(at[0].abs() < 1.0 && at[1] > 300.0, "{at:?}");
    }

    /// A turned-away frag that neither goes back nor cooks waits until the
    /// view is on its throw: half a turn round, for the slowest skill and
    /// with the wait for a blocked lob all but spent as the enemy closes in.
    /// Let go when that wait ran out, one went 31 degrees off its throw and
    /// killed its bot.
    #[test]
    fn a_turned_away_frag_leaves_only_on_its_throw() {
        for (skill, spent) in [(1.0, AWAY_TICKS - 1), (0.0, 0), (0.0, AWAY_TICKS - 1)] {
            let mut bot = Bot::new("allies", true, 1);
            bot.skill = Skill::at(skill, 0);
            bot.held_over = spent;
            let mut v = view();
            v.weapon = 6;
            v.frag_put_back = false;
            v.view = [0.0; 3];
            v.enemy = Some(EnemyView {
                slot: 3,
                origin: [200.0, 0.0, 40.0],
                eye: [200.0, 0.0, 40.0],
                velocity: [0.0; 3],
                slow: 0,
                beside: 0,
            });
            bot.stage = Stage::Cook { left: 1, spoon: 0 };
            // The first think turns the throw away; the probe answers from then on.
            let mut held = 0;
            loop {
                let cmd = bot.think(&v);
                if cmd.buttons & BUTTON_ATTACK == 0 {
                    break;
                }
                held += 1;
                assert!(held < 60, "skill {skill}: held for good");
                v.lob = Some([AWAY_PITCH, 180.0]);
                for i in 0..2 {
                    v.view[i] = (cmd.angles[i] + v.delta_angles[i]) as f32 / ANGLE2SHORT;
                }
            }
            let off = [
                yaw_diff(v.view[0], AWAY_PITCH).abs(),
                yaw_diff(v.view[1], 180.0).abs(),
            ];
            assert!(
                off[0] <= LOB_SLACK && off[1] <= LOB_SLACK,
                "skill {skill}, {spent} spent: let go {off:?} off after {held}"
            );
        }
    }

    /// mp_toujane, seed 3: a bot lobbed a frag at the spot it lost an enemy
    /// at, 460 off, then walked after the enemy along that line under the
    /// frag, which hung over [`FLEE_HEIGHT`], and took its blast. Until it
    /// has gone off the bot runs from where it threw, and a goal past it
    /// waits.
    #[test]
    fn a_thrower_keeps_off_where_its_frag_went() {
        let mut bot = Bot::new("allies", true, 1);
        bot.rifle = 10;
        let mut v = view();
        v.weapon = 6;
        v.lob = Some([-80.0, 0.0]);
        v.view = [-80.0, 0.0, 0.0];
        let at = [460.0, 0.0, 40.0];
        bot.throw_at = Some(at);
        bot.throw_for = ThrowFor::Spot;
        bot.stage = Stage::Cook { left: 1, spoon: 0 };
        let cmd = bot.think(&v);
        assert_eq!(cmd.buttons & BUTTON_ATTACK, 0, "let go");
        assert_eq!(bot.throws(), 1);
        v.weapon = 10;
        v.lob = None;
        v.view = [0.0, 0.0, 0.0];
        bot.think(&v);
        assert!(matches!(bot.stage, Stage::Wander));
        // A goal past it, the frag between: the bot stands short of it.
        bot.forced = Some([900.0, 0.0, 64.0]);
        v.origin = [460.0 - FLEE_WAIT + 20.0, 0.0, 64.0];
        let marked = |bot: &Bot, v: &BotView| {
            let mut v = v.clone();
            bot.mark_own_frag(&mut v);
            v
        };
        let w = marked(&bot, &v);
        assert_eq!((w.frag_near, w.frag_wait), (None, Some(at)));
        assert_eq!(w.frags.len(), 1);
        assert_eq!(bot.goal(&w), Goal::Hold);
        // Inside the blast it runs from it, back along the line, and the way
        // the server plans is out of it, not on to the goal.
        v.origin = [160.0, 0.0, 64.0];
        let w = marked(&bot, &v);
        assert_eq!(bot.goal(&w), Goal::Clear(at));
        bot.forced = None;
        let cmd = bot.think(&w);
        assert!(cmd.forward < 0, "runs from it: {}", cmd.forward);
        // Gone off by now: nothing more of it.
        for _ in 0..OWN_FRAG_TICKS {
            bot.think(&v);
        }
        assert!(marked(&bot, &v) == v);
    }

    /// mp_cassino on UO, seed 1: the tick a throw started sent null angles,
    /// which turned the view onto `delta_angles` (45 degrees off the
    /// enemy), and the enemy left sight before any target was recorded.
    /// The cook ran out with no target and the frag went flat along that
    /// heading into the wall beside the thrower.
    #[test]
    fn the_tick_a_throw_starts_aims_and_records_the_enemy() {
        let mut v = view();
        v.view = [0.0, 10.0, 0.0];
        v.delta_angles = [0, 8192, 0];
        v.grenade = Some(6);
        v.lob = Some([-10.0, 0.0]);
        v.enemy = Some(EnemyView {
            slot: 3,
            origin: [400.0, 0.0, 40.0],
            eye: [400.0, 0.0, 40.0],
            velocity: [0.0; 3],
            slow: 0,
            beside: 0,
        });
        let mut bot = Bot::new("allies", true, 1);
        let cmd = (0..400)
            .find_map(|_| {
                let cmd = bot.think(&v);
                matches!(bot.stage, Stage::ToGrenade).then_some(cmd)
            })
            .expect("a throw starts");
        assert_eq!(cmd.weapon, 6);
        let yaw = (cmd.angles[1] + v.delta_angles[1]) as f32 / ANGLE2SHORT;
        assert!(yaw.abs() < 10.0, "the view turns onto the enemy: {yaw}");
        v.enemy = None;
        assert_eq!(bot.throw_target(&v), Some([400.0, 0.0, 40.0]));
    }

    /// On the rungs the hands stay empty: no throw starts there, and one
    /// whose switch never lands (the body grabbed a ladder mid-switch) is
    /// given up, the bot back on its keys. mp_ship's hold ladder held
    /// such a bot 3000 ticks.
    #[test]
    fn a_throw_whose_switch_never_lands_is_given_up() {
        let mut v = view();
        v.grenade = Some(6);
        v.lob = Some([-10.0, 0.0]);
        v.enemy = Some(EnemyView {
            slot: 3,
            origin: [400.0, 0.0, 40.0],
            eye: [400.0, 0.0, 40.0],
            velocity: [0.0; 3],
            slow: 0,
            beside: 0,
        });
        v.on_ladder = true;
        let mut bot = Bot::new("allies", true, 1);
        for _ in 0..400 {
            bot.think(&v);
            assert!(
                matches!(bot.stage, Stage::Wander),
                "a throw starts on the rungs"
            );
        }
        bot.stage = Stage::ToGrenade;
        v.weapon = 0;
        v.busy_ms = 0;
        for _ in 0..SWITCH_IDLE_TICKS {
            bot.think(&v);
            assert!(matches!(bot.stage, Stage::ToGrenade), "given up early");
        }
        bot.think(&v);
        assert!(
            matches!(bot.stage, Stage::Wander),
            "the switch waited for good"
        );
    }

    /// An enemy lost from sight a second ago is thrown at where he went;
    /// one gone longer than [`LOST_THROW_TICKS`] is not.
    #[test]
    fn a_bot_throws_where_an_enemy_was_lost() {
        let mut v = view();
        v.grenade = Some(6);
        v.lob = Some([-10.0, 0.0]);
        let mut bot = Bot::new("allies", true, 1);
        bot.grenade_cooldown = 0;
        let lost = |ticks| Recall {
            at: [400.0, 0.0, 40.0],
            eye: [400.0, 0.0, 40.0],
            ticks,
            seen: true,
            look: None,
        };
        bot.recall = Some(lost(bot.skill.memory_ticks - LOST_THROW_TICKS - 2));
        bot.think(&v);
        assert!(
            matches!(bot.stage, Stage::Wander),
            "a stale spot drew a throw"
        );
        bot.recall = Some(lost(bot.skill.memory_ticks - 20));
        let cmd = bot.think(&v);
        assert!(matches!(bot.stage, Stage::ToGrenade));
        assert_eq!(cmd.weapon, 6);
        assert_eq!(bot.throw_target(&v), Some([400.0, 0.0, 40.0]));
    }

    /// An enemy in sight gets the gun until it was free for
    /// [`COVER_THROW_TICKS`] and sent no round.
    #[test]
    fn a_bot_throws_at_an_enemy_only_once_the_gun_has_failed() {
        let mut v = view();
        v.lob = Some([-10.0, 0.0]);
        v.enemy = Some(EnemyView {
            slot: 3,
            origin: [400.0, 0.0, 40.0],
            eye: [400.0, 0.0, 40.0],
            velocity: [0.0; 3],
            slow: 0,
            beside: 0,
        });
        let mut bot = Bot::new("allies", true, 1);
        bot.grenade_cooldown = 0;
        bot.gun_failed = Some((3, COVER_THROW_TICKS - 2));
        assert_eq!(bot.throw_target(&v), None);
        bot.gun_failed = Some((3, COVER_THROW_TICKS));
        assert_eq!(bot.throw_target(&v), Some([400.0, 0.0, 40.0]));
        v.enemy.as_mut().unwrap().slot = 4;
        assert_eq!(bot.throw_target(&v), None, "the count was another's");
        v.enemy.as_mut().unwrap().slot = 3;
        bot.think(&v);
        assert!(matches!(bot.stage, Stage::ToGrenade));

        // A bolt rifle's cycle is longer than the count.
        let (mut bot, mut v) = engaged(7);
        bot.grenade_cooldown = 0;
        v.lob = Some([-10.0, 0.0]);
        v.fire_time_ms = 1330;
        v.enemy.as_mut().unwrap().origin = [400.0, 0.0, 64.0];
        v.enemy.as_mut().unwrap().eye = [400.0, 0.0, 124.0];
        let mut rounds = 0;
        for tick in 0..300 {
            let cmd = bot.think(&v);
            rounds += u32::from(cmd.buttons & BUTTON_ATTACK != 0);
            assert!(matches!(bot.stage, Stage::Wander), "a frag at {tick}");
            v.view = [0, 1, 2].map(|i| (cmd.angles[i] + v.delta_angles[i]) as f32 / ANGLE2SHORT);
        }
        assert!(rounds >= 8, "{rounds} rounds");
    }

    /// Before a throw only a body at rest may start one, so a running bot
    /// asks for no lob; with a frag in hand it asks whatever its pace, and
    /// once the frag is out no more.
    #[test]
    fn only_a_bot_that_may_throw_asks_for_a_lob() {
        let mut v = view();
        v.lob = Some([-10.0, 0.0]);
        v.enemy = Some(EnemyView {
            slot: 3,
            origin: [400.0, 0.0, 40.0],
            eye: [400.0, 0.0, 40.0],
            velocity: [0.0; 3],
            slow: 0,
            beside: 0,
        });
        let mut bot = Bot::new("allies", true, 1);
        bot.grenade_cooldown = 0;
        bot.gun_failed = Some((3, COVER_THROW_TICKS));
        assert!(bot.wants_lob(&v));
        v.speed = super::super::walk::THROW_SPEED;
        assert!(!bot.wants_lob(&v), "a running bot asked");
        v.speed = 0.0;
        v.eye_settled = false;
        assert!(!bot.wants_lob(&v), "a bot whose eye moves asked");
        v.eye_settled = true;
        bot.think(&v);
        assert!(matches!(bot.stage, Stage::ToGrenade));
        v.speed = 190.0;
        assert!(bot.wants_lob(&v), "a throw under way stopped asking");
        bot.stage = Stage::BackToRifle { weapon: 10 };
        assert!(!bot.wants_lob(&v), "a bot whose frag is out asked");
    }

    /// Once the frag is out the view holds where the release left it, off
    /// the enemy in sight: a CoD4 frag is still in the hand.
    #[test]
    fn the_switch_back_holds_the_view() {
        let mut v = view();
        v.view = [-20.0, 30.0, 0.0];
        v.enemy = Some(EnemyView {
            slot: 3,
            origin: [400.0, 0.0, 40.0],
            eye: [400.0, 0.0, 40.0],
            velocity: [0.0; 3],
            slow: 0,
            beside: 0,
        });
        let mut bot = Bot::new("allies", true, 1);
        bot.stage = Stage::BackToRifle { weapon: 10 };
        let held = cmd_angles(&v, [-20.0, 30.0]);
        assert_eq!(bot.lob_angles(&v), held);
        bot.stage = Stage::Cook { left: 3, spoon: 0 };
        assert_ne!(bot.lob_angles(&v), held, "the hold left the view");
    }

    /// A CoD4 frag let go leaves `fireDelay` later: the switch back, whose
    /// view is held ([`the_switch_back_holds_the_view`]), lasts until the
    /// frag is out of the hand, though the gun is already back.
    #[test]
    fn the_switch_back_waits_for_the_frag_to_leave() {
        let mut v = view();
        v.weapon = 10;
        v.grenade_leaving = true;
        let mut bot = Bot::new("allies", true, 1);
        bot.stage = Stage::BackToRifle { weapon: 10 };
        for _ in 0..3 {
            bot.think(&v);
            assert!(
                matches!(bot.stage, Stage::BackToRifle { .. }),
                "left before the frag"
            );
        }
        v.grenade_leaving = false;
        bot.think(&v);
        assert!(matches!(bot.stage, Stage::Wander));
    }

    /// Before a throw a failed probe answers again for a few ticks while
    /// the thrower and the target stay put, a found one never; with a frag
    /// in hand either does, but the release is probed afresh.
    #[test]
    fn a_probed_lob_answers_again_only_for_a_near_still_ask() {
        let v = view();
        let at = [400.0, 0.0, 40.0];
        let mut bot = Bot::new("allies", true, 1);
        let kept = |bot: &Bot, v: &BotView, at, now| bot.kept_lob(v, 6, at, false, now);
        assert_eq!(kept(&bot, &v, at, 0), None);
        bot.keep_lob(&v, 6, at, false, 0, None);
        assert_eq!(kept(&bot, &v, at, 150), Some(None));
        assert_eq!(kept(&bot, &v, at, LOB_KEEP_MS), None, "kept too long");
        assert_eq!(bot.kept_lob(&v, 7, at, false, 50), None, "another grenade");
        assert_eq!(bot.kept_lob(&v, 6, at, true, 50), None, "a room's probe");
        let mut moved = v.clone();
        moved.origin[0] += LOB_KEEP_MOVE + 1.0;
        assert_eq!(kept(&bot, &moved, at, 50), None, "the thrower moved");
        let away = [at[0], at[1] + LOB_KEEP_TARGET + 1.0, at[2]];
        assert_eq!(kept(&bot, &v, away, 50), None, "the target moved");

        let lob = Some([-10.0, 0.0]);
        bot.keep_lob(&v, 6, at, false, 0, lob);
        assert_eq!(
            kept(&bot, &v, at, 50),
            None,
            "a throw started on a kept lob"
        );
        bot.stage = Stage::ToGrenade;
        assert_eq!(kept(&bot, &v, at, 50), None, "the stage's first ask");
        bot.keep_lob(&v, 6, at, false, 0, lob);
        assert_eq!(kept(&bot, &v, at, 50), Some(lob));
        bot.stage = Stage::Cook { left: 2, spoon: 0 };
        assert_eq!(kept(&bot, &v, at, 50), Some(lob));
        bot.stage = Stage::Cook { left: 1, spoon: 0 };
        assert_eq!(kept(&bot, &v, at, 50), None, "the release");
    }

    /// No clear lob at the enemy (a wall, a ceiling or a body in the way):
    /// no throw starts, whatever the dice.
    #[test]
    fn no_frag_goes_without_a_clear_lob() {
        let mut v = view();
        v.lob = None;
        v.enemy = Some(EnemyView {
            slot: 3,
            origin: [300.0, 0.0, 40.0],
            eye: [300.0, 0.0, 40.0],
            velocity: [0.0; 3],
            slow: 0,
            beside: 0,
        });
        let mut bot = Bot::new("allies", true, 0x1234_5678);
        for _ in 0..600 {
            let cmd = bot.think(&v);
            assert_ne!(cmd.weapon, 6, "switched to the frag");
        }
    }

    /// A defender at its gather with a bomb 600 east and the retake's frag
    /// dealt at `RETAKE_AT`, a lob found along its view.
    fn gathered_view() -> BotView {
        let mut v = sd_view(ObjRole::Defend);
        let sd = v.sd.as_mut().unwrap();
        sd.sites.clear();
        sd.bomb = Some(BombView {
            origin: [600.0, 0.0, 64.0],
            aim: [600.0, 0.0, 80.0],
        });
        sd.retake = Some(RetakeView {
            gather: v.origin,
            go: false,
            defuser: false,
            frag: Some(RETAKE_AT),
        });
        // The fake view never turns: a lob along it.
        v.lob = Some([v.view[0], v.view[1]]);
        v
    }

    const RETAKE_AT: [f32; 3] = [400.0, 0.0, 64.0];

    /// Thinks `bot` over `v` until its retake frag is out, the byte
    /// following the switch: the hands it went through.
    fn throw_retake_frag(bot: &mut Bot, v: &mut BotView) -> Vec<RetakeHand> {
        let mut hands = vec![bot.retake_hand()];
        for _ in 0..200 {
            let cmd = bot.think(v);
            v.weapon = cmd.weapon;
            hands.push(bot.retake_hand());
        }
        hands.dedup();
        hands
    }

    /// A retaker at its gather throws the frag the retake dealt it, once a
    /// life, by the room's probe; off its gather it does not.
    #[test]
    fn a_gathered_retaker_throws_its_frag_once() {
        let (mut v, at) = (gathered_view(), RETAKE_AT);
        let mut bot = Bot::new("axis", true, 0x1234_5678);
        (bot.grenade_cooldown, bot.retake) = (0, false);
        assert_eq!(bot.throw_spot(&v), None, "retake off");
        bot.retake = true;
        let mut away = v.clone();
        away.origin = [-300.0, 0.0, 64.0];
        assert_eq!(bot.throw_spot(&away), None, "off its gather");
        assert_eq!(bot.throw_spot(&v), Some(at));
        assert!(bot.room_throw(&v, at), "the room's probe");
        assert_eq!(
            throw_retake_frag(&mut bot, &mut v),
            [RetakeHand::Ready, RetakeHand::Held, RetakeHand::Out]
        );
        assert_eq!(bot.retake_frag(&v), None, "once a life");
        assert_eq!(bot.throws, 1);
    }

    /// A bot that lived through the round throws its retake frag again in
    /// the next: the restart's `rearm` clears the last one.
    #[test]
    fn a_round_restart_rearms_the_retake_frag() {
        let mut v = gathered_view();
        let mut bot = Bot::new("axis", true, 0x1234_5678);
        (bot.retake, bot.grenade_cooldown) = (true, 0);
        throw_retake_frag(&mut bot, &mut v);
        assert_eq!(bot.retake_hand(), RetakeHand::Out);
        bot.rearm();
        assert_eq!(bot.retake_hand(), RetakeHand::Ready);
        assert_eq!(bot.retake_frag(&v), Some(RETAKE_AT));
    }

    /// A death mid-grenade-phase must not strand the corpse: the stage
    /// machine must not swallow the respawn press.
    #[test]
    fn a_bot_killed_mid_grenade_phase_still_presses_use() {
        for start_stage in 0..3 {
            let mut bot = Bot::new("allies", true, 1);
            // Walk the machine into each non-wander stage by force.
            match start_stage {
                0 => {
                    bot.rifle = 10;
                    bot.stage = Stage::ToGrenade;
                }
                1 => {
                    bot.rifle = 10;
                    bot.stage = Stage::Cook { left: 5, spoon: 0 };
                }
                _ => {
                    bot.stage = Stage::BackToRifle { weapon: 10 };
                }
            }
            let mut v = view();
            v.dead = true;
            v.playing = false;
            let mut pressed = false;
            for _ in 0..RESPAWN_DELAY + RESPAWN_RETRY * 3 {
                if bot.think(&v).buttons & BUTTON_USE != 0 {
                    pressed = true;
                    break;
                }
            }
            assert!(
                pressed,
                "stage {start_stage}: a bot killed mid-grenade-phase never pressed use"
            );
        }
    }

    /// A frag aimed into a teammate's blast is refused, one into an enemy's
    /// or a `free` player's is not (BUG-058).
    #[test]
    fn a_lob_into_a_teammate_s_blast_is_refused() {
        use crate::game::script::{TEAM_ALLIES, TEAM_AXIS};
        use glam::Vec3;
        let target = Vec3::new(100.0, 0.0, 0.0);
        let near = Vec3::new(150.0, 0.0, 0.0);
        let far = Vec3::new(600.0, 0.0, 0.0);
        let mine = Some(TEAM_AXIS);
        assert!(mate_in_blast(mine, [(TEAM_AXIS, near)], target, 256.0));
        assert!(!mate_in_blast(mine, [(TEAM_AXIS, far)], target, 256.0));
        assert!(!mate_in_blast(mine, [(TEAM_ALLIES, near)], target, 256.0));
        assert!(!mate_in_blast(Some(3), [(3, near)], target, 256.0));
    }

    /// A lob flies its whole fuse and no more: one that goes off in the air
    /// within its radius of the thrower is not thrown.
    #[test]
    fn a_lob_flies_the_fuse_it_has() {
        let w = vcod_common::collision::test_world(&[]);
        let throw = |fuse_ms| test_lob(Vec::new(), fuse_ms);
        let target = glam::Vec3::new(500.0, 0.0, 0.0);
        assert!(lob(&shot(&w), &throw(3500), target).is_some());
        assert_eq!(lob(&shot(&w), &throw(300), target), None);
    }

    /// A lob that meets a body early in its flight is not thrown: CoD2
    /// frags that struck one 50 to 250 units out came back at their
    /// throwers.
    #[test]
    fn a_lob_through_a_body_is_not_thrown() {
        let w = vcod_common::collision::test_world(&[]);
        let target = glam::Vec3::new(500.0, 0.0, 0.0);
        let body = |x: f32, h: f32| {
            let g = glam::Vec3::splat(LOB_BODY_GROW);
            (
                glam::Vec3::new(x - 15.0, -15.0, 0.0) - g,
                glam::Vec3::new(x + 15.0, 15.0, h) + g,
            )
        };
        let throw = |bodies| test_lob(bodies, 3500);
        let open = lob(&shot(&w), &throw(Vec::new()), target).expect("a lob in the open");
        // The enemy stands on the spot: the open lob comes down through him,
        // and the one chosen instead clears him.
        let enemy = body(480.0, 70.0);
        assert!(arc_meets(&w, &throw(Vec::new()), -open[0], enemy));
        let aim = lob(&shot(&w), &throw(vec![enemy]), target).expect("a lob over him");
        assert!(!arc_meets(&w, &throw(Vec::new()), -aim[0], enemy));
        // A wall of bodies the whole way out leaves nothing to throw.
        let crowd = (1..12).map(|i| body(i as f32 * 40.0, 4000.0)).collect();
        assert_eq!(lob(&shot(&w), &throw(crowd), target), None);
    }

    /// A lob whose pitch [`LOB_SLACK`] up meets a body is not thrown, though
    /// its own flight is clear: the release lands within that slack of it.
    #[test]
    fn a_lob_with_a_blocked_neighbour_is_not_thrown() {
        let w = vcod_common::collision::test_world(&[]);
        let target = glam::Vec3::new(500.0, 0.0, 0.0);
        let throw = |bodies| test_lob(bodies, 3500);
        let open = lob(&shot(&w), &throw(Vec::new()), target).expect("a lob in the open");
        // A small box on the higher neighbour's arc, half a second out.
        let up = -open[0] + LOB_SLACK;
        let (sp, cp) = up.to_radians().sin_cos();
        let at = glam::Vec3::new(0.0, 0.0, 60.0) + glam::Vec3::new(cp, 0.0, sp) * 300.0
            - glam::Vec3::Z * 100.0;
        let bx = (at - glam::Vec3::splat(2.0), at + glam::Vec3::splat(2.0));
        assert!(!arc_meets(&w, &throw(Vec::new()), -open[0], bx));
        assert!(arc_meets(&w, &throw(Vec::new()), up, bx));
        assert_ne!(lob(&shot(&w), &throw(vec![bx]), target), Some(open));
    }

    /// A frag thrown at a wall 200 off as hard as CoD4's comes back off it
    /// and lies down well short of it, before its fuse is out.
    #[test]
    fn a_frag_thrown_at_a_wall_comes_back_off_it() {
        use glam::Vec3;
        let wall = (
            Vec3::new(200.0, -512.0, 0.0),
            Vec3::new(216.0, 512.0, 400.0),
        );
        let w = vcod_common::collision::test_world(&[wall]);
        let throw = test_lob(Vec::new(), 3500);
        let path = (flight(
            &shot(&w),
            &throw,
            throw.from,
            Vec3::new(940.0, 0.0, 120.0),
            None,
            None,
        )
        .unwrap())
        .path;
        let reach = path.iter().map(|p| p.x).fold(f32::MIN, f32::max);
        let burst = *path.last().unwrap();
        assert!(reach > 195.0, "it met the wall: {reach}");
        assert!(burst.x < 120.0, "it came back: {burst}");
        assert!(burst.z < 2.0, "on the floor: {burst}");
        assert!(path.len() < 70, "at rest before the fuse: {}", path.len());
        // Flown for a lob's window, it is given up there.
        let window = Some(path.len() - 1..=69);
        let v = Vec3::new(940.0, 0.0, 120.0);
        assert!(flight(&shot(&w), &throw, throw.from, v, window, None).is_none());
    }

    /// A target just behind cover too tall to lob over takes no frag: a
    /// CoD4 throw that strikes the cover near it comes back inside the
    /// radius, where a probe that took the first contact for the burst
    /// threw it.
    #[test]
    fn a_lob_whose_frag_comes_back_off_cover_is_not_thrown() {
        use glam::Vec3;
        let wall = (
            Vec3::new(300.0, -512.0, 0.0),
            Vec3::new(316.0, 512.0, 2000.0),
        );
        let w = vcod_common::collision::test_world(&[wall]);
        let throw = Lob {
            speed: 940.0,
            speed_up: 120.0,
            ..test_lob(Vec::new(), 3500)
        };
        let target = Vec3::new(330.0, 0.0, 0.0);
        assert_eq!(lob(&shot(&w), &throw, target), None);
        // In the open the same target takes one.
        let open = vcod_common::collision::test_world(&[]);
        assert!(lob(&shot(&open), &throw, target).is_some());
    }

    /// A frag that cooks goes off a cook short of its fuse, or what is left
    /// of it once it runs in the hand; one that does not, at its fuse.
    #[test]
    fn a_cooked_frag_goes_off_on_the_fuse_left() {
        let wait = (AWAY_TICKS * FRAME_MS as u32) as i32;
        assert_eq!(fuse_window(3500, false, 0), (3500, 3500));
        assert_eq!(
            fuse_window(3500, true, 0),
            (3500 - COOK_MEAN_MS, 3500 - COOK_MOST_MS)
        );
        assert_eq!(fuse_window(3500, true, 2000), (2000, 2000 - wait));
    }

    /// A lob is aimed by where its frag would land on its whole fuse: one
    /// cooked so short that it goes off in the air on the way still goes.
    #[test]
    fn a_cooked_lob_is_aimed_by_where_it_would_land() {
        let w = vcod_common::collision::test_world(&[]);
        let target = glam::Vec3::new(880.0, 0.0, 0.0);
        let mut throw = Lob {
            speed: 940.0,
            ..test_lob(Vec::new(), 550)
        };
        assert_eq!(lob(&shot(&w), &throw, target), None, "aimed by its burst");
        throw.aim_ms = 3500;
        assert!(lob(&shot(&w), &throw, target).is_some());
    }

    /// A frag turned away toward a wall it would come back off goes round to
    /// a throw that stays clear; boxed in all round, it still goes, by the
    /// way it goes off farthest from its thrower.
    #[test]
    fn a_frag_turned_away_goes_by_the_nearest_clear_throw() {
        use glam::Vec3;
        let throw = Lob {
            speed: 940.0,
            speed_up: 120.0,
            ..test_lob(Vec::new(), 3500)
        };
        let find = |walls: &[(Vec3, Vec3)], by_mate: &dyn Fn(Vec3) -> bool| {
            let w = vcod_common::collision::test_world(walls);
            let at = away(&shot(&w), &throw, 180.0, by_mate, &mut 0).expect("a throw");
            let launch = launch(&throw, -at[0], at[1]);
            let path = flight(&shot(&w), &throw, throw.from, launch, None, None).unwrap();
            (at, path.path.last().unwrap().length())
        };
        let none = |_: Vec3| false;
        assert_eq!(find(&[], &none).0, [AWAY_PITCH, 180.0]);
        let wall = |x: f32, y: f32| {
            let at = Vec3::new(x, y, 0.0);
            let out = Vec3::new(16.0 + y.abs(), 16.0 + x.abs(), 0.0);
            (at - out, at + out + Vec3::Z * 3000.0)
        };
        let (at, off) = find(&[wall(-150.0, 0.0)], &none);
        assert_ne!(at[1], 180.0);
        assert!(off > throw.radius, "{at:?} goes off {off} away");
        // Nor does one go where it would burst by a teammate.
        let (by, _) = find(&[], &|burst: Vec3| burst.x < -100.0);
        assert!(yaw_diff(by[1], 180.0).abs() >= 90.0, "{by:?}");
        let boxed = [(-120.0, 0.0), (120.0, 0.0), (0.0, -120.0), (0.0, 200.0)];
        let (at, off) = find(&boxed.map(|(x, y)| wall(x, y)), &none);
        assert!(off < throw.radius, "{at:?} goes off {off} away");
        assert!(at[1].to_radians().sin() > 0.0, "{at:?}: not the far side");
        // Teammates stand on that side: the way that spares them goes first.
        let far = |burst: Vec3| burst.y > 40.0;
        let (at, _) = find(&boxed.map(|(x, y)| wall(x, y)), &far);
        let launch = launch(&throw, -at[0], at[1]);
        let w = vcod_common::collision::test_world(&boxed.map(|(x, y)| wall(x, y)));
        let path = flight(&shot(&w), &throw, throw.from, launch, None, None).unwrap();
        assert!(!far(*path.path.last().unwrap()), "{at:?} goes off by them");
    }

    /// A bot that moves as it lets go adds its pace along the toss to the
    /// frag: backing off the throw, one clear from rest goes off too near.
    #[test]
    fn a_frag_turned_away_carries_its_throwers_pace() {
        use glam::Vec3;
        let w = vcod_common::collision::test_world(&[]);
        let find = |velocity| {
            let throw = Lob {
                velocity,
                ..test_lob(Vec::new(), 500)
            };
            away(&shot(&w), &throw, 0.0, &|_| false, &mut 0).expect("a throw")
        };
        assert_eq!(find(Vec3::ZERO), [AWAY_PITCH, 0.0]);
        let backing = find(Vec3::X * -190.0);
        assert!(backing[1].abs() >= 90.0, "{backing:?}");
    }

    /// So does a lob at an enemy: thrown on the back foot by the aim of a
    /// thrower at rest it lands short, and on mp_toujane two came down on
    /// their throwers off a wall and a roof that aim passed by.
    #[test]
    fn a_lob_carries_its_throwers_pace() {
        use glam::Vec3;
        let w = vcod_common::collision::test_world(&[]);
        let target = Vec3::new(600.0, 0.0, 0.0);
        let throw = |velocity| Lob {
            velocity,
            speed: 900.0,
            ..test_lob(Vec::new(), 3500)
        };
        let moving = throw(Vec3::X * -150.0);
        let lands = |at: [f32; 2]| {
            let v = launch(&moving, -at[0], at[1]);
            let f = flight(&shot(&w), &moving, moving.from, v, None, None).unwrap();
            f.landed.unwrap().distance(target)
        };
        let [still, back] = [throw(Vec3::ZERO), throw(Vec3::X * -150.0)]
            .map(|t| lands(lob(&shot(&w), &t, target).expect("a lob")));
        assert!(
            back < 40.0 && still > 80.0,
            "{back} off, {still} by the other"
        );
    }

    /// `w`'s shot trace, the probe's world in a test.
    fn shot(
        w: &vcod_common::collision::CollisionWorld,
    ) -> impl Fn(glam::Vec3, glam::Vec3) -> vcod_common::collision::Trace + '_ {
        |a, b| w.shot_trace(a, b)
    }

    /// A 600-unit throw from 60 over the origin, 256 of radius, `fuse_ms`
    /// on its fuse from the release, bouncing off every face by half along
    /// it and a quarter across.
    fn test_lob(bodies: Vec<(glam::Vec3, glam::Vec3)>, fuse_ms: i32) -> Lob {
        Lob {
            from: glam::Vec3::new(0.0, 0.0, 60.0),
            thrower: glam::Vec3::ZERO,
            speed: 600.0,
            speed_up: 0.0,
            speed_forward: 0.0,
            velocity: glam::Vec3::ZERO,
            fuse_ms,
            fuse_early_ms: fuse_ms,
            aim_ms: fuse_ms,
            radius: 256.0,
            bodies,
            bounce: [(0.5, 0.25); 32],
            gone: vcod_common::clipmap::SURF_SKY,
            lands: false,
        }
    }

    /// Whether a throw `up` degrees over the flat along +x meets `bx` in
    /// its first [`BODY_ARC_S`] before the world, as [`lob`] flies it.
    fn arc_meets(
        w: &vcod_common::collision::CollisionWorld,
        throw: &Lob,
        up: f32,
        bx: (glam::Vec3, glam::Vec3),
    ) -> bool {
        let (sp, cp) = up.to_radians().sin_cos();
        let v = glam::Vec3::new(cp, 0.0, sp) * throw.speed + glam::Vec3::Z * throw.speed_up;
        let at = |t: f32| throw.from + v * t - glam::Vec3::Z * 400.0 * t * t;
        for i in 0..30 {
            let (a, b) = (at(i as f32 * 0.05), at((i + 1) as f32 * 0.05));
            let tr = w.shot_trace(a, b);
            if crate::game::combat::ray_box(a, b, bx.0, bx.1).is_some_and(|f| f < tr.fraction) {
                return true;
            }
            if tr.fraction < 1.0 {
                return false;
            }
        }
        false
    }
}
