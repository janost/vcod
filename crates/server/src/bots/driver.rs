//! The bots' per-tick driver: what the brains ([`super::Bot`]) are fed and
//! what their cmds become, over a game's [`BotWorld`] (docs/bots.md).

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use glam::Vec3;
use vcod_common::net::msg::UserCmd;

use crate::nav::{Creases, Follower, NavGraph, NavJob, Pull};
use crate::world::World;

use super::board::{Board, Contact, ContactKind};
use super::{Bot, BotView, EnemyView, FollowView, Goal, Noise, NoiseKind, Respawn, SeatView};
use crate::game::builtins::sound::QuickCall;

mod ctf;
pub(crate) mod par;
mod push;
mod retake;
mod takers;
pub use par::with_threads;

/// A* nodes a tick may expand across all bots; a plan left unfinished
/// resumes next tick.
const PLAN_BUDGET: u32 = 4000;
/// How often a bot re-runs its enemy search (range gate + LOS traces).
/// The cached verdict is at most this stale.
const ENEMY_REFRESH_MS: i32 = 100;
/// How often a fighting bot re-checks its cover spot, or looks for one.
const COVER_REFRESH_MS: i32 = 250;

/// Every playing client on a side: slot, team and feet.
type OnSide = Vec<(usize, i32, [f32; 3])>;

/// What the driver keeps per bot and per level, inside the game that owns
/// the bots. The fields are grouped by how long they live; the three
/// resets ([`Self::forget`], [`Self::new_graph`], [`Self::new_level`])
/// are the only places a game clears them.
#[derive(Default)]
pub(crate) struct BotDriver {
    // For the match: the brains, the build's mode, the counts `bot_match`
    // reads.
    /// The brains, by slot. An entry whose client is gone goes with it.
    pub(crate) bots: BTreeMap<usize, Bot>,
    /// Whether the tick waits for the build of [`Self::nav`] or ticks on
    /// with the bots off the graph until it lands.
    pub(crate) nav_background: bool,
    /// Edges the followers gave up on ([`Follower::gave_up`]), and those
    /// of them with another body within [`STALL_NEAR`]: the measure of
    /// stalls on a body (`bot_match`, `ship_stalls`).
    pub(crate) edge_stalls: [u32; 2],
    /// The routes walked ahead that the loop took, and those it walked
    /// again, by what differed first ([`ROUTE_PLANS`]).
    #[cfg(any(test, feature = "testing"))]
    pub(crate) route_plans: [u32; 6],
    /// The generation of [`Self::nav`]: [`Self::new_graph`] steps it, and
    /// [`super::posts::Posts`] keeps its surveys only under the one they
    /// were made in.
    pub(crate) graph: u64,
    /// The last pass spent all of [`PLAN_BUDGET`]: this one's turns go by
    /// the wait for a plan ([`plan_turns`]).
    pub(crate) plans_short: bool,
    /// The candidate rules on for the bots' pass ([`super::trial`]).
    pub(crate) trials: super::trial::Trials,

    // For the graph: kept across a level on the same map.
    /// The level's navigation graph, built on the first tick with bots.
    pub(crate) nav: Option<Arc<NavGraph>>,
    /// The build of `nav` under way.
    pub(crate) nav_job: Option<NavJob>,
    /// Each zone's `(mins, maxs)` and the stand picked in it, for the life
    /// of the nav graph.
    pub(crate) sites: Vec<([f32; 3], [f32; 3], [f32; 3])>,
    /// Each headquarters radio's point and the stand picked for it, as
    /// [`Self::sites`].
    pub(crate) radios: Vec<([f32; 3], [f32; 3])>,

    // For the world: kept across a level on the same map.
    /// The drop probe's crease verdicts on the loaded world.
    pub(crate) creases: std::cell::RefCell<Creases>,
    /// The drop and wall probes by the feet they were felt from, on a
    /// game whose world holds still ([`BotWorld::STILL_WORLD`]); kept as
    /// long as [`Self::creases`].
    pub(crate) probes: std::cell::RefCell<Probes>,

    // For the level, per bot: [`Self::forget`] drops a bot's entries.
    /// Per bot, `(sv_time of the last look, the enemy that look found)`.
    /// A fresh LOS trace per bot per tick was the other half of the 24-bot
    /// CPU load; a bot does not need a new verdict every 50 ms.
    pub(crate) enemies: BTreeMap<usize, (i32, Option<EnemyView>)>,
    /// Per bot, the sidestep it is walking to and the sv_time it was picked
    /// ([`super::BotView::sidestep`]), held until reached, no longer clear
    /// or too old (`bots::held_sidestep`): picked afresh every tick, the
    /// nearest spot moved with the body and a moving teammate's line, and
    /// the bot jittered between spots.
    pub(crate) sidesteps: BTreeMap<usize, ([f32; 3], i32)>,
    /// Per fighting bot, `(sv_time of the last look, the cover spot it
    /// found)` ([`super::BotView::cover`]).
    pub(crate) covers: BTreeMap<usize, (i32, Option<super::cover::Spot>)>,
    /// Per hunting bot, `(the lost enemy's spot, its vantage)`
    /// ([`super::BotView::hunt`]).
    pub(crate) hunts: BTreeMap<usize, ([f32; 3], Option<[f32; 3]>)>,
    /// Per bot, its walk along `nav`; a new graph drops them too.
    pub(crate) paths: BTreeMap<usize, Follower>,
    /// Per playing bot, where its body has rested of late ([`Rest`]).
    pub(crate) rests: BTreeMap<usize, Rest>,
    /// Per bot giving way, the give way under way ([`Giving`]).
    pub(crate) giving: BTreeMap<usize, Giving>,

    // For the level.
    /// The shots and blasts since the bots last listened, in sim order;
    /// the tick takes them at its top.
    pub(crate) noises: Vec<Noise>,
    /// Who may yell now, and who was alive last tick (`super::yell`).
    pub(crate) yells: super::yell::Gate,
    /// The guards' posts round their objectives ([`super::posts`]); its
    /// cue counts run over the match, its surveys over the graph.
    pub(crate) posts: super::posts::Posts,
    /// Each side's sightings of enemies on a `ctf` level, `(team, where,
    /// sv_time)`, kept [`ctf::DANGER_MS`] ([`ctf::sightings`]).
    pub(crate) ctf_seen: Vec<(i32, [f32; 3], i32)>,
    /// Per side (axis 0, allies 1), the stand of the other side's flag at
    /// home, as last seen there ([`ctf::danger`]).
    pub(crate) ctf_home: [Option<[f32; 3]>; 2],
    /// Per side, its own flag's stand at home as last seen there, and its
    /// take under way ([`ctf::deal_take`]).
    pub(crate) ctf_base: [Option<[f32; 3]>; 2],
    pub(crate) ctf_take: [Option<ctf::Take>; 2],
    /// Per `re` objective, by its place in the frame, the defender that
    /// held its goal last tick ([`super::team::goal_holder`]).
    pub(crate) re_holders: Vec<Option<usize>>,
    /// The level's gametype and round with each spawn side's mean, which
    /// [`BotView::enemy_from`] reads ([`deal_enemy_from`]).
    pub(crate) enemy_spawns: Option<(i32, String, crate::nav::SideMeans)>,
    /// The round and the time the bomb was first seen down in it
    /// ([`bomb_left`]).
    pub(crate) bomb_down: Option<(u32, i32)>,
    /// The round and its bombzones' stands, from its last tick with one
    /// standing ([`keep_sites`]).
    pub(crate) sd_sites: Option<(u32, Vec<[f32; 3]>)>,
    /// Per bot, the last [`BotView::enemy_from`] dealt, for the tests.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) enemy_from_seen: BTreeMap<usize, Option<[f32; 3]>>,
    /// The quick messages players played since the last tick
    /// ([`BotWorld::take_calls`]): the caller's slot, the message and the
    /// level time.
    pub(crate) calls: Vec<(usize, QuickCall, i32)>,
    /// Per escort, the "Follow me" it answers ([`deal_follow`]).
    pub(crate) follows: BTreeMap<usize, Follow>,
    /// Escorts whose "Yes sir" waits for the yell gate, and until when
    /// (the game's clock) it is still sent ([`yes_due`]).
    pub(crate) yes: Vec<(usize, i32)>,
    /// Per side (axis 0, allies 1), what it perceived of the enemy of late
    /// ([`write_boards`]), and the round (`sv_serverid`) they hold.
    pub(crate) boards: [Board; 2],
    pub(crate) board_round: i32,
    /// Per side, the retake of the bomb down ([`deal_retake`]).
    pub(crate) retakes: [Option<retake::Retake>; 2],
    /// The attackers' entries and pre-aim spots ([`deal_push`]).
    pub(crate) push: push::Push,
    /// Per side, the takers' deal on its objectives ([`takers::deal_takers`]).
    pub(crate) takers: [takers::Takers; 2],
    /// The last tick's steps, the clients then on a side, as [`sense`]
    /// read them, and each step's source bot's last think against the quiet
    /// stretch ([`Bot::step_src`]), for the tests ([`Self::test_heard_steps`]).
    #[cfg(any(test, feature = "testing"))]
    pub(crate) steps_seen: (Vec<Noise>, OnSide, Vec<super::StepSrc>),
    /// `bot_match`'s `BOARD_WRITE=1`: both sides' boards are written in
    /// every gametype, read or not ([`write_boards`]).
    #[cfg(any(test, feature = "testing"))]
    pub(crate) board_always: bool,
    /// The last written boards' clock and the clients then on a side, for
    /// [`Self::test_board_read`].
    #[cfg(any(test, feature = "testing"))]
    pub(crate) board_seen: (i32, OnSide),
    /// Per bot, the point its dealt post watched last tick
    /// ([`super::GuardPost::watched`]), kept only with
    /// [`Self::record_posts`] (`bot_match`'s `SIGHT_SPLIT`).
    #[cfg(any(test, feature = "testing"))]
    pub(crate) post_seen: BTreeMap<usize, [f32; 3]>,
    #[cfg(any(test, feature = "testing"))]
    pub(crate) record_posts: bool,
    /// The bots playing a taker's part last tick ([`Self::test_takers`]).
    #[cfg(any(test, feature = "testing"))]
    pub(crate) takers_seen: Vec<usize>,
    /// The bots dealt a `ctf` carrier's escort last tick
    /// ([`Self::test_escorts`]).
    #[cfg(any(test, feature = "testing"))]
    pub(crate) escorts_seen: Vec<usize>,
}

impl BotDriver {
    /// With a bomb down, whether the attackers' deal round it found a
    /// bomb-line post ([`super::SdProbe::bomb_line`]).
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn test_bomb_line(&self) -> Option<bool> {
        self.posts.bomb_line.map(|(_, p)| p.is_some())
    }

    /// The bots dealt a `ctf` carrier's escort last tick
    /// (`CtfView::lead`).
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn test_escorts(&self) -> Vec<usize> {
        self.escorts_seen.clone()
    }

    /// The bots playing a taker's part last tick (`BotView::take_part`).
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn test_takers(&self) -> Vec<usize> {
        self.takers_seen.clone()
    }

    /// `slot` is a retaker whose side's go came (`retake::Retake::went`).
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn test_retake_went(&self, slot: usize) -> bool {
        self.retakes.iter().flatten().any(|k| k.went(slot))
    }

    /// Fills `p`'s retake frag counts over both sides' retakes
    /// (`retake::Retake::frags`).
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn test_retake_frags(&self, p: &mut super::SdProbe) {
        for k in self.retakes.iter().flatten() {
            let [dealt, started, dropped, out] = k.frags();
            p.retake_dealt += dealt;
            p.retake_started += started;
            p.retake_dropped += dropped;
            p.retake_frags += out;
            for (a, b) in p.retake_why.iter_mut().zip(k.frag_whys()) {
                *a += b;
            }
            (p.retake_go, p.retake_wait) = k.go_by();
        }
    }

    /// The last tick's steps (source, where, [`super::StepSrc`]) an enemy
    /// bot with [`Bot::steps`] heard, as [`super::heard_step`] reads one.
    /// Takes them, so a tick the bots skip reads none.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn test_heard_steps(&mut self) -> Vec<(usize, [f32; 3], super::StepSrc)> {
        let (steps, on_side, srcs) = std::mem::take(&mut self.steps_seen);
        let team = |s: usize| on_side.iter().find(|c| c.0 == s).map(|c| c.1);
        // `srcs` is empty with `STILL_BY` off.
        let srcs = srcs
            .into_iter()
            .chain(std::iter::repeat(Default::default()));
        (steps.into_iter().zip(srcs))
            .filter(|(n, _)| {
                on_side.iter().any(|&(s, t, at)| {
                    s != n.source
                        && !super::same_team(Some(t), team(n.source))
                        && (self.bots.get(&s)).is_some_and(|b| {
                            b.steps
                                && super::dist_sq(at, n.at) < (n.radius * b.skill.hearing).powi(2)
                        })
                })
            })
            .map(|(n, src)| (n.source, n.at, src))
            .collect()
    }

    /// The contacts `slot`'s bot reads on its side's board now
    /// ([`Board::read`]), each with its age in ms since its last write;
    /// none while the boards go unwritten.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn test_board_read(&self, slot: usize) -> Vec<([f32; 3], ContactKind, i32)> {
        use crate::game::script::{TEAM_ALLIES, TEAM_AXIS};
        let (now, on_side) = &self.board_seen;
        let Some(&(_, team, feet)) = on_side.iter().find(|c| c.0 == slot) else {
            return Vec::new();
        };
        let board = match team {
            TEAM_AXIS => &self.boards[0],
            TEAM_ALLIES => &self.boards[1],
            _ => return Vec::new(),
        };
        (board.read(slot, feet, *now))
            .map(|c| (c.at, c.kind, now.wrapping_sub(c.ms)))
            .collect()
    }

    /// The server has a bot: the games record steps as noises, for the
    /// posts' contact cue (`contact_heard`) whatever `Bot::steps` says.
    pub(crate) fn has_bots(&self) -> bool {
        !self.bots.is_empty()
    }

    /// The bomb plant and defuse sounds the script played since the last
    /// tick (`ScriptRuntime::take_objective_noises`: each player's spot
    /// and slot) as noises, for the posts' contact cue and the eyes
    /// hand-back (`Bot::eyes`), while the server has a bot; none otherwise.
    pub(crate) fn objective_noises(&self, plants: Vec<([f32; 3], usize)>) -> Vec<Noise> {
        if self.bots.is_empty() {
            return Vec::new();
        }
        (plants.into_iter())
            .map(|(at, by)| super::objective_sound(by, at))
            .collect()
    }

    /// `bot_match`'s still split for `slot`'s bot ([`Bot::why`]), a post
    /// held split by the deal: round the objective, an outpost, the
    /// circuit, and on a corner post whether it stands stepped out.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn still_why(&self, slot: usize) -> &'static str {
        use super::posts::{Hold, PostClass};
        let Some(b) = self.bots.get(&slot) else {
            return "none";
        };
        let why = b.why();
        let Some(h) = self.posts.held.get(&slot).filter(|_| why == "post") else {
            return why;
        };
        let corner = matches!(h.post.class, Some(PostClass::Corner { .. }));
        match (h.key.hold(), corner, h.peek.out) {
            (Hold::Inner, false, _) => "post inner",
            (Hold::Inner, true, false) => "post inner corner",
            (Hold::Inner, true, true) => "post inner corner out",
            (Hold::Outer, false, _) => "post outer",
            (Hold::Outer, true, false) => "post outer corner",
            (Hold::Outer, true, true) => "post outer corner out",
            (Hold::Circuit, _, _) => "post circuit",
            (Hold::Line, _, _) => "post bomb-line",
        }
    }

    /// `bot_match`'s guard tally: the node of the post `slot`'s guard has
    /// reached and stands on ([`Self::still_why`] a post).
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn held_post(&self, slot: usize) -> Option<[f32; 3]> {
        let h = self.posts.held.get(&slot).filter(|h| h.reached.is_some())?;
        self.still_why(slot)
            .starts_with("post")
            .then(|| h.post.at.into())
    }

    /// The leader `slot`'s bot escorts ([`deal_follow`]).
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn escorting(&self, slot: usize) -> Option<usize> {
        self.follows.get(&slot).map(|f| f.leader)
    }

    /// Drops what the driver keeps for `slot`'s bot: its brain and every
    /// entry by its slot. Every field is named, so a new one is placed.
    pub(crate) fn forget(&mut self, slot: usize) {
        let BotDriver {
            bots,
            enemies,
            sidesteps,
            covers,
            hunts,
            paths,
            rests,
            giving,
            yells,
            posts,
            nav_background: _,
            edge_stalls: _,
            #[cfg(any(test, feature = "testing"))]
                route_plans: _,
            graph: _,
            plans_short: _,
            trials: _,
            nav: _,
            nav_job: _,
            sites: _,
            radios: _,
            creases: _,
            probes: _,
            noises: _,
            ctf_seen: _,
            ctf_home: _,
            ctf_base: _,
            ctf_take: _,
            re_holders,
            enemy_spawns: _,
            bomb_down: _,
            sd_sites: _,
            #[cfg(any(test, feature = "testing"))]
            enemy_from_seen,
            calls: _,
            follows,
            yes,
            boards: _,
            board_round: _,
            retakes: _,
            push,
            takers,
            #[cfg(any(test, feature = "testing"))]
                steps_seen: _,
            #[cfg(any(test, feature = "testing"))]
                board_always: _,
            #[cfg(any(test, feature = "testing"))]
                board_seen: _,
            #[cfg(any(test, feature = "testing"))]
            post_seen,
            #[cfg(any(test, feature = "testing"))]
                record_posts: _,
            #[cfg(any(test, feature = "testing"))]
            takers_seen,
            #[cfg(any(test, feature = "testing"))]
            escorts_seen,
        } = self;
        for h in re_holders.iter_mut().filter(|h| **h == Some(slot)) {
            *h = None;
        }
        bots.remove(&slot);
        enemies.remove(&slot);
        sidesteps.remove(&slot);
        covers.remove(&slot);
        hunts.remove(&slot);
        paths.remove(&slot);
        rests.remove(&slot);
        giving.remove(&slot);
        yells.forget(slot);
        posts.forget(slot);
        follows.remove(&slot);
        yes.retain(|y| y.0 != slot);
        push.forget(slot);
        for k in takers.iter_mut() {
            k.forget(slot);
        }
        #[cfg(any(test, feature = "testing"))]
        enemy_from_seen.remove(&slot);
        #[cfg(any(test, feature = "testing"))]
        takers_seen.retain(|s| *s != slot);
        #[cfg(any(test, feature = "testing"))]
        escorts_seen.retain(|s| *s != slot);
        #[cfg(any(test, feature = "testing"))]
        post_seen.remove(&slot);
    }

    /// The graph is gone (a new map, a world built again): the walks, the
    /// stands picked on it and, by the next [`Self::graph`], the posts'
    /// surveys go with it, for the next tick to build it again.
    pub(crate) fn new_graph(&mut self) {
        self.nav = None;
        self.nav_job = None;
        self.sites.clear();
        self.radios.clear();
        self.paths.clear();
        self.graph = self.graph.wrapping_add(1);
    }

    /// A graph rebuilt over the same world replaces the one the bots walk:
    /// what rested on the old one goes ([`Self::new_graph`]).
    pub(crate) fn swap_graph(&mut self, g: Arc<NavGraph>) {
        self.new_graph();
        self.nav = Some(g);
    }

    /// The world under the bots changed: its probes' verdicts go with the
    /// graph built over it.
    pub(crate) fn new_world(&mut self) {
        self.new_graph();
        self.creases = Default::default();
        self.probes = Default::default();
    }

    /// A new level under the bots: everything the level kept starts over
    /// but the brains, the match's counts and the build's mode; on
    /// `same_map` the graph and the world built over it stay too. A field
    /// not named here starts over.
    pub(crate) fn new_level(&mut self, same_map: bool) {
        let mut old = std::mem::take(self);
        *self = BotDriver {
            bots: old.bots,
            nav_background: old.nav_background,
            edge_stalls: old.edge_stalls,
            #[cfg(any(test, feature = "testing"))]
            route_plans: old.route_plans,
            graph: old.graph,
            trials: old.trials,
            #[cfg(any(test, feature = "testing"))]
            board_always: old.board_always,
            #[cfg(any(test, feature = "testing"))]
            record_posts: old.record_posts,
            ..Default::default()
        };
        self.posts.tally = old.posts.tally;
        if same_map {
            self.nav = old.nav;
            self.nav_job = old.nav_job;
            self.sites = old.sites;
            self.radios = old.radios;
            self.creases = old.creases;
            self.probes = old.probes;
            self.posts.carry_surveys(&mut old.posts);
        } else {
            self.new_world();
        }
    }

    /// [`NavGraph::zone_stand`], cached per zone in [`Self::sites`]; the
    /// middle of the zone's floor until the graph lands.
    pub(crate) fn zone_stand(&mut self, mins: [f32; 3], maxs: [f32; 3]) -> [f32; 3] {
        if let Some(&(_, _, p)) = self
            .sites
            .iter()
            .find(|(lo, hi, _)| *lo == mins && *hi == maxs)
        {
            return p;
        }
        let mid = [
            (mins[0] + maxs[0]) * 0.5,
            (mins[1] + maxs[1]) * 0.5,
            mins[2],
        ];
        let Some(g) = self.nav.as_ref() else {
            return mid;
        };
        let p = g.zone_stand(mins, maxs).unwrap_or(mid);
        self.sites.push((mins, maxs, p));
        p
    }

    /// [`NavGraph::radio_stand`], cached per radio in [`Self::radios`];
    /// the radio itself until the graph lands.
    pub(crate) fn radio_stand(&mut self, at: [f32; 3], reach: f32, height: f32) -> [f32; 3] {
        if let Some(&(_, p)) = self.radios.iter().find(|(r, _)| *r == at) {
            return p;
        }
        let Some(g) = self.nav.as_ref() else {
            return at;
        };
        let p = g.radio_stand(at, reach, height).unwrap_or(at);
        self.radios.push((at, p));
        p
    }
}

/// A playing or idle body as the driver's team passes read it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Body {
    pub(crate) origin: Vec3,
    pub(crate) velocity: Vec3,
    /// The view's yaw, degrees: a teammate's model shows where he faces.
    pub(crate) yaw: f32,
    /// In the world and alive (`PM_NORMAL`, not dead).
    pub(crate) playing: bool,
    pub(crate) on_ground: bool,
    pub(crate) on_ladder: bool,
}

/// Where a bot's body has stood of late, read off its origin, which a body
/// pressed into a corner or a teammate holds while its velocity swings: within [`REST_REACH`] of one spot
/// it rests, within [`HELD_REACH`] it is held up.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Rest {
    still: Window,
    held: Window,
}

/// A spot the body has stayed within a reach of since it last moved
/// farther, and for how many ticks.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Window {
    at: Vec3,
    ticks: u32,
}

impl Window {
    fn step(&mut self, origin: Vec3, reach: f32) {
        if self.ticks == 0 || origin.distance(self.at) > reach {
            *self = Window {
                at: origin,
                ticks: 1,
            };
        } else {
            self.ticks += 1;
        }
    }
}

/// Ticks within a reach of one spot that a [`Rest`] judges by, and its
/// two reaches: [`MATE_STILL`]'s and [`HELD_UP_SPEED`]'s pace over them.
const REST_TICKS: u32 = 10;
const REST_SECS: f32 = (REST_TICKS as i32 * crate::server::FRAME_MS) as f32 / 1000.0;
const REST_REACH: f32 = MATE_STILL * REST_SECS;
const HELD_REACH: f32 = HELD_UP_SPEED * REST_SECS;

impl Rest {
    /// The windows after a tick with the body at `origin`.
    fn step(&mut self, origin: Vec3) {
        self.still.step(origin, REST_REACH);
        self.held.step(origin, HELD_REACH);
    }

    /// Whether the body has stood within [`REST_REACH`] of one spot for
    /// [`REST_TICKS`].
    fn still(&self) -> bool {
        self.still.ticks >= REST_TICKS
    }

    /// Whether the body has kept within [`HELD_REACH`] of one spot for
    /// [`REST_TICKS`]: slower than [`HELD_UP_SPEED`] over the window.
    fn held(&self) -> bool {
        self.held.ticks >= REST_TICKS
    }
}

/// What [`cover::find`] needs of the bot and its threat that only the game
/// knows: the bot's feet, the threat's eye and the lean sphere's clip mask.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CoverBody {
    pub(crate) origin: Vec3,
    pub(crate) threat_eye: Vec3,
    pub(crate) mask: u32,
}

/// Where a bot stands in the join after its server commands were read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Joining {
    /// Nothing to do this tick past its brain.
    No,
    /// Connected: its gamestate goes out after the replies.
    Joined,
    /// Primed with no body yet: it sends the entering cmd.
    Entering,
}

/// Test-facing: every anchor the posts were asked for since the graph
/// was built, its builds made again and timed (`posts::build_times`).
#[cfg(any(test, feature = "testing"))]
pub(crate) fn post_build_times(w: &impl BotWorld) -> Vec<(String, f64, u64, u64, usize, u64)> {
    let d = w.driver();
    let (Some(g), Some(world)) = (d.nav.as_ref(), w.world()) else {
        return Vec::new();
    };
    let clear = |a: Vec3, b: Vec3| world.collision.shot_trace(a, b).fraction >= 1.0;
    super::posts::build_times(g, &clear, &d.posts.anchors)
}

/// What a game lends the driver for one tick. Each method is a read or a
/// write the driver makes at one point of the tick, and the driver keeps
/// that order (docs/dev/traps.md, "Bots"): a call moved across another changes
/// what the bots draw and see.
pub(crate) trait BotWorld {
    /// The game's objective state, read once a tick before the views and
    /// dealt over them after ([`Self::frame`], [`Self::deal`]).
    type Frame;
    /// A bot's cmds for the tick as the game sends them ([`Self::cmd`]).
    type Cmd;

    /// What a game's route leaves out. Each is a behaviour change to
    /// turn on (the `bot_match` digests pin it).
    ///
    /// The route yields to teammates on and off the ladders, pays to share
    /// a teammate's path (`team::Mates`) and keeps off
    /// [`Self::blocked_nodes`].
    const YIELDS: bool = true;
    /// With [`Self::YIELDS`] off, the route still pays to share a
    /// teammate's path and plans with the bot's own noise and flank on an
    /// objective level, for a bot with `Bot::tactics` on. Neither yields to anyone.
    const SPREADS: bool = false;
    /// The route plans round any other body standing in a bot's way
    /// once it is held up by it ([`crate::nav::Follower::bodies_in_way`]).
    const SHUNS_BODIES: bool = true;
    /// The route plans round a teammate standing still in the way of a
    /// bot held up beside him ([`mates_in_way`]).
    const PARTS_MATES: bool = false;
    /// With [`Self::PARTS_MATES`], a bot held off the ground beside a
    /// still teammate (hung on his capsule at a step) is held up by him
    /// as one standing is.
    const PARTS_MATES_ALOFT: bool = false;
    /// With [`Self::PARTS_MATES`], a still teammate counts by his distance
    /// across, within [`MATE_RISE`] up or down, not in three dimensions: a
    /// guard on a stair's top holds up the bot on the treads under him.
    const PARTS_MATES_FLAT: bool = false;
    /// With [`Self::PARTS_MATES`], the way round a still teammate keeps
    /// off every node where a body's box would meet his, not only the
    /// node nearest him: two guards a node apart left a gap on the grid
    /// no box fits through.
    const PARTS_MATES_BOX: bool = false;
    /// The route's edge cues that step CoD1's pmove: the lip, the push off
    /// the rungs, the unpin ([`Self::weapon_defs`]).
    const PMOVE_PROBES: bool = true;
    /// A mantle edge is followed to its landing however far across it
    /// lies ([`crate::nav::Follower::long_mantles`]).
    const LONG_MANTLES: bool = false;
    /// The follower reads a waypoint as off the path only a reach past
    /// the build's ([`crate::nav::Follower::foot_slack`]).
    const FOOT_SLACK: bool = false;
    /// On a mantle edge the bot runs at the landing its probe proved, not
    /// at the node the edge ends at ([`crate::nav::Follower::mantle_land`]).
    const MANTLE_AIMS: bool = false;
    /// A mantle edge down is taken from rest at its foot, facing the wall
    /// ([`crate::nav::Follower::mantle_rests`]), even where CoD1's walks
    /// proved the graph.
    const MANTLE_RESTS: bool = false;
    /// A bot gives up a mantle edge up whose landing another body stands
    /// still on ([`crate::nav::Follower::mantle_held`]).
    const MANTLE_YIELDS: bool = false;
    /// A bot that walked out its plan to an objective's point and comes no
    /// nearer it gives the point up for a while ([`Bot::arrived_goal`]).
    const GIVES_UP_GOALS: bool = false;
    /// By a ladder's head that a walk leaves down onto a ledge, with an
    /// enemy in view, no key steps toward a drop that hurts, and a body
    /// moving that way brakes ([`BotView::brink`]).
    const HOLDS_LADDER_HEADS: bool = true;
    /// What a jump edge adds to a plan's length
    /// ([`crate::nav::Follower::jump_cost`]).
    const JUMP_COST: f32 = 0.0;
    /// The bots' world holds still for the level ([`Self::world`] never
    /// moves a brush), so a drop or wall probe from a spot reads the same
    /// on every tick and [`BotDriver::probes`] keeps it.
    const STILL_WORLD: bool = false;
    /// A move key goes out as its sign times 127 ([`BotView::whole_keys`]):
    /// a walker's side watch and heard-step look turn the view to the path
    /// or exactly `eyes::WHOLE_WATCH_DEG` off it (docs/dev/traps.md, "Bots").
    const WHOLE_KEYS: bool = false;
    /// Takers a `dom` flag the side does not hold, under `Bot::dom_take`
    /// (`takers::want_dom`). UO takes a flag faster with more cappers
    /// (coduo-diff.md 10).
    const DOM_TAKERS: u8 = 2;
    /// The rows of the game's quick message menus its bots yell with.
    const YELLS: &'static super::yell::Rows;

    fn driver(&self) -> &BotDriver;
    fn driver_mut(&mut self) -> &mut BotDriver;
    /// `level.time` of the frame the bots move in.
    fn now(&self) -> i32;
    /// What an `mr` names, and the rounds' rotation seed (`team::round_rank`).
    fn server_id(&self) -> i32;
    /// The engine family and the level's gametype, which pick the spawn
    /// classes the enemy comes from ([`crate::nav::gametype_prefixes`]).
    fn spawn_gametype(&self) -> (crate::nav::SpawnGame, String);
    fn world(&self) -> Option<&World>;
    /// Whether a client still holds `slot`.
    fn connected(&self, slot: usize) -> bool;
    /// A planted S&D bomb's fuse in the stock script, ms; `None` where the
    /// level runs no bomb.
    fn bomb_fuse_ms(&self) -> Option<i32>;
    /// The hold an S&D defuse takes in the stock script, ms; `None` where
    /// the level runs no bomb.
    fn defuse_ms(&self) -> Option<i32>;

    /// The shots and blasts since the last tick, in sim order.
    fn take_noises(&mut self) -> Vec<Noise>;
    /// The quick messages the bots read that players played since the last
    /// tick ([`crate::game::builtins::sound::QUICK_ALIASES`]); none by
    /// default.
    fn take_calls(&mut self) -> Vec<(usize, QuickCall, i32)> {
        Vec::new()
    }
    /// The bot admin's pass (`crate::server::bot_admin::manage`).
    fn manage(&mut self);
    /// The tick found no bot after [`Self::manage`].
    fn idle(&mut self) {}
    /// The graph's build, poll and rebuild, and whatever the game blocks
    /// on it, before the bots read it.
    fn nav_tick(&mut self);
    /// Every slot's script team.
    fn teams(&mut self) -> Vec<i32>;

    /// Pass 1 for one bot: the reliable commands it was sent since the
    /// last tick, answered as a menu-opening client would, into `replies`.
    fn read_commands(
        &mut self,
        slot: usize,
        sid: i32,
        replies: &mut Vec<(usize, String)>,
    ) -> Joining;

    fn frame(&mut self) -> Self::Frame;
    /// The hit the bot in `slot` felt, read every tick ahead of its enemy
    /// lookup, cached or not; [`Self::enemy`] and [`Self::view`] read it.
    fn feel(&mut self, _slot: usize) {}
    /// The health packs lying about, for the retreat's heal; none by
    /// default (CoD2's and CoD4's stock levels place none).
    fn health_packs(&mut self) -> Vec<[f32; 3]> {
        Vec::new()
    }
    fn body(&self, slot: usize) -> Option<Body>;
    /// The enemy the bot in `slot` fights, looked for afresh.
    fn enemy(&self, slot: usize, teams: &[i32]) -> Option<EnemyView>;
    /// The body in `slot` as the brain reads it; `None` with no body.
    fn view(&self, slot: usize, enemy: Option<EnemyView>) -> Option<BotView>;
    /// The last hit on the client in `slot`, bot or not, as
    /// [`BotView::hurt`] holds it for a bot: the boards read a human
    /// teammate's ([`write_boards`]). None by default.
    fn hurt_of(&self, _slot: usize) -> Option<super::Hurt> {
        None
    }
    /// [`BotView::friend_in_line`] and [`BotView::sidestep`] against
    /// `target`, `held` the sidestep under way; by default no teammate is
    /// in the line and no sidestep is picked (CoD1's alone).
    fn friend_in_line(
        &self,
        _slot: usize,
        _target: [f32; 3],
        _teams: &[i32],
        _held: Option<([f32; 3], i32)>,
    ) -> (bool, Option<[f32; 3]>) {
        (false, None)
    }
    fn cover_body(&self, slot: usize, threat: usize) -> Option<CoverBody>;
    /// Pass 2's objective roles over every view.
    fn deal(
        &mut self,
        frame: Self::Frame,
        teams: &[i32],
        solo: &[usize],
        round: u32,
        views: &mut Vec<(usize, BotView)>,
    );

    /// Pass 3 for one bot ahead of its goal and route: the game's own
    /// throws (CoD2's smoke).
    fn pre_route(&mut self, _slot: usize, _view: &mut BotView, _teams: &[i32]) {}
    /// The route just walked `follower` along `g`.
    fn routed(&mut self, _slot: usize, _follower: &Follower, _g: &NavGraph) {}
    /// Pass 3 for one bot after its route, ahead of the drop probe: the
    /// game's own walks over the waypoint (CoD2's guns and dropped guns).
    fn pre_think(&mut self, _slot: usize, _view: &mut BotView, _teams: &[i32]) {}
    /// Whether the brain's respawn (`Bot::take_kill`) is held off.
    fn keeps_alive(&mut self, _slot: usize) -> bool {
        false
    }
    /// The client commands the brain's respawn for `why` goes out as for
    /// the bot in `slot` on `team`: `kill` by default.
    fn respawn(&mut self, _slot: usize, _team: i32, _why: Respawn) -> Vec<String> {
        vec!["kill".into()]
    }
    /// The brain's `cmd` for the bot in `slot` as the game sends it, right
    /// after `think`; `None` sends nothing.
    fn cmd(&mut self, slot: usize, cmd: UserCmd, view: &BotView) -> Option<Self::Cmd>;

    /// The bot's body as the follower's edge tests read it (CoD1's
    /// playerstate).
    fn move_ps(&self, slot: usize) -> Option<vcod_common::pmove::PlayerState>;
    /// The fall that kills the body in `slot` now
    /// ([`crate::nav::fall_that_kills`]); none known by default.
    fn fall_kills(&self, _slot: usize) -> Option<f32> {
        None
    }
    /// Whether pmove's climb is under way for the body in `slot`
    /// ([`crate::nav::Follower::climbing`]); never by default.
    fn climbing(&self, _slot: usize) -> bool {
        false
    }
    /// The graph nodes the follower of the bot in `slot` keeps off; none
    /// by default (only UO's parked vehicles block nodes).
    fn blocked_nodes(&self, _slot: usize) -> Arc<[u32]> {
        Arc::default()
    }
    /// The weapon table the edge probes step pmove with; read only under
    /// [`Self::PMOVE_PROBES`], so empty by default.
    fn weapon_defs(&self) -> &[Option<vcod_common::weapon::WeaponDef>] {
        &[]
    }
    /// The driver's seat's waypoint toward `goal`; marks
    /// [`SeatView::short`] when the route ran out short of it. No seats
    /// by default.
    fn drive_waypoint(
        &mut self,
        _slot: usize,
        _goal: Goal,
        _seat: &mut SeatView,
    ) -> Option<[f32; 3]> {
        None
    }
    /// The bot in `slot` is out of a driver's seat.
    fn forget_drive(&mut self, _slot: usize) {}
    /// [`BotView::lob`]: the throw of grenade `weapon` that bursts nearest
    /// `target`. Adds the world traces it ran to `traces` (CoD2's and
    /// CoD4's; CoD1's, kept by its memo, counts none).
    fn lob_probe(
        &self,
        slot: usize,
        weapon: u8,
        target: [f32; 3],
        teams: &[i32],
        traces: &mut u32,
    ) -> Option<[f32; 2]>;
    /// A frag turned away ([`Bot::throw_away`]) is looked a clear throw for
    /// all round ([`Self::away_probe`]), not only at the spot straight along
    /// its yaw: one that cannot be put back goes whatever that finds.
    const FANS_AWAY: bool = false;
    /// [`BotView::lob`] for the frag `weapon` thrown away about `yaw`
    /// ([`super::away`]), under [`Self::FANS_AWAY`]. Adds its world traces to
    /// `traces`.
    fn away_probe(
        &self,
        _slot: usize,
        _weapon: u8,
        _yaw: f32,
        _teams: &[i32],
        _traces: &mut u32,
    ) -> Option<[f32; 2]> {
        None
    }
    /// [`BotWorld::lob_probe`] for a frag into a held `bas` room
    /// ([`Bot::room_frag`]), also tried `toward` the bot's next waypoint and
    /// let off the walls into the room; the plain probe where no game has
    /// `bas`.
    fn room_lob_probe(
        &self,
        slot: usize,
        weapon: u8,
        target: [f32; 3],
        teams: &[i32],
        _toward: Option<[f32; 3]>,
        traces: &mut u32,
    ) -> Option<[f32; 2]> {
        self.lob_probe(slot, weapon, target, teams, traces)
    }

    /// Client commands queued for the bots outside the tick; none by
    /// default (CoD2's and CoD4's admin answers at once).
    fn take_orders(&mut self) -> Vec<(usize, String)> {
        Vec::new()
    }
    /// One client command from the bot in `slot`.
    fn bot_command(&mut self, slot: usize, text: String);
    /// The index of the script menu `name` among the menu configstrings,
    /// what an `mr` names it by; `None` when the level has none.
    fn menu_index(&self, name: &str) -> Option<usize>;
    /// How long the script's menu loop waits after a quick message, ms
    /// ([`super::yell::Gate::holds_menus`]).
    fn menu_wait_ms(&self) -> i32 {
        super::yell::MENU_WAIT_MS
    }
    /// The client whose hit on the body in `slot` was the last, within the
    /// last second: who a death just now is credited to.
    fn killer(&self, _slot: usize) -> Option<usize> {
        None
    }
    /// The joined bot's gamestate; called only for a bot
    /// [`Self::read_commands`] returned [`Joining::Joined`] for.
    fn begin(&mut self, _slot: usize) {}
    /// The bots' cmds are one packet: stamped once before them.
    fn bot_packet(&mut self);
    /// The bot's cmd for the tick, `split` into a climber's cmds on the
    /// rungs or held in the air (`Bot::held`).
    fn send_cmd(&mut self, slot: usize, cmd: Self::Cmd, split: bool);
    /// The entering cmd of a bot [`Self::read_commands`] returned
    /// [`Joining::Entering`] for.
    fn enter(&mut self, _slot: usize) {}
    /// The bot read every reliable command sent; a game that acknowledges
    /// them as it reads them ([`Self::manage`]) leaves this empty.
    fn ack(&mut self, _slot: usize) {}
    /// The tick's last step, after the acks.
    fn tick_done(&mut self) {}
}

/// A level whose bots share out a team objective: `sd`, `re` and UO's
/// `ctf`, `dom`, `hq` and `bas`.
pub(crate) fn team_objective(v: &BotView) -> bool {
    v.sd.is_some() || v.re.is_some() || v.uo.is_some()
}

/// [`BotView::squad`] over each side's S&D and `re` attackers with team
/// play and `Bot::squad` on, dead ones counted, so a death keeps the rest
/// in their parts: [`super::team::squad`] by their
/// [`super::team::round_rank`]. A `re` carrier stays in the main group.
fn deal_squads(
    bots: &BTreeMap<usize, Bot>,
    views: &mut [(usize, BotView)],
    teams: &[i32],
    round: u32,
) {
    use crate::game::script::{TEAM_ALLIES, TEAM_AXIS};
    let attacks = |slot: usize, v: &BotView| {
        bots.get(&slot).is_some_and(|b| b.team_play && b.squad)
            && (v.sd.as_ref().map(|sd| sd.role))
                .or(v.re.as_ref().map(|re| re.role))
                .is_some_and(|r| r == super::ObjRole::Attack)
    };
    let carries = |v: &BotView| {
        v.re.as_ref()
            .is_some_and(|re| re.objectives.iter().any(|o| o.mine))
    };
    for team in [TEAM_AXIS, TEAM_ALLIES] {
        let side: Vec<usize> = views
            .iter()
            .filter(|(s, v)| teams.get(*s) == Some(&team) && attacks(*s, v))
            .map(|(s, _)| *s)
            .collect();
        for (s, v) in views.iter_mut().filter(|(s, _)| side.contains(s)) {
            let rank = super::team::round_rank(*s, &side, team, round);
            v.squad = match carries(v) {
                true => super::team::Squad::Main,
                false => super::team::squad(rank, side.len()),
            };
        }
    }
}

/// An S&D site with an enemy seen within this of its stand is under
/// attack, and stays so this long past the last such sighting, ms
/// ([`super::SdView::hot`]).
const HOT_NEAR: f32 = 1000.0;
pub(crate) const HOT_MS: i32 = 10_000;

/// [`super::SdView::hot`] over each side's S&D defenders before a plant,
/// from the enemies its playing bots see this tick: the site nearest a
/// sighting within [`HOT_NEAR`], held [`HOT_MS`] past the last one.
fn deal_hot<W: BotWorld>(w: &mut W, views: &mut [(usize, BotView)], teams: &[i32]) {
    use crate::game::script::{TEAM_ALLIES, TEAM_AXIS};
    let (now, round) = (w.now(), w.server_id() as u32);
    let posts = &mut w.driver_mut().posts;
    if posts.round != round {
        posts.round = round;
        posts.hot = [None; 2];
    }
    for (i, team) in [TEAM_AXIS, TEAM_ALLIES].into_iter().enumerate() {
        let mine = |s: usize| teams.get(s) == Some(&team);
        let sites: Vec<[f32; 3]> = views
            .iter()
            .filter(|(s, _)| mine(*s))
            .find_map(|(_, v)| {
                v.sd.as_ref()
                    .filter(|sd| sd.role == super::ObjRole::Defend && sd.bomb.is_none())
                    .map(|sd| sd.sites.iter().map(|x| x.stand).collect())
            })
            .unwrap_or_default();
        if sites.len() < 2 {
            w.driver_mut().posts.hot[i] = None;
            continue;
        }
        let near = views
            .iter()
            .filter(|(s, v)| mine(*s) && v.playing && !v.dead)
            .filter_map(|(_, v)| v.enemy.map(|e| e.origin))
            .flat_map(|e| {
                sites
                    .iter()
                    .enumerate()
                    .map(move |(k, st)| (k, super::dist_sq(e, *st)))
            })
            .filter(|(_, d)| *d < HOT_NEAR * HOT_NEAR)
            .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        let hot = &mut w.driver_mut().posts.hot[i];
        match near {
            Some((k, _)) => *hot = Some((k, now.wrapping_add(HOT_MS))),
            None if hot.is_some_and(|(_, until)| now.wrapping_sub(until) >= 0) => *hot = None,
            None => {}
        }
        let h = hot.map(|(k, _)| k);
        for (s, v) in views.iter_mut().filter(|(s, _)| mine(*s)) {
            let on = w
                .driver()
                .bots
                .get(s)
                .is_some_and(|b| b.converge && b.team_play);
            if let Some(sd) =
                v.sd.as_mut()
                    .filter(|sd| on && sd.role == super::ObjRole::Defend)
            {
                sd.hot = h;
            }
        }
    }
}

/// [`super::SdView::bomb_left_ms`] over the S&D views, the fuse read only
/// with a bomb down.
fn deal_bomb_left<W: BotWorld>(w: &mut W, views: &mut [(usize, BotView)]) {
    let shown = views
        .iter()
        .any(|(_, v)| v.sd.as_ref().is_some_and(|sd| sd.bomb.is_some()));
    let fuse = if shown { w.bomb_fuse_ms() } else { None };
    let (now, round) = (w.now(), w.server_id() as u32);
    bomb_left(&mut w.driver_mut().bomb_down, fuse, now, round, views);
}

/// [`super::SdView::bomb_left_ms`]: `fuse` less the ms since `down`, the
/// round and time the bomb was first seen down in it. A tick with no bomb
/// shown clears `down`, so `sab`'s bomb planted again counts afresh.
fn bomb_left(
    down: &mut Option<(u32, i32)>,
    fuse: Option<i32>,
    now: i32,
    round: u32,
    views: &mut [(usize, BotView)],
) {
    let shown = |v: &BotView| v.sd.as_ref().is_some_and(|sd| sd.bomb.is_some());
    if !views.iter().any(|(_, v)| shown(v)) {
        *down = None;
        return;
    }
    let at = match *down {
        Some((r, at)) if r == round => at,
        _ => {
            *down = Some((round, now));
            now
        }
    };
    let left = fuse.map(|f| f.saturating_sub(now.wrapping_sub(at)).max(0));
    for sd in views.iter_mut().filter_map(|(_, v)| v.sd.as_mut()) {
        if sd.bomb.is_some() {
            sd.bomb_left_ms = left;
        }
    }
}

/// Every [`SHELTER_EVERY`]th tick a bot near its objective samples how
/// many of the ways in see it ([`super::BotView::exposure`]).
const SHELTER_EVERY: i32 = 5;
/// Near its objective: within this of the point it centres on.
pub(crate) const OBJ_NEAR: f32 = 800.0;

/// [`super::BotView::guard_post`] over each side's guards of one
/// objective ([`super::posts::assign_by`]), with team play and
/// `Bot::tactics` on, and [`super::BotView::exposure`] for every bot
/// near its objective. The surveys are made here, once per objective
/// and graph, before any bot thinks, and the posts' lists one objective a
/// tick ([`super::posts::Posts::waits`]). With `Bot::far` on, a side's guards
/// hold outposts on the ways in and its cues pull a share of them back
/// ([`deal_far`]); `heard` is the tick's, for the cues, and `on_side`
/// tells who died since.
fn deal_posts<W: BotWorld>(
    w: &mut W,
    views: &mut [(usize, BotView)],
    teams: &[i32],
    heard: Heard,
    on_side: &[(usize, i32, [f32; 3])],
) {
    let Some(g) = w.driver().nav.clone() else {
        return;
    };
    let (now, round) = (w.now(), w.server_id() as u32);
    // Each living bot on foot with an objective that holds still: the
    // anchor its posts are dealt round (a guard), else one its exposure is
    // counted against, whether it plays by posts, and how it holds.
    let wants: Vec<Want> = views
        .iter()
        .filter(|(_, v)| v.playing && !v.dead && v.seat.is_none())
        .filter_map(|(s, v)| {
            let b = w.driver().bots.get(s)?;
            let (a, guard) = match b.guard_anchor(v) {
                Some(a) => (a, true),
                None => (b.counted_anchor(v)?, false),
            };
            let posted = guard && b.tactics && b.team_play;
            Some(Want {
                cover: b.posts,
                patrol: b.patrol,
                slot: *s,
                team: *teams.get(*s)?,
                anchor: a,
                posted,
                lane: b.lane_target(v),
                hold: b.guard_hold(v),
                cues: b.cues,
                travel: b.travel && b.team_play,
                hearing: b.skill.hearing,
                eyes: b.sees(super::eyes::Part::Guard),
                plant: b.plant_watch,
            })
        })
        .collect();
    // A post on a node a guard's follower keeps off (under a parked hull,
    // in a burning one's reach) is passed over.
    let blocked: Vec<(usize, Arc<[u32]>)> = (wants.iter())
        .filter(|x| x.posted)
        .map(|x| (x.slot, w.blocked_nodes(x.slot)))
        .filter(|(_, b)| !b.is_empty())
        .collect();
    let covered = |slot: usize, p: Vec3| {
        blocked.iter().any(|(s, b)| {
            *s == slot
                && g.nearest(p.into())
                    .is_some_and(|n| b.binary_search(&n).is_ok())
        })
    };
    let graph = w.driver().graph;
    let sites = keep_sites(&mut w.driver_mut().sd_sites, views, round);
    let mut kept = std::mem::take(&mut w.driver_mut().posts);
    kept.new_tick();
    // A guard listening to a heard step starts no new hop.
    for (s, h) in kept.held.iter_mut() {
        h.waits = w.driver().bots.get(s).is_some_and(Bot::listens);
    }
    let Some(world) = w.world() else {
        w.driver_mut().posts = kept;
        return;
    };
    let clear = |a: Vec3, b: Vec3| world.collision.shot_trace(a, b).fraction >= 1.0;
    deal_posts_in(
        &mut kept,
        (graph, &g),
        &clear,
        &covered,
        (now, round),
        views,
        &wants,
        (teams, heard, on_side, &sites),
    );
    w.driver_mut().posts = kept;
}

/// The round's bombzone stands: this tick's while any stands, else those
/// kept from its last tick with one ([`super::SdView::sites`] empties once
/// a bomb is down). Another round's are forgotten.
fn keep_sites(
    kept: &mut Option<(u32, Vec<[f32; 3]>)>,
    views: &[(usize, BotView)],
    round: u32,
) -> Vec<[f32; 3]> {
    let standing = (views.iter())
        .filter_map(|(_, v)| v.sd.as_ref())
        .find(|s| !s.sites.is_empty());
    if let Some(sd) = standing {
        let stands = sd.sites.iter().map(|s| s.stand);
        match kept {
            Some((r, v)) if *r == round && v.iter().copied().eq(stands.clone()) => {}
            _ => *kept = Some((round, stands.collect())),
        }
    }
    match kept {
        Some((r, v)) if *r == round => v.clone(),
        _ => Vec::new(),
    }
}

/// Where a retake of the objective at `centre` comes from, as the
/// attackers know it: the defenders' spawn mean (`enemy_from`), then each
/// of the round's `sites` but the one nearest `centre`.
fn retake_sources(enemy_from: Option<[f32; 3]>, sites: &[[f32; 3]], centre: [f32; 3]) -> Vec<Vec3> {
    let own = (sites.iter().copied())
        .min_by(|a, b| super::dist_sq(*a, centre).total_cmp(&super::dist_sq(*b, centre)));
    (enemy_from.into_iter())
        .chain(sites.iter().copied().filter(|s| Some(*s) != own))
        .map(Vec3::from)
        .collect()
}

/// With `Bot::plant_watch` on for an attacking side whose first guard's
/// view is `v`, what its guards of the objective at `centre` watch from:
/// round its planter, the retake's sources ([`retake_sources`]), taken in
/// turn; round its planted bomb, the bomb and the sources. Empty and
/// `None` otherwise.
fn plant_watch(
    v: Option<&BotView>,
    sites: &[[f32; 3]],
    centre: [f32; 3],
) -> (Vec<Vec3>, Option<(super::BombView, Vec<Vec3>)>) {
    let Some(sd) = v
        .and_then(|v| v.sd.as_ref())
        .filter(|sd| sd.role == super::ObjRole::Attack)
    else {
        return (Vec::new(), None);
    };
    let sources = || retake_sources(v.and_then(|v| v.enemy_from), sites, centre);
    match sd.bomb {
        None if sd.cover == Some(centre) => (sources(), None),
        Some(b) if b.origin == centre => (Vec::new(), Some((b, sources()))),
        _ => (Vec::new(), None),
    }
}

/// The teams, noises and playing clients by side that [`deal_posts_in`]
/// reads of the tick, and the round's bombzone stands ([`keep_sites`]).
type TickSides<'a> = (
    &'a [i32],
    Heard<'a>,
    &'a [(usize, i32, [f32; 3])],
    &'a [[f32; 3]],
);

/// [`deal_posts`] past its reads of the world: `kept` dealt over `views`
/// for `wants` on graph `g` (generation `graph`), `clear` the shot
/// trace's verdict, `covered` a guard's follower keeping off a post.
fn deal_posts_in(
    kept: &mut super::posts::Posts,
    (graph, g): (u64, &Arc<crate::nav::NavGraph>),
    clear: &dyn Fn(Vec3, Vec3) -> bool,
    covered: &dyn Fn(usize, Vec3) -> bool,
    (now, round): (i32, u32),
    views: &mut [(usize, BotView)],
    wants: &[Want],
    (teams, heard, on_side, sites): TickSides,
) {
    use super::posts;
    type Groups = Vec<((i32, posts::Key), Vec<(usize, Vec3)>)>;
    let join = |groups: &mut Groups, k: (i32, posts::Key), m: (usize, Vec3)| match groups
        .iter_mut()
        .find(|(g, _)| *g == k)
    {
        Some((_, g)) => g.push(m),
        None => groups.push((k, vec![m])),
    };
    let (mut groups, mut laned): (Groups, Groups) = Default::default();
    #[cfg(any(test, feature = "testing"))]
    kept.surveyed.clear();
    let mut surveys: Vec<(posts::Key, std::sync::Arc<posts::Survey>, posts::Anchor)> = Vec::new();
    if kept.bomb_line.is_some()
        && !(views.iter()).any(|(_, v)| v.sd.as_ref().is_some_and(|s| s.bomb.is_some()))
    {
        kept.bomb_line = None;
    }
    for want in wants {
        let (slot, team, a) = (want.slot, want.team, want.anchor);
        let key = a.key();
        let survey = kept.survey(graph, g, clear, &a);
        #[cfg(any(test, feature = "testing"))]
        kept.surveyed.insert(slot, survey.clone());
        let Some(i) = views.iter().position(|(s, _)| *s == slot) else {
            continue;
        };
        let v = &mut views[i].1;
        if super::dist_sq(v.origin, a.centre()) < OBJ_NEAR * OBJ_NEAR {
            if (now / crate::server::FRAME_MS + slot as i32) % SHELTER_EVERY == 0 {
                match survey.exposure(clear, Vec3::from(v.origin), v.eye_height) {
                    Some(e) => kept.exposure.insert(slot, e),
                    None => kept.exposure.remove(&slot),
                };
            }
            v.exposure = kept.exposure.get(&slot).copied();
        }
        if want.posted {
            join(&mut groups, (team, key), (slot, v.origin.into()));
        }
        if want.lane {
            join(&mut laned, (team, key), (slot, v.origin.into()));
        }
        if (want.posted || want.lane) && !surveys.iter().any(|(k, _, _)| *k == key) {
            surveys.push((key, survey, a));
        }
    }
    let member =
        |groups: &Groups, s: &usize| groups.iter().any(|(_, g)| g.iter().any(|(m, _)| m == s));
    kept.held.retain(|s, _| member(&groups, s));
    kept.lanes.retain(|s, _| member(&laned, s));
    kept.collapse
        .retain(|s, c| member(&groups, s) && now.wrapping_sub(c.until) < 0);
    kept.falling.retain(|_, f| now.wrapping_sub(f.until) < 0);
    kept.heard.retain(|_, until| now.wrapping_sub(*until) < 0);
    let first = |slot: usize| wants.iter().find(|x| x.slot == slot);
    for ((_, key), bots) in &laned {
        let Some((_, survey, a)) = surveys.iter().find(|(k, _, _)| k == key) else {
            continue;
        };
        let centre = Vec3::from(a.centre());
        let far = match first(bots[0].0) {
            Some(x) if x.travel => posts::TRAVEL_LANE_FAR,
            _ => posts::LANE_FAR,
        };
        for (slot, via) in posts::lanes(survey, *key, centre, bots, &mut kept.lanes, now, far) {
            if let Some((_, v)) = views.iter_mut().find(|(s, _)| *s == slot) {
                v.lane = Some(via.into());
            }
        }
    }
    let died: Vec<(i32, [f32; 3])> = kept
        .alive
        .iter()
        .filter(|(s, (t, _))| teams.get(**s) == Some(t) && !on_side.iter().any(|c| c.0 == **s))
        .map(|(_, x)| *x)
        .collect();
    kept.fallen
        .retain(|f| now.wrapping_sub(f.2) < posts::FALLEN_MS);
    kept.fallen.extend(died.iter().map(|&(t, p)| (t, p, now)));
    for (slot, v) in views.iter_mut() {
        let team = teams.get(*slot);
        v.fallen = kept
            .fallen
            .iter()
            .filter(|f| Some(&f.0) == team)
            .map(|f| f.1)
            .collect();
    }
    for ((team, key), guards) in &groups {
        let Some((_, survey, a)) = surveys.iter().find(|(k, _, _)| k == key) else {
            continue;
        };
        let Some(want) = first(guards[0].0).copied() else {
            continue;
        };
        let centre = a.centre();
        let mut posted: Vec<(usize, posts::Post, Option<[f32; 3]>)> = Vec::new();
        let lead = views.iter().find(|(s, _)| *s == guards[0].0);
        let (cover_from, planted) =
            plant_watch(lead.map(|(_, v)| v).filter(|_| want.plant), sites, centre);
        let mut lined = None;
        let band = match want.hold {
            super::GuardHold::Far => Some(&posts::OUT_BAND),
            super::GuardHold::FarNear => Some(&posts::CTF_NEAR_BAND),
            _ => None,
        };
        // A side's guards share the deal: the first one's `Bot::posts`
        // picks today's posts or the cover ones for all of them, made the
        // first time a side asks. The side waits, unposted, for a tick its
        // anchor's builds may take ([`posts::Posts::waits`]).
        let cover = want.cover;
        // The circuit (patrol on, outposts dealt) is made over the cover
        // deal's posts round the objective, cover on or off.
        let circling = want.patrol && band.is_some();
        let need: Vec<posts::List> = (band.map(posts::List::Outer).into_iter())
            .chain((cover || circling).then_some(posts::List::CoverInner))
            .chain(band.filter(|_| cover).map(posts::List::CoverOuter))
            .collect();
        if kept.waits(a, &need) {
            continue;
        }
        let far = band.map(|b| kept.outer(graph, g, clear, a, b));
        let inner_cover = cover.then(|| kept.cover_inner(graph, g, clear, a, survey));
        let inner: &[posts::Post] = inner_cover.as_deref().unwrap_or(&survey.posts);
        // The first one's `Bot::patrol` sets the side's patrol the same way.
        let patrol = want.patrol;
        match far.filter(|o| !o.posts.is_empty()).zip(band) {
            Some((outer, band)) => {
                let outer_cover = cover.then(|| kept.cover_outer(graph, g, clear, a, band));
                // Built only once a guard walks it ([`deal_far`]).
                let circuit = |kept: &mut posts::Posts| kept.circuit(graph, g, clear, a, survey);
                let tick = Tick {
                    now,
                    round,
                    teams,
                    heard,
                    died: &died,
                };
                let plant = planted.as_ref().map(|(bomb, sources)| PlantDeal {
                    aim: bomb.aim.into(),
                    sources,
                    clear,
                });
                lined = deal_far(
                    kept,
                    &tick,
                    views,
                    wants,
                    *team,
                    *key,
                    centre,
                    guards,
                    (inner, outer_cover.as_deref().unwrap_or(&outer.posts)),
                    patrol.then_some(&circuit as MakeCircuit),
                    &covered,
                    plant.as_ref(),
                    &mut posted,
                );
            }
            None => {
                let careful = (want.hold == super::GuardHold::Back).then_some(centre);
                let rules = posts::Rules {
                    patrol,
                    ..posts::INNER
                };
                let dealt = posts::assign_by(
                    inner,
                    &rules,
                    *key,
                    guards,
                    &mut kept.held,
                    now,
                    round,
                    &covered,
                );
                for (slot, p) in dealt {
                    posted.push((slot, p, careful));
                }
            }
        }
        // With `Bot::eyes` on, a guard on a post round the objective
        // watches a way in while the objective itself needs no watching.
        let eyed = |slot: usize| first(slot).is_some_and(|x| x.eyes);
        // Any guard of the side hears for it, eyed or not; only the eyed act.
        let heard_here = guards.iter().any(|(s, _)| eyed(*s)) && {
            let side = (*team, *key);
            let hear =
                |n: &Noise| guards_hear(n, teams, wants, *team, centre, posts::CUE_FIRE, guards);
            if heard.sounds.iter().any(hear) {
                kept.heard
                    .insert(side, now.wrapping_add(posts::OBJECTIVE_HEARD_MS));
            }
            kept.heard
                .get(&side)
                .is_some_and(|u| now.wrapping_sub(*u) < 0)
        };
        // A planter's guards take the retake's sources in turn, by slot.
        let mut covers: Vec<usize> = Vec::new();
        if !cover_from.is_empty() {
            covers.extend(posted.iter().map(|x| x.0));
            covers.sort_unstable();
        }
        let source = |slot: usize| {
            let i = covers.iter().position(|s| *s == slot)?;
            Some(cover_from[i % cover_from.len()])
        };
        for (slot, p, careful) in posted {
            if let Some((_, v)) = views.iter_mut().find(|(s, _)| *s == slot) {
                let feet = Vec3::from(v.origin);
                let watches = eyed(slot)
                    && p.lane == posts::NO_LANE
                    && !heard_here
                    && !objective_shown(v, centre);
                let from = source(slot).or(v.enemy_from.filter(|_| watches).map(Vec3::from));
                let approach = from.and_then(|from| {
                    let h = kept.held.get_mut(&slot)?;
                    let r = posts::draw(slot, round, posts::APPROACH_SALT ^ h.since as u32);
                    *h.approach
                        .get_or_insert_with(|| posts::approach(survey, clear, p.at, from, r))
                });
                let h = kept.held.get_mut(&slot);
                let arms = (cover, patrol);
                let mut post = guard_post(&p, h, arms, careful, slot, round, feet, now);
                post.approach = approach.map(Into::into);
                // The bomb-line guard holds its post's line: no patrol, no step out.
                if lined == Some(slot) {
                    post.at = p.at.into();
                    post.patrol = None;
                }
                v.guard_post = Some(post);
            }
        }
    }
    deal_hunt(kept, views, wants, teams, now);
    kept.alive = on_side.iter().map(|&(s, t, p)| (s, (t, p))).collect();
}

/// `slot`'s view of its dealt post `p`, kept as `h`, with the side's
/// `(cover, patrol)` arms ([`Want`]): with cover on, the spot
/// [`super::posts::peek`] names this tick for `feet`; with patrol on, its
/// patrol, keyed on `p`'s node whichever spot it stands on.
pub(super) fn guard_post(
    p: &super::posts::Post,
    h: Option<&mut super::posts::Held>,
    (cover, patrol): (bool, bool),
    careful: Option<[f32; 3]>,
    slot: usize,
    round: u32,
    feet: Vec3,
    now: i32,
) -> super::GuardPost {
    let patrol = (h.as_deref()).filter(|_| patrol).map(|h| super::Patrol {
        post: p.at.into(),
        walk: h.hop,
        glance: h.glance.map(|g| g.to_array()),
    });
    let at = match h.filter(|_| cover) {
        Some(h) => super::posts::peek(h, slot, round, feet, now),
        None => p.at,
    };
    super::GuardPost {
        at: at.into(),
        crouch: p.crouch,
        look: p.look.into(),
        careful,
        exact: cover,
        patrol,
        approach: None,
    }
}

/// One bot's part in [`deal_posts`].
#[derive(Clone, Copy)]
struct Want {
    slot: usize,
    /// `Bot::posts`: the cover deal.
    cover: bool,
    /// `Bot::patrol`: patrol holds, glances and the circuit.
    patrol: bool,
    team: i32,
    anchor: super::posts::Anchor,
    posted: bool,
    lane: bool,
    hold: super::GuardHold,
    cues: bool,
    travel: bool,
    hearing: f32,
    /// `Bot::eyes`: on a post round the objective it watches a way in.
    eyes: bool,
    /// `Bot::plant_watch`: an attacker covers its planter and its planted
    /// bomb from the ways a retake comes by.
    plant: bool,
}

/// What [`deal_far`] reads of an attacking side's planted bomb under
/// `Bot::plant_watch`.
struct PlantDeal<'a> {
    /// The bomb's aim point ([`super::BombView::aim`]).
    aim: Vec3,
    /// Where a retake comes from ([`retake_sources`]).
    sources: &'a [Vec3],
    clear: &'a dyn Fn(Vec3, Vec3) -> bool,
}

/// What [`deal_far`] reads of the tick.
struct Tick<'a> {
    now: i32,
    round: u32,
    teams: &'a [i32],
    heard: Heard<'a>,
    /// Each side's clients playing last tick and not this one: team, feet.
    died: &'a [(i32, [f32; 3])],
}

/// The salt of the draw that picks the one guard of a side kept near its
/// objective ([`deal_far`]).
const NEAR_SALT: u32 = 0x6e65_6172;

/// The fewest guards round a planted bomb that deal one of them the
/// bomb-line post ([`deal_far`]): the near guard and a lane guard stay.
const LINE_GUARDS: usize = 3;

/// The cue a side's bots perceive this tick at its objective `centre`, and where: a sighting by any of its bots (the
/// call-out reaches the side), a shot or blast near it a guard hears
/// ([`super::loudest`]'s range), a teammate's death near it with a guard
/// in earshot, an enemy's take of it the side perceives
/// ([`contact_heard`]). None reads where the enemies stand.
fn cue_at(
    tick: &Tick,
    views: &[(usize, BotView)],
    wants: &[Want],
    team: i32,
    centre: [f32; 3],
    guards: &[(usize, Vec3)],
) -> Option<(super::posts::Cue, [f32; 3])> {
    use super::posts::{self, Cue};
    let near = |p: [f32; 3], r: f32| super::dist_sq(p, centre) < r * r;
    let heard_by = |p: [f32; 3], r: f32| {
        guards
            .iter()
            .any(|(_, f)| super::dist_sq(f.to_array(), p) < r * r)
    };
    let seen = views
        .iter()
        .filter(|(s, v)| tick.teams.get(*s) == Some(&team) && v.playing && !v.dead)
        .filter_map(|(_, v)| v.enemy.map(|e| e.origin))
        .find(|e| near(*e, posts::CUE_SEEN));
    if let Some(e) = seen {
        return Some((Cue::Sighting, e));
    }
    let fire = tick.heard.noises.iter().find(|n| {
        n.kind.fight()
            && near(n.at, posts::CUE_FIRE)
            && guards.iter().any(|(s, f)| {
                let hearing = wants
                    .iter()
                    .find(|x| x.slot == *s)
                    .map_or(1.0, |x| x.hearing);
                *s != n.source && super::dist_sq(f.to_array(), n.at) < (n.radius * hearing).powi(2)
            })
    });
    if let Some(n) = fire {
        return Some((Cue::Gunfire, n.at));
    }
    if let Some((_, p)) = tick.died.iter().find(|(t, p)| {
        *t == team && near(*p, posts::CUE_DEATH) && heard_by(*p, posts::CUE_DEATH_HEAR)
    }) {
        return Some((Cue::Death, *p));
    }
    let taken = contact_shown(views, guards, centre);
    contact_heard(tick, wants, team, centre, guards, taken)
}

/// Whether the game shows every player of a side an enemy taking its
/// objective at `centre`, read off its first guard's view
/// ([`take_shown`]). A guard with no objective in view shows nothing: far
/// guards come only from these gametypes, so that is a bug, and the
/// enemies on the objective stay unread all the same.
fn contact_shown(views: &[(usize, BotView)], guards: &[(usize, Vec3)], centre: [f32; 3]) -> bool {
    let shown = (guards.first())
        .and_then(|(g, _)| views.iter().find(|(s, _)| s == g))
        .and_then(|(_, v)| take_shown(v, centre));
    debug_assert!(
        shown.is_some(),
        "a far guard at {centre:?} with no objective in view"
    );
    shown.unwrap_or(false)
}

/// Whether the game shows the player with view `v` an enemy taking the
/// objective at `centre`: a `dom` flag (the one nearest `centre`) or `hq`
/// radio his side holds being taken ([`super::DomFlagView::losing`],
/// [`super::HqRadioView::losing`]). S&D's cue is the plant or defuse
/// sound; a `ctf` flag or `re` objective is taken at a touch, and the
/// carry the game shows moves the guards off it. `None` with no objective
/// in view.
fn take_shown(v: &BotView, centre: [f32; 3]) -> Option<bool> {
    use super::UoView;
    if v.sd.is_some() || v.re.is_some() {
        return Some(false);
    }
    match v.uo.as_ref()? {
        UoView::Ctf(_) => Some(false),
        UoView::Dom(d) => (d.flags.iter())
            .min_by(|a, b| {
                super::dist_sq(a.site.stand, centre)
                    .total_cmp(&super::dist_sq(b.site.stand, centre))
            })
            .map(|f| f.losing),
        UoView::Hq(h) => h.radio.map(|r| r.losing),
        UoView::Bas(_) => None,
    }
}

/// The game shows the guard with view `v` that its objective at `centre`
/// needs watching: a bomb planted anywhere, or a take of it
/// ([`take_shown`]). Its
/// way in hands the look back ([`super::GuardPost::approach`]).
fn objective_shown(v: &BotView, centre: [f32; 3]) -> bool {
    v.sd.as_ref().is_some_and(|s| s.bomb.is_some()) || take_shown(v, centre) == Some(true)
}

/// `n`, made by an enemy of `team` within `r` of `centre`, is heard by
/// one of `guards`, each to the noise's radius scaled by its
/// `skill.hearing`.
fn guards_hear(
    n: &Noise,
    teams: &[i32],
    wants: &[Want],
    team: i32,
    centre: [f32; 3],
    r: f32,
    guards: &[(usize, Vec3)],
) -> bool {
    teams.get(n.source).is_some_and(|t| *t != team)
        && super::dist_sq(n.at, centre) < r * r
        && guards.iter().any(|(s, f)| {
            let hearing = (wants.iter())
                .find(|x| x.slot == *s)
                .map_or(1.0, |x| x.hearing);
            *s != n.source && super::dist_sq(f.to_array(), n.at) < (n.radius * hearing).powi(2)
        })
}

/// The contact cue a side perceives at its objective `centre`, whatever
/// its `Bot::steps` (the step look) says: an enemy's plant or defuse sound within
/// [`super::posts::CUE_FIRE`] of it that a guard hears, a take of it its
/// HUD shows (`taken`, [`contact_shown`]), an enemy's step within
/// [`super::posts::CUE_CONTACT`] of it that a guard hears. Each guard
/// hears to a noise's radius scaled by its `skill.hearing`.
fn contact_heard(
    tick: &Tick,
    wants: &[Want],
    team: i32,
    centre: [f32; 3],
    guards: &[(usize, Vec3)],
    taken: bool,
) -> Option<(super::posts::Cue, [f32; 3])> {
    use super::posts::{self, Cue};
    let heard = |n: &&Noise, r: f32| guards_hear(n, tick.teams, wants, team, centre, r, guards);
    if let Some(n) = tick.heard.sounds.iter().find(|n| heard(n, posts::CUE_FIRE)) {
        return Some((Cue::Contact, n.at));
    }
    if taken {
        return Some((Cue::Contact, centre));
    }
    (tick.heard.steps.iter())
        .find(|n| heard(n, posts::CUE_CONTACT))
        .map(|n| (Cue::Contact, n.at))
}

/// One side's far guards of one objective: one
/// kept near it (from two guards up, by a draw of the round) and those a
/// cue pulled back take posts round it ([`super::posts::assign_by`]), the
/// pulled back walking in with care; the rest outposts apart on the ways
/// in ([`super::posts::OUTER`]), leaving one an enemy saw, shot or nearly
/// shot them on. A cue pulls back [`super::posts::COLLAPSE_SHARE`] of the
/// outposted, nearest it first, their starts staggered; a cue again holds
/// them there. The posts round it and the outposts come as the side is
/// dealt them: today's or the cover deal's (`posts::cover_inner`,
/// `cover_outer`).
/// With `circuit` (`Bot::patrol` on) every deal patrols
/// ([`super::posts::Rules::patrol`]), and the outposted past one a lane, up
/// to [`super::posts::SURPLUS_CAP`], walk the circuit it makes
/// ([`super::posts::deal_circuit`]): those on it already first, then by
/// slot. It is asked for only when there is such a guard.
/// With `plant` (an attacking side's planted bomb, `Bot::plant_watch` on)
/// the outposts go lane by lane in [`super::posts::retake_order`]. With
/// [`LINE_GUARDS`] guards or more, the next guard by the same draw after
/// the one kept near holds the [`super::posts::bomb_line`] post instead,
/// watching the bomb: while it holds the post no cue pulls it back and no
/// sighting or hit burns it off; with none, or that post burnt or covered
/// for it, it is dealt as the rest. Fewer guards deal no line post. Under [`super::posts::Rules::ranked`]
/// the outposted count the line post as held. Returns that guard's slot.
#[expect(clippy::too_many_arguments)]
fn deal_far(
    kept: &mut super::posts::Posts,
    tick: &Tick,
    views: &[(usize, BotView)],
    wants: &[Want],
    team: i32,
    key: super::posts::Key,
    centre: [f32; 3],
    guards: &[(usize, Vec3)],
    (inner_posts, outer_posts): (&[super::posts::Post], &[super::posts::Post]),
    circuit: Option<MakeCircuit>,
    covered: &dyn Fn(usize, Vec3) -> bool,
    plant: Option<&PlantDeal>,
    out: &mut Vec<(usize, super::posts::Post, Option<[f32; 3]>)>,
) -> Option<usize> {
    use super::posts;
    let (now, round) = (tick.now, tick.round);
    let side = usize::from(team == crate::game::script::TEAM_ALLIES);
    let by_draw = |skip: Option<usize>| {
        (guards.iter())
            .filter(|(s, _)| Some(*s) != skip)
            .min_by_key(|(s, _)| (posts::draw(*s, round, NEAR_SALT), *s))
            .map(|(s, _)| *s)
    };
    let near_one = (guards.len() >= 2).then(|| by_draw(None)).flatten();
    let line = plant.and_then(|pd| {
        let post = match kept.bomb_line {
            Some((k, p)) if k == key => p,
            _ => {
                let p = posts::bomb_line(outer_posts, pd.aim, pd.clear);
                kept.bomb_line = Some((key, p));
                p
            }
        }?;
        let look = pd.aim;
        let slot = by_draw(near_one).filter(|_| guards.len() >= LINE_GUARDS)?;
        Some((slot, posts::Post { look, ..post }))
    });
    // The bomb-line guard's one post, dealt again each time its hold ends.
    // Burnt or covered for it, the guard is dealt as today.
    let mut line_held: Vec<posts::Post> = Vec::new();
    let mut lined = None;
    if let Some((slot, post)) = line {
        let on: Vec<(usize, Vec3)> = (guards.iter())
            .filter(|(s, _)| *s == slot)
            .copied()
            .collect();
        if let Some((s, p)) = posts::assign_by(
            &[post],
            &posts::OUTER,
            posts::line_key(key),
            &on,
            &mut kept.held,
            now,
            round,
            covered,
        )
        .pop()
        {
            out.push((s, p, None));
            line_held.push(p);
            lined = Some(s);
        }
    }
    let ordered: Vec<posts::Post>;
    let outer_posts = match plant {
        Some(pd) => {
            let off_line = |p: &&posts::Post| line_held.iter().all(|l| l.at != p.at);
            let rest: Vec<posts::Post> = outer_posts.iter().filter(off_line).copied().collect();
            ordered = posts::retake_order(&rest, Vec3::from(centre), pd.sources);
            &ordered[..]
        }
        None => outer_posts,
    };
    let back = |kept: &posts::Posts, s: usize| {
        kept.collapse
            .get(&s)
            .is_some_and(|c| c.key == key && now.wrapping_sub(c.start) >= 0)
    };
    let pulled =
        |kept: &posts::Posts, s: usize| kept.collapse.get(&s).is_some_and(|c| c.key == key);
    let cues = wants
        .iter()
        .find(|x| x.slot == guards[0].0)
        .is_some_and(|x| x.cues);
    if cues && let Some((_, at)) = cue_at(tick, views, wants, team, centre, guards) {
        let until = now.wrapping_add(posts::COLLAPSE_MS);
        match kept.falling.get_mut(&(side, key)) {
            Some(f) => {
                f.until = until;
                for (s, _) in guards {
                    if let Some(c) = kept.collapse.get_mut(s).filter(|c| c.key == key) {
                        c.until = until;
                    }
                }
            }
            None => {
                // The line guard holds its post through a cue.
                let mut out_guards: Vec<(f32, usize)> = guards
                    .iter()
                    .filter(|(s, _)| Some(*s) != near_one && Some(*s) != lined)
                    .filter(|(s, _)| !pulled(kept, *s))
                    .map(|(s, f)| (super::dist_sq(f.to_array(), at), *s))
                    .collect();
                out_guards.sort_by(|x, y| x.0.total_cmp(&y.0).then(x.1.cmp(&y.1)));
                let n = ((out_guards.len() as f32 * posts::COLLAPSE_SHARE).ceil() as usize)
                    .clamp(1, out_guards.len().max(1))
                    .min(out_guards.len());
                for (i, (_, s)) in out_guards.iter().take(n).enumerate() {
                    let draw = posts::draw(*s, round, now as u32) % posts::STAGGER_DRAW_MS;
                    let start = now.wrapping_add(i as i32 * posts::STAGGER_MS + draw as i32);
                    kept.collapse
                        .insert(*s, posts::Collapse { key, start, until });
                }
                if n > 0 {
                    kept.falling.insert(
                        (side, key),
                        posts::Falling {
                            fired: now,
                            until,
                            back: false,
                        },
                    );
                    kept.tally[side].cues += 1;
                }
            }
        }
    }
    // The first of the pulled back within reach of the objective.
    if let Some(f) = kept.falling.get_mut(&(side, key)).filter(|f| !f.back) {
        let home = guards.iter().any(|(s, feet)| {
            kept.collapse
                .get(s)
                .is_some_and(|c| c.key == key && now.wrapping_sub(c.start) >= 0)
                && super::dist_sq(feet.to_array(), centre) < posts::BACK_NEAR * posts::BACK_NEAR
        });
        if home {
            f.back = true;
            kept.tally[side].back += 1;
            kept.tally[side].back_ms += now.wrapping_sub(f.fired).max(0) as u64;
        }
    }
    type Guards = Vec<(usize, Vec3)>;
    let (inner, mut outside): (Guards, Guards) = (guards.iter())
        .filter(|(s, _)| Some(*s) != lined)
        .partition(|(s, _)| Some(*s) == near_one || back(kept, *s));
    let ckey = posts::circuit_key(key);
    let mut circling = Guards::new();
    let lanes = (outer_posts.iter())
        .fold(0u64, |m, p| m | 1 << (p.lane % 64))
        .count_ones() as usize;
    let n = outside.len().saturating_sub(lanes).min(posts::SURPLUS_CAP);
    let path = circuit.filter(|_| n > 0).map(|make| make(kept));
    if path.as_ref().is_some_and(|c| !c.is_empty()) {
        let mut by: Vec<(bool, usize)> = (outside.iter())
            .map(|(s, _)| (kept.held.get(s).is_none_or(|h| h.key != ckey), *s))
            .collect();
        by.sort();
        let surplus: Vec<usize> = by.iter().take(n).map(|x| x.1).collect();
        (circling, outside) = outside.into_iter().partition(|(s, _)| surplus.contains(s));
    }
    // Seen, shot or missed close on its outpost: off it for another, a
    // hop away. A near miss is filled only with the duck on (`Bot::duck`),
    // on foot and free to react (`Bot::duck_free`). The line guard is not
    // among `outside`: nothing burns it off the line post.
    let okey = posts::outer_key(key);
    for (s, _) in &outside {
        let Some(v) = views.iter().find(|(x, _)| x == s).map(|(_, v)| v) else {
            continue;
        };
        if let Some(h) = kept.held.get_mut(s).filter(|h| h.key == okey)
            && h.reached.is_some()
            && (v.hurt.is_some() || v.enemy.is_some() || v.near_miss.is_some())
        {
            h.burnt = Some((h.post.at, now.wrapping_add(posts::BURN_MS)));
            h.reached = Some(now.wrapping_sub(h.hold));
        }
    }
    let patrol = circuit.is_some();
    for (slot, p) in posts::assign_by(
        inner_posts,
        &posts::Rules {
            patrol,
            ..posts::INNER
        },
        key,
        &inner,
        &mut kept.held,
        now,
        round,
        covered,
    ) {
        let careful = back(kept, slot).then_some(centre);
        out.push((slot, p, careful));
    }
    for (slot, p) in posts::assign_by(
        outer_posts,
        &posts::Rules {
            patrol,
            ranked: plant.map(|_| &line_held[..]),
            ..posts::OUTER
        },
        okey,
        &outside,
        &mut kept.held,
        now,
        round,
        covered,
    ) {
        out.push((slot, p, None));
    }
    let c = path.as_deref().unwrap_or_default();
    for (slot, p) in posts::deal_circuit(c, ckey, &circling, &mut kept.held, now, round, covered) {
        out.push((slot, p, None));
    }
    lined
}

/// Makes or fetches the circuit of the posts round an objective
/// ([`super::posts::Posts::circuit`]), for [`deal_far`].
type MakeCircuit<'a> = &'a dyn Fn(&mut super::posts::Posts) -> Arc<[super::posts::Post]>;

/// A `ctf` side's bots sent after the enemy carrying its flag: while one of them saw him within
/// [`CARRIER_MS`], the [`HUNTERS`] nearest that sighting, with
/// `Bot::cues` on, chase it ([`super::CtfView::hunt`]): those not carrying
/// the other flag, or a side's lone carrier ([`super::CtfView::alone`]).
fn deal_hunt(
    kept: &mut super::posts::Posts,
    views: &mut [(usize, BotView)],
    wants: &[Want],
    teams: &[i32],
    now: i32,
) {
    use super::UoView;
    use crate::game::script::{TEAM_ALLIES, TEAM_AXIS};
    for (side, team) in [TEAM_AXIS, TEAM_ALLIES].into_iter().enumerate() {
        let mine = |s: usize| teams.get(s) == Some(&team);
        let carrier =
            views
                .iter()
                .filter(|(s, _)| mine(*s))
                .find_map(|(_, v)| match v.uo.as_ref() {
                    Some(UoView::Ctf(c)) => Some(c.ours.carrier),
                    _ => None,
                });
        let Some(Some(k)) = carrier else {
            kept.carrier[side] = None;
            continue;
        };
        if let Some(e) = views
            .iter()
            .filter(|(s, v)| mine(*s) && v.playing && !v.dead)
            .find_map(|(_, v)| v.enemy.filter(|e| e.slot == k))
        {
            kept.carrier[side] = Some((e.origin, now));
        }
        let Some((at, _)) = kept.carrier[side].filter(|(_, t)| now.wrapping_sub(*t) < CARRIER_MS)
        else {
            continue;
        };
        let cues = |s: usize| wants.iter().any(|x| x.slot == s && x.cues);
        let mut hunters: Vec<(f32, usize)> = views
            .iter()
            .filter(|(s, v)| mine(*s) && v.playing && !v.dead && cues(*s))
            .filter(
                |(_, v)| matches!(v.uo.as_ref(), Some(UoView::Ctf(c)) if !c.carrying || c.alone),
            )
            .map(|(s, v)| (super::dist_sq(v.origin, at), *s))
            .collect();
        hunters.sort_by(|x, y| x.0.total_cmp(&y.0).then(x.1.cmp(&y.1)));
        for (_, s) in hunters.into_iter().take(HUNTERS) {
            if let Some((_, v)) = views.iter_mut().find(|(x, _)| *x == s)
                && let Some(UoView::Ctf(c)) = v.uo.as_mut()
            {
                c.hunt = Some(at);
            }
        }
    }
}

/// A sighting of the enemy carrying a side's flag sends [`HUNTERS`] of it
/// after him for this long, ms ([`deal_hunt`]).
const CARRIER_MS: i32 = 5000;
const HUNTERS: usize = 2;

/// A `ctf` carrier's plan is dropped for a new sighting on its way at most
/// this often, ticks ([`route_core`]).
const DANGER_REPLAN: u32 = 40;

/// How near its probe's landing a body on a mantle edge has climbed
/// ([`BotWorld::MANTLE_AIMS`]): a body in front of the wall stands at least
/// its radius and the wall's depth short of it.
const MANTLE_LANDED: f32 = 24.0;

/// Whether a body at `at` on a mantle edge stands at the probe's landing
/// `land`: within [`MANTLE_LANDED`] flat, and up within a step of it. A
/// foot can lie nearer than that flat: on CoD4 mp_carentan's wall at
/// (1071, 155, 27..68) the landing is 17 flat from the foot, and
/// a flat test sent the bot at the node over its head, never into the wall.
fn mantle_landed(at: [f32; 3], land: Vec3) -> bool {
    land.truncate().distance(glam::Vec2::new(at[0], at[1])) <= MANTLE_LANDED
        && land.z - at[2] <= vcod_common::pmove::STEPSIZE
}

/// The bots' pass of the tick: join like a client, then move like one.
/// Runs before the frame's client moves, so a bot's cmd for this frame is
/// queued when the sim reads it. Four passes, because the brains need the
/// whole world to think and their writes land after.
pub(crate) fn step<W: BotWorld>(w: &mut W) {
    let trials = w.driver().trials;
    super::trial::enter(trials, || pass(w));
}

/// [`step`] under the driver's trials.
fn pass<W: BotWorld>(w: &mut W) {
    let noises = w.take_noises();
    w.driver_mut().calls = w.take_calls();
    let p = crate::tick_profile::phase("bots/manage");
    w.manage();
    drop(p);
    if w.driver().bots.is_empty() {
        w.idle();
        return;
    }
    {
        let _p = crate::tick_profile::phase("bots/nav tick");
        w.nav_tick();
    }
    // On a core by the plans, and parked again after them.
    if w.driver().bots.len() > 1 {
        par::wake();
    }
    let head = crate::tick_profile::phase("bots/commands and inputs");
    let sid = w.server_id();
    // The team table once per frame; the game's team lookup may need its
    // mutable face, so the enemy pass reads this instead.
    let teams = w.teams();

    // Pass 1: the reliable commands each bot just received, answered the
    // way a menu-opening client would execute them client-side.
    let mut replies: Vec<(usize, String)> = Vec::new();
    let mut joined: Vec<usize> = Vec::new();
    let mut entering: Vec<usize> = Vec::new();
    let slots: Vec<usize> = w.driver().bots.keys().copied().collect();
    let (now, wait) = (w.now(), w.menu_wait_ms());
    for &slot in &slots {
        let d = w.driver_mut();
        let held = d.yells.holds_menus(slot, now, wait);
        if let Some(bot) = d.bots.get_mut(&slot) {
            bot.menus_held = held;
        }
        match w.read_commands(slot, sid, &mut replies) {
            Joining::Joined => joined.push(slot),
            Joining::Entering => entering.push(slot),
            Joining::No => {}
        }
    }

    // Pass 2: what each bot's body sees, for the brains. The enemy
    // lookup refreshes at ~10 Hz per bot and is cached in between.
    let frame = w.frame();
    let packs = w.health_packs();
    // Every playing client on a side, by slot, team and feet: who stands
    // nearer a noise than a bot (`team::answers`).
    let on_side: OnSide = teams
        .iter()
        .enumerate()
        .filter_map(|(slot, &team)| {
            let body = w.body(slot)?;
            (body.playing
                && (team == crate::game::script::TEAM_AXIS
                    || team == crate::game::script::TEAM_ALLIES))
                .then(|| (slot, team, body.origin.into()))
        })
        .collect();
    // The steps of clients still playing, for the bots that hear them
    // (`BotView::step`) and the posts' contact cue: a body that died or
    // left the world since is none. The plant and defuse sounds go to that
    // cue and the eyes hand-back (`Bot::eyes`) alone. The rest, the fights' noises, are all the goals, cues,
    // answers and near misses read (docs/dev/traps.md, "Bots").
    let (steps, noises): (Vec<Noise>, Vec<Noise>) =
        noises.into_iter().partition(|n| n.kind == NoiseKind::Step);
    let (sounds, noises): (Vec<Noise>, Vec<Noise>) = noises
        .into_iter()
        .partition(|n| n.kind == NoiseKind::Objective);
    let steps: Vec<Noise> = steps
        .into_iter()
        .filter(|n| w.body(n.source).is_some_and(|b| b.playing))
        .collect();
    #[cfg(any(test, feature = "testing"))]
    {
        let bots = &w.driver().bots;
        let srcs = if super::STILL_BY.load(std::sync::atomic::Ordering::Relaxed) {
            (steps.iter())
                .map(|n| bots.get(&n.source).map(|b| b.step_src).unwrap_or_default())
                .collect()
        } else {
            Vec::new()
        };
        w.driver_mut().steps_seen = (steps.clone(), on_side.clone(), srcs);
    }
    drop(head);
    let mut views: Vec<(usize, BotView)> = Vec::new();
    let mut fights: Vec<Option<EnemyView>> = Vec::new();
    let sensing = crate::tick_profile::phase("bots/sense");
    let heard = Heard {
        noises: &noises,
        steps: &steps,
        sounds: &sounds,
    };
    for &slot in &slots {
        if let Some((view, enemy)) = sense(w, slot, &teams, heard, &on_side, &packs) {
            views.push((slot, view));
            fights.push(enemy);
        }
    }
    drop(sensing);
    let p = crate::tick_profile::phase("bots/covers");
    let covers: Vec<CoverStep> = (views.iter().zip(&fights))
        .map(|((slot, _), e)| cover(w, *slot, *e))
        .collect();
    // On threads each look runs in its bot's plan ([`plan`]): nothing
    // before the plans reads a cover spot.
    let planning = planning(w, views.len());
    let covers = if planning {
        Some(covers)
    } else {
        let found = look_covers(w, &covers);
        land_covers(w, &mut views, covers, &found);
        None
    };
    drop(p);
    let round = sid as u32;
    // Bots with team play off (`Bot::team_play`) rank by slot, keep by
    // a carrier, cover nobody and plan alone, as before `bots::team`.
    let solo: Vec<usize> = slots
        .iter()
        .copied()
        .filter(|s| w.driver().bots.get(s).is_some_and(|b| !b.team_play))
        .collect();
    let p = crate::tick_profile::phase("bots/deal");
    w.deal(frame, &teams, &solo, round, &mut views);
    deal_bomb_left(w, &mut views);
    deal_squads(&w.driver().bots, &mut views, &teams, round);
    deal_hot(w, &mut views, &teams);
    deal_enemy_from(w, &mut views, &teams);
    write_boards(w, &views, &teams, heard, &on_side);
    deal_retake(w, &mut views, &teams, &on_side);
    deal_follow(w, &mut views, &teams);
    // A `ctf` flag's guards on its carrier's way out, before the posts read their targets.
    if views
        .iter()
        .any(|(_, v)| matches!(v.uo.as_ref(), Some(super::UoView::Ctf(_))))
    {
        ctf::deal_take(w, &mut views, &teams);
    }
    // Who takes an objective and who holds a post round it, before the
    // posts read their targets.
    takers::deal_takers(w, &mut views, &teams);
    deal_posts(w, &mut views, &teams, heard, &on_side);
    deal_push(w, &mut views, &teams);
    deal_hearing(&w.driver().bots, &mut views, &teams, &on_side);
    #[cfg(any(test, feature = "testing"))]
    if w.driver().record_posts {
        let seen = (views.iter())
            .filter_map(|(s, v)| Some((*s, v.guard_post?.watched())))
            .collect();
        w.driver_mut().post_seen = seen;
    }
    // A `ctf` carrier's escorts, and the edges near the enemies his side
    // saw of late, which his plan pays more on.
    let danger = if views
        .iter()
        .any(|(_, v)| matches!(v.uo.as_ref(), Some(super::UoView::Ctf(_))))
    {
        ctf::deal_escort(w, &mut views, &teams, &on_side);
        #[cfg(any(test, feature = "testing"))]
        {
            w.driver_mut().escorts_seen = (views.iter())
                .filter(|(_, v)| matches!(v.uo.as_ref(), Some(super::UoView::Ctf(c)) if c.lead.is_some()))
                .map(|(s, _)| *s)
                .collect();
        }
        let now = w.now();
        let mut seen = std::mem::take(&mut w.driver_mut().ctf_seen);
        ctf::sightings(&mut seen, &views, &teams, now);
        let routed = views.iter().any(|(s, v)| {
            matches!(v.uo.as_ref(), Some(super::UoView::Ctf(c)) if c.carrying)
                && w.driver()
                    .bots
                    .get(s)
                    .is_some_and(|b| b.ctf_route && b.team_play)
        });
        ctf::homes(&mut w.driver_mut().ctf_home, &views, &teams);
        let d = w.driver();
        let danger = match d.nav.as_ref() {
            Some(g) if routed => ctf::danger(g, &seen, &d.posts, d.ctf_home),
            _ => Vec::new(),
        };
        w.driver_mut().ctf_seen = seen;
        danger
    } else {
        Vec::new()
    };
    drop(p);

    // Pass 3: the tick's waypoint toward each brain's goal, then its
    // cmd. A* is capped per tick across all bots; one that misses out
    // wanders for a tick and asks again, in the order of [`plan_turns`].
    let mut moves: Vec<(usize, W::Cmd, bool)> = Vec::new();
    let mut yells: Vec<(usize, super::yell::Yell)> = Vec::new();
    let mut budget = PLAN_BUDGET;
    let p = crate::tick_profile::phase("bots/bodies and paths");
    let resting: Vec<(usize, Option<Vec3>)> = slots
        .iter()
        .map(|&s| (s, w.body(s).filter(|b| b.playing).map(|b| b.origin)))
        .collect();
    let rests = &mut w.driver_mut().rests;
    for (slot, at) in resting {
        match at {
            Some(o) => rests.entry(slot).or_default().step(o),
            None => _ = rests.remove(&slot),
        }
    }
    // Every player on a ladder, and off one, for the bots that wait for
    // one.
    let bodies = |on_ladder: bool| -> Vec<(usize, Vec3, Vec3)> {
        (0..teams.len())
            .filter_map(|slot| {
                let b = w.body(slot)?;
                (b.playing && b.on_ladder == on_ladder).then_some((slot, b.origin, b.velocity))
            })
            .collect()
    };
    let (climbers, standing) = (bodies(true), bodies(false));
    let rested = w.driver().rests.clone();
    // On an objective level each playing bot's path ahead, which its
    // teammates' plans pay more to share (`team::Mates`).
    let paths: Vec<super::team::TeamPath> = views
        .iter()
        .filter(|(_, v)| v.playing && !v.dead && team_objective(v))
        .filter_map(|(slot, _)| {
            let f = w.driver().paths.get(slot)?;
            Some((*slot, teams.get(*slot).copied()?, f.ahead().collect()))
        })
        .collect();
    // Where each bot's plan keeps off the bodies in its way, as the pass
    // starts (`Follower::bodies_in_way`'s `rounding`).
    let rounding: Vec<(usize, Vec3)> = w
        .driver()
        .paths
        .iter()
        .flat_map(|(s, f)| f.shunned().iter().map(move |&p| (*s, p)))
        .collect();
    // Whose paths a flanker plans round.
    let main: Vec<usize> = views
        .iter()
        .filter(|(_, v)| v.squad == super::team::Squad::Main)
        .map(|(s, _)| *s)
        .collect();
    let ways = Arc::new(super::team::Ways::new(paths, main));
    drop(p);
    let p = crate::tick_profile::phase("bots/plans");
    let cx = Shared {
        teams: &teams,
        solo: &solo,
        ways: &ways,
        climbers: &climbers,
        standing: &standing,
        rounding: &rounding,
        rests: &rested,
        danger: &danger,
        board_roams: roams_by_board(&w.spawn_gametype().1),
    };
    let plans = if planning {
        plan(w, &views, covers.as_deref(), &cx)
    } else {
        Vec::new()
    };
    par::rest();
    if let Some(covers) = covers {
        let found = match plans.len() == views.len() {
            true => plans.iter().map(|p| p.cover.flatten()).collect(),
            false => look_covers(w, &covers),
        };
        land_covers(w, &mut views, covers, &found);
    }
    let mut plans = plans.into_iter();
    let mut turns: Vec<(usize, (BotView, Plan))> = views
        .into_iter()
        .map(|(slot, view)| (slot, (view, plans.next().unwrap_or_default())))
        .collect();
    if w.driver().plans_short {
        plan_turns(&mut turns, &w.driver().paths);
    }
    drop(p);
    let mut lob_traces = 0;
    for (slot, (mut view, plan)) in turns {
        let looking = crate::tick_profile::phase("bots/cover and vantage");
        if let Some((threat, held)) = w.driver().bots.get(&slot).and_then(|b| b.cover_query())
            && let (Some(g), Some(world)) = (w.driver().nav.as_ref(), w.world())
        {
            let key = (view.origin, threat, held);
            view.survive.cover = match plan.retreat.filter(|p| p.0 == key) {
                Some((_, spot)) => spot,
                None => super::retreat::cover_spot(g, &world.collision, view.origin, threat, held),
            };
        }
        view.hunt = vantage(w, slot, &view, plan.vantage);
        drop(looking);
        let p = crate::tick_profile::phase("bots/goal");
        if W::PARTS_MATES || W::SHUNS_BODIES {
            let _p = crate::tick_profile::phase("goal/give way");
            let giving = give_way(w, slot, &teams);
            view.give_way = giving.map(|k| k.spot.to_array());
            let held = &mut w.driver_mut().giving;
            match giving {
                Some(k) => _ = held.insert(slot, k),
                None => _ = held.remove(&slot),
            }
        }
        let pre = crate::tick_profile::phase("goal/pre route");
        w.pre_route(slot, &mut view, &teams);
        drop(pre);
        let brain = crate::tick_profile::phase("goal/brain");
        let Some(goal) = w.driver().bots.get(&slot).map(|b| b.goal(&view)) else {
            continue;
        };
        drop(brain);
        // A seat leaves the walk's follower alone; a driver steers along
        // a route its hull fits (`drive_waypoint`).
        if let Some(mut s) = view.seat.filter(|s| s.seat == 1) {
            let _p = crate::tick_profile::phase("goal/drive");
            view.waypoint = w.drive_waypoint(slot, goal, &mut s);
            view.seat = Some(s);
        } else {
            w.forget_drive(slot);
        }
        drop(p);
        if let Some(g) = w.driver().nav.clone().filter(|_| view.seat.is_none()) {
            let _p = crate::tick_profile::phase("bots/route");
            route(w, slot, &mut view, goal, &g, &cx, &mut budget, plan.route);
        }
        let probing = crate::tick_profile::phase("bots/probes");
        let p = crate::tick_profile::phase("probes/pre-think");
        let way = view.waypoint;
        w.pre_think(slot, &mut view, &teams);
        // A run from a live frag outranks the walk to a gun.
        if matches!(goal, Goal::Clear(_)) {
            view.waypoint = way;
        }
        drop(p);
        let p = crate::tick_profile::phase("probes/drops and walls");
        if w.driver()
            .bots
            .get(&slot)
            .is_some_and(|b| b.reads_drops(&view))
        {
            view.drop_ahead = drop_probe(w, slot, plan.drops);
        }
        if w.driver()
            .bots
            .get(&slot)
            .is_some_and(|b| b.reads_walls(&view))
        {
            view.wall_ahead = wall_probe(w, slot, plan.walls);
        }
        if w.driver()
            .bots
            .get(&slot)
            .is_some_and(|b| b.reads_watch_walls(&view))
        {
            view.watch_walls = watch_wall_probe(w, slot);
        }
        if W::HOLDS_LADDER_HEADS && view.enemy.is_some() {
            view.brink = brink_probe(w, slot);
        }
        drop(p);
        // Before the footing, which a pre-aim's probe tick reads.
        if let Some(spot) = (w.driver().bots.get(&slot)).and_then(|b| b.reads_preaim(&view, slot)) {
            let _p = crate::tick_profile::phase("probes/preaim");
            view.preaim_clear = preaim_probe(w, &view, spot);
        }
        if w.driver()
            .bots
            .get(&slot)
            .is_some_and(|b| b.reads_footing(&view))
        {
            let _p = crate::tick_profile::phase("probes/footing");
            view.narrow = footing_probe(w, &view);
        }
        view.whole_keys = W::WHOLE_KEYS;
        if w.driver()
            .bots
            .get(&slot)
            .is_some_and(|b| b.reads_sides(&view, slot))
        {
            let _p = crate::tick_profile::phase("probes/sides");
            view.side_deg = super::eyes::side_deg(slot);
            view.sides = side_probe(w, &view);
        }
        view.contact = look_contact(w.driver(), slot, teams.get(slot).copied(), &view, w.now());
        view.board_roams = cx.board_roams;
        let p = crate::tick_profile::phase("probes/lob");
        lob(w, slot, &mut view, &teams, &mut lob_traces);
        drop(p);
        drop(probing);
        let _p = crate::tick_profile::phase("bots/think");
        let Some((mut cmd, kill, yell, cycle, held)) =
            w.driver_mut().bots.get_mut(&slot).map(|bot| {
                let cmd = bot.think(&view);
                (
                    cmd,
                    bot.take_kill(),
                    bot.take_yell(),
                    bot.take_seat_change(),
                    bot.held(),
                )
            })
        else {
            continue;
        };
        if let Some(why) = kill.filter(|_| !w.keeps_alive(slot)) {
            let team = teams.get(slot).copied().unwrap_or_default();
            replies.extend(w.respawn(slot, team, why).into_iter().map(|r| (slot, r)));
        }
        replies.extend(cycle.map(|c| (slot, c.to_string())));
        yells.extend(yell.map(|y| (slot, y)));
        turn_footwork(w, slot, &mut cmd);
        brake_at_drop(w, slot, &view, &mut cmd);
        if let Some(cmd) = w.cmd(slot, cmd, &view) {
            moves.push((slot, cmd, (view.on_ladder && !view.on_ground) || held));
        }
    }
    w.driver_mut().plans_short = budget == 0;

    // Pass 4: everything lands.
    let p = crate::tick_profile::phase("bots/land");
    yell(w, sid, &teams, yells, &mut replies);
    let gone: Vec<usize> = w
        .driver()
        .bots
        .keys()
        .chain(w.driver().enemies.keys())
        .chain(w.driver().sidesteps.keys())
        .chain(w.driver().paths.keys())
        .copied()
        .filter(|s| !w.connected(*s))
        .collect();
    let d = w.driver_mut();
    for slot in gone {
        d.forget(slot);
    }
    replies.append(&mut w.take_orders());
    for (slot, r) in replies {
        if w.driver().bots.contains_key(&slot) {
            w.bot_command(slot, r);
        }
    }
    for slot in joined {
        if let Some(bot) = w.driver_mut().bots.get_mut(&slot) {
            bot.rearm();
        }
        w.begin(slot);
    }
    drop(p);
    // Every bot's cmds are one packet, after every real one, in slot
    // order: `SV_Frame` bumps the DObj stamp once ahead of its bot pass
    // (movers doc 15), so the moves pose them under one build.
    let _p = crate::tick_profile::phase("bots/moves");
    moves.sort_by_key(|m| m.0);
    w.bot_packet();
    for (slot, cmd, split) in moves {
        w.send_cmd(slot, cmd, split);
    }
    for slot in entering {
        w.enter(slot);
    }
    // The bot consumed everything; a real client's ack would say the same.
    let slots: Vec<usize> = w.driver().bots.keys().copied().collect();
    for slot in slots {
        w.ack(slot);
    }
    w.tick_done();
}

/// The world traces the tick's lob probes may run before the next bot's
/// waits a tick: two of the old first-contact probe's worst (20 pitches,
/// their neighbours, 70 frames), one of the bouncing probe's. Read before
/// each probe, so the last one may pass it: by 2,125 at most for
/// [`super::away`]'s fan over 19,956 on three CoD2 maps.
const LOB_TICK_TRACES: u32 = 8400;

/// [`BotView::lob`] for the bot in `slot`, when its brain wants one: the
/// last probe's while it still answers ([`Bot::kept_lob`]), else probed
/// while the tick's `traces` are under [`LOB_TICK_TRACES`], else none
/// this tick.
fn lob<W: BotWorld>(w: &mut W, slot: usize, view: &mut BotView, teams: &[i32], traces: &mut u32) {
    let now = w.now();
    let Some(b) = w.driver().bots.get(&slot).filter(|b| b.wants_lob(view)) else {
        return;
    };
    let (Some(g), Some(at)) = (view.grenade, b.throw_target(view)) else {
        return;
    };
    let room = b.room_throw(view, at);
    if let Some(kept) = b.kept_lob(view, g, at, room, now) {
        view.lob = kept;
        return;
    }
    if *traces >= LOB_TICK_TRACES {
        return;
    }
    let away = b.throw_away.filter(|_| W::FANS_AWAY);
    view.lob = match away {
        Some(yaw) => w.away_probe(slot, g, yaw, teams, traces),
        None if room => w.room_lob_probe(slot, g, at, teams, view.waypoint, traces),
        None => w.lob_probe(slot, g, at, teams, traces),
    };
    if let Some(b) = w.driver_mut().bots.get_mut(&slot) {
        b.keep_lob(view, g, at, room, now, view.lob);
    }
}

/// The tick's yells as quick-message `mr`s into `replies`: the brains'
/// own, and "Enemy down" for each bot whose hit was the last on an enemy
/// who died since the last tick. A yell [`BotWorld::YELLS`] has no row for
/// is not sent. Only a playing bot yells. The stock gametypes run the quick
/// message inline in their `menuresponse` loop, whose `wait 2` drops any
/// menu answer behind it, even once the bot is dead. So the brain's team and
/// weapon answers ([`Bot::observe`]), the balancer's move and CoD4's way out
/// of a crease wait it out ([`super::yell::Gate::holds_menus`]). CoD4's
/// class answer does not: its `changeTeam` keeps the class, and only a team
/// answer, which waits, clears it.
fn yell<W: BotWorld>(
    w: &mut W,
    sid: i32,
    teams: &[i32],
    mut yells: Vec<(usize, super::yell::Yell)>,
    replies: &mut Vec<(usize, String)>,
) {
    let playing: Vec<bool> = (0..teams.len())
        .map(|s| w.body(s).is_some_and(|b| b.playing))
        .collect();
    for victim in w.driver_mut().yells.deaths(playing.clone()) {
        if let Some(k) = w.killer(victim)
            && w.driver().bots.contains_key(&k)
            && teams.get(k) != teams.get(victim)
        {
            yells.push((k, super::yell::Yell::Down));
        }
    }
    let now = w.now();
    for (slot, y) in yells {
        if !playing.get(slot).copied().unwrap_or(false) {
            continue;
        }
        let Some(menu) = w.menu_index(y.menu()) else {
            continue;
        };
        let team = teams.get(slot).copied().unwrap_or_default();
        if let Some(row) = w.driver_mut().yells.pass(slot, team, y, W::YELLS, now) {
            replies.push((slot, format!("mr {sid} {menu} {row}")));
        }
    }
    if w.driver().yes.is_empty() {
        return;
    }
    let Some(menu) = w.menu_index(super::yell::Yell::Yes.menu()) else {
        w.driver_mut().yes.clear();
        return;
    };
    let d = w.driver_mut();
    for (slot, row) in yes_due(&mut d.yes, &mut d.yells, W::YELLS, &playing, teams, now) {
        replies.push((slot, format!("mr {sid} {menu} {row}")));
    }
}

/// The escorts' "Yes sir" rows the gate passes at `now`, off `yes`: each
/// waits for a playing body and the gate's quiet, and is dropped once its
/// time runs out.
fn yes_due(
    yes: &mut Vec<(usize, i32)>,
    gate: &mut super::yell::Gate,
    rows: &super::yell::Rows,
    playing: &[bool],
    teams: &[i32],
    now: i32,
) -> Vec<(usize, u8)> {
    let mut out = Vec::new();
    yes.retain(|&(slot, until)| {
        if now.wrapping_sub(until) >= 0 {
            return false;
        }
        if !playing.get(slot).copied().unwrap_or(false) {
            return true;
        }
        let team = teams.get(slot).copied().unwrap_or_default();
        match gate.pass(slot, team, super::yell::Yell::Yes, rows, now) {
            Some(row) => {
                out.push((slot, row));
                false
            }
            None => true,
        }
    });
    out
}

/// A "Follow me" draws escorts from among the caller's bot teammates
/// within this of him, units, and an escort leaves him past
/// [`FOLLOW_LOST`] ([`deal_follow`]).
const FOLLOW_NEAR: f32 = 1500.0;
const FOLLOW_LOST: f32 = 2000.0;
/// A side with this many living bots sends two escorts, else one.
const FOLLOW_PAIR: usize = 4;
/// How long an escort lasts, ms, drawn off the leader and the call.
const FOLLOW_MS: (i32, i32) = (45_000, 90_000);
/// How far behind the leader an escort keeps, units, drawn per escort.
const FOLLOW_DIST: (u32, u32) = (150, 350);
/// Escort 0 keeps this many degrees left of straight behind the leader,
/// escort 1 as many right.
const FOLLOW_SPREAD_DEG: f32 = 20.0;
/// A pair watches this many degrees either side of straight behind the
/// leader's view; a lone escort draws its watch within it.
const FOLLOW_WATCH_DEG: u32 = 45;
/// A lone escort draws its watch again this often, ms.
const FOLLOW_REDRAW_MS: (i32, i32) = (2000, 4000);
/// A leader faster than this across, units/s, runs ([`FollowView::moving`]).
const FOLLOW_MOVING: f32 = 60.0;
/// The leader's heading turns to where he went once he has gone this far
/// from where it last turned, units ([`Follow::heading`]).
const FOLLOW_STRIDE: f32 = 64.0;
/// A stride turns the heading only within this many degrees of the
/// leader's view: a strafe or a back-off leaves it where it was.
const FOLLOW_ALONG_DEG: f32 = 75.0;
/// How long the first escort's "Yes sir" waits for the yell gate, ms.
const FOLLOW_YES_MS: i32 = 3000;
/// Salts the escort's draws apart from the other `posts::draw`s.
const FOLLOW_SALT: [u32; 4] = [0x666f_6c00, 0x666f_6c01, 0x666f_6c02, 0x666f_6c03];

/// One bot's escort of a player who called "Follow me" ([`deal_follow`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Follow {
    leader: usize,
    /// The side both played when it was dealt.
    team: i32,
    /// 0 or 1: which shoulder it keeps.
    k: usize,
    /// How far behind the leader it keeps.
    dist: f32,
    /// When it ends, the game's clock, and the round it was dealt in.
    until: i32,
    round: i32,
    /// A lone escort's watch off straight behind, degrees, and when it is
    /// drawn again.
    off: f32,
    redraw: i32,
    /// The leader's heading, degrees, and his feet where the last stride
    /// ended: where he went, [`FOLLOW_STRIDE`] at a time and roughly the way
    /// he faced ([`FOLLOW_ALONG_DEG`]). Off his view alone, the point swung
    /// round a still leader as he looked about.
    heading: f32,
    trail: Vec3,
}

/// [`BotView::follow`] for the bots escorting a player who called "Follow
/// me", dealt once a tick after the roles, while a call or an escort is
/// live.
fn deal_follow<W: BotWorld>(w: &mut W, views: &mut [(usize, BotView)], teams: &[i32]) {
    let d = w.driver();
    if d.follows.is_empty() && !d.calls.iter().any(|c| c.1 == QuickCall::FollowMe) {
        return;
    }
    let (now, round) = (w.now(), w.server_id());
    let bodies: Vec<Option<Body>> = (0..teams.len()).map(|s| w.body(s)).collect();
    let body = |s: usize| bodies.get(s).copied().flatten();
    let BotDriver {
        bots,
        calls,
        follows,
        yes,
        ..
    } = w.driver_mut();
    follow_in(follows, yes, bots, calls, &body, views, teams, (now, round));
}

/// [`deal_follow`] past its reads of the game: `follows` kept and dealt
/// over `views` for `calls`, `body` each slot's, `now` the game's clock
/// and `round` its `sv_serverid`. A call from a bot, a dead player, a
/// spectator or a player on neither side draws none.
fn follow_in(
    follows: &mut BTreeMap<usize, Follow>,
    yes: &mut Vec<(usize, i32)>,
    bots: &BTreeMap<usize, Bot>,
    calls: &[(usize, QuickCall, i32)],
    body: &dyn Fn(usize) -> Option<Body>,
    views: &mut [(usize, BotView)],
    teams: &[i32],
    (now, round): (i32, i32),
) {
    use crate::game::script::{TEAM_ALLIES, TEAM_AXIS};
    // A player playing on `team`, not a bot.
    let leads = |s: usize, team: i32| {
        !bots.contains_key(&s) && teams.get(s) == Some(&team) && body(s).is_some_and(|b| b.playing)
    };
    // Held at a plant or defuse, the S&D lead with a bomb down, or carrying.
    let busy = |v: &BotView, b: &Bot| {
        v.linked || b.carrying(v) || v.sd.as_ref().is_some_and(|sd| sd.lead && sd.bomb.is_some())
    };
    let view = |views: &[(usize, BotView)], s: usize| views.iter().position(|v| v.0 == s);
    follows.retain(|&s, f| {
        let (Some(i), Some(b)) = (view(views, s), bots.get(&s)) else {
            return false;
        };
        let v = &views[i].1;
        let near = body(f.leader).is_some_and(|l| {
            super::dist_sq(l.origin.into(), v.origin) <= FOLLOW_LOST * FOLLOW_LOST
        });
        // The escort's own death ends nothing: it falls in again once it
        // spawns within `FOLLOW_LOST`.
        f.round == round
            && now.wrapping_sub(f.until) < 0
            && b.follow
            && teams.get(s) == Some(&f.team)
            && !busy(v, b)
            && leads(f.leader, f.team)
            && near
    });
    yes.retain(|y| follows.contains_key(&y.0));
    for &(caller, kind, t) in calls {
        let Some(&team) = teams.get(caller) else {
            continue;
        };
        if kind != QuickCall::FollowMe
            || !(team == TEAM_AXIS || team == TEAM_ALLIES)
            || !leads(caller, team)
        {
            continue;
        }
        let span = (FOLLOW_MS.1 - FOLLOW_MS.0 + 1) as u64;
        let draw = super::posts::draw(caller, t as u32, FOLLOW_SALT[0]);
        let until = now.wrapping_add(FOLLOW_MS.0 + (draw % span) as i32);
        let Some(lead) = body(caller) else {
            continue;
        };
        let feet = lead.origin;
        let living = |v: &BotView| v.playing && !v.dead;
        // A dead escort gives its place up to a living teammate: kept, it
        // took the renewal, and in S&D nobody followed for the round.
        follows.retain(|s, f| {
            f.leader != caller || view(views, *s).is_some_and(|i| living(&views[i].1))
        });
        yes.retain(|y| follows.contains_key(&y.0));
        // The same escorts, their clock restarted; their heading for any
        // new one.
        let mut kept: Vec<(usize, f32, Vec3)> = Vec::new();
        for f in follows.values_mut().filter(|f| f.leader == caller) {
            f.until = until;
            kept.push((f.k, f.heading, f.trail));
        }
        let side = (views.iter())
            .filter(|(s, v)| teams.get(*s) == Some(&team) && living(v))
            .count();
        let want: usize = if side >= FOLLOW_PAIR { 2 } else { 1 };
        let shoulders: Vec<usize> = (0..2)
            .filter(|k| !kept.iter().any(|e| e.0 == *k))
            .take(want.saturating_sub(kept.len()))
            .collect();
        let (heading, trail) = kept.first().map_or_else(
            || match lead.velocity.truncate().length() > FOLLOW_MOVING {
                true => (lead.velocity.y.atan2(lead.velocity.x).to_degrees(), feet),
                false => (lead.yaw, feet),
            },
            |e| (e.1, e.2),
        );
        let mut free: Vec<(f32, usize)> = (views.iter())
            .filter(|(s, v)| {
                teams.get(*s) == Some(&team)
                    && living(v)
                    && !follows.contains_key(s)
                    && bots.get(s).is_some_and(|b| b.follow && !busy(v, b))
            })
            .map(|(s, v)| (feet.distance_squared(Vec3::from(v.origin)), *s))
            .filter(|(d, _)| *d < FOLLOW_NEAR * FOLLOW_NEAR)
            .collect();
        free.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let (lo, hi) = FOLLOW_DIST;
        for (n, (&k, &(_, s))) in shoulders.iter().zip(&free).enumerate() {
            let d = super::posts::draw(s, t as u32, FOLLOW_SALT[1] ^ caller as u32);
            follows.insert(
                s,
                Follow {
                    leader: caller,
                    team,
                    k,
                    dist: (lo + (d % u64::from(hi - lo + 1)) as u32) as f32,
                    until,
                    round,
                    off: 0.0,
                    redraw: now,
                    heading,
                    trail,
                },
            );
            if n == 0 {
                yes.push((s, now.wrapping_add(FOLLOW_YES_MS)));
            }
        }
    }
    let tick = (now / crate::server::FRAME_MS) as u32;
    let alive = |views: &[(usize, BotView)], s: usize| {
        view(views, s).is_some_and(|i| views[i].1.playing && !views[i].1.dead)
    };
    // A dead partner leaves a lone escort, who draws its watch as one.
    let leaders: Vec<usize> = (follows.iter())
        .filter(|(s, _)| alive(views, **s))
        .map(|(_, f)| f.leader)
        .collect();
    for (&s, f) in follows.iter_mut() {
        let (Some(l), Some(i)) = (body(f.leader), view(views, s)) else {
            continue;
        };
        // Kept while the escort is dead, so it respawns on his heading.
        let went = (l.origin - f.trail).truncate();
        if went.length() >= FOLLOW_STRIDE {
            let to = went.y.atan2(went.x).to_degrees();
            if ((to - l.yaw + 180.0).rem_euclid(360.0) - 180.0).abs() <= FOLLOW_ALONG_DEG {
                f.heading = to;
            }
            f.trail = l.origin;
        }
        if !alive(views, s) {
            continue;
        }
        let moving = l.velocity.truncate().length() > FOLLOW_MOVING;
        let turn = if f.k == 0 {
            FOLLOW_SPREAD_DEG
        } else {
            -FOLLOW_SPREAD_DEG
        };
        let (sin, cos) = (f.heading + 180.0 - turn).to_radians().sin_cos();
        let behind = l.origin + Vec3::new(cos, sin, 0.0) * f.dist;
        let off = if leaders.iter().filter(|x| **x == f.leader).count() > 1 {
            if f.k == 0 {
                FOLLOW_WATCH_DEG as f32
            } else {
                -(FOLLOW_WATCH_DEG as f32)
            }
        } else {
            if now.wrapping_sub(f.redraw) >= 0 {
                let w = FOLLOW_WATCH_DEG;
                let d = super::posts::draw(s, tick, FOLLOW_SALT[2]);
                f.off = (d % u64::from(2 * w + 1)) as f32 - w as f32;
                let (lo, hi) = FOLLOW_REDRAW_MS;
                let d = super::posts::draw(s, tick, FOLLOW_SALT[3]);
                f.redraw = now.wrapping_add(lo + (d % (hi - lo + 1) as u64) as i32);
            }
            f.off
        };
        views[i].1.follow = Some(FollowView {
            leader: f.leader,
            behind: behind.into(),
            watch_yaw: (l.yaw + 180.0 + off).rem_euclid(360.0),
            moving,
        });
    }
}

/// Sets [`BotView::enemy_from`] once the roles are dealt (an attacker's
/// enemy spawns as the defenders), from the spawn means kept per round.
/// Without typed spawns for the gametype, a `dom` bot gets the nearest flag
/// its side does not hold.
fn deal_enemy_from<W: BotWorld>(w: &mut W, views: &mut [(usize, BotView)], teams: &[i32]) {
    let (game, gametype) = w.spawn_gametype();
    let round = w.server_id();
    if w.driver()
        .enemy_spawns
        .as_ref()
        .is_none_or(|(r, g, _)| *r != round || *g != gametype)
    {
        // No world yet (CoD4 builds its own on the first tick): try again.
        let Some(world) = w.world() else { return };
        let prefixes = crate::nav::gametype_prefixes(game, &gametype);
        let means = crate::nav::SideMeans::of(&world.spawns, prefixes);
        w.driver_mut().enemy_spawns = Some((round, gametype, means));
    }
    let Some((_, _, means)) = w.driver().enemy_spawns.as_ref() else {
        return;
    };
    for (slot, view) in views.iter_mut() {
        let team = teams.get(*slot).copied();
        let axis = match team {
            Some(t) if t == crate::game::script::TEAM_AXIS => true,
            Some(t) if t == crate::game::script::TEAM_ALLIES => false,
            _ => continue,
        };
        let attacking = view.sd.as_ref().map(|s| s.role == super::ObjRole::Attack);
        view.enemy_from = means.enemy(axis, attacking).or_else(|| {
            let Some(super::UoView::Dom(d)) = view.uo.as_ref() else {
                return None;
            };
            let from = Vec3::from(view.origin);
            (d.flags.iter().filter(|f| !f.ours))
                .min_by(|a, b| {
                    let (a, b) = (Vec3::from(a.site.stand), Vec3::from(b.site.stand));
                    a.distance_squared(from)
                        .total_cmp(&b.distance_squared(from))
                })
                .map(|f| f.site.stand)
        });
    }
    #[cfg(any(test, feature = "testing"))]
    {
        let seen = views.iter().map(|(s, v)| (*s, v.enemy_from)).collect();
        w.driver_mut().enemy_from_seen = seen;
    }
}

/// Each side's retake of a planted bomb ([`retake::retake_in`]), with a
/// bot of [`Bot::retake`] on, over the game's graph, the shot trace and
/// the bomb guards' survey and outposts, which [`deal_posts`] reuses. The driver is lent
/// out while they run, as [`write_boards`] lends it.
fn deal_retake<W: BotWorld>(
    w: &mut W,
    views: &mut [(usize, BotView)],
    teams: &[i32],
    on_side: &OnSide,
) {
    let down = (views.iter()).any(|(_, v)| v.sd.as_ref().is_some_and(|sd| sd.bomb.is_some()));
    if !down || !w.driver().bots.values().any(|b| b.retake) {
        w.driver_mut().retakes = [None, None];
        return;
    }
    // Each side's living count alone: the retake never sees a position.
    use crate::game::script::{TEAM_ALLIES, TEAM_AXIS};
    let alive = [TEAM_AXIS, TEAM_ALLIES].map(|t| on_side.iter().filter(|c| c.1 == t).count());
    let mut d = std::mem::take(w.driver_mut());
    let mut kept = std::mem::take(&mut d.retakes);
    retake_over(w, &mut d, &mut kept, None, views, teams, alive);
    d.retakes = kept;
    *w.driver_mut() = d;
}

/// [`BotView::enemy_hears`] for every bot: a client playing on the other
/// side is a human, who hears every step, or a bot with `Bot::steps` on.
/// Who plays on a side is the scoreboard's, not where they stand.
fn deal_hearing(
    bots: &BTreeMap<usize, Bot>,
    views: &mut [(usize, BotView)],
    teams: &[i32],
    on_side: &OnSide,
) {
    use crate::game::script::{TEAM_ALLIES, TEAM_AXIS};
    let hears = |side: i32| {
        (on_side.iter()).any(|&(s, t, _)| t == side && bots.get(&s).is_none_or(|b| b.steps))
    };
    let (axis, allies) = (hears(TEAM_AXIS), hears(TEAM_ALLIES));
    for (s, v) in views.iter_mut() {
        v.enemy_hears = match teams.get(*s) {
            Some(&TEAM_AXIS) => allies,
            Some(&TEAM_ALLIES) => axis,
            _ => false,
        };
    }
}

/// The attackers' push ([`push`]), after the posts dealt the lanes: a
/// living attacker with `Bot::push` on making for a site holds at its way
/// in for a teammate's entry ([`BotView::entry_hold`]), and within
/// [`push::PREAIM_NEAR`] of the site with no enemy in view is dealt the
/// spots it pre-aims ([`BotView::preaim`]). While no bot pushes nothing
/// runs and nothing is kept.
fn deal_push<W: BotWorld>(w: &mut W, views: &mut [(usize, BotView)], teams: &[i32]) {
    use crate::game::script::{TEAM_ALLIES, TEAM_AXIS};
    if !w.driver().bots.values().any(|b| b.push) {
        if !w.driver().push.is_empty() {
            w.driver_mut().push = Default::default();
        }
        return;
    }
    let (now, round, graph) = (w.now(), w.server_id(), w.driver().graph);
    let d = w.driver();
    let pushers: Vec<(push::Pusher, super::posts::Anchor)> = (views.iter())
        .filter(|(_, v)| v.playing && !v.dead)
        .filter_map(|(s, v)| {
            let b = d.bots.get(s).filter(|b| b.push)?;
            let p = push::Pusher {
                slot: *s,
                team: *teams.get(*s)?,
                feet: v.origin,
                site: b.push_site(v)?,
                entry: b.push_entry,
                free: b.entry_free(v),
                held: b.entry_held(),
            };
            Some((p, b.push_anchor(v)?))
        })
        .collect();
    let mut kept = std::mem::take(&mut w.driver_mut().push);
    let list: Vec<push::Pusher> = pushers.iter().map(|p| p.0).collect();
    push::entry_in(&mut kept, now, round, &list, views);
    let near = |p: &push::Pusher| {
        super::dist_sq(p.feet, p.site) < push::PREAIM_NEAR * push::PREAIM_NEAR
            && (views.iter()).any(|(s, v)| *s == p.slot && v.enemy.is_none())
    };
    let near: Vec<&(push::Pusher, super::posts::Anchor)> =
        pushers.iter().filter(|(p, _)| near(p)).collect();
    let mut posts = std::mem::take(&mut w.driver_mut().posts);
    if !near.is_empty()
        && let (Some(g), Some(world)) = (w.driver().nav.clone(), w.world())
    {
        let clear = |a: Vec3, b: Vec3| world.collision.shot_trace(a, b).fraction >= 1.0;
        let d = w.driver();
        for (p, a) in near {
            let spots = kept.spots(a.key(), graph, || {
                let s = posts.survey(graph, &g, &clear, a);
                super::posts::preaim_spots(&posts.cover_inner(graph, &g, &clear, a, &s))
            });
            let side = [TEAM_AXIS, TEAM_ALLIES].iter().position(|t| *t == p.team);
            let seen = side.map_or_else(Vec::new, |i| preaim_seen(&d.boards[i], p, now));
            let ahead = (d.paths.get(&p.slot).into_iter())
                .flat_map(|f| f.ahead().map(|(_, n)| g.nodes[n as usize]));
            let path: Vec<Vec3> = std::iter::once(Vec3::from(p.feet)).chain(ahead).collect();
            let pre = push::preaim_for(Vec3::from(p.site), &path, &seen, &spots, now);
            if let Some((_, v)) = views.iter_mut().find(|(s, _)| *s == p.slot) {
                v.preaim = pre;
            }
        }
    }
    w.driver_mut().posts = posts;
    w.driver_mut().push = kept;
}

/// The `Seen` contacts pusher `p` reads on its side's `board` at `now`,
/// with their last write ms: at the chest they were written at, as the
/// site's spots are.
fn preaim_seen(board: &Board, p: &push::Pusher, now: i32) -> Vec<(Vec3, i32)> {
    (board.read(p.slot, p.feet, now))
        .filter(|c| c.kind == ContactKind::Seen)
        .map(|c| (Vec3::from(c.at), c.ms))
        .collect()
}

/// [`BotView::preaim_clear`] for `spot`: whether the eye has a line to it,
/// one shot trace; `None` with no world.
fn preaim_probe<W: BotWorld>(w: &W, view: &BotView, spot: [f32; 3]) -> Option<([f32; 3], bool)> {
    let world = w.world()?;
    let eye = Vec3::from(view.origin) + Vec3::Z * view.eye_height;
    Some((
        spot,
        world.collision.shot_trace(eye, spot.into()).fraction >= 1.0,
    ))
}

/// [`deal_retake`] past its gate, with the driver `d` lent out of `w`:
/// `kept` stepped over `views`, by `bots` or else `d`'s brains, with the
/// teams and the clients alive on each side (axis, allies).
fn retake_over<W: BotWorld>(
    w: &W,
    d: &mut BotDriver,
    kept: &mut [Option<retake::Retake>; 2],
    bots: Option<&BTreeMap<usize, Bot>>,
    views: &mut [(usize, BotView)],
    teams: &[i32],
    alive: [usize; 2],
) {
    // Last tick's deaths: this tick's land in `deal_posts`, after the retake.
    let fallen = d.posts.fallen.clone();
    let t = retake::RetakeTick {
        now: w.now(),
        round: w.server_id(),
        teams,
        defuse_ms: w.defuse_ms(),
        fallen: &fallen,
        alive,
    };
    let world = w.world();
    let clear =
        |a: Vec3, b: Vec3| world.is_some_and(|wd| wd.collision.shot_trace(a, b).fraction >= 1.0);
    let BotDriver {
        bots: brains,
        follows,
        posts,
        nav,
        graph,
        boards,
        ..
    } = d;
    let g = nav.clone().filter(|_| world.is_some());
    let mut ring = |a: &super::posts::Anchor| match g.as_ref() {
        Some(g) => {
            let s = posts.survey(*graph, g, &clear, a);
            let out = posts.outer(*graph, g, &clear, a, &super::posts::OUT_BAND);
            let eye = Vec3::Z * vcod_common::pmove::VIEW_STAND;
            retake::RetakeRing {
                ways: s.ways.clone(),
                posts: s.posts.iter().map(|p| p.at + eye).collect(),
                lanes: out.posts.iter().map(|p| (p.at + eye, p.look)).collect(),
            }
        }
        None => Default::default(),
    };
    let mut map = retake::RetakeMap {
        g: g.as_deref(),
        ring: &mut ring,
        clear: &clear,
    };
    let escort = |s: usize| follows.contains_key(&s);
    let bots = bots.unwrap_or(brains);
    retake::retake_in(kept, &t, bots, &escort, boards, &mut map, views);
}

/// Test-facing: the retake the axis would fix this tick with retakers
/// standing at `feet` (slots 0 up, in order) and `bomb` down with `left`
/// ms on its fuse: its ways, gathers and defuser. The bots' own retakes
/// stay as they are.
#[cfg(any(test, feature = "testing"))]
pub(crate) fn retake_plan<W: BotWorld>(
    w: &mut W,
    bomb: super::BombView,
    left: Option<i32>,
    feet: &[[f32; 3]],
) -> Option<super::RetakeProbe> {
    use crate::game::script::TEAM_AXIS;
    let sd = super::SdView {
        role: super::ObjRole::Defend,
        sites: Vec::new(),
        bomb: Some(bomb),
        bomb_left_ms: left,
        rank: 0,
        lead: false,
        cover: None,
        key: None,
        hot: None,
        retake: None,
    };
    let mut views: Vec<(usize, BotView)> = (feet.iter().enumerate())
        .map(|(s, at)| {
            let v = BotView {
                origin: *at,
                playing: true,
                sd: Some(sd.clone()),
                ..Default::default()
            };
            (s, v)
        })
        .collect();
    let bots: BTreeMap<usize, Bot> = (0..feet.len())
        .map(|s| {
            let mut b = Bot::new("axis", true, s as u64);
            b.retake = true;
            (s, b)
        })
        .collect();
    let teams = vec![TEAM_AXIS; feet.len()];
    // The attackers' spawns, which the live deal reads the gathers off.
    deal_enemy_from(w, &mut views, &teams);
    let alive = [feet.len(), 0];
    let mut d = std::mem::take(w.driver_mut());
    let mut kept = [None, None];
    retake_over(w, &mut d, &mut kept, Some(&bots), &mut views, &teams, alive);
    *w.driver_mut() = d;
    kept[0].as_ref().map(retake::Retake::probe)
}

/// How far back along a fresh hit its [`ContactKind::Hurt`] lies, units:
/// the hit gives the bearing, not the range.
const HURT_BACK: f32 = 500.0;
/// How far a human teammate's "Enemy spotted" looks along his view, units.
const CALL_REACH: f32 = 1500.0;

/// The sides' boards for the tick ([`boards_in`]), over the game's reads:
/// a human's body and last hit ([`BotWorld::hurt_of`]), and the shot trace
/// his "Enemy spotted" casts. With no bot reading a board in the tick's
/// mode ([`Bot::reads_board_in`]) none is written. `bot_match`'s
/// `BOARD_WRITE=1` writes both sides' anyway (`BotDriver::board_always`).
/// The driver is lent out while they run: none of the three reads it.
fn write_boards<W: BotWorld>(
    w: &mut W,
    views: &[(usize, BotView)],
    teams: &[i32],
    heard: Heard,
    on_side: &[(usize, i32, [f32; 3])],
) {
    let _p = crate::tick_profile::phase("deal/board");
    let sd = sd_tick(views);
    let always = board_always(w.driver());
    if !always && !w.driver().bots.values().any(|b| b.reads_board_in(sd)) {
        w.driver_mut().boards.iter_mut().for_each(Board::clear);
        return;
    }
    #[cfg(any(test, feature = "testing"))]
    {
        w.driver_mut().board_seen = (w.now(), on_side.to_vec());
    }
    let mut d = std::mem::take(w.driver_mut());
    let world = w.world();
    let ray = |a: Vec3, b: Vec3| world.map(|wd| wd.collision.shot_trace(a, b).endpos);
    let body = |s: usize| w.body(s);
    let hurt = |s: usize| w.hurt_of(s);
    let tick = BoardTick {
        now: w.now(),
        round: w.server_id(),
        teams,
        views,
        noises: heard.noises,
        on_side,
    };
    boards_in(&mut d, &tick, &body, &hurt, &ray);
    *w.driver_mut() = d;
}

/// The tick is on an S&D level: a view shows its objectives.
fn sd_tick(views: &[(usize, BotView)]) -> bool {
    views.iter().any(|(_, v)| v.sd.is_some())
}

/// [`BotView::contact`] for `slot`'s bot on `team`, its view `view`, at
/// `now`: the best contact on its side's board ([`Board::best`]) while its
/// look is on and it plays, unlinked, standing or walking in
/// ([`Bot::reads_contact`]) with no enemy in sight.
fn look_contact(
    d: &BotDriver,
    slot: usize,
    team: Option<i32>,
    view: &BotView,
    now: i32,
) -> Option<Contact> {
    use crate::game::script::{TEAM_ALLIES, TEAM_AXIS};
    let b = d.bots.get(&slot)?;
    if !b.sees(super::eyes::Part::Look)
        || !view.playing
        || view.dead
        || view.linked
        || view.enemy.is_some()
        || !b.reads_contact(view)
    {
        return None;
    }
    let i = [TEAM_AXIS, TEAM_ALLIES]
        .iter()
        .position(|t| Some(*t) == team)?;
    d.boards[i].best(slot, view.origin, now).copied()
}

/// `bot_match`'s `BOARD_WRITE=1` (`BotDriver::board_always`); never in a
/// release build.
fn board_always(d: &BotDriver) -> bool {
    #[cfg(any(test, feature = "testing"))]
    return d.board_always;
    #[cfg(not(any(test, feature = "testing")))]
    {
        let _ = d;
        false
    }
}

/// What [`boards_in`] reads of the tick: the game's clock and round, the
/// teams, the bots' views, the fights' noises and who plays on a side.
struct BoardTick<'a> {
    now: i32,
    round: i32,
    teams: &'a [i32],
    views: &'a [(usize, BotView)],
    noises: &'a [Noise],
    on_side: &'a [(usize, i32, [f32; 3])],
}

/// [`write_boards`] past its reads of the game: `d`'s boards (axis,
/// allies) written from what each side perceived this tick, in slot order,
/// and cleared when their round is not the tick's. Deaths are read off
/// `Posts::alive` (last tick's) against `t.on_side`, the quick messages off
/// `d.calls`. A side with no bot that reads its board in the tick's mode
/// ([`Bot::reads_board_in`]) keeps it empty, unless `BotDriver::board_always`.
/// `body` and `hurt` are a slot's, `ray` the shot trace's end. Nothing
/// reads where an enemy stands.
fn boards_in(
    d: &mut BotDriver,
    t: &BoardTick,
    body: &dyn Fn(usize) -> Option<Body>,
    hurt: &dyn Fn(usize) -> Option<super::Hurt>,
    ray: &dyn Fn(Vec3, Vec3) -> Option<Vec3>,
) {
    use crate::game::script::{TEAM_ALLIES, TEAM_AXIS};
    use ContactKind::*;
    let always = board_always(d);
    let sd = sd_tick(t.views);
    let BotDriver {
        boards,
        board_round: kept,
        bots,
        posts,
        calls,
        ..
    } = d;
    if *kept != t.round {
        *kept = t.round;
        boards.iter_mut().for_each(Board::clear);
    }
    for (board, side) in boards.iter_mut().zip([TEAM_AXIS, TEAM_ALLIES]) {
        let ours = |s: usize| t.teams.get(s) == Some(&side);
        if !always && !bots.iter().any(|(s, b)| ours(*s) && b.reads_board_in(sd)) {
            board.clear();
            continue;
        }
        board.evict(t.now);
        let mut put = |at: [f32; 3], kind: ContactKind, enemy: Option<usize>| {
            board.write(Contact {
                at,
                kind,
                enemy,
                since: t.now,
                ms: t.now,
            })
        };
        let playing: Vec<&(usize, BotView)> = (t.views.iter())
            .filter(|(s, v)| ours(*s) && v.playing && !v.dead)
            .collect();
        for (_, v) in &playing {
            if let Some(e) = v.enemy {
                put(e.origin, Seen, Some(e.slot));
            }
            if let Some(at) = v.step {
                put(at, Heard, None);
            }
            // A teammate's hit, with friendly fire on, shows no enemy.
            if let Some(at) = back_along(v.origin, v.hurt.filter(|h| !ours(h.slot))) {
                put(at, Hurt, None);
            }
        }
        // `loudest` counts a teammate's fire on purpose; the board does not.
        for n in (t.noises.iter()).filter(|n| n.kind.fight() && !ours(n.source)) {
            let hears = playing.iter().any(|(s, v)| {
                let hearing = bots.get(s).map_or(1.0, |b| b.skill.hearing);
                super::dist_sq(v.origin, n.at) < (n.radius * hearing).powi(2)
            });
            if hears {
                put(n.at, Heard, None);
            }
        }
        // Who played on the side last tick and does not now, as
        // `deal_posts_in` reads its fallen: the yell gate keeps its own.
        for (&s, &(team, feet)) in &posts.alive {
            if team == side && ours(s) && !t.on_side.iter().any(|c| c.0 == s) {
                put(feet, Death, None);
            }
        }
        let humans = (t.on_side.iter()).filter(|c| c.1 == side && !bots.contains_key(&c.0));
        for &(s, _, feet) in humans {
            for n in (t.noises.iter()).filter(|n| n.source == s && n.kind == NoiseKind::Gunfire) {
                if let Some((_, end)) = n.line {
                    put(end, Heard, None);
                }
            }
            if let Some(at) = back_along(feet, hurt(s).filter(|h| !ours(h.slot))) {
                put(at, Hurt, None);
            }
        }
        // One level ray along a human's yaw from a standing eye: it reads
        // the world, never an enemy.
        for &(s, call, _) in calls.iter() {
            if call != QuickCall::EnemySpotted || bots.contains_key(&s) || !ours(s) {
                continue;
            }
            let Some(b) = body(s).filter(|b| b.playing) else {
                continue;
            };
            // All three engines stand at one view height.
            let eye = b.origin + Vec3::Z * vcod_common::pmove::VIEW_STAND;
            let (sin, cos) = b.yaw.to_radians().sin_cos();
            if let Some(end) = ray(eye, eye + Vec3::new(cos, sin, 0.0) * CALL_REACH) {
                put(end.into(), Called, None);
            }
        }
    }
}

/// Where a fresh hit on a body at `feet` puts its [`ContactKind::Hurt`]:
/// [`HURT_BACK`] back along its direction. A hit read up to a tick old is
/// fresh: one landed as the last pass's cmds went out reads a whole tick.
fn back_along(feet: [f32; 3], hurt: Option<super::Hurt>) -> Option<[f32; 3]> {
    let h = hurt.filter(|h| (0..=crate::server::FRAME_MS).contains(&h.ago_ms))?;
    let dir = Vec3::from(h.dir).try_normalize()?;
    Some((Vec3::from(feet) - dir * HURT_BACK).into())
}

/// The tick's noises as [`sense`] and [`deal_posts`] read them: the
/// fights' (gunfire and blasts), the steps of clients still playing, and
/// the plant and defuse sounds (the posts' contact cue and the eyes
/// hand-back, `Bot::eyes`, alone).
#[derive(Clone, Copy, Default)]
struct Heard<'a> {
    noises: &'a [Noise],
    steps: &'a [Noise],
    sounds: &'a [Noise],
}

/// Pass 2 for one bot: its view, with the enemy (cached), the noise it
/// answers, the step it hears, the heal and the sidestep round a friend in
/// the line; and the enemy its cover spot is looked for against
/// ([`look_covers`]).
fn sense<W: BotWorld>(
    w: &mut W,
    slot: usize,
    teams: &[i32],
    heard: Heard,
    on_side: &[(usize, i32, [f32; 3])],
    packs: &[[f32; 3]],
) -> Option<(BotView, Option<EnemyView>)> {
    let noises = heard.noises;
    let now = w.now();
    w.feel(slot);
    let fresh = w
        .driver()
        .enemies
        .get(&slot)
        .is_none_or(|(t, _)| now.wrapping_sub(*t) >= ENEMY_REFRESH_MS);
    let enemy = if fresh {
        let e = w.enemy(slot, teams);
        w.driver_mut().enemies.insert(slot, (now, e));
        e
    } else {
        w.driver().enemies.get(&slot)?.1
    };
    // One the brain gave up on (`Bot::ignores`) is left out.
    let enemy = enemy.filter(|e| {
        !w.driver()
            .bots
            .get(&slot)
            .is_some_and(|b| b.ignores(e.slot))
    });
    let mut view = w.view(slot, enemy)?;
    if let Some(b) = w.driver_mut().bots.get_mut(&slot) {
        b.keep_frags(&view);
        b.mark_own_frag(&mut view);
    }
    view.stand_room = stand_room(w, view.origin);
    let hearing = w.driver().bots.get(&slot).map_or(1.0, |b| b.skill.hearing);
    // On a side with team play on, only the teammates nearest a
    // noise go to it.
    let mine = on_side.iter().find(|c| c.0 == slot).map(|c| c.1);
    let answered: Vec<Noise> = match mine {
        Some(mine) if w.driver().bots.get(&slot).is_some_and(|b| b.team_play) => {
            let mates: Vec<(usize, [f32; 3])> = on_side
                .iter()
                .filter(|(s, t, _)| *s != slot && *t == mine)
                .map(|(s, _, p)| (*s, *p))
                .collect();
            noises
                .iter()
                .filter(|n| super::team::answers(view.origin, n, &mates))
                .copied()
                .collect()
        }
        _ => noises.to_vec(),
    };
    view.noise = super::loudest(&answered, slot, view.origin, hearing);
    if let Some(b) = w.driver().bots.get(&slot).filter(|b| b.steps) {
        view.step = super::heard_step(
            heard.steps,
            slot,
            teams,
            view.origin,
            view.eye_height,
            &b.skill,
            now,
        );
    }
    // A shot that just missed, for a bot with the duck on (`Bot::duck`)
    // where the reaction may act: the burn reads it too.
    if Bot::duck_free(&view) && w.driver().bots.get(&slot).is_some_and(|b| b.duck) {
        let chest = Vec3::from(super::chest(view.origin, view.eye_height));
        view.near_miss = near_miss(noises, slot, teams, chest);
    }
    let bot = w.driver().bots.get(&slot);
    let heal_at = bot.and_then(|b| b.heal_at);
    let open: Vec<[f32; 3]> = packs
        .iter()
        .copied()
        .filter(|p| bot.is_none_or(|b| !b.passes_over(*p)))
        .collect();
    view.survive.heal =
        super::retreat::nearest_pack(&view, &open, heal_at, w.driver().nav.as_deref());
    let held = w.driver_mut().sidesteps.remove(&slot);
    if let Some(e) = enemy {
        (view.friend_in_line, view.sidestep) = w.friend_in_line(slot, e.origin, teams, held);
        if let Some(p) = view.sidestep {
            let since = held.filter(|(h, _)| *h == p).map_or(now, |(_, t)| t);
            w.driver_mut().sidesteps.insert(slot, (p, since));
        }
    }
    Some((view, enemy))
}

/// The eye of the enemy shot among `noises` whose line passes nearest
/// `chest`, within [`super::sight::NEAR_MISS`], with the chest between the
/// eye and the line's end ([`super::sight::line_pass`]): a shot fired away
/// from the bot or stopped short of it is none. Arithmetic only, no trace:
/// a line ends where the world stopped its round.
fn near_miss(noises: &[Noise], slot: usize, teams: &[i32], chest: Vec3) -> Option<[f32; 3]> {
    let mine = teams.get(slot).copied();
    noises
        .iter()
        .filter(|n| n.source != slot && !super::same_team(mine, teams.get(n.source).copied()))
        .filter_map(|n| {
            let line = n.line?;
            let d = super::sight::line_pass(line, chest)?;
            (d < super::sight::NEAR_MISS).then_some((d, line.0))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, eye)| eye)
}

/// A bot's [`BotView::cover`] as its sense leaves it ([`cover`]): the
/// spot, or the look to take for one.
type CoverStep = Result<Option<super::cover::Spot>, CoverLook>;

/// The spots of `steps`' looks, by view, on the pass's threads
/// ([`par::map`]); `None` where a step took no look.
fn look_covers<W: BotWorld>(w: &W, steps: &[CoverStep]) -> Vec<Option<super::cover::Spot>> {
    let (Some(g), Some(world)) = (w.driver().nav.as_deref(), w.world()) else {
        return vec![None; steps.len()];
    };
    par::map(steps, |s| s.as_ref().err().and_then(|l| l.find(g, world)))
}

/// Every view's [`BotView::cover`], each against the enemy its bot
/// fights, `found` the spot each look found: kept as its bot's
/// ([`BotDriver::covers`]). A bot's look reads its own spot, its body, its
/// threat and the still world, and writes only its own spot, and no step
/// between the senses and the routes reads a spot, so taking the looks
/// after every bot's sense, not each after its own, moves nothing.
fn land_covers<W: BotWorld>(
    w: &mut W,
    views: &mut [(usize, BotView)],
    steps: Vec<CoverStep>,
    found: &[Option<super::cover::Spot>],
) {
    let now = w.now();
    for (((slot, view), step), &spot) in views.iter_mut().zip(steps).zip(found) {
        view.cover = match step {
            Ok(spot) => spot,
            Err(_) => {
                w.driver_mut().covers.insert(*slot, (now, spot));
                spot
            }
        };
    }
}

/// What [`cover`] looks for a spot with: the bot's body against its
/// enemy, and the spot to check first (its own, else the one it was
/// given).
#[derive(Clone, Copy)]
struct CoverLook {
    body: CoverBody,
    enemy: EnemyView,
    first: Option<super::cover::Spot>,
}

impl CoverLook {
    /// The spot, or none in range ([`super::cover::find`]).
    fn find(&self, g: &NavGraph, world: &World) -> Option<super::cover::Spot> {
        use super::cover;
        let (body, e) = (self.body, self.enemy);
        if super::dist_sq(body.origin.into(), e.origin) < cover::MIN_RANGE * cover::MIN_RANGE {
            return None;
        }
        let clear = |a: Vec3, b: Vec3| world.collision.shot_trace(a, b).fraction >= 1.0;
        // `PM_UpdateLean`'s sphere from the eye toward the full lean.
        let lean_room = |a: Vec3, b: Vec3| {
            let r = Vec3::splat(8.0);
            world.collision.move_trace(a, b, -r, r, body.mask).fraction
        };
        let sight = cover::Sight {
            threat_eye: body.threat_eye,
            target: e.origin.into(),
            clear: &clear,
            lean_room: &lean_room,
        };
        self.first
            .and_then(|s| sight.recheck(s))
            .or_else(|| cover::find(g, body.origin, &sight))
    }
}

/// [`BotView::stand_room`]: a standing box at `feet` starts clear, the
/// test `update_stance` makes before a crouched or prone body may rise. Clear until the world is up.
fn stand_room<W: BotWorld>(w: &W, feet: [f32; 3]) -> bool {
    use vcod_common::pmove::{HALF_WIDTH, HEIGHT_STAND};
    let Some(world) = w.world() else {
        return true;
    };
    let o = Vec3::from(feet);
    let mask = vcod_common::collision::MASK_PLAYERSOLID & !vcod_common::movetrace::CONTENTS_BODY;
    let (mins, maxs) = (
        Vec3::new(-HALF_WIDTH, -HALF_WIDTH, 0.0),
        Vec3::new(HALF_WIDTH, HALF_WIDTH, HEIGHT_STAND),
    );
    !world
        .collision
        .move_trace(o, o, mins, maxs, mask)
        .startsolid
}

/// [`BotView::cover`] for the bot in `slot` fighting `enemy`: the spot it
/// holds while that still hides and peeks, else the nearest that does
/// ([`super::cover::find`]), looked at every [`COVER_REFRESH_MS`]: `Ok`
/// with the spot, or `Err` with the look to take, whose spot
/// [`BotDriver::covers`] keeps.
fn cover<W: BotWorld>(
    w: &mut W,
    slot: usize,
    enemy: Option<EnemyView>,
) -> Result<Option<super::cover::Spot>, CoverLook> {
    let Some(e) = enemy.filter(|_| w.driver().bots.get(&slot).is_some_and(|b| b.cover.enabled))
    else {
        w.driver_mut().covers.remove(&slot);
        return Ok(None);
    };
    let now = w.now();
    let held = w.driver().covers.get(&slot).copied();
    // A wary bot that shifted off the spot it was given has its own
    // checked at once.
    let mine = w
        .driver()
        .bots
        .get(&slot)
        .filter(|b| b.wary)
        .and_then(|b| b.held_spot());
    if let Some((t, spot)) = held
        && now.wrapping_sub(t) < COVER_REFRESH_MS
        && mine.is_none_or(|m| spot.is_some_and(|s| s.at == m.at))
    {
        return Ok(spot);
    }
    let Some(body) = w.cover_body(slot, e.slot) else {
        return Ok(None);
    };
    if w.driver().nav.is_none() || w.world().is_none() {
        return Ok(None);
    }
    Err(CoverLook {
        body,
        enemy: e,
        first: mine.or(held.and_then(|(_, s)| s)),
    })
}

/// [`BotView::hunt`] for the bot in `slot` with `view`: the vantage over
/// the spot it hunts ([`super::hunt::vantage`]), looked for once per spot;
/// `planned`'s when its plan looked from there for that spot.
fn vantage<W: BotWorld>(
    w: &mut W,
    slot: usize,
    view: &BotView,
    planned: Option<Looked>,
) -> Option<[f32; 3]> {
    let from = view.origin;
    let Some(spot) = w.driver().bots.get(&slot).and_then(|b| b.hunt_query(view)) else {
        w.driver_mut().hunts.remove(&slot);
        return None;
    };
    if let Some((s, v)) = w.driver().hunts.get(&slot)
        && *s == spot
    {
        return *v;
    }
    let (g, world) = (w.driver().nav.as_ref()?, w.world()?);
    let v = match planned.filter(|p| p.0 == (spot, from)) {
        Some((_, v)) => v,
        None => hunt_vantage(g, world, from, spot),
    };
    w.driver_mut().hunts.insert(slot, (spot, v));
    v
}

/// [`super::hunt::vantage`] from `from` over `spot`.
fn hunt_vantage(g: &NavGraph, world: &World, from: [f32; 3], spot: [f32; 3]) -> Option<[f32; 3]> {
    let sees = |feet: Vec3| {
        world
            .collision
            .shot_trace(super::hunt::eye(feet), spot.into())
            .fraction
            >= 1.0
    };
    super::hunt::vantage(g, from.into(), spot.into(), &sees).map(Into::into)
}

/// [`BotView::drop_ahead`] for the body in `slot`: per octant, the drop
/// [`crate::nav::drop_ahead`] feels standing on the ground off a ladder;
/// `planned`'s when its plan felt from these feet and every crease it
/// felt afresh reads as here ([`crate::nav::Creases::merge`]).
fn drop_probe<W: BotWorld>(w: &W, slot: usize, planned: Option<Dropped>) -> [Option<f32>; 8] {
    let standing = w.body(slot).filter(|b| b.on_ground && !b.on_ladder);
    let (Some(body), Some(world)) = (standing, w.world()) else {
        return [None; 8];
    };
    let feet = body.origin.to_array().map(f32::to_bits);
    let key = W::STILL_WORLD.then_some(feet);
    if let Some(d) = key.and_then(|k| w.driver().probes.borrow().drops.get(&k).copied()) {
        return d;
    }
    let creases = &mut w.driver().creases.borrow_mut();
    let d = match planned.filter(|p| p.0 == feet && creases.merge(&p.2)) {
        Some((_, d, _)) => d,
        None => drops(&world.collision, body.origin, &mut **creases),
    };
    if let Some(k) = key {
        Probes::keep(&mut w.driver().probes.borrow_mut().drops, k, d);
    }
    d
}

/// [`BotView::sides`]: the clear distance of one shot trace each from the
/// eye, [`BotView::side_deg`] left and right of the path's heading, out to
/// `eyes::SIDE_RAY`; none with no world or no heading.
fn side_probe<W: BotWorld>(w: &W, view: &BotView) -> Option<[f32; 2]> {
    let world = w.world()?;
    let path = super::path_yaw(view)?;
    let eye = Vec3::from(view.origin) + Vec3::Z * view.eye_height;
    let ray = super::eyes::SIDE_RAY;
    Some([view.side_deg, -view.side_deg].map(|off| {
        let dir = glam::Vec2::from_angle((path + off).to_radians()).extend(0.0);
        world.collision.shot_trace(eye, eye + dir * ray).fraction * ray
    }))
}

/// [`BotView::narrow`]: a fall that hurts under the feet or beside the
/// path ([`crate::nav::narrow_footing`]), felt along the path's heading
/// and up to [`crate::nav::NARROW_AHEAD`] toward the waypoint; along the
/// view with the waypoint under the feet.
fn footing_probe<W: BotWorld>(w: &W, view: &BotView) -> bool {
    let Some(world) = w.world() else {
        return false;
    };
    let feet = Vec3::from(view.origin);
    let to = view
        .waypoint
        .map_or(Vec3::ZERO, |p| (Vec3::from(p) - feet).with_z(0.0));
    let yaw = super::path_yaw(view).unwrap_or(view.view[1]).to_radians();
    let dir = Vec3::new(yaw.cos(), yaw.sin(), 0.0);
    let ahead = to.length().min(crate::nav::NARROW_AHEAD);
    let hurts = crate::nav::falls().min;
    crate::nav::narrow_footing(&world.collision, feet, dir, ahead, hurts)
}

/// [`BotView::brink`] for the body in `slot`: per octant, a drop that
/// hurts ([`crate::nav::drop_ahead`]), felt only standing by a ladder's
/// head that a walk leaves down onto a ledge ([`NavGraph::by_ladder_ledge`]).
/// The footwork ran bots off mp_ship's heads at x 3354 into the shaft.
fn brink_probe<W: BotWorld>(w: &W, slot: usize) -> [bool; 8] {
    let standing = w.body(slot).filter(|b| b.on_ground && !b.on_ladder);
    let (Some(body), Some(world), Some(g)) = (standing, w.world(), w.driver().nav.as_ref()) else {
        return [false; 8];
    };
    let hurts = crate::nav::falls().min;
    if !g.by_ladder_ledge(body.origin, hurts) {
        return [false; 8];
    }
    let creases = &mut w.driver().creases.borrow_mut();
    drops(&world.collision, body.origin, &mut **creases).map(|d| d.is_some_and(|d| d > hurts))
}

/// The footwork's keys for the body in `slot` turned off a drop
/// ([`super::fight::turn_off_drop`]), on the ticks they move it on the
/// ground. Each probe is a [`crate::nav::wall_slide`] trace and a
/// [`crate::nav::drop_ahead`] along the heading, and another along the
/// slide off a wall met square. The keys' heading is probed every such
/// tick, and the velocity's on every tick the body drifts off the keys'
/// heading ([`super::fight::turn_off_drop`]); the other tries only at a
/// drop. Any drop it reads, not only one that hurts (docs/dev/traps.md,
/// "Bots").
fn turn_footwork<W: BotWorld>(w: &mut W, slot: usize, cmd: &mut UserCmd) {
    let Some((yaw, side)) =
        (w.driver().bots.get(&slot)).and_then(|b| Some((b.footwork_yaw()?, b.footwork_strafe())))
    else {
        return;
    };
    let (Some(body), Some(world)) = (w.body(slot), w.world()) else {
        return;
    };
    let _p = crate::tick_profile::phase("probes/footwork");
    let keys = (cmd.forward, cmd.right);
    let v = body.velocity.truncate().to_array();
    let turned = super::fight::turn_off_drop(yaw, keys, side, v, |[x, y]| {
        let creases = &mut w.driver().creases.borrow_mut();
        let (c, p) = (&world.collision, body.origin);
        let look = super::HAZARD_LOOK;
        let mut drop = |dir| crate::nav::drop_ahead(c, p, dir, look, &mut **creases).is_some();
        let dir = Vec3::new(x, y, 0.0);
        !drop(dir) && !crate::nav::wall_slide(c, p, dir).is_some_and(drop)
    });
    if turned != keys {
        (cmd.forward, cmd.right) = turned;
        if let Some(b) = w.driver_mut().bots.get_mut(&slot) {
            b.footwork_turned(turned.1);
        }
    }
}

/// The keys of the body in `slot` turned against its pace where its own
/// momentum takes it at a drop ([`super::fight::brake_at_drop`]), whatever
/// let them go or turned them: a stop on a node, a turn of the path, a
/// fight, a frag. Not on its way down a drop, whose pace is the landing's
/// ([`BotView::down_on`]) or the back down's own creep, nor on a jump, and
/// off a shelf it means to leave only where the fall hurts: braked there,
/// bots stood at the heads of mp_ship's hull ladders. A
/// [`crate::nav::drop_ahead`] on the ticks the body runs on past its keys.
fn brake_at_drop<W: BotWorld>(w: &W, slot: usize, view: &BotView, cmd: &mut UserCmd) {
    let down = view.down_on.is_some() || view.back_drop;
    if !W::PMOVE_PROBES || down || view.seat.is_some() || cmd.up > 0 {
        return;
    }
    let (Some(body), Some(world)) = (w.body(slot), w.world()) else {
        return;
    };
    if !body.playing || !body.on_ground || body.on_ladder {
        return;
    }
    let _p = crate::tick_profile::phase("probes/brake");
    let yaw = (cmd.angles[1] + view.delta_angles[1]) as f32 / vcod_common::pmove::cmd::ANGLE2SHORT;
    let v = body.velocity.truncate().to_array();
    let mut run = vcod_common::pmove::SPEED_RUN;
    if view.sprinting {
        run *= vcod_common::pmove::SCALE_SPRINT;
    }
    let keys =
        super::fight::brake_at_drop(yaw, (cmd.forward, cmd.right), v, run, |[x, y], look| {
            let creases = &mut w.driver().creases.borrow_mut();
            let dir = Vec3::new(x, y, 0.0);
            let drop =
                crate::nav::drop_ahead(&world.collision, body.origin, dir, look, &mut **creases);
            drop.is_none_or(|depth| view.runs_down && depth.is_finite())
        });
    if let Some(keys) = keys {
        (cmd.forward, cmd.right) = keys;
    }
}

/// [`drop_probe`]'s eight drops from `feet`.
fn drops(
    world: &vcod_common::collision::CollisionWorld,
    feet: Vec3,
    creases: &mut impl crate::nav::CreaseCache,
) -> [Option<f32>; 8] {
    std::array::from_fn(|i| {
        let (s, c) = (i as f32 * 45.0).to_radians().sin_cos();
        let dir = Vec3::new(c, s, 0.0);
        let look = super::HAZARD_LOOK;
        crate::nav::drop_ahead(world, feet, dir, look, creases)
    })
}

/// [`BotView::wall_ahead`] for the body in `slot`: per octant, whether
/// [`crate::nav::wall_ahead`] pins it standing on the ground off a ladder;
/// `planned`'s when its plan felt from these feet.
fn wall_probe<W: BotWorld>(w: &W, slot: usize, planned: Option<Walled>) -> [bool; 8] {
    let standing = w.body(slot).filter(|b| b.on_ground && !b.on_ladder);
    let (Some(body), Some(world)) = (standing, w.world()) else {
        return [false; 8];
    };
    let feet = body.origin.to_array().map(f32::to_bits);
    let key = W::STILL_WORLD.then_some(feet);
    if let Some(d) = key.and_then(|k| w.driver().probes.borrow().walls.get(&k).copied()) {
        return d;
    }
    let d = match planned.filter(|p| p.0 == feet) {
        Some((_, d)) => d,
        None => walls(&world.collision, body.origin),
    };
    if let Some(k) = key {
        Probes::keep(&mut w.driver().probes.borrow_mut().walls, k, d);
    }
    d
}

/// [`BotView::watch_walls`] for the body in `slot`: per octant, whether
/// [`crate::nav::wall_within`] meets a wall within
/// [`super::walk::WATCH_WALL`], standing on the ground off a ladder.
fn watch_wall_probe<W: BotWorld>(w: &W, slot: usize) -> [bool; 8] {
    let standing = w.body(slot).filter(|b| b.on_ground && !b.on_ladder);
    let (Some(body), Some(world)) = (standing, w.world()) else {
        return [false; 8];
    };
    std::array::from_fn(|i| {
        let (s, c) = (i as f32 * 45.0).to_radians().sin_cos();
        let dir = Vec3::new(c, s, 0.0);
        crate::nav::wall_within(&world.collision, body.origin, dir, super::walk::WATCH_WALL)
    })
}

/// [`wall_probe`]'s eight headings from `feet`.
fn walls(world: &vcod_common::collision::CollisionWorld, feet: Vec3) -> [bool; 8] {
    std::array::from_fn(|i| {
        let (s, c) = (i as f32 * 45.0).to_radians().sin_cos();
        crate::nav::wall_ahead(world, feet, Vec3::new(c, s, 0.0))
    })
}

/// The drop and wall probes' verdicts by the bit pattern of the feet they
/// were felt from ([`BotDriver::probes`]). A verdict is a function of the
/// feet and the still world alone: a crease cell it read was filled by
/// its first reading, so a probe run again reads the same.
#[derive(Default)]
pub(crate) struct Probes {
    drops: std::collections::HashMap<[u32; 3], [Option<f32>; 8]>,
    walls: std::collections::HashMap<[u32; 3], [bool; 8]>,
}

impl Probes {
    /// Spots kept before a map starts over.
    const KEPT: usize = 1 << 14;

    fn keep<T>(m: &mut std::collections::HashMap<[u32; 3], T>, k: [u32; 3], v: T) {
        if m.len() >= Self::KEPT {
            m.clear();
        }
        m.insert(k, v);
    }
}

/// A teammate this slow stands still ([`Rest::still`] over its window).
const MATE_STILL: f32 = 10.0;
/// A body this slow, with a still teammate within [`MATE_REACH`], is
/// held up by him ([`Rest::held`] over its window).
const HELD_UP_SPEED: f32 = 60.0;
const MATE_REACH: f32 = 48.0;
/// How far up or down a still teammate stands and still holds a bot up,
/// with `BotWorld::PARTS_MATES_FLAT`.
const MATE_RISE: f32 = 64.0;
/// Ticks held up before the plan goes round the teammate, and the ticks
/// it keeps going round where he stood: let go at once, the bot walked
/// back into him from the node beside him and paced between the two.
const MATE_TICKS: u32 = 20;
const MATE_HOLD_TICKS: u32 = 200;

/// The graph nodes still teammates (`allies` or `axis`) stand on, once the bot in `slot` has
/// been held up beside one for [`MATE_TICKS`]: its follower plans round
/// them, or to a clear node beside a destination one stands on, as round
/// a parked vehicle ([`crate::nav::Follower::blocked`]), for the next
/// [`MATE_HOLD_TICKS`]. A guard who
/// held a door left a queue of teammates behind him, each walking into
/// his back. Empty otherwise. Still and held up
/// are read off the bots' windows `rests`, and a player no bot drives off
/// his velocity: a body pressed into another reads 51 and 6 units/s by
/// turns where it stands, and the count to the block started over.
#[expect(clippy::too_many_arguments)]
fn mates_in_way(
    follower: &mut crate::nav::Follower,
    g: &NavGraph,
    slot: usize,
    body: Option<&Body>,
    fighting: bool,
    aloft: bool,
    flat: bool,
    boxed: bool,
    teams: &[i32],
    standing: &[(usize, Vec3, Vec3)],
    rests: &BTreeMap<usize, Rest>,
) -> Arc<[u32]> {
    use crate::game::script::{TEAM_ALLIES, TEAM_AXIS};
    let team = teams
        .get(slot)
        .copied()
        .filter(|&t| t == TEAM_ALLIES || t == TEAM_AXIS);
    let still: Vec<Vec3> = standing
        .iter()
        .filter(|(s, _, v)| {
            *s != slot
                && team.is_some()
                && teams.get(*s).copied() == team
                && rests.get(s).map_or(v.length() < MATE_STILL, Rest::still)
        })
        .map(|&(_, o, _)| o)
        .collect();
    // The node the path heads for next.
    let next = follower.current().0.map(|n| g.nodes[n as usize]);
    let held = !fighting
        && body.is_some_and(|b| {
            let ahead = |o: &Vec3| {
                next.is_some_and(|n| {
                    let (to, way) = ((*o - b.origin).truncate(), (n - b.origin).truncate());
                    to.dot(way) > 0.5 * to.length() * way.length()
                })
            };
            (b.on_ground || (aloft && !b.on_ladder))
                && rests
                    .get(&slot)
                    .map_or(b.velocity.truncate().length() < HELD_UP_SPEED, Rest::held)
                && still.iter().any(|o| {
                    let near = if flat {
                        (*o - b.origin).truncate().length() < MATE_REACH
                            && (o.z - b.origin.z).abs() < MATE_RISE
                    } else {
                        o.distance(b.origin) < MATE_REACH
                    };
                    near && ahead(o)
                })
        });
    follower.mate_ticks = if held { follower.mate_ticks + 1 } else { 0 };
    if follower.mate_ticks >= MATE_TICKS {
        let mut nodes: Vec<u32> = still
            .iter()
            .filter_map(|o| g.nearest(o.to_array()))
            .collect();
        if boxed {
            // On his own floor only: a node a ledge under him is no way
            // past him (mp_crash's mantle foot under a guard 57 up).
            use vcod_common::pmove::{HALF_WIDTH, STEPSIZE};
            nodes.extend(
                still
                    .iter()
                    .flat_map(|o| g.nodes_in_box(*o, 2.0 * HALF_WIDTH, STEPSIZE)),
            );
        }
        nodes.sort_unstable();
        nodes.dedup();
        follower.mate_ticks = 0;
        follower.mate_block = (MATE_HOLD_TICKS, nodes.into());
        follower.held_way = follower.ahead().map(|e| e.1).collect();
    }
    let (left, nodes) = &mut follower.mate_block;
    if *left == 0 {
        return Arc::default();
    }
    *left -= 1;
    nodes.clone()
}

/// How near another body stands, flat and in height, for an edge given
/// up on to count as a stall on a body ([`BotDriver::edge_stalls`]).
const STALL_NEAR: f32 = 64.0;

/// How far a teammate held up behind a bot may stand for it to give way,
/// and how far it steps when no node off his way is near.
const GIVE_WAY_REACH: f32 = 96.0;
const GIVE_WAY_STEP: f32 = 64.0;
/// The most ticks a give way holds its spot ([`Giving`]).
const GIVE_WAY_TICKS: u32 = 80;

/// A give way under way: the spot the bot steps to, the teammate it makes
/// room for, where the bot stood when it began, and the ticks it has left.
/// It holds until he is [`GIVE_WAY_REACH`] from where the bot stood, for
/// [`GIVE_WAY_TICKS`], or, two rest windows on, until the bot rests and he
/// is still held up. Ended by the bot's own first step off its rest, it
/// walked back to its post: on 1.1's mp_rocket a bot gave way 11 times in
/// 5 s and moved 7 units. Held to its ticks in
/// a crowd, a bot stood out three in a row on mp_rocket's upper floor
///.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Giving {
    spot: Vec3,
    mate: usize,
    from: Vec3,
    left: u32,
}

/// Where the bot in `slot`, standing still, steps to make room for a
/// teammate within [`GIVE_WAY_REACH`] planning round it
/// ([`mates_in_way`]), or held up and planning round the node under it
/// ([`crate::nav::Follower::bodies_in_way`]): a node off his way on
/// ([`give_way_spot`]). Two guards in mp_crash's radio room door held a
/// third outside it until the round ended: there was no way round them. A guard posted at mp_dawnville's stair foot
/// pinned a teammate in the nook beside it. The shun's give way
/// keeps off ladders ([`NavGraph::by_ladder`]).
fn give_way<W: BotWorld>(w: &W, slot: usize, teams: &[i32]) -> Option<Giving> {
    let d = w.driver();
    give_way_among(
        &|s| w.body(s),
        d.nav.as_deref(),
        &d.paths,
        &d.rests,
        &d.giving,
        slot,
        teams,
    )
}

/// [`give_way`] over the bodies `body` reads, the followers `paths`, the
/// bodies' windows `rests` (the bot's at rest, the teammate's held up)
/// and the bots' give ways under way, `giving`. A teammate giving way is
/// not given way to: two bots each shunning the other's node gave way to
/// each other on 1.1's mp_rocket and stood out both latches. Nor does a bot give way while a teammate
/// gives way to it: a crowd on UO mp_carentan gave way along a chain, each
/// stepping aside for the next, none walking on.
fn give_way_among(
    body: &dyn Fn(usize) -> Option<Body>,
    g: Option<&NavGraph>,
    paths: &BTreeMap<usize, Follower>,
    rests: &BTreeMap<usize, Rest>,
    giving: &BTreeMap<usize, Giving>,
    slot: usize,
    teams: &[i32],
) -> Option<Giving> {
    let me = body(slot).filter(|b| b.playing)?;
    if let Some(k) = giving.get(&slot).filter(|k| k.left > 0)
        && body(k.mate).is_some_and(|m| m.playing && m.origin.distance(k.from) < GIVE_WAY_REACH)
    {
        // At rest aside and he is held up all the same: it freed nothing.
        if GIVE_WAY_TICKS - k.left >= 2 * REST_TICKS
            && rests.get(&slot).is_some_and(Rest::still)
            && rests.get(&k.mate).is_some_and(Rest::held)
        {
            return None;
        }
        return Some(Giving {
            left: k.left - 1,
            ..*k
        });
    }
    if !rests.get(&slot).is_some_and(Rest::still) || giving.values().any(|k| k.mate == slot) {
        return None;
    }
    let team = teams.get(slot).copied()?;
    let g = g?;
    let mine = g.nearest(me.origin.to_array())?;
    let queued = paths
        .iter()
        .filter(|(s, _)| **s != slot && teams.get(**s) == Some(&team) && !giving.contains_key(*s))
        .filter_map(|(s, f)| {
            let b = body(*s)?;
            let parts = f.mate_block.0 > 0 && f.mate_block.1.contains(&mine);
            // Not by a ladder, where the ladder's yields part the two: a
            // guard on mp_ship's crow's nest plate stepped off it into the
            // hatch.
            let shuns = f.shuns(mine)
                && rests.get(s).is_some_and(Rest::held)
                && !g.by_ladder(me.origin)
                && !g.by_ladder(b.origin);
            (parts || shuns).then_some((*s, b.origin, f))
        })
        .filter(|q| q.1.distance(me.origin) < GIVE_WAY_REACH)
        .min_by(|a, b| a.1.distance(me.origin).total_cmp(&b.1.distance(me.origin)))?;
    let (mate, at, f) = queued;
    // His way on once the bot is gone, near: the path he was held up on,
    // not the one round the bot, or through the bot.
    let mut way: Vec<Vec3> = f
        .held_way
        .iter()
        .map(|&n| g.nodes[n as usize])
        .take_while(|p| p.distance(at) < 2.0 * GIVE_WAY_REACH)
        .collect();
    if way.is_empty() {
        way.push(me.origin);
    }
    Some(Giving {
        spot: give_way_spot(g, me.origin, at, &way),
        mate,
        from: me.origin,
        left: GIVE_WAY_TICKS,
    })
}

/// Where a bot at `at` steps to make room for a teammate at `mate` whose
/// way on runs through `way`: the nearest node a level step or two off
/// ([`NavGraph::sidestep`]), across the leg of his way nearest the bot and
/// two half-widths clear of him and of every leg, else [`GIVE_WAY_STEP`]
/// on from him, away. Stepped straight away, a guard at mp_dawnville's
/// stair foot walked up the stair, the pinned teammate's way out.
fn give_way_spot(g: &NavGraph, at: Vec3, mate: Vec3, way: &[Vec3]) -> Vec3 {
    use crate::nav::seg_dist_flat;
    use vcod_common::pmove::HALF_WIDTH;
    let legs: Vec<[Vec3; 2]> = std::iter::once(mate)
        .chain(way.iter().copied())
        .collect::<Vec<_>>()
        .windows(2)
        .map(|w| [w[0], w[1]])
        .collect();
    let away = (at - mate).truncate().normalize_or_zero().extend(0.0);
    let line = legs
        .iter()
        .min_by(|a, b| seg_dist_flat(a[0], a[1], at).total_cmp(&seg_dist_flat(b[0], b[1], at)))
        .map(|l| l[1] - l[0])
        .filter(|d| d.truncate().length() > 1.0)
        .unwrap_or(away);
    let clear = |p: Vec3| {
        (p - mate).truncate().length() > 2.0 * HALF_WIDTH
            && legs
                .iter()
                .all(|l| seg_dist_flat(l[0], l[1], p) > 2.0 * HALF_WIDTH)
    };
    g.sidestep(at, line, clear)
        .unwrap_or(at + away * GIVE_WAY_STEP)
}

/// The bodies off the rungs the bot in `slot` gives way to when they meet
/// it head-on ([`crate::nav::Follower::stand_aside`]), each with the way it
/// heads: every player not a bot, by its velocity, and every bot in a
/// lower slot, toward its waypoint. Of two bots one always gives way.
fn oncoming(
    bots: &BTreeMap<usize, Bot>,
    paths: &BTreeMap<usize, Follower>,
    slot: usize,
    standing: &[(usize, Vec3, Vec3)],
) -> Vec<(Vec3, Vec3)> {
    standing
        .iter()
        .filter(|(s, _, _)| *s != slot)
        .filter_map(|&(s, o, v)| match bots.contains_key(&s) {
            false => Some((o, v)),
            true if s < slot => Some((o, paths.get(&s)?.heading()? - o)),
            true => None,
        })
        .collect()
}

/// What pass 3's loop shares with every bot's route: the team table, the
/// bots planning alone, the objective paths with the S&D main group, and
/// who stands on and off the ladders.
struct Shared<'a> {
    teams: &'a [i32],
    solo: &'a [usize],
    ways: &'a Arc<super::team::Ways>,
    climbers: &'a [(usize, Vec3, Vec3)],
    standing: &'a [(usize, Vec3, Vec3)],
    /// Where each bot's plan keeps off the bodies in its way, as the pass
    /// starts.
    rounding: &'a [(usize, Vec3)],
    /// The bots' rest windows as the pass starts ([`Rest`]).
    rests: &'a BTreeMap<usize, Rest>,
    /// Per side, the edges a `ctf` carrier of it plans round
    /// ([`ctf::danger`]).
    danger: &'a [(i32, Vec<(u32, u32)>)],
    /// The level's gametype lets a roam read its side's board
    /// ([`roams_by_board`]).
    board_roams: bool,
}

/// What a bot's route reads of its game and its brain ([`route_in`]),
/// besides its view and goal: the plan of it on a worker thread holds only
/// while the loop reads the same.
#[derive(Clone, PartialEq)]
struct RouteIn {
    sid: i32,
    squad: bool,
    /// `Bot::tactics`, which [`BotWorld::SPREADS`] reads.
    tactics: bool,
    /// `Bot::travel`: the walk behind a teammate ahead keeps farther back.
    travel: bool,
    /// `Bot::ctf_route` with team play.
    ctf_route: bool,
    stuck: bool,
    rng: u64,
    blocked: Option<Arc<[u32]>>,
    body: Option<Body>,
    ps: Option<vcod_common::pmove::PlayerState>,
    fall_kills: Option<f32>,
    climbing: bool,
    /// `Bot::keys_off`: the keys are off the path ([`Follower::keys_off`]).
    keys_off: bool,
    /// `Bot::in_throw` ([`Follower::in_throw`]).
    in_throw: bool,
    /// What the bot's next roam pick is drawn toward ([`roam_pull`]).
    roam_pull: Vec<Pull>,
}

/// [`RouteIn`] for the bot in `slot`, its view `view` and its `stuck`
/// flag: the loop's, which takes the flag, and the worker's ([`plan`]),
/// which reads it.
fn route_in<W: BotWorld>(w: &W, slot: usize, view: &BotView, cx: &Shared, stuck: bool) -> RouteIn {
    let d = w.driver();
    let bot = d.bots.get(&slot);
    RouteIn {
        sid: w.server_id(),
        squad: bot.is_some_and(|b| b.squad),
        tactics: bot.is_some_and(|b| b.tactics),
        travel: bot.is_some_and(|b| b.travel && b.team_play),
        ctf_route: bot.is_some_and(|b| b.ctf_route && b.team_play),
        stuck,
        rng: bot.map_or(1, |b| b.rng),
        blocked: W::YIELDS.then(|| w.blocked_nodes(slot)),
        body: w.body(slot),
        ps: w.move_ps(slot),
        fall_kills: w.fall_kills(slot),
        climbing: w.climbing(slot),
        keys_off: bot.is_some_and(|b| b.keys_off()),
        in_throw: bot.is_some_and(|b| b.in_throw()),
        roam_pull: roam_pull(d, slot, view, w.now(), cx),
    }
}

/// A roam reads its side's board on a level of `gametype` (`Bot::roam_board`):
/// `tdm` or `war`, never an objective mode, whose views a level can drop
/// for a while (CoD4 `sd` past its bomb).
fn roams_by_board(gametype: &str) -> bool {
    matches!(gametype, "tdm" | "war")
}

/// [`RouteIn::roam_pull`] for the bot in `slot`, its view `view`, at
/// `now`: its side's [`Board::roam_pulls`] while `Bot::roam_board` is on,
/// the level roams by the board ([`Shared::board_roams`]), the bot plays
/// on a side and its follower holds no destination
/// ([`Follower::picks_roam`]). Else none, and the roam picks as with the
/// arm off.
fn roam_pull(d: &BotDriver, slot: usize, view: &BotView, now: i32, cx: &Shared) -> Vec<Pull> {
    use crate::game::script::{TEAM_ALLIES, TEAM_AXIS};
    if !cx.board_roams
        || !d.bots.get(&slot).is_some_and(|b| b.roam_board)
        || !d.paths.get(&slot).is_none_or(Follower::picks_roam)
    {
        return Vec::new();
    }
    let team = cx.teams.get(slot).copied();
    let Some(i) = [TEAM_AXIS, TEAM_ALLIES]
        .iter()
        .position(|t| Some(*t) == team)
    else {
        return Vec::new();
    };
    let mut pulls = d.boards[i].roam_pulls(slot, view.origin, now);
    let mates: Vec<Vec3> = (cx.standing.iter().chain(cx.climbers))
        .filter(|(s, ..)| *s != slot && cx.teams.get(*s).copied() == team)
        .map(|&(_, at, _)| at)
        .collect();
    spread_pulls(&mut pulls, &mates);
    pulls
}

/// A hot spot with a teammate standing this near it already has him,
/// units.
const MATE_PULL_NEAR: f32 = crate::nav::PULL_RANGE;
/// Teammates at a hot spot that take its pull away.
const MATE_PULL_CAP: usize = 2;

/// Spreads a roam's `pulls` over the hot spots by where its teammates
/// stand (`mates`): a spot with one within [`MATE_PULL_NEAR`] pulls half
/// as hard, one with [`MATE_PULL_CAP`] not at all, so a side does not
/// gather on one fight.
fn spread_pulls(pulls: &mut Vec<Pull>, mates: &[Vec3]) {
    pulls.retain_mut(|p| {
        let n = (mates.iter())
            .filter(|m| m.distance(p.at) <= MATE_PULL_NEAR)
            .count();
        p.weight *= 0.5f32.powi(n as i32);
        n < MATE_PULL_CAP
    });
}

/// A route walked on a worker thread ([`plan`]): what it read, and what it
/// left of the follower, the view and the bot's generator.
struct RoutePlan {
    input: RouteIn,
    view: BotView,
    goal: Goal,
    /// The bodies it gave way to ([`oncoming`]), when it read them.
    oncoming: Option<Vec<(Vec3, Vec3)>>,
    follower: Follower,
    after: BotView,
    rng: u64,
    /// The plan budget it was walked on, and what its search took of that.
    had: u32,
    used: u32,
    stalled: Option<bool>,
}

/// What the loop read otherwise than the walk made ahead ([`RoutePlan`]),
/// so that the bot's route is walked again, in the order it looks.
#[derive(Clone, Copy)]
enum Differs {
    View = 1,
    Input,
    Goal,
    Oncoming,
    Budget,
}

/// [`BotDriver::route_plans`]' columns: the plans the loop took, then
/// [`Differs`].
#[cfg(any(test, feature = "testing"))]
pub const ROUTE_PLANS: [&str; 6] = ["taken", "view", "input", "goal", "oncoming", "budget"];

/// Takes what a walk made ahead `used` of the plan budget it `had` from what
/// the tick has left. `false`, with nothing taken, where the walk here could
/// end otherwise: a search goes the same way on any budget that covers what
/// it used, one that used all it had only on as much.
fn charge(budget: &mut u32, had: u32, used: u32) -> bool {
    let covered = if used == had {
        *budget == had
    } else {
        *budget >= used.max(1)
    };
    if covered {
        *budget -= used;
    }
    covered
}

/// Pass 3's walk for one bot on the graph `g` ([`route_core`]), with its
/// game's reads ([`route_in`]) and what it leaves: the stall tally, the
/// game's `routed`, the bot's generator and goal, its follower. `planned`
/// stands in for the walk when it read the same and the budget covers it
/// ([`charge`]).
fn route<W: BotWorld>(
    w: &mut W,
    slot: usize,
    view: &mut BotView,
    goal: Goal,
    g: &Arc<NavGraph>,
    cx: &Shared,
    budget: &mut u32,
    planned: Option<RoutePlan>,
) {
    let stuck = (w.driver_mut().bots.get_mut(&slot)).is_some_and(|b| b.take_stuck());
    let input = route_in(w, slot, view, cx, stuck);
    let follower = w.driver_mut().paths.remove(&slot).unwrap_or_default();
    let gave_up = follower.gave_up;
    let d = w.driver();
    let on = || oncoming(&d.bots, &d.paths, slot, cx.standing);
    let differs = planned.as_ref().and_then(|p| {
        if p.view != *view {
            Some(Differs::View)
        } else if p.input != input {
            Some(Differs::Input)
        } else if p.goal != goal {
            Some(Differs::Goal)
        } else if p.oncoming.as_ref().is_some_and(|o| *o != on()) {
            Some(Differs::Oncoming)
        } else {
            (p.follower.read_budget && !charge(budget, p.had, p.used)).then_some(Differs::Budget)
        }
    });
    #[cfg(any(test, feature = "testing"))]
    let ahead = planned.is_some();
    let planned = planned.filter(|_| differs.is_none());
    let (follower, rng, stalled) = match planned {
        Some(p) => {
            *view = p.after;
            (p.follower, p.rng, p.stalled)
        }
        None => {
            let (mut follower, mut rng) = (follower, input.rng);
            let world = w.world();
            let defs = w.weapon_defs();
            let stalled = route_core::<W>(
                &input,
                &mut follower,
                gave_up,
                slot,
                view,
                goal,
                g,
                world,
                defs,
                &on,
                cx,
                budget,
                &mut rng,
            );
            (follower, rng, stalled)
        }
    };
    #[cfg(any(test, feature = "testing"))]
    if ahead {
        w.driver_mut().route_plans[differs.map_or(0, |d| d as usize)] += 1;
    }
    if let Some(near) = stalled {
        let tally = &mut w.driver_mut().edge_stalls;
        tally[0] += 1;
        tally[1] += u32::from(near);
    }
    w.routed(slot, &follower, g);
    if let Some(b) = w.driver_mut().bots.get_mut(&slot) {
        b.rng = rng;
        b.heal_walked = matches!(goal, Goal::To(p)
            if follower.walked_out() && view.survive.heal == Some(p));
        b.walked_to = match goal {
            Goal::To(p) if follower.walked_out() => Some(p),
            _ => None,
        };
        if W::GIVES_UP_GOALS {
            b.arrived_goal = match goal {
                Goal::To(p) if follower.walked_out() => Some(p),
                _ => None,
            };
        }
    }
    w.driver_mut().paths.insert(slot, follower);
}

/// The follower's waypoint toward `goal` and the edge cues it reads off
/// the graph, after the yields to teammates on and off the ladders
/// (`climbers`, `standing`), over what [`route_in`] read: a function of
/// its arguments alone, so a worker thread walks it as the loop would;
/// `oncoming` the bodies the bot gives way to, read only when needed.
/// `Some` when the follower gave up an edge (`gave_up` before), `true`
/// with another body near ([`BotDriver::edge_stalls`]).
#[expect(clippy::too_many_arguments)]
fn route_core<W: BotWorld>(
    input: &RouteIn,
    follower: &mut Follower,
    gave_up: u32,
    slot: usize,
    view: &mut BotView,
    goal: Goal,
    g: &NavGraph,
    world: Option<&World>,
    defs: &[Option<vcod_common::weapon::WeaponDef>],
    oncoming: &dyn Fn() -> Vec<(Vec3, Vec3)>,
    cx: &Shared,
    budget: &mut u32,
    rng: &mut u64,
) -> Option<bool> {
    use super::team::{self, Mates, Squad};
    follower.read_budget = false;
    let (teams, standing, climbers) = (cx.teams, cx.standing, cx.climbers);
    follower.post = view.guard_post.map(|p| p.at);
    let shared = team_objective(view) && !cx.solo.contains(&slot);
    let squad = shared && input.squad;
    let noise = |t: i32| team::route_seed(input.sid as u32, t, slot);
    let spreads = W::YIELDS || (W::SPREADS && input.tactics);
    let carrier = input.ctf_route
        && spreads
        && matches!(view.uo.as_ref(), Some(super::UoView::Ctf(c)) if c.carrying);
    let was = std::mem::take(&mut follower.danger);
    let mates = |t: i32, main: bool| {
        Some(Mates {
            ways: cx.ways.clone(),
            slot,
            team: t,
            main,
        })
    };
    (follower.mates, follower.crowd_cost, follower.noise) = match teams.get(slot) {
        // A `ctf` carrier plans round where his side saw enemies of late,
        // not round his teammates' ways.
        Some(&t) if carrier => {
            if let Some(d) = cx.danger.iter().find(|d| d.0 == t) {
                follower.danger.clone_from(&d.1);
            }
            (None, crate::nav::DANGER_COST, noise(t))
        }
        // A flanker pays far more on the main group's ways than on its
        // other teammates'.
        Some(&t) if spreads && squad && view.squad == Squad::Flank => {
            (mates(t, true), crate::nav::FLANK_COST, noise(t))
        }
        Some(&t) if spreads && shared => (
            mates(t, false),
            crate::nav::CROWD_COST,
            if squad { noise(t) } else { 0 },
        ),
        _ => (None, crate::nav::CROWD_COST, 0),
    };
    // A sighting new since the plan on the carrier's way ahead: plan again,
    // at most every [`DANGER_REPLAN`] ticks. Every tick a sighting moved and
    // the plan was dropped, and the carrier stood (UO mp_cassino seed 4).
    follower.danger_wait = follower.danger_wait.saturating_sub(1);
    if carrier
        && follower.danger_wait == 0
        && follower
            .ahead()
            .map(|(a, b)| (a.min(b), a.max(b)))
            .any(|e| follower.danger.binary_search(&e).is_ok() && was.binary_search(&e).is_err())
    {
        follower.replan();
        follower.danger_wait = DANGER_REPLAN;
    }
    if let Some(blocked) = &input.blocked {
        follower.blocked = blocked.clone();
    }
    if W::PARTS_MATES {
        let fighting = view.enemy.is_some();
        follower.blocked = mates_in_way(
            follower,
            g,
            slot,
            input.body.as_ref(),
            fighting,
            W::PARTS_MATES_ALOFT,
            W::PARTS_MATES_FLAT,
            W::PARTS_MATES_BOX,
            teams,
            standing,
            cx.rests,
        );
    }
    if input.stuck {
        follower.stuck();
    }
    let ps = input.ps;
    follower.climbing = input.climbing;
    follower.frags = view.frags.iter().map(|f| (f.at, f.blast)).collect();
    follower.in_throw = input.in_throw;
    follower.keys_off = input.keys_off;
    follower.pull_roam(input.roam_pull.clone());
    if W::MANTLE_YIELDS {
        let others: Vec<(Vec3, Vec3)> = standing
            .iter()
            .filter(|c| c.0 != slot)
            .map(|c| (c.1, c.2))
            .collect();
        if follower.mantle_held(g, view.origin.into(), &others) {
            follower.stuck();
        }
    }
    // The pace the bot runs at: a light weapon's is cut to the graph's on
    // the ground (`Bot::think`).
    follower.move_scale = view.move_scale.min(1.0);
    // What a fall off a ladder takes from this body now: a hurt bot backed
    // off mp_ship's 296-unit hold ladder onto a climber's head and died of
    // it.
    follower.fall_kills = input.fall_kills;
    follower.long_mantles = W::LONG_MANTLES;
    follower.foot_slack = W::FOOT_SLACK;
    // Only where a game's own step proved the graph (`NavGraph::step`).
    follower.mantle_rests = g.step.is_some() || W::MANTLE_RESTS;
    follower.jump_cost = W::JUMP_COST;
    follower.aims_drops = W::PMOVE_PROBES;
    let body = crate::nav::Footing {
        still: ps.as_ref().is_some_and(crate::nav::ready_to_leap),
        on_ground: ps.as_ref().is_some_and(|ps| ps.on_ground),
        on_ladder: ps.as_ref().is_some_and(|ps| ps.on_ladder),
        velocity: ps.as_ref().map_or(Vec3::ZERO, |ps| ps.velocity),
    };
    // The bot's own generator, copied out ([`RouteIn::rng`]) and written
    // back after.
    let mut rand = || (vcod_common::rng::xorshift(rng) >> 33) as i32 & 0x7fff_ffff;
    // A seat plans from the vehicle on the ground under it.
    let at = view.seat.map_or(view.origin, |s| s.origin);
    let others = |all: &[(usize, Vec3, Vec3)]| -> Vec<(Vec3, Vec3)> {
        all.iter()
            .filter(|c| c.0 != slot)
            .map(|c| (c.1, c.2))
            .collect()
    };
    let (others, aground) = (others(climbers), others(standing));
    let collision = world.map(|w| &w.collision);
    // A drop's top flown over, passed while a body stands on the way back.
    if W::SHUNS_BODIES {
        follower.overshot(g, collision, at.into(), body, &aground);
    }
    if W::SHUNS_BODIES && view.enemy.is_none() {
        let rounding: Vec<Vec3> = cx
            .rounding
            .iter()
            .filter(|r| r.0 != slot)
            .map(|r| r.1)
            .collect();
        view.detour = follower.bodies_in_way(g, at.into(), body, &aground, &rounding);
    }
    let aside = (W::SHUNS_BODIES && view.enemy.is_none())
        .then(|| follower.stand_aside(g, at.into(), body, oncoming))
        .flatten();
    if let Some(spot) = aside {
        // Come to rest there, as on a leap's foot.
        view.waypoint = Some(spot.into());
        view.stop = true;
    } else if W::YIELDS
        && let Some(spot) = follower.ladder_yield(g, at.into(), body, &others, &aground)
    {
        // Come to rest there, as on a leap's foot.
        view.waypoint = Some(spot.into());
        view.stop = true;
    } else if W::YIELDS && follower.abreast_yield(g, at.into(), body, &others) {
        // No waypoint on the rungs climbs down (`Bot::think`).
        view.waypoint = None;
    } else if W::YIELDS
        && let Some(head) = follower.head_on_yield(g, at.into(), body, &others)
    {
        view.waypoint = Some(head.into());
    } else {
        view.waypoint = follower.waypoint(g, collision, goal, at, body, budget, &mut rand);
        // No waypoint while the next plan is searched for: come to rest on
        // the last one, as on a leap's foot.
        let resting = view.waypoint.is_none() && goal != Goal::Hold;
        let rest = follower.rest_point(at, body).filter(|_| resting);
        if let Some(p) = follower.climb_line(g) {
            view.ladder_middle = Some(p.into());
        }
        view.back_face = follower.back_face(g).map(|(y, m)| (y, m.into()));
        if view.breath.is_some() {
            view.sprint_room = follower.straight_run(g, at.into());
        }
        // Off the ground off a jump since the last tick.
        if ps
            .as_ref()
            .is_some_and(|ps| ps.since_jump_ms < crate::server::FRAME_MS as f32 && !ps.on_ladder)
        {
            follower.took_off(g);
        }
        view.jump = follower.jump_cued(g);
        view.leap = follower.leaping(g);
        // A jump edge proved aimed beside its top: steer there. So does a
        // walk edge proved aimed beside its far node.
        if let (true, Some(w), Some(p)) = (view.jump, view.waypoint, follower.jump_aim(g)) {
            view.waypoint = Some([p.x, p.y, w[2]]);
        } else if let Some(p) = view.waypoint.and_then(|w| follower.walk_aim(g, w)) {
            view.waypoint = Some(p);
        }
        view.stop = follower.holding(g);
        view.stop_on = follower.stops_on(g, at.into());
        if let Some(foot) = ps.as_ref().and_then(|ps| follower.jump_wait(g, at, ps)) {
            // A jump that fails from rest there is planned round; the body
            // holds still meanwhile.
            let round = collision.is_some_and(|w| follower.rest_jump_fails(g, w, foot));
            if !round {
                follower.held_for_jump();
            }
            view.waypoint = Some(if round { at } else { foot });
            view.stop = true;
            view.stop_on = true;
            view.jump = false;
        }
        if let Some(p) = rest {
            view.waypoint = Some(p);
            view.stop = true;
        }
        if W::YIELDS
            && let Some(w) = view.waypoint
            && let Some(p) = follower.rising_hold(at.into(), w.into(), body, &others)
        {
            view.waypoint = Some(p.into());
            view.stop = true;
        }
        if W::YIELDS && body.on_ladder && view.waypoint.is_some() {
            let all: Vec<(Vec3, Vec3)> = others.iter().chain(&aground).copied().collect();
            if follower.under_hold(g, at.into(), body, &all) {
                view.rungs_hold = true;
                view.stop = true;
            }
        }
        if W::YIELDS
            && let Some(w) = view.waypoint
            && let Some(p) = follower.pressed_yield(at.into(), w.into(), body, &aground)
        {
            view.waypoint = Some(p.into());
        }
        view.mantle = follower.mantling(g);
        // Until the body stands at the landing: from there on to the node.
        if W::MANTLE_AIMS
            && let (Some(w), Some(q)) = (view.waypoint, follower.mantle_land(g))
            && !view.stop
            && !mantle_landed(at, q)
        {
            view.waypoint = Some([q.x, q.y, w[2]]);
        }
        // A mantle down is climbed facing the wall, never backed down
        // (only where a game's step proved the graph).
        view.run_off = !body.on_ladder
            && ((follower.mantle_rests && view.mantle)
                || follower.running_off(g, collision, at.into(), super::BACK_DOWN_HEIGHT));
        view.runs_down = W::PMOVE_PROBES
            && !body.on_ladder
            && follower.running_off(g, collision, at.into(), vcod_common::pmove::JUMP_HEIGHT);
        view.back_drop = W::PMOVE_PROBES
            && !body.on_ladder
            && !view.run_off
            && follower.backs_off(g, collision, at.into());
        view.crouch_jump = view.jump && follower.crouch_jumping(g);
        if W::PMOVE_PROBES {
            view.lip = view.jump
                && matches!((world, ps, view.waypoint), (Some(w), Some(ps), Some(to))
                if crate::nav::lip_ahead(&w.collision, &ps, glam::Vec2::new(to[0], to[1]), defs));
            view.capped = view.jump
                && !view.leap
                && matches!((world, ps, view.waypoint), (Some(w), Some(ps), Some(to))
                if crate::nav::capped_under(&w.collision, &ps, to[2]));
            view.push_off = match (world, ps, view.waypoint) {
                (Some(w), Some(ps), Some(to)) if ps.on_ladder => {
                    crate::nav::push_off(&w.collision, &ps, to.into(), defs)
                }
                _ => None,
            };
            view.unpin = match (world, ps, view.waypoint) {
                (Some(w), Some(ps), Some(to)) if !view.stop => {
                    follower.way_out(&w.collision, &w.hazards, &ps, to.into(), defs)
                }
                _ => None,
            };
        }
    }
    // On the ground only on the way there: a wait or a give way has its own
    // spot.
    view.down_on = collision
        .and_then(|w| follower.comes_down_on(g, w, at.into(), body))
        .map(Into::into)
        .filter(|to| !body.on_ground || view.waypoint == Some(*to));
    view.run_off |= view.down_on.is_some();
    if squad
        && view.enemy.is_none()
        && let (Some(t), Some(to)) = (teams.get(slot), view.waypoint)
    {
        let mates: Vec<([f32; 3], [f32; 3])> = standing
            .iter()
            .filter(|(s, _, _)| *s != slot && teams.get(*s) == Some(t))
            .map(|(_, o, v)| (o.to_array(), v.to_array()))
            .collect();
        let spacing = if input.travel {
            team::TRAVEL_SPACING
        } else {
            team::SPACING
        };
        view.mate_ahead = team::mate_within(at, to, &mates, spacing);
    }
    if follower.gave_up <= gave_up {
        return None;
    }
    Some(climbers.iter().chain(standing).any(|&(s, o, _)| {
        s != slot
            && (o - Vec3::from(at)).truncate().length() < STALL_NEAR
            && (o.z - at[2]).abs() < STALL_NEAR
    }))
}

/// A vantage looked for on a worker thread: `(spot, from)` and what it
/// found ([`vantage`]).
type Looked = (([f32; 3], [f32; 3]), Option<[f32; 3]>);
/// A retreat's cover looked for on a worker thread: `(from, threat,
/// held)` and the spot ([`super::retreat::cover_spot`]).
type Retreated = (([f32; 3], [f32; 3], Option<[f32; 3]>), Option<[f32; 3]>);
/// Drops felt on a worker thread: the feet's bits, the drops and the
/// creases felt afresh ([`drop_probe`]).
type Dropped = ([u32; 3], [Option<f32>; 8], Vec<([i32; 3], bool)>);
/// Walls felt on a worker thread: the feet's bits and the walls
/// ([`wall_probe`]).
type Walled = ([u32; 3], [bool; 8]);

/// One bot's pass 3 worked out ahead on a worker thread ([`plan`]): each
/// part with what it read, for the loop to take where it reads the same
/// and work out afresh where it does not.
#[derive(Default)]
struct Plan {
    /// The spot its cover look found, when it took one ([`cover`]).
    cover: Option<Option<super::cover::Spot>>,
    retreat: Option<Retreated>,
    vantage: Option<Looked>,
    route: Option<RoutePlan>,
    drops: Option<Dropped>,
    walls: Option<Walled>,
}

/// What every bot's [`plan_one`] reads: the graph, the world and the
/// driver's state as pass 3 starts, each body, and the loop's [`Shared`].
struct PlanCx<'a> {
    g: &'a NavGraph,
    world: &'a World,
    defs: &'a [Option<vcod_common::weapon::WeaponDef>],
    bots: &'a BTreeMap<usize, Bot>,
    paths: &'a BTreeMap<usize, Follower>,
    rests: &'a BTreeMap<usize, Rest>,
    giving: &'a BTreeMap<usize, Giving>,
    hunts: &'a BTreeMap<usize, ([f32; 3], Option<[f32; 3]>)>,
    creases: &'a Creases,
    probes: &'a Probes,
    bodies: &'a [Option<Body>],
    shared: &'a Shared<'a>,
    /// The plan budget left by the routes walked so far.
    budget: AtomicU32,
}

/// Puts `turns`, by slot, in the order the bots take pass 3 in while plans
/// are short of budget, which is the order they draw on it: the bot that has gone longest
/// without the plan it asks for ([`Follower::asked`]), so none starves; the
/// ones with no search under way, whose plan is mostly a short one; then
/// the searches under way, the newest first. In slot order the low slots'
/// plans took the budget every tick, and at 60 bots the last slots of a
/// large map went up to 12 s without one. With the oldest first throughout,
/// a bot held up in a door planned again behind everybody's first plan and
/// stood in it.
fn plan_turns<T>(turns: &mut [(usize, T)], paths: &BTreeMap<usize, Follower>) {
    let asked = |slot: &usize| paths.get(slot).map_or(0, |f| f.asked());
    let searching = |slot: &usize| paths.get(slot).is_some_and(|f| f.searching());
    turns.sort_by_key(|(slot, _)| (searching(slot), asked(slot)));
    let first = (0..turns.len()).max_by_key(|&i| (asked(&turns[i].0), Reverse(turns[i].0)));
    if let Some(i) = first {
        turns[..=i].rotate_right(1);
    }
}

/// Whether pass 3 plans `n` views on the pass's threads ([`plan`]): on more
/// than one thread, for more than one bot, over a graph and a world.
fn planning<W: BotWorld>(w: &W, n: usize) -> bool {
    par::threads() > 1 && n > 1 && w.driver().nav.is_some() && w.world().is_some()
}

/// Pass 3's costly parts for every view on the pass's threads
/// ([`par::map`]), given in the views' order, with the cover looks `covers`
/// pass 2 left them ([`land_covers`]); empty with no graph or world.
/// Each bot's plan runs its loop turn up to its think over the state the
/// pass starts with, the game's own hooks left out: the retreat's cover,
/// the vantage, the way given, the goal, the route and the drop and wall
/// probes. The loop then takes each part whose reads it matches (the
/// route's [`RouteIn`], view and goal; the probes' feet and creases), so
/// a bot moves as the loop alone would move it: whatever an earlier bot's
/// turn or a hook changed fails its part's check.
fn plan<W: BotWorld>(
    w: &W,
    views: &[(usize, BotView)],
    covers: Option<&[CoverStep]>,
    shared: &Shared,
) -> Vec<Plan> {
    let d = w.driver();
    let (Some(g), Some(world)) = (d.nav.as_deref(), w.world()) else {
        return Vec::new();
    };
    let slots = (views.iter().map(|v| v.0))
        .chain(d.paths.keys().copied())
        .max()
        .map_or(0, |s| s + 1)
        .max(shared.teams.len());
    let bodies: Vec<Option<Body>> = (0..slots).map(|s| w.body(s)).collect();
    type In<'a> = (usize, &'a BotView, Option<&'a CoverStep>, RouteIn);
    let mut ins: Vec<(usize, In)> = views
        .iter()
        .enumerate()
        .map(|(i, (slot, view))| {
            let stuck = d.bots.get(slot).is_some_and(|b| b.stuck);
            let input = route_in(w, *slot, view, shared, stuck);
            (*slot, (i, view, covers.and_then(|c| c.get(i)), input))
        })
        .collect();
    // In the loop's order, for each walk to find what the loop will have
    // left of the budget by its turn, or close to it.
    if d.plans_short {
        plan_turns(&mut ins, &d.paths);
    }
    let gp = crate::tick_profile::phase("plans/gather");
    let (creases, probes) = (d.creases.borrow(), d.probes.borrow());
    let cx = PlanCx {
        g,
        world,
        defs: w.weapon_defs(),
        bots: &d.bots,
        paths: &d.paths,
        rests: &d.rests,
        giving: &d.giving,
        hunts: &d.hunts,
        creases: &creases,
        probes: &probes,
        bodies: &bodies,
        shared,
        budget: AtomicU32::new(PLAN_BUDGET),
    };
    drop(gp);
    let _mp = crate::tick_profile::phase("plans/map");
    let found = par::map(&ins, |(slot, (i, view, cover, input))| {
        (*i, plan_one::<W>(&cx, *slot, view, *cover, input))
    });
    let mut plans: Vec<Plan> = views.iter().map(|_| Plan::default()).collect();
    for (i, p) in found {
        plans[i] = p;
    }
    plans
}

/// [`plan`] for the bot in `slot` from its view `view` and its cover look,
/// in the loop's order. The game's `pre_route` and `pre_think` are the loop's: a view
/// the first changes fails the route's check.
fn plan_one<W: BotWorld>(
    cx: &PlanCx,
    slot: usize,
    view: &BotView,
    cover: Option<&CoverStep>,
    input: &RouteIn,
) -> Plan {
    let mut plan = Plan::default();
    let mut view = view.clone();
    match cover {
        Some(Ok(spot)) => view.cover = *spot,
        Some(Err(look)) => {
            view.cover = look.find(cx.g, cx.world);
            plan.cover = Some(view.cover);
        }
        None => {}
    }
    let Some(bot) = cx.bots.get(&slot) else {
        return plan;
    };
    if let Some((threat, held)) = bot.cover_query() {
        let spot = super::retreat::cover_spot(cx.g, &cx.world.collision, view.origin, threat, held);
        plan.retreat = Some(((view.origin, threat, held), spot));
        view.survive.cover = spot;
    }
    view.hunt = bot
        .hunt_query(&view)
        .and_then(|spot| match cx.hunts.get(&slot) {
            Some(&(s, v)) if s == spot => v,
            _ => {
                let v = hunt_vantage(cx.g, cx.world, view.origin, spot);
                plan.vantage = Some(((spot, view.origin), v));
                v
            }
        });
    if W::PARTS_MATES || W::SHUNS_BODIES {
        let body = |s: usize| cx.bodies.get(s).copied().flatten();
        view.give_way = give_way_among(
            &body,
            Some(cx.g),
            cx.paths,
            cx.rests,
            cx.giving,
            slot,
            cx.shared.teams,
        )
        .map(|k| k.spot.to_array());
    }
    let goal = bot.goal(&view);
    if view.seat.is_none() {
        let read = std::cell::RefCell::new(None);
        let on = || {
            let o = oncoming(cx.bots, cx.paths, slot, cx.shared.standing);
            *read.borrow_mut() = Some(o.clone());
            o
        };
        let before = view.clone();
        let mut follower = cx.paths.get(&slot).cloned().unwrap_or_default();
        let gave_up = follower.gave_up;
        // The loop takes the routes walked before this one before it, so it
        // has no more left by then: with nothing left here, neither searches.
        let had = cx.budget.load(Ordering::Relaxed);
        let (mut budget, mut rng) = (had, input.rng);
        let stalled = route_core::<W>(
            input,
            &mut follower,
            gave_up,
            slot,
            &mut view,
            goal,
            cx.g,
            Some(cx.world),
            cx.defs,
            &on,
            cx.shared,
            &mut budget,
            &mut rng,
        );
        let used = had - budget;
        let left = |b: u32| b.saturating_sub(used);
        cx.budget.update(Ordering::Relaxed, Ordering::Relaxed, left);
        plan.route = Some(RoutePlan {
            input: input.clone(),
            view: before,
            goal,
            oncoming: read.into_inner(),
            follower,
            after: view.clone(),
            rng,
            had,
            used,
            stalled,
        });
    }
    if let Some(b) = input.body.filter(|b| b.on_ground && !b.on_ladder) {
        let feet = b.origin.to_array().map(f32::to_bits);
        let collision = &cx.world.collision;
        if bot.reads_drops(&view) && !(W::STILL_WORLD && cx.probes.drops.contains_key(&feet)) {
            let mut read = crate::nav::CreaseRead {
                base: cx.creases,
                fresh: Vec::new(),
            };
            let d = drops(collision, b.origin, &mut read);
            plan.drops = Some((feet, d, read.fresh));
        }
        if bot.reads_walls(&view) && !(W::STILL_WORLD && cx.probes.walls.contains_key(&feet)) {
            plan.walls = Some((feet, walls(collision, b.origin)));
        }
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bots::posts;
    use crate::game::script::{TEAM_ALLIES, TEAM_AXIS};
    use crate::nav::Footing;

    /// A named change to a scene, for a table of cases.
    type Case<T> = (&'static str, fn(&mut T));

    /// The foot of CoD4 mp_carentan's wall lies 17 flat from the landing
    /// over it, 43 under: not landed, so the bot runs on into the wall. On
    /// top it is.
    #[test]
    fn a_foot_under_its_landing_has_not_landed() {
        let land = Vec3::new(1072.0, 162.0, 70.0);
        assert!(!mantle_landed([1055.9, 155.6, 27.1], land));
        assert!(mantle_landed([1066.9, 168.2, 68.1], land));
        assert!(!mantle_landed([1040.0, 162.0, 70.0], land));
    }

    /// A still bot on a corridor's node 2 gives way to a teammate held up
    /// behind it whose plan keeps off that node (CoD1's shun): it steps off his way, to node 5 beside
    /// it, not on along the corridor. Not while
    /// it is not at rest, nor to one walking up, nor to an enemy. Held up
    /// is read off his origin over the window, not his velocity: pressed
    /// into a bot on mp_cassino his read 12 to 90 by turns, and the give
    /// way came and went with it. Nor to one giving way himself,
    /// nor while another teammate gives way to the bot.
    #[test]
    fn a_still_bot_gives_way_to_a_teammate_shunning_its_node() {
        let mut nodes: Vec<Vec3> = (0..5)
            .map(|i| Vec3::new(i as f32 * 48.0, 0.0, 0.0))
            .collect();
        nodes.push(Vec3::new(96.0, 48.0, 0.0));
        let mut edges: Vec<Vec<u32>> = (0..5u32)
            .map(|i| {
                [i.checked_sub(1), (i < 4).then_some(i + 1)]
                    .into_iter()
                    .flatten()
                    .collect()
            })
            .collect();
        let corridor = NavGraph::from_parts(nodes[..5].to_vec(), edges.clone());
        edges[2].push(5);
        edges.push(vec![2]);
        let g = NavGraph::from_parts(nodes, edges);
        let w = vcod_common::collision::test_world(&[]);
        let (guard, mate) = (Vec3::new(96.0, 0.0, 0.0), Vec3::new(66.0, 0.0, 0.0));
        let mut f = Follower::default();
        let goal = Goal::To([192.0, 0.0, 0.0]);
        assert!(
            f.waypoint(
                &g,
                Some(&w),
                goal,
                mate.into(),
                Footing::STANDING,
                &mut 100,
                &mut || 0
            )
            .is_some()
        );
        let others = [(guard, Vec3::ZERO)];
        assert!((0..8).any(|_| f.bodies_in_way(&g, mate, Footing::STANDING, &others, &[])));
        assert!(f.shuns(2));
        let paths = BTreeMap::from([(1, f)]);
        let at = |o: Vec3, v: f32| Body {
            origin: o,
            velocity: Vec3::new(v, 0.0, 0.0),
            playing: true,
            on_ground: true,
            on_ladder: false,
            yaw: 0.0,
        };
        // The guard at rest or just stopped; the teammate's last
        // `REST_TICKS` origins `pace` apart, up to where he stands, and
        // the velocity he reads there; and the give way he has under way.
        let giving_mate = Giving {
            spot: mate - Vec3::Y * 48.0,
            mate: 0,
            from: mate,
            left: GIVE_WAY_TICKS,
        };
        let gives_with =
            |still: bool, pace: f32, speed: f32, teams: &[i32], giving: &[(usize, Giving)]| {
                let mut rests = BTreeMap::from([(0, Rest::default()), (1, Rest::default())]);
                for t in 0..REST_TICKS {
                    if still || t == 0 {
                        rests.get_mut(&0).unwrap().step(guard);
                    }
                    let back = (REST_TICKS - 1 - t) as f32 * pace;
                    rests.get_mut(&1).unwrap().step(mate - Vec3::X * back);
                }
                let body = |s: usize| [Some(at(guard, 0.0)), Some(at(mate, speed))][s];
                let giving = BTreeMap::from_iter(giving.iter().copied());
                give_way_among(&body, Some(&g), &paths, &rests, &giving, 0, teams)
                    .map(|k| k.spot.to_array())
            };
        let gives = |still, pace, speed, teams: &[i32]| gives_with(still, pace, speed, teams, &[]);
        let team = [TEAM_AXIS, TEAM_AXIS];
        let aside = Some([96.0, 48.0, 0.0]);
        assert_eq!(gives(true, 0.0, 0.0, &team), aside);
        assert_eq!(gives(true, 0.0, 90.0, &team), aside);
        assert_eq!(gives(true, 2.5, 50.0, &team), aside);
        assert_eq!(gives(false, 0.0, 0.0, &team), None);
        assert_eq!(gives(true, 5.0, 100.0, &team), None);
        assert_eq!(gives(true, 0.0, 0.0, &[TEAM_AXIS, TEAM_ALLIES]), None);
        // Nor to one giving way himself: two on mp_rocket gave way to each
        // other.
        assert_eq!(gives_with(true, 0.0, 0.0, &team, &[(1, giving_mate)]), None);
        // Nor while a third gives way to the guard: on UO mp_carentan a
        // crowd gave way along a chain, none walking on.
        let to_guard = Giving {
            mate: 0,
            ..giving_mate
        };
        assert_eq!(gives_with(true, 0.0, 0.0, &team, &[(2, to_guard)]), None);
        // With no node off his way, on along the corridor, away from him.
        assert_eq!(
            give_way_spot(&corridor, guard, mate, &[guard]),
            Vec3::new(160.0, 0.0, 0.0)
        );
    }

    /// A teammate shunning the bot's node plans round it, through nodes 6
    /// and 7; the give way keeps off the way he was held up on, the corridor
    /// on past the bot, and steps to node 5 beside it. Read off his plan
    /// round, the spot was node 3, on along that corridor.
    #[test]
    fn a_give_way_keeps_off_the_way_the_teammate_was_held_up_on() {
        let mut nodes: Vec<Vec3> = (0..5)
            .map(|i| Vec3::new(i as f32 * 48.0, 0.0, 0.0))
            .collect();
        nodes.push(Vec3::new(96.0, -40.0, 0.0));
        nodes.push(Vec3::new(96.0, 48.0, 0.0));
        nodes.push(Vec3::new(144.0, 48.0, 0.0));
        let mut edges: Vec<Vec<u32>> = vec![Vec::new(); 8];
        let mut link = |a: u32, b: u32| {
            edges[a as usize].push(b);
            edges[b as usize].push(a);
        };
        for i in 0..4 {
            link(i, i + 1);
        }
        for (a, b) in [(2, 5), (1, 6), (6, 7), (7, 4)] {
            link(a, b);
        }
        let g = NavGraph::from_parts(nodes, edges);
        let w = vcod_common::collision::test_world(&[]);
        let (guard, mate) = (Vec3::new(96.0, 0.0, 0.0), Vec3::new(66.0, 0.0, 0.0));
        let mut f = Follower::default();
        let plan = |f: &mut Follower| {
            f.waypoint(
                &g,
                Some(&w),
                Goal::To([192.0, 0.0, 0.0]),
                mate.into(),
                Footing::STANDING,
                &mut 100,
                &mut || 0,
            )
        };
        assert!(plan(&mut f).is_some());
        let others = [(guard, Vec3::ZERO)];
        assert!((0..8).any(|_| f.bodies_in_way(&g, mate, Footing::STANDING, &others, &[])));
        assert!((0..3).find_map(|_| plan(&mut f)).is_some());
        assert!(
            f.ahead().any(|e| e.1 == 6),
            "{:?}",
            f.ahead().collect::<Vec<_>>()
        );
        let paths = BTreeMap::from([(1, f)]);
        let mut rests = BTreeMap::from([(0, Rest::default()), (1, Rest::default())]);
        for _ in 0..REST_TICKS {
            rests.get_mut(&0).unwrap().step(guard);
            rests.get_mut(&1).unwrap().step(mate);
        }
        let at = |o: Vec3| Body {
            origin: o,
            velocity: Vec3::ZERO,
            playing: true,
            on_ground: true,
            on_ladder: false,
            yaw: 0.0,
        };
        let body = |s: usize| [Some(at(guard)), Some(at(mate))][s];
        let none = BTreeMap::new();
        let k = give_way_among(&body, Some(&g), &paths, &rests, &none, 0, &[TEAM_AXIS; 2]);
        assert_eq!(k.map(|k| k.spot), Some(Vec3::new(96.0, -40.0, 0.0)));
    }

    /// A give way holds its spot once the bot has stepped off its rest:
    /// ended by the first step, a bot on 1.1's mp_rocket gave way 11 times
    /// in 5 s. It ends once the teammate is
    /// `GIVE_WAY_REACH` from where the bot stood, or after
    /// `GIVE_WAY_TICKS`, and the bot needs its rest again for the next; or
    /// once the bot has rested aside and he is held up all the same: on
    /// mp_rocket's upper floor a bot stood out three latches in a row for
    /// teammates jostling in a crowd.
    #[test]
    fn a_give_way_holds_its_spot_off_the_bots_rest() {
        let g = NavGraph::from_parts(vec![Vec3::ZERO], vec![Vec::new()]);
        let (from, spot) = (Vec3::new(96.0, 0.0, 0.0), Vec3::new(96.0, 48.0, 0.0));
        let paths = BTreeMap::new();
        let mut rests = BTreeMap::from([(0, Rest::default())]);
        rests.get_mut(&0).unwrap().step(from + Vec3::Y * 12.0);
        let at = |o: Vec3| Body {
            origin: o,
            velocity: Vec3::ZERO,
            playing: true,
            on_ground: true,
            on_ladder: false,
            yaw: 0.0,
        };
        let k = Giving {
            spot,
            mate: 1,
            from,
            left: GIVE_WAY_TICKS,
        };
        let step_among = |mate: Vec3, k: &Giving, rests: &BTreeMap<usize, Rest>| {
            let body = |s: usize| [Some(at(from + Vec3::Y * 12.0)), Some(at(mate))][s];
            let giving = BTreeMap::from([(0, *k)]);
            give_way_among(&body, Some(&g), &paths, rests, &giving, 0, &[TEAM_AXIS; 2])
        };
        let step = |mate: Vec3, k: &Giving| step_among(mate, k, &rests);
        let pinned = Vec3::new(66.0, 0.0, 0.0);
        let next = step(pinned, &k).expect("held off its rest");
        assert_eq!((next.spot, next.left), (spot, GIVE_WAY_TICKS - 1));
        assert_eq!(step(from + Vec3::Y * GIVE_WAY_REACH, &k), None);
        let last = Giving { left: 0, ..k };
        assert_eq!(step(pinned, &last), None);
        // At rest aside, he held up where he stands: kept for a window
        // after the bot's own, then let go.
        let mut aside = BTreeMap::from([(0, Rest::default()), (1, Rest::default())]);
        for _ in 0..REST_TICKS {
            aside.get_mut(&0).unwrap().step(spot);
            aside.get_mut(&1).unwrap().step(pinned);
        }
        let early = Giving {
            left: GIVE_WAY_TICKS - 2 * REST_TICKS + 1,
            ..k
        };
        assert!(step_among(pinned, &early, &aside).is_some());
        let late = Giving {
            left: GIVE_WAY_TICKS - 2 * REST_TICKS,
            ..k
        };
        assert_eq!(step_among(pinned, &late, &aside), None);
    }

    /// One long row of 90 by 90 nodes, folded up: the straight line guesses
    /// wrong nearly everywhere, so a plan along it expands most of its nodes.
    fn folded_row() -> NavGraph {
        let side = 90u32;
        let nodes = (0..side * side)
            .map(|i| {
                let (x, y) = (i % side, i / side);
                let x = if y % 2 == 0 { x } else { side - 1 - x };
                Vec3::new(x as f32 * 32.0, y as f32 * 32.0, 0.0)
            })
            .collect();
        let edges = (0..side * side)
            .map(|i| {
                (i.checked_sub(1).into_iter())
                    .chain((i + 1 < side * side).then_some(i + 1))
                    .collect()
            })
            .collect();
        NavGraph::from_parts(nodes, edges)
    }

    /// Twenty bots on [`folded_row`] walk each plan three ticks and ask for
    /// the next, `ticks` long, sharing the budget as pass 3 does; `odd` says
    /// where one more stands on a tick and where it wants to go, `None` when
    /// it asks for nothing. The longest any of the twenty waited, and the
    /// longest the odd one did.
    fn waits(ticks: u32, odd: impl Fn(&NavGraph, u32) -> Option<(Vec3, Vec3)>) -> (u32, u32) {
        let g = folded_row();
        let n = 20;
        let ends = [0, 8099, 200, 7900, 400, 7700].map(|i| g.nodes[i]);
        let mut paths: BTreeMap<usize, Follower> =
            (0..=n).map(|s| (s, Follower::default())).collect();
        let (mut walked, mut most) = (vec![0; n + 1], vec![0; n + 1]);
        let mut short = false;
        for tick in 0..ticks {
            let mut turns: Vec<(usize, ())> = (0..=n).map(|s| (s, ())).collect();
            if short {
                plan_turns(&mut turns, &paths);
            }
            let mut budget = PLAN_BUDGET;
            for (s, ()) in turns {
                let f = paths.get_mut(&s).unwrap();
                let (at, to) = match odd(&g, tick) {
                    _ if s < n => {
                        let k = walked[s] / 4;
                        (ends[k % 6], ends[(k + 1) % 6])
                    }
                    Some(way) => way,
                    None => {
                        *f = Follower::default();
                        continue;
                    }
                };
                let w = f.waypoint(
                    &g,
                    None,
                    Goal::To(to.into()),
                    at.into(),
                    Footing::STANDING,
                    &mut budget,
                    &mut || 0,
                );
                walked[s] += usize::from(w.is_some());
                most[s] = most[s].max(f.asked());
            }
            short = budget == 0;
        }
        (*most[..n].iter().max().unwrap(), most[n])
    }

    /// Every long plan ends in its turn, and a short one asked for now and
    /// then is found within three ticks. In slot order the first bots took
    /// all of the budget for good.
    #[test]
    fn every_slot_gets_its_share_of_the_plan_budget() {
        let short = |g: &NavGraph, tick| {
            (tick > 20 && tick % 20 < 3)
                .then(|| (g.nodes[0], g.nodes[0] + Vec3::new(96.0, 0.0, 0.0)))
        };
        let (long, short) = waits(400, short);
        assert!(long <= 120 && short <= 2, "{long} and {short} ticks");
    }

    /// A bot does not keep the place of the longest wait for good: one off
    /// the graph, one whose goal moves off before its plan is found, and one
    /// that asks for the next plan as soon as it has one. It held the place,
    /// and a search under way waited 1992 of 2000 ticks behind the newer
    /// ones.
    #[test]
    fn a_bot_that_asks_on_and_on_starves_no_other() {
        let flips = |g: &NavGraph, tick: u32, every: u32, to: [usize; 2]| {
            let to = to[(tick / every) as usize % 2];
            Some((g.nodes[0], g.nodes[to]))
        };
        let far = [8099, 4050];
        let off = Vec3::splat(-9000.0);
        let none = waits(2000, |_, _| None).0;
        let odd = [
            (
                "off the graph",
                waits(2000, |g, _| Some((off, g.nodes[0]))).0,
            ),
            ("moves each tick", waits(2000, |g, t| flips(g, t, 1, far)).0),
            (
                "moves each third",
                waits(2000, |g, t| flips(g, t, 3, far)).0,
            ),
            (
                "found each tick",
                waits(2000, |g, t| flips(g, t, 1, [10, 20])).0,
            ),
        ];
        assert!(
            none <= 100 && odd.iter().all(|o| o.1 <= none + 30),
            "{none} ticks without, {odd:?}"
        );
    }

    /// `mates_in_way` reads a bot's still and held up off its window, not
    /// its velocity: pressed into a teammate a body reads 51 and 6 units/s
    /// by turns where it stands, and the count to the block started over. Here both read past the speeds while
    /// standing; a player no bot drives is read off his velocity.
    #[test]
    fn mates_in_way_reads_the_bots_windows() {
        let nodes: Vec<Vec3> = (0..4)
            .map(|i| Vec3::new(64.0 * i as f32, 0.0, 0.0))
            .collect();
        let g = NavGraph::from_parts(nodes, vec![vec![1], vec![0, 2], vec![1, 3], vec![2]]);
        let foot = Footing {
            still: false,
            on_ground: true,
            on_ladder: false,
            velocity: Vec3::ZERO,
        };
        let (here, there) = (Vec3::new(10.0, 0.0, 0.0), Vec3::new(40.0, 0.0, 0.0));
        let mut f = Follower::default();
        for _ in 0..4 {
            let mut budget = PLAN_BUDGET;
            f.waypoint(
                &g,
                None,
                Goal::To([192.0, 0.0, 0.0]),
                here.into(),
                foot,
                &mut budget,
                &mut || 0,
            );
        }
        let me = Body {
            origin: here,
            velocity: Vec3::new(61.0, 0.0, 0.0),
            playing: true,
            on_ground: true,
            on_ladder: false,
            yaw: 0.0,
        };
        let mate = [(1, there, Vec3::new(51.0, 0.0, 0.0))];
        let mut rested = BTreeMap::from([(0, Rest::default()), (1, Rest::default())]);
        for _ in 0..REST_TICKS {
            rested.get_mut(&0).unwrap().step(here);
            rested.get_mut(&1).unwrap().step(there);
        }
        let teams = [TEAM_ALLIES; 2];
        let run = |f: &mut Follower, rests: &BTreeMap<usize, Rest>| {
            f.mate_ticks = 0;
            f.mate_block = (0, Arc::default());
            (0..MATE_TICKS)
                .map(|_| {
                    mates_in_way(
                        f,
                        &g,
                        0,
                        Some(&me),
                        false,
                        false,
                        false,
                        false,
                        &teams,
                        &mate,
                        rests,
                    )
                })
                .last()
                .unwrap()
        };
        assert_eq!(&*run(&mut f, &rested), &[1]);
        assert!(run(&mut f, &BTreeMap::new()).is_empty());
    }

    /// A body rests once it has stood within `REST_REACH` of one spot for
    /// `REST_TICKS`, whatever its velocity: pressed into mp_cassino's
    /// corner by the roof dent it read 51 and 6 units/s by turns, and its
    /// give way swapped each tick. A walk
    /// starts the window over. Held up is the same over `HELD_REACH`
    ///.
    #[test]
    fn a_body_rests_by_where_it_stands_over_the_window() {
        let mut r = Rest::default();
        let at = Vec3::new(4907.0, -1404.0, 280.0);
        for t in 1..REST_TICKS {
            r.step(at + Vec3::X * ((t + 1) % 2) as f32);
            assert!(!r.still(), "tick {t}");
        }
        r.step(at);
        assert!(r.still());
        r.step(at + Vec3::X * (REST_REACH + 1.0));
        assert!(!r.still());
        // A walk at the graph's pace is never at rest nor held up; one
        // under `HELD_UP_SPEED` is held up once its window fills.
        let mut r = Rest::default();
        for t in 0..4 * REST_TICKS {
            r.step(at + Vec3::X * 9.5 * t as f32);
            assert!(!r.still() && !r.held(), "tick {t}");
        }
        let mut r = Rest::default();
        for t in 0..REST_TICKS {
            assert!(!r.held(), "tick {t}");
            r.step(at + Vec3::X * 2.5 * t as f32);
        }
        assert!(r.held() && !r.still());
    }

    /// Six `re` attackers with `Bot::squad` on get S&D's parts, two
    /// flankers and a rear guard, and the one carrying stays in the main
    /// group; defenders get none.
    #[test]
    fn re_attackers_get_the_attack_parts_but_the_carrier() {
        use crate::bots::ObjRole;
        use crate::bots::team::Squad;
        use crate::bots::tests::re_view;
        let bots: BTreeMap<usize, Bot> = (0..8).map(|s| (s, Bot::new("b", true, 1))).collect();
        let mut teams = vec![TEAM_ALLIES; 6];
        teams.extend([TEAM_AXIS; 2]);
        let mut views: Vec<(usize, BotView)> = (0..8)
            .map(|s| {
                let role = if s < 6 {
                    ObjRole::Attack
                } else {
                    ObjRole::Defend
                };
                (s, re_view(role))
            })
            .collect();
        deal_squads(&bots, &mut views, &teams, 1);
        let parts = |views: &[(usize, BotView)], p: Squad| {
            views
                .iter()
                .filter(|(_, v)| v.squad == p)
                .map(|(s, _)| *s)
                .collect::<Vec<_>>()
        };
        let flank = parts(&views, Squad::Flank);
        assert_eq!(flank.len(), 2, "{flank:?}");
        assert_eq!(parts(&views, Squad::Rear).len(), 1);
        assert!(flank.iter().all(|&s| s < 6));
        let carrier = flank[0];
        views[carrier].1.re.as_mut().unwrap().objectives[0].mine = true;
        deal_squads(&bots, &mut views, &teams, 1);
        assert_eq!(views[carrier].1.squad, Squad::Main);
        assert_eq!(parts(&views, Squad::Flank), [flank[1]]);
    }

    /// A bot gone takes every entry by its slot with it, its cover, hunt
    /// and post too (QUAL-019).
    #[test]
    fn forget_drops_every_entry_of_the_slot() {
        let mut d = BotDriver::default();
        d.bots.insert(3, Bot::new("axis", true, 1));
        d.covers.insert(3, (0, None));
        d.hunts.insert(3, ([0.0; 3], None));
        d.posts.exposure.insert(3, [0.5; 2]);
        d.posts.exposure.insert(4, [0.5; 2]);
        d.forget(3);
        assert!(d.bots.is_empty() && d.covers.is_empty() && d.hunts.is_empty());
        assert_eq!(d.posts.exposure.keys().collect::<Vec<_>>(), [&4]);
    }

    /// A level on a new map keeps the brains and the match's counts and
    /// drops the rest, the posts' record of who was alive included; on
    /// the same map it keeps the graph and its generation (QUAL-019).
    #[test]
    fn a_new_level_keeps_the_match_and_on_the_same_map_the_graph() {
        let g = Arc::new(NavGraph::from_parts(vec![Vec3::ZERO], vec![Vec::new()]));
        let fill = || {
            let mut d = BotDriver::default();
            d.bots.insert(3, Bot::new("axis", true, 1));
            d.nav = Some(g.clone());
            d.edge_stalls = [2, 1];
            d.posts.tally[0].cues = 5;
            d.posts.alive.insert(7, (TEAM_AXIS, [0.0; 3]));
            d.noises.push(Noise {
                at: [0.0; 3],
                source: 1,
                radius: 1.0,
                line: None,
                kind: crate::bots::NoiseKind::Blast,
            });
            d
        };
        let mut d = fill();
        d.new_level(true);
        assert!(d.nav.is_some() && d.graph == 0);
        assert!(d.posts.alive.is_empty() && d.noises.is_empty());
        let mut d = fill();
        d.new_level(false);
        assert!(d.nav.is_none() && d.graph == 1);
        assert!(d.bots.contains_key(&3));
        assert_eq!((d.edge_stalls, d.posts.tally[0].cues), ([2, 1], 5));
        assert!(d.posts.alive.is_empty() && d.noises.is_empty());
    }

    /// A post on `lane` at (`x`, `y`) classed `class`.
    fn post_at(x: f32, y: f32, lane: u8, class: Option<posts::PostClass>) -> posts::Post {
        posts::Post {
            at: Vec3::new(x, y, 0.0),
            score: 1.0,
            crouch: false,
            look: Vec3::ZERO,
            lane,
            class,
        }
    }

    /// Three objectives' guards on an open grid, two to an objective,
    /// slots 0-5, with the cover deal on: `objective` is slot / 2, from
    /// `order`. [`deal_posts_in`] for the tick at `now`; which slots it
    /// posted.
    struct Spread {
        g: Arc<crate::nav::NavGraph>,
        anchors: Vec<posts::Anchor>,
        wants: Vec<Want>,
    }

    impl Spread {
        fn new(order: [usize; 3]) -> Spread {
            let span = 40;
            let cells: Vec<(i32, i32)> = (-span..=span)
                .flat_map(|j| (-span..=span).map(move |i| (i, j)))
                .collect();
            let index = |i: i32, j: i32| ((j + span) * (2 * span + 1) + i + span) as u32;
            let nodes = (cells.iter())
                .map(|&(i, j)| Vec3::new(32.0 * i as f32, 32.0 * j as f32, 0.0))
                .collect();
            let edges = (cells.iter())
                .map(|&(i, j)| {
                    [(1, 0), (-1, 0), (0, 1), (0, -1)]
                        .iter()
                        .filter(|(di, dj)| (i + di).abs() <= span && (j + dj).abs() <= span)
                        .map(|(di, dj)| index(i + di, j + dj))
                        .collect()
                })
                .collect();
            let g = Arc::new(crate::nav::NavGraph::from_parts(nodes, edges));
            let ring = |x: f32, y: f32| posts::Anchor::Ring {
                at: [x, y, 0.0],
                inner: 48.0,
                outer: 300.0,
            };
            let anchors = vec![ring(-640.0, 0.0), ring(640.0, 0.0), ring(0.0, 640.0)];
            let wants = (0..6)
                .map(|slot| Want {
                    slot,
                    cover: true,
                    patrol: false,
                    team: if slot % 2 == 0 {
                        TEAM_AXIS
                    } else {
                        TEAM_ALLIES
                    },
                    anchor: anchors[order[slot / 2]],
                    posted: true,
                    lane: false,
                    hold: crate::bots::GuardHold::Near,
                    cues: false,
                    travel: false,
                    hearing: 1.0,
                    eyes: false,
                    plant: false,
                })
                .collect();
            Spread { g, anchors, wants }
        }

        fn deal(&self, kept: &mut posts::Posts, now: i32) -> Vec<usize> {
            let mut views: Vec<(usize, BotView)> = (self.wants.iter())
                .map(|w| {
                    let at = w.anchor.centre();
                    let v = BotView {
                        playing: true,
                        origin: [at[0], at[1] - 200.0, 0.0],
                        ..Default::default()
                    };
                    (w.slot, v)
                })
                .collect();
            let teams: Vec<i32> = self.wants.iter().map(|w| w.team).collect();
            kept.new_tick();
            deal_posts_in(
                kept,
                (1, &self.g),
                &|_, _| true,
                &|_, _| false,
                (now, 1),
                &mut views,
                &self.wants,
                (&teams, Heard::default(), &[], &[]),
            );
            (views.iter())
                .filter(|(_, v)| v.guard_post.is_some())
                .map(|(s, _)| *s)
                .collect()
        }

        /// Whether `kept` holds the cover deal's posts round anchor `i`.
        fn built(&self, kept: &posts::Posts, i: usize) -> bool {
            let key = self.anchors[i].key();
            kept.covers.iter().any(|(k, _)| *k == key)
        }
    }

    /// The first deal builds one objective's lists a tick, the objective
    /// of the lowest slot first; the guards of the others go unposted
    /// until theirs land.
    #[test]
    fn a_first_deal_builds_one_objective_a_tick_in_slot_order() {
        let spread = Spread::new([2, 0, 1]);
        let mut kept = posts::Posts::default();
        assert_eq!(
            spread.deal(&mut kept, 0),
            [0, 1],
            "slots 0 and 1's objective"
        );
        assert!(spread.built(&kept, 2));
        assert!(!spread.built(&kept, 0) && !spread.built(&kept, 1));
        assert_eq!(spread.deal(&mut kept, 50), [0, 1, 2, 3]);
        assert!(spread.built(&kept, 0) && !spread.built(&kept, 1));
        assert_eq!(spread.deal(&mut kept, 100), [0, 1, 2, 3, 4, 5]);
        assert_eq!(spread.deal(&mut kept, 150), [0, 1, 2, 3, 4, 5]);
    }

    /// A round restart mid-spread keeps the lists made and builds the
    /// rest one objective a tick from its first deal, none made twice.
    #[test]
    fn a_restart_mid_spread_builds_the_rest_one_a_tick() {
        let spread = Spread::new([0, 1, 2]);
        let mut kept = posts::Posts::default();
        assert_eq!(spread.deal(&mut kept, 0), [0, 1]);
        let first = (kept.covers.iter())
            .find(|(k, _)| *k == spread.anchors[0].key())
            .map(|(_, c)| c.clone())
            .unwrap();
        let mut fresh = posts::Posts::default();
        fresh.carry_surveys(&mut kept);
        assert_eq!(spread.deal(&mut fresh, 0), [0, 1, 2, 3]);
        assert!(!spread.built(&fresh, 2));
        let kept_first = (fresh.covers.iter())
            .find(|(k, _)| *k == spread.anchors[0].key())
            .map(|(_, c)| c.clone())
            .unwrap();
        assert!(Arc::ptr_eq(&first, &kept_first), "made again");
        assert_eq!(spread.deal(&mut fresh, 50), [0, 1, 2, 3, 4, 5]);
    }

    /// Six far guards on patrol with two lanes: one kept near the
    /// objective, one a lane on the outposts, the next two on the circuit
    /// apart, walking it post to post in bearing order, and the last one
    /// sharing an outpost. With no guard to circle the circuit is never
    /// made. Off patrol nobody circles.
    #[test]
    fn surplus_guards_circuit_and_the_rest_share() {
        use posts::{NO_LANE, PostClass};
        let inner = [
            post_at(100.0, 0.0, NO_LANE, None),
            post_at(-100.0, 0.0, NO_LANE, None),
        ];
        let outer = [
            post_at(800.0, 0.0, 0, None),
            post_at(1000.0, 0.0, 0, None),
            post_at(0.0, 800.0, 1, None),
            post_at(0.0, 1000.0, 1, None),
        ];
        let hd = Some(PostClass::HullDown);
        let circuit = posts::circuit_of(
            &[
                post_at(150.0, 0.0, NO_LANE, hd),
                post_at(0.0, 150.0, NO_LANE, hd),
                post_at(-150.0, 0.0, NO_LANE, hd),
                post_at(0.0, -150.0, NO_LANE, Some(PostClass::Open)),
            ],
            Vec3::ZERO,
        );
        assert_eq!(circuit.len(), 3, "hull down and corners only");
        let anchor = posts::Anchor::Ring {
            at: [0.0; 3],
            inner: 0.0,
            outer: 300.0,
        };
        let key = anchor.key();
        let (okey, ckey) = (posts::outer_key(key), posts::circuit_key(key));
        let guards: Vec<(usize, Vec3)> =
            (1..=6).map(|s| (s, Vec3::new(0.0, -2000.0, 0.0))).collect();
        let views: Vec<(usize, BotView)> = (guards.iter())
            .map(|(s, _)| {
                let v = BotView {
                    playing: true,
                    ..Default::default()
                };
                (*s, v)
            })
            .collect();
        let wants: Vec<Want> = (guards.iter())
            .map(|(s, _)| Want {
                slot: *s,
                cover: false,
                patrol: true,
                team: TEAM_AXIS,
                anchor,
                posted: true,
                lane: false,
                hold: crate::bots::GuardHold::Far,
                cues: false,
                travel: false,
                hearing: 1.0,
                eyes: false,
                plant: false,
            })
            .collect();
        let asked = std::cell::Cell::new(0);
        let deal =
            |kept: &mut posts::Posts, now: i32, at: &[(usize, Vec3)], c: Option<&[posts::Post]>| {
                let make = |_: &mut posts::Posts| {
                    asked.set(asked.get() + 1);
                    Arc::<[posts::Post]>::from(c.unwrap_or_default())
                };
                let tick = Tick {
                    now,
                    round: 1,
                    teams: &[],
                    heard: Heard::default(),
                    died: &[],
                };
                let mut out = Vec::new();
                let (centre, open) = ([0.0; 3], |_: usize, _: Vec3| false);
                deal_far(
                    kept,
                    &tick,
                    &views,
                    &wants,
                    TEAM_AXIS,
                    key,
                    centre,
                    at,
                    (&inner, &outer),
                    c.map(|_| &make as MakeCircuit),
                    &open,
                    None,
                    &mut out,
                );
                out.len()
            };
        let on = |kept: &posts::Posts, k| {
            (kept.held.iter())
                .filter(|(_, h)| h.key == k)
                .map(|(s, _)| *s)
                .collect::<Vec<_>>()
        };
        // Three guards fill the near post and one a lane: none to circle,
        // and the circuit is never asked for (no build, no traces).
        let mut kept = posts::Posts::default();
        assert_eq!(deal(&mut kept, 0, &guards[..3], Some(&circuit)), 3);
        assert_eq!((on(&kept, ckey).len(), asked.get()), (0, 0));
        let mut kept = posts::Posts::default();
        assert_eq!(deal(&mut kept, 0, &guards, Some(&circuit)), 6);
        assert_eq!(asked.get(), 1);
        let circling = on(&kept, ckey);
        assert_eq!(
            (on(&kept, key).len(), on(&kept, okey).len(), circling.len()),
            (1, 3, 2)
        );
        let at = |kept: &posts::Posts, s: usize| kept.held[&s].post.at;
        assert!(
            circling
                .iter()
                .all(|s| circuit.iter().any(|p| p.at == at(&kept, *s)))
        );
        assert_ne!(at(&kept, circling[0]), at(&kept, circling[1]));
        // On its post and past its hold, a circling guard walks on to the
        // next post round, and the same two keep circling.
        let s = circling[0];
        let i = circuit.iter().position(|p| p.at == at(&kept, s)).unwrap();
        let feet: Vec<(usize, Vec3)> = guards.iter().map(|(g, _)| (*g, at(&kept, *g))).collect();
        deal(&mut kept, 50, &feet, Some(&circuit));
        let now = 50 + kept.held[&s].hold;
        deal(&mut kept, now, &feet, Some(&circuit));
        assert_eq!(at(&kept, s), circuit[(i + 1) % circuit.len()].at);
        assert!(kept.held[&s].hop, "walked on from a post reached");
        assert_eq!(on(&kept, ckey), circling);
        // Off patrol the five outside share the outposts.
        let mut kept = posts::Posts::default();
        deal(&mut kept, 0, &guards, None);
        assert_eq!((on(&kept, ckey).len(), on(&kept, okey).len()), (0, 5));
    }

    /// A new round (a new level on the same map) drops every guard's post,
    /// patrol hop and circuit place, and the brain's watch with the
    /// level's rearm; the circuit itself rests on the graph and stays.
    #[test]
    fn a_new_round_drops_patrol_state() {
        let mut d = BotDriver::default();
        d.bots.insert(3, Bot::new("axis", true, 1));
        let ckey = posts::circuit_key(posts::Key::default());
        let circuit = [
            post_at(100.0, 0.0, posts::NO_LANE, None),
            post_at(-100.0, 0.0, posts::NO_LANE, None),
        ];
        let open = |_: usize, _: Vec3| false;
        let feet = [(3, circuit[0].at)];
        posts::deal_circuit(&circuit, ckey, &feet, &mut d.posts.held, 0, 1, &open);
        posts::deal_circuit(&circuit, ckey, &feet, &mut d.posts.held, 10_000, 1, &open);
        assert!(d.posts.held[&3].hop);
        d.posts.covers.push((ckey, Arc::from(circuit.to_vec())));
        d.bots.get_mut(&3).unwrap().watch = Some(super::super::walk::Watch {
            post: circuit[1].at.into(),
            yaw: 0.0,
            ticks: 30,
            glance: true,
        });
        d.new_level(true);
        assert!(d.posts.held.is_empty());
        assert_eq!(d.posts.covers.len(), 1, "the circuit stays");
        // `GameBots::new_level` rearms every brain.
        let bot = d.bots.get_mut(&3).unwrap();
        bot.rearm();
        assert!(bot.watch.is_none());
    }

    /// With the game's `PARTS_MATES_BOX` the way round a still teammate
    /// standing between two nodes 32 apart keeps off both, the nodes a
    /// body's box there would meet his; without it, off the nearest only.
    #[test]
    fn a_still_teammate_blocks_the_nodes_his_box_meets() {
        let nodes: Vec<Vec3> = (0..5)
            .map(|i| Vec3::new(32.0 * i as f32, 0.0, 0.0))
            .collect();
        let edges = (0..5u32)
            .map(|i| {
                [i.wrapping_sub(1), i + 1]
                    .into_iter()
                    .filter(|&n| n < 5)
                    .collect()
            })
            .collect();
        let g = NavGraph::from_parts(nodes, edges);
        let foot = Footing {
            still: false,
            on_ground: true,
            on_ladder: false,
            velocity: Vec3::ZERO,
        };
        let me = Body {
            origin: Vec3::new(4.0, 0.0, 0.0),
            velocity: Vec3::ZERO,
            playing: true,
            on_ground: true,
            on_ladder: false,
            yaw: 0.0,
        };
        let teams = [TEAM_ALLIES, TEAM_ALLIES];
        let mate = [(1, Vec3::new(48.0, 0.0, 0.0), Vec3::ZERO)];
        let block = |boxed: bool| {
            let mut f = Follower::default();
            let mut rand = || 0;
            for _ in 0..4 {
                let mut budget = PLAN_BUDGET;
                f.waypoint(
                    &g,
                    None,
                    Goal::To([128.0, 0.0, 0.0]),
                    [4.0, 0.0, 0.0],
                    foot,
                    &mut budget,
                    &mut rand,
                );
            }
            (0..MATE_TICKS)
                .map(|_| {
                    mates_in_way(
                        &mut f,
                        &g,
                        0,
                        Some(&me),
                        false,
                        false,
                        true,
                        boxed,
                        &teams,
                        &mate,
                        &BTreeMap::new(),
                    )
                    .to_vec()
                })
                .last()
                .unwrap()
        };
        assert_eq!(block(false), [1]);
        assert_eq!(block(true), [1, 2]);
    }

    /// A walk made ahead on a full plan budget is taken on less wherever the
    /// walk here ends as it did, and the budget ends spent, not wrapped: a
    /// run from a frag, whose search opens every node in the frag's reach,
    /// more than a search's slice here; a plan done in its first slice; one
    /// that is not. A bot with its path does not read the budget.
    #[test]
    fn a_walk_made_ahead_stands_on_what_it_used() {
        // A row of nodes 0.3 apart, the frag and the bot well inside it.
        let nodes: Vec<Vec3> = (0..6000)
            .map(|i| Vec3::new(0.3 * i as f32, 0.0, 0.0))
            .collect();
        let edges = (0..6000u32)
            .map(|i| [i.wrapping_sub(1), i + 1])
            .map(|e| e.into_iter().filter(|&n| n < 6000).collect())
            .collect();
        let g = NavGraph::from_parts(nodes, edges);
        let foot = Footing {
            still: false,
            on_ground: true,
            on_ladder: false,
            velocity: Vec3::ZERO,
        };
        let walk = |f: &mut Follower, goal, budget: &mut u32| {
            let way = f.waypoint(&g, None, goal, [601.0, 0.0, 0.0], foot, budget, &mut || 0);
            (way, f.searching(), f.asked())
        };
        for (goal, slices, at_once) in [
            (Goal::Clear([600.0, 0.0, 0.0]), 1.., true),
            (Goal::To([900.0, 0.0, 0.0]), 0.., true),
            (Goal::To([1700.0, 0.0, 0.0]), 1.., false),
        ] {
            let mut full = PLAN_BUDGET;
            let mut f = Follower::default();
            let way = walk(&mut f, goal, &mut full);
            let used = PLAN_BUDGET - full;
            assert_eq!(way.0.is_some(), at_once, "{goal:?}");
            assert!(slices.contains(&(used / crate::nav::PLAN_SLICE)), "{used}");
            for left in [0, 1, used - 1, used, used + 1, PLAN_BUDGET] {
                let (mut ahead, mut here) = (left, left);
                let same = walk(&mut Follower::default(), goal, &mut here) == way;
                let taken = charge(&mut ahead, PLAN_BUDGET, used);
                assert_eq!(taken, used <= left, "{goal:?}: {left} left of {used}");
                assert!(same || !taken, "{goal:?}: {left} left of {used}");
                assert_eq!(ahead, if taken { here } else { left });
            }
            assert!(f.read_budget);
            f.read_budget = false;
            if at_once {
                let on = walk(&mut f.clone(), goal, &mut 0);
                assert_eq!(walk(&mut f, goal, &mut full), on);
                assert!(!f.read_budget && on.0.is_some(), "{goal:?}");
            }
        }
        // Off the graph a plan costs nothing, but one with nothing left
        // still waits its turn.
        assert!(!charge(&mut 0, PLAN_BUDGET, 0) && charge(&mut 1, PLAN_BUDGET, 0));
        // A walk cut short by what it had stands on that alone.
        assert!(charge(&mut 0, 0, 0) && !charge(&mut 1, 0, 0));
        assert!(charge(&mut 700, 700, 700) && !charge(&mut 701, 700, 700));
    }

    /// A bot held up by a still teammate between it and its next node
    /// plans round him after [`MATE_TICKS`]; one fighting, one with the
    /// teammate behind it, or one beside an enemy does not.
    #[test]
    fn a_still_teammate_in_the_way_is_planned_round() {
        let nodes: Vec<Vec3> = (0..4)
            .map(|i| Vec3::new(64.0 * i as f32, 0.0, 0.0))
            .collect();
        let edges = vec![vec![1], vec![0, 2], vec![1, 3], vec![2]];
        let g = NavGraph::from_parts(nodes, edges);
        let mut f = Follower::default();
        let foot = Footing {
            still: false,
            on_ground: true,
            on_ladder: false,
            velocity: Vec3::ZERO,
        };
        let mut rand = || 0;
        for _ in 0..4 {
            let mut budget = PLAN_BUDGET;
            f.waypoint(
                &g,
                None,
                Goal::To([192.0, 0.0, 0.0]),
                [10.0, 0.0, 0.0],
                foot,
                &mut budget,
                &mut rand,
            );
        }
        assert!(f.current().0.is_some(), "the bot has a path");
        let me = Body {
            origin: Vec3::new(10.0, 0.0, 0.0),
            velocity: Vec3::ZERO,
            playing: true,
            on_ground: true,
            on_ladder: false,
            yaw: 0.0,
        };
        let teams = [TEAM_ALLIES, TEAM_ALLIES, TEAM_AXIS];
        let ahead = [(1, Vec3::new(40.0, 0.0, 0.0), Vec3::ZERO)];
        let behind = [(1, Vec3::new(-20.0, 0.0, 0.0), Vec3::ZERO)];
        let enemy = [(2, Vec3::new(40.0, 0.0, 0.0), Vec3::ZERO)];
        let run = |f: &mut Follower, fighting: bool, standing: &[(usize, Vec3, Vec3)]| {
            f.mate_ticks = 0;
            f.mate_block = (0, Arc::default());
            (0..MATE_TICKS)
                .map(|_| {
                    mates_in_way(
                        f,
                        &g,
                        0,
                        Some(&me),
                        fighting,
                        false,
                        false,
                        false,
                        &teams,
                        standing,
                        &BTreeMap::new(),
                    )
                })
                .last()
                .unwrap()
        };
        assert_eq!(&*run(&mut f, false, &ahead), &[1]);
        assert!(run(&mut f, true, &ahead).is_empty());
        assert!(run(&mut f, false, &behind).is_empty());
        assert!(run(&mut f, false, &enemy).is_empty());
        // Off the ground (hung on a step's lip by his capsule) only with
        // the game's `PARTS_MATES_ALOFT`.
        let aloft = Body {
            on_ground: false,
            ..me
        };
        let lifted = |f: &mut Follower, on: bool| {
            f.mate_ticks = 0;
            f.mate_block = (0, Arc::default());
            (0..MATE_TICKS)
                .map(|_| {
                    mates_in_way(
                        f,
                        &g,
                        0,
                        Some(&aloft),
                        false,
                        on,
                        false,
                        false,
                        &teams,
                        &ahead,
                        &BTreeMap::new(),
                    )
                })
                .last()
                .unwrap()
        };
        assert!(lifted(&mut f, false).is_empty());
        assert_eq!(&*lifted(&mut f, true), &[1]);
        // On a stair's top 40 over the bot and 30 across: out of reach in
        // three dimensions, in it across with the game's
        // `PARTS_MATES_FLAT`.
        let up = [(1, Vec3::new(40.0, 0.0, 40.0), Vec3::ZERO)];
        let stair = |f: &mut Follower, flat: bool| {
            f.mate_ticks = 0;
            f.mate_block = (0, Arc::default());
            (0..MATE_TICKS)
                .map(|_| {
                    mates_in_way(
                        f,
                        &g,
                        0,
                        Some(&me),
                        false,
                        false,
                        flat,
                        false,
                        &teams,
                        &up,
                        &BTreeMap::new(),
                    )
                })
                .last()
                .unwrap()
        };
        assert!(stair(&mut f, false).is_empty());
        assert_eq!(&*stair(&mut f, true), &[1]);
        // One tick short of the wait plans as before; once round, the
        // way round holds for its ticks after the teammate has gone.
        f.mate_ticks = 0;
        f.mate_block = (0, Arc::default());
        for _ in 1..MATE_TICKS {
            assert!(
                mates_in_way(
                    &mut f,
                    &g,
                    0,
                    Some(&me),
                    false,
                    false,
                    false,
                    false,
                    &teams,
                    &ahead,
                    &BTreeMap::new()
                )
                .is_empty()
            );
        }
        assert_eq!(
            &*mates_in_way(
                &mut f,
                &g,
                0,
                Some(&me),
                false,
                false,
                false,
                false,
                &teams,
                &ahead,
                &BTreeMap::new()
            ),
            &[1]
        );
        for _ in 1..MATE_HOLD_TICKS {
            assert_eq!(
                &*mates_in_way(
                    &mut f,
                    &g,
                    0,
                    Some(&me),
                    false,
                    false,
                    false,
                    false,
                    &teams,
                    &[],
                    &BTreeMap::new()
                ),
                &[1]
            );
        }
        assert!(
            mates_in_way(
                &mut f,
                &g,
                0,
                Some(&me),
                false,
                false,
                false,
                false,
                &teams,
                &[],
                &BTreeMap::new()
            )
            .is_empty()
        );
    }

    /// An enemy's shot from `eye` to `end` (`near_miss`'s line).
    fn shot(source: usize, eye: [f32; 3], end: [f32; 3]) -> Noise {
        Noise {
            at: eye,
            source,
            radius: crate::bots::HEAR_GUNFIRE,
            line: Some((eye, end)),
            kind: crate::bots::NoiseKind::Gunfire,
        }
    }

    /// Bot 0 (axis) at 500 down +x, beside the line of shots from the
    /// origin: one within 64 of the chest is a near miss, the nearest of
    /// several, and the answer is its shooter's eye. In `dm` everyone's
    /// shot counts.
    #[test]
    fn a_shot_passing_close_is_a_near_miss() {
        let teams = [TEAM_AXIS, TEAM_ALLIES, TEAM_ALLIES];
        let chest = Vec3::new(500.0, 40.0, 40.0);
        let (a, b) = ([0.0, 0.0, 40.0], [0.0, 60.0, 40.0]);
        let close = [shot(1, a, [1500.0, 0.0, 40.0])];
        assert_eq!(near_miss(&close, 0, &teams, chest), Some(a));
        let wide = [shot(1, a, [1500.0, -100.0, 40.0])];
        assert_eq!(near_miss(&wide, 0, &teams, chest), None, "100 off");
        let two = [close[0], shot(2, b, [1500.0, 60.0, 40.0])];
        assert_eq!(near_miss(&two, 0, &teams, chest), Some(b), "the nearer");
        let dm = [crate::game::script::TEAM_NONE; 2];
        assert_eq!(near_miss(&close, 0, &dm, chest), Some(a));
    }

    #[test]
    fn a_teammates_shot_is_not() {
        let teams = [TEAM_AXIS, TEAM_AXIS];
        let n = [shot(1, [0.0, 0.0, 40.0], [1500.0, 0.0, 40.0])];
        assert_eq!(near_miss(&n, 0, &teams, Vec3::new(500.0, 20.0, 40.0)), None);
    }

    #[test]
    fn the_bots_own_shot_is_not() {
        let teams = [TEAM_AXIS];
        let n = [shot(0, [0.0, 0.0, 40.0], [1500.0, 0.0, 40.0])];
        assert_eq!(near_miss(&n, 0, &teams, Vec3::new(500.0, 20.0, 40.0)), None);
    }

    /// The round stopped in a wall 300 out, short of the bot at 500.
    #[test]
    fn a_shot_stopped_short_is_not() {
        let teams = [TEAM_AXIS, TEAM_ALLIES];
        let n = [shot(1, [0.0, 0.0, 40.0], [300.0, 0.0, 40.0])];
        assert_eq!(near_miss(&n, 0, &teams, Vec3::new(500.0, 20.0, 40.0)), None);
    }

    /// CoD2's and CoD4's shot (`gunfire`), fired down +x past bot 0's
    /// chest at 500, is cut where the world stops it: behind a wall at 300
    /// the bot takes no near miss, in the open it does, from 3000 out too.
    /// A line no chest lies near is never traced.
    #[test]
    fn a_shot_a_wall_stops_is_no_near_miss() {
        let teams = [TEAM_AXIS, TEAM_ALLIES];
        let chest = Vec3::new(500.0, 20.0, 40.0);
        let traced = std::cell::Cell::new(0);
        let fire = |from: f32, wall: Option<f32>, at: Vec3| {
            let stop = |a: Vec3, b: Vec3| {
                traced.set(traced.get() + 1);
                wall.map_or(1.0, |x| (x - a.x) / (b.x - a.x))
            };
            [crate::bots::gunfire(
                1,
                [from, 0.0, 0.0],
                40.0,
                [0.0; 3],
                [at],
                stop,
            )]
        };
        let eye = [0.0, 0.0, 40.0];
        assert_eq!(
            near_miss(&fire(0.0, None, chest), 0, &teams, chest),
            Some(eye)
        );
        let walled = fire(0.0, Some(300.0), chest);
        assert_eq!(walled[0].line.unwrap().1[0], 300.0, "cut at the wall");
        assert_eq!(
            near_miss(&walled, 0, &teams, chest),
            None,
            "the wall took it"
        );
        let far = fire(-3000.0, None, chest);
        assert_eq!(
            near_miss(&far, 0, &teams, chest),
            Some([-3000.0, 0.0, 40.0])
        );
        assert_eq!(traced.get(), 3);
        let wide = fire(0.0, Some(300.0), Vec3::new(500.0, 400.0, 40.0));
        assert_eq!(traced.get(), 3, "nobody near: untraced");
        assert_eq!(wide[0].line.unwrap().1[0], 8192.0);
    }

    /// Fired down -x, away from the bot standing 20 behind the shooter.
    #[test]
    fn a_shot_fired_away_is_not() {
        let teams = [TEAM_AXIS, TEAM_ALLIES];
        let n = [shot(1, [0.0, 0.0, 40.0], [-1500.0, 0.0, 40.0])];
        assert_eq!(near_miss(&n, 0, &teams, Vec3::new(20.0, 0.0, 40.0)), None);
    }

    /// A standing bot with the duck on, missed close by a shooter off +y,
    /// crouches for 0.5 to 1.2 s and its watch takes his bearing; the outpost
    /// it holds is burnt as a seen guard's is. Unmissed, the outpost is
    /// kept.
    #[test]
    fn a_near_miss_ducks_turns_and_burns_the_post() {
        use crate::bots::posts;
        use vcod_common::net::msg::WBUTTON_CROUCH;
        let mut bot = Bot::new("axis", true, 1);
        bot.duck = true;
        let mut v = crate::bots::tests::view();
        v.near_miss = Some([0.0, 800.0, 124.0]);
        let first = bot.think(&v);
        assert!(first.wbuttons & WBUTTON_CROUCH != 0 && first.up < 0);
        let watch = bot.duck_watch().unwrap();
        assert!((watch - 90.0).abs() < 0.01, "{watch}");
        v.near_miss = None;
        let held = 1
            + (0..30)
                .take_while(|_| bot.think(&v).wbuttons & WBUTTON_CROUCH != 0)
                .count();
        assert!((10..=24).contains(&held), "{held} ticks");

        let at = |x: f32| posts::Post {
            at: Vec3::new(x, 0.0, 0.0),
            score: 1.0,
            crouch: false,
            look: Vec3::new(x + 400.0, 0.0, 0.0),
            lane: 0,
            class: None,
        };
        let outer = posts::Outer {
            posts: vec![at(1000.0), at(2000.0), at(3000.0)],
        };
        let key = posts::Key::default();
        let burnt = |near_miss: Option<[f32; 3]>| {
            let mut kept = posts::Posts::default();
            kept.held.insert(
                3,
                posts::Held {
                    key: posts::outer_key(key),
                    post: outer.posts[0],
                    since: 0,
                    reached: Some(0),
                    hold: posts::OUTER.hold_ms,
                    turn: 0,
                    spread: 0.0,
                    burnt: None,
                    peek: posts::Peek::default(),
                    hop: false,
                    glance: None,
                    waits: false,
                    approach: None,
                },
            );
            let mut v = crate::bots::tests::view();
            v.origin = [1000.0, 0.0, 0.0];
            v.near_miss = near_miss;
            let tick = Tick {
                now: 1000,
                round: 1,
                teams: &[TEAM_AXIS; 4],
                heard: Heard::default(),
                died: &[],
            };
            let mut out = Vec::new();
            deal_far(
                &mut kept,
                &tick,
                &[(3, v)],
                &[],
                TEAM_AXIS,
                key,
                [0.0; 3],
                &[(3, Vec3::new(1000.0, 0.0, 0.0))],
                (&[], &outer.posts),
                None,
                &|_, _| false,
                None,
                &mut out,
            );
            kept.held[&3].burnt.map(|(p, _)| p)
        };
        assert_eq!(burnt(Some([1000.0, 800.0, 124.0])), Some(outer.posts[0].at));
        assert_eq!(burnt(None), None);
    }

    /// A side's far guards of an objective at the origin, for the contact
    /// cue: axis guard 1 at `guard`, allied slot 2 the enemy. `obj` is the
    /// guard's objective view, `centre` the guards' anchor.
    struct Contact {
        guard: [f32; 3],
        centre: [f32; 3],
        hearing: f32,
        obj: fn(&mut BotView),
        steps_heard: Vec<Noise>,
        sounds: Vec<Noise>,
    }

    /// An S&D defender guarding site A, at the origin.
    fn sd_site(v: &mut BotView) {
        let site = crate::bots::SiteView {
            mins: [-100.0, -100.0, 0.0],
            maxs: [100.0, 100.0, 100.0],
            stand: [0.0; 3],
        };
        v.sd = Some(crate::bots::SdView {
            role: crate::bots::ObjRole::Defend,
            sites: vec![site],
            bomb: None,
            bomb_left_ms: None,
            rank: 0,
            lead: false,
            cover: None,
            key: None,
            hot: None,
            retake: None,
        });
    }

    /// A UO `dom` flag at the origin the axis holds, `losing` as given.
    fn dom_flag(v: &mut BotView, losing: bool) {
        v.uo = Some(crate::bots::UoView::Dom(crate::bots::DomView {
            flags: vec![crate::bots::DomFlagView {
                site: crate::bots::SiteView {
                    mins: [-100.0, -100.0, 0.0],
                    maxs: [100.0, 100.0, 100.0],
                    stand: [0.0; 3],
                },
                ours: true,
                contested: false,
                losing,
            }],
            rank: 0,
            koth: false,
        }));
    }

    impl Contact {
        /// The enemy stands on the objective, silent, with the guard 400
        /// out.
        fn new(obj: fn(&mut BotView)) -> Self {
            Contact {
                guard: [0.0, -400.0, 0.0],
                centre: [0.0; 3],
                hearing: 1.0,
                obj,
                steps_heard: Vec::new(),
                sounds: Vec::new(),
            }
        }

        fn cue(&self) -> Option<(posts::Cue, [f32; 3])> {
            let mut v = BotView {
                playing: true,
                origin: self.guard,
                ..Default::default()
            };
            (self.obj)(&mut v);
            let anchor = posts::Anchor::Ring {
                at: self.centre,
                inner: 0.0,
                outer: 300.0,
            };
            let want = Want {
                slot: 1,
                cover: false,
                patrol: false,
                team: TEAM_AXIS,
                anchor,
                posted: true,
                lane: false,
                hold: crate::bots::GuardHold::Far,
                cues: true,
                travel: false,
                hearing: self.hearing,
                eyes: false,
                plant: false,
            };
            let tick = Tick {
                now: 1000,
                round: 1,
                teams: &[0, TEAM_AXIS, TEAM_ALLIES],
                heard: Heard {
                    noises: &[],
                    steps: &self.steps_heard,
                    sounds: &self.sounds,
                },
                died: &[],
            };
            let guards = [(1, Vec3::from(self.guard))];
            cue_at(&tick, &[(1, v)], &[want], TEAM_AXIS, self.centre, &guards)
        }
    }

    /// An enemy crouched on the site (no steps) and not planting, or
    /// standing on a flag the HUD does not show being taken, is not
    /// perceived: no contact, whatever the side's `Bot::steps`.
    #[test]
    fn a_silent_enemy_on_the_objective_raises_no_contact() {
        assert_eq!(Contact::new(sd_site).cue(), None);
        assert_eq!(Contact::new(|v| dom_flag(v, false)).cue(), None);
    }

    /// The plant sound, from the planter on the site, heard by a guard 400
    /// out (the sound carries 500).
    #[test]
    fn a_plant_heard_by_a_guard_raises_contact() {
        let mut c = Contact::new(sd_site);
        c.sounds = vec![crate::bots::objective_sound(2, [20.0, 0.0, 0.0])];
        assert_eq!(c.cue(), Some((posts::Cue::Contact, [20.0, 0.0, 0.0])));
    }

    /// A guard 450 out hears the plant at full hearing; at level 0's
    /// hearing (0.75, 375 units) it does not, nor does one past 500.
    #[test]
    fn a_plant_beyond_hearing_raises_none() {
        let mut c = Contact::new(sd_site);
        c.sounds = vec![crate::bots::objective_sound(2, [0.0; 3])];
        c.guard = [0.0, -450.0, 0.0];
        assert!(c.cue().is_some());
        c.hearing = 0.75;
        assert_eq!(c.cue(), None);
        c.hearing = 1.0;
        c.guard = [0.0, -510.0, 0.0];
        assert_eq!(c.cue(), None);
        // A teammate's plant sound is none either.
        c.guard = [0.0, -400.0, 0.0];
        c.sounds = vec![crate::bots::objective_sound(3, [0.0; 3])];
        assert_eq!(c.cue(), None);
    }

    /// The stock plant's `playsound` once, then a held use over a second:
    /// one plant noise, taken once, from the planter where he stands; an
    /// alias that is not a plant or defuse makes none.
    #[test]
    fn the_plant_sound_is_emitted_once() {
        const SCRIPT: &str = r#"
            main() {
                wait 1;
                players = getentarray("noclass", "classname");
                players[0] playsound("MP_bomb_plant");
                players[0] playsound("Explo_plant_no_tick");
                for (i = 0; i < 20; i++)
                    wait 0.05;
            }
            CodeCallback_PlayerConnect() {}
        "#;
        let mut rt = crate::game::script::ScriptRuntime::for_test_at(
            crate::game::script::CALLBACK_SETUP,
            SCRIPT,
        );
        rt.spawn_client_for_test(3, [100.0, 200.0, 30.0]);
        let mut d = BotDriver::default();
        let mut bot = Bot::new("allies", true, 1);
        bot.steps = true;
        d.bots.insert(5, bot);
        let mut heard = Vec::new();
        for t in (1000..=2200).step_by(50) {
            rt.run_frame(t);
            heard.extend(d.objective_noises(rt.take_objective_noises()));
        }
        assert!(rt.aborts().is_empty(), "{:?}", rt.aborts());
        assert_eq!(heard.len(), 1, "{heard:?}");
        let n = heard[0];
        assert_eq!(
            (n.at, n.source, n.kind),
            ([100.0, 200.0, 30.0], 3, NoiseKind::Objective)
        );
        assert_eq!(n.radius, crate::bots::sight::HEAR_OBJECTIVE);
        // With the step look and the eyes off, the posts'
        // contact cue still hears it, and the steps are still recorded.
        let b = d.bots.get_mut(&5).unwrap();
        (b.steps, b.eyes) = (false, false);
        assert_eq!(d.objective_noises(vec![([0.0; 3], 3)]).len(), 1);
        assert!(d.has_bots());
        // With no bot the sound is drained and dropped.
        d.bots.clear();
        assert!(d.objective_noises(vec![([0.0; 3], 3)]).is_empty());
    }

    /// A human on the other side hears every step: with every enemy bot's
    /// step look off, an attacker's `enemy_hears` comes on with him, and
    /// its quiet move runs. An enemy bot hearing steps turns it on too.
    #[test]
    fn a_human_enemy_turns_the_quiet_move_on() {
        let mut bots = BTreeMap::new();
        let mut deaf = Bot::new("axis", true, 1);
        deaf.steps = false;
        bots.insert(5, deaf);
        let mut attacker = Bot::new("allies", true, 1);
        (
            attacker.quiet,
            attacker.skill.quiet_in,
            attacker.since_fight,
        ) = (true, 1.0, 1000);
        bots.insert(6, attacker);
        let teams = [0, TEAM_AXIS, 0, 0, 0, TEAM_AXIS, TEAM_ALLIES];
        let mut v = crate::bots::tests::sd_view(crate::bots::ObjRole::Attack);
        (v.origin, v.view) = ([-550.0, 0.0, 64.0], [0.0; 3]);
        (v.waypoint, v.speed) = (Some([0.0, 0.0, 64.0]), vcod_common::pmove::SPEED_RUN);
        let mut views = vec![(6, v)];
        let mut on_side = vec![(5, TEAM_AXIS, [0.0; 3]), (6, TEAM_ALLIES, [0.0; 3])];
        let hears = |bots: &BTreeMap<usize, Bot>, on_side: &OnSide, views: &mut Vec<_>| {
            deal_hearing(bots, views, &teams, on_side);
            views[0].1.enemy_hears
        };
        assert!(!hears(&bots, &on_side, &mut views), "bots that hear none");
        let crouch = |bots: &mut BTreeMap<usize, Bot>, v: &BotView| {
            let cmd = bots.get_mut(&6).unwrap().think(v);
            cmd.wbuttons & vcod_common::net::msg::WBUTTON_CROUCH != 0
        };
        assert!(!crouch(&mut bots, &views[0].1));
        on_side.push((1, TEAM_AXIS, [0.0; 3]));
        assert!(hears(&bots, &on_side, &mut views), "a human");
        assert!(crouch(&mut bots, &views[0].1));
        on_side.pop();
        bots.get_mut(&5).unwrap().steps = true;
        assert!(hears(&bots, &on_side, &mut views), "a bot hearing steps");
        // A human on the attacker's own side hears none of its steps.
        bots.get_mut(&5).unwrap().steps = false;
        on_side.push((1, TEAM_ALLIES, [0.0; 3]));
        assert!(!hears(&bots, &on_side, &mut views), "a teammate");
    }

    /// `test_heard_steps` keeps the steps an enemy bot hearing steps has
    /// in range, as `heard_step` reads them, and takes them.
    #[test]
    fn heard_steps_are_an_enemy_listeners_in_range() {
        let mut d = BotDriver::default();
        let mut bot = Bot::new("allies", true, 1);
        bot.steps = true;
        let range = crate::bots::sight::HEAR_STEP * bot.skill.hearing;
        d.bots.insert(5, bot);
        let mut deaf = Bot::new("allies", true, 1);
        deaf.steps = false;
        d.bots.insert(6, deaf);
        let on_side = vec![
            (1, TEAM_AXIS, [0.0; 3]),
            (2, TEAM_ALLIES, [0.0; 3]),
            (5, TEAM_ALLIES, [0.0; 3]),
            (6, TEAM_ALLIES, [5000.0, 0.0, 0.0]),
        ];
        let at = |x: f32| [x, 0.0, 0.0];
        let steps = vec![
            crate::bots::sight::step(at(range - 1.0), 1, false),
            crate::bots::sight::step(at(range + 1.0), 1, false),
            // A teammate's step; one by 6's side 6 cannot hear (steps off).
            crate::bots::sight::step(at(10.0), 2, false),
            crate::bots::sight::step(at(4990.0), 1, false),
        ];
        let srcs = vec![Default::default(); steps.len()];
        d.steps_seen = (steps, on_side, srcs);
        assert_eq!(
            d.test_heard_steps(),
            vec![(1, at(range - 1.0), Default::default())]
        );
        assert!(d.test_heard_steps().is_empty(), "taken");
    }

    /// A plant sound is no goal: not view noise, no team answer, no near
    /// miss, no gunfire cue.
    #[test]
    fn an_objective_noise_is_no_goal() {
        let n = crate::bots::objective_sound(2, [100.0, 0.0, 0.0]);
        assert!(!n.kind.fight() && n.line.is_none());
        assert_eq!(crate::bots::loudest(&[n], 1, [0.0; 3], 3.0), None);
        assert!(!crate::bots::team::answers([0.0; 3], &n, &[]));
        let teams = [0, TEAM_AXIS, TEAM_ALLIES];
        assert_eq!(
            near_miss(&[n], 1, &teams, Vec3::new(100.0, 0.0, 40.0)),
            None
        );
        // Even among the fights' noises the gunfire cue passes it over.
        let fights = [n];
        let tick = Tick {
            now: 1000,
            round: 1,
            teams: &teams,
            heard: Heard {
                noises: &fights,
                ..Heard::default()
            },
            died: &[],
        };
        let want = Want {
            slot: 1,
            cover: false,
            patrol: false,
            team: TEAM_AXIS,
            anchor: posts::Anchor::Ring {
                at: [0.0; 3],
                inner: 0.0,
                outer: 300.0,
            },
            posted: true,
            lane: false,
            hold: crate::bots::GuardHold::Far,
            cues: true,
            travel: false,
            hearing: 1.0,
            eyes: false,
            plant: false,
        };
        let guards = [(1, Vec3::new(0.0, -400.0, 0.0))];
        let mut v = BotView {
            playing: true,
            ..Default::default()
        };
        sd_site(&mut v);
        assert_eq!(
            cue_at(&tick, &[(1, v)], &[want], TEAM_AXIS, [0.0; 3], &guards),
            None
        );
    }

    /// UO's `dom`: a flag the side holds that the HUD shows being taken
    /// (`beingcapped`) is a contact, with nobody heard; one not being
    /// taken is none.
    #[test]
    fn a_lone_capper_on_a_uo_dom_flag_raises_contact() {
        let mut c = Contact::new(|v| dom_flag(v, true));
        c.guard = [0.0, -2000.0, 0.0];
        assert_eq!(c.cue(), Some((posts::Cue::Contact, [0.0; 3])));
        c.obj = |v| dom_flag(v, false);
        assert_eq!(c.cue(), None);
    }

    /// An enemy's step on the site a guard hears is a contact; one past
    /// `CUE_CONTACT` from it, or past the guard's hearing, is none.
    #[test]
    fn an_enemy_running_onto_the_objective_raises_contact() {
        let mut c = Contact::new(sd_site);
        c.guard = [0.0, -50.0, 0.0];
        c.steps_heard = vec![crate::bots::step([0.0, 100.0, 0.0], 2, false)];
        assert_eq!(c.cue(), Some((posts::Cue::Contact, [0.0, 100.0, 0.0])));
        c.steps_heard = vec![crate::bots::step([0.0, 200.0, 0.0], 2, false)];
        assert_eq!(c.cue(), None, "off the site");
        c.steps_heard = vec![crate::bots::step([0.0, 100.0, 0.0], 2, false)];
        c.guard = [0.0, -250.0, 0.0];
        assert_eq!(c.cue(), None, "out of earshot");
    }

    /// An anchor off its flag's stand still reads that flag's take, and a
    /// guard with no objective in view reads nothing. The second trips a
    /// debug assertion.
    #[test]
    fn a_moved_anchor_reads_its_flags_take() {
        let mut c = Contact::new(|v| dom_flag(v, false));
        c.centre = [40.0, 30.0, 0.0];
        c.guard = [0.0, -50.0, 0.0];
        assert_eq!(c.cue(), None);
        c.obj = |v| dom_flag(v, true);
        assert_eq!(c.cue(), Some((posts::Cue::Contact, c.centre)));
        c.obj = |_| {};
        let cue = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| c.cue()));
        if cfg!(debug_assertions) {
            assert!(cue.is_err(), "the debug assertion trips");
        } else {
            assert_eq!(cue.ok(), Some(None));
        }
    }

    /// The guards of a ring round the origin of a 32-unit grid 2560
    /// across, on the axis, `eyes` per slot, holding as `hold`.
    struct Approach {
        g: Arc<crate::nav::NavGraph>,
        wants: Vec<Want>,
        views: Vec<(usize, BotView)>,
        teams: Vec<i32>,
        /// The round's bombzone stands ([`keep_sites`]).
        sites: Vec<[f32; 3]>,
        clear: fn(Vec3, Vec3) -> bool,
    }

    impl Approach {
        fn new(eyes: &[bool], hold: crate::bots::GuardHold) -> Approach {
            let span = 40;
            let cells: Vec<(i32, i32)> = (-span..=span)
                .flat_map(|j| (-span..=span).map(move |i| (i, j)))
                .collect();
            let index = |i: i32, j: i32| ((j + span) * (2 * span + 1) + i + span) as u32;
            let nodes = (cells.iter())
                .map(|&(i, j)| Vec3::new(32.0 * i as f32, 32.0 * j as f32, 0.0))
                .collect();
            let edges = (cells.iter())
                .map(|&(i, j)| {
                    [(1, 0), (-1, 0), (0, 1), (0, -1)]
                        .iter()
                        .filter(|(di, dj)| (i + di).abs() <= span && (j + dj).abs() <= span)
                        .map(|(di, dj)| index(i + di, j + dj))
                        .collect()
                })
                .collect();
            let anchor = posts::Anchor::Ring {
                at: [0.0; 3],
                inner: 48.0,
                outer: 300.0,
            };
            let wants = (eyes.iter().enumerate())
                .map(|(slot, &eyes)| Want {
                    slot,
                    cover: false,
                    patrol: false,
                    team: TEAM_AXIS,
                    anchor,
                    posted: true,
                    lane: false,
                    hold,
                    cues: false,
                    travel: false,
                    hearing: 1.0,
                    eyes,
                    plant: false,
                })
                .collect();
            let views = (0..eyes.len())
                .map(|slot| {
                    let v = BotView {
                        playing: true,
                        origin: [0.0, -200.0, 0.0],
                        enemy_from: Some([3000.0, 0.0, 0.0]),
                        ..Default::default()
                    };
                    (slot, v)
                })
                .collect();
            let mut teams = vec![TEAM_AXIS; eyes.len()];
            teams.push(TEAM_ALLIES);
            Approach {
                g: Arc::new(crate::nav::NavGraph::from_parts(nodes, edges)),
                wants,
                views,
                teams,
                sites: Vec::new(),
                clear: |_, _| true,
            }
        }

        /// [`deal_posts_in`] at `now`, the enemy (the last slot) heard
        /// planting at `plant`.
        fn deal(&mut self, kept: &mut posts::Posts, now: i32, plant: Option<[f32; 3]>) {
            let enemy = self.teams.len() - 1;
            let sounds: Vec<Noise> = (plant.iter())
                .map(|at| crate::bots::objective_sound(enemy, *at))
                .collect();
            kept.new_tick();
            for (_, v) in self.views.iter_mut() {
                v.guard_post = None;
            }
            deal_posts_in(
                kept,
                (1, &self.g),
                &self.clear,
                &|_, _| false,
                (now, 1),
                &mut self.views,
                &self.wants,
                (
                    &self.teams,
                    Heard {
                        sounds: &sounds,
                        ..Heard::default()
                    },
                    &[],
                    &self.sites,
                ),
            );
        }

        fn post(&self, slot: usize) -> crate::bots::GuardPost {
            self.views[slot].1.guard_post.expect("posted")
        }
    }

    /// With `Bot::eyes` on, a guard on a post round the objective watches
    /// the way in nearest the bearing to where the enemy comes from (or
    /// the draw's second, within `posts::APPROACH_TIE_DEG` of it), chosen
    /// once per post taken; with it off it watches the objective.
    #[test]
    fn with_eyes_a_guard_watches_the_way_in_nearest_the_enemy() {
        let mut a = Approach::new(&[true, false], crate::bots::GuardHold::Near);
        let mut kept = posts::Posts::default();
        a.deal(&mut kept, 0, None);
        let (on, off) = (a.post(0), a.post(1));
        assert_eq!((off.approach, off.look), (None, [0.0; 3]), "eyes off");
        let at = Vec3::from(on.at);
        let bearing = |p: Vec3, to: Vec3| {
            let (d, t) = ((p - at).truncate(), (to - at).truncate());
            d.perp_dot(t).atan2(d.dot(t)).abs().to_degrees()
        };
        let from = Vec3::new(3000.0, 0.0, 0.0);
        let ways = &kept.surveyed[&0].ways;
        let best = (ways.iter())
            .map(|w| bearing(*w, from))
            .fold(f32::MAX, f32::min);
        let way = Vec3::from(on.approach.expect("a way in"));
        assert!(ways.contains(&way), "{way}");
        assert!(bearing(way, from) <= best + posts::APPROACH_TIE_DEG);
        assert_eq!(on.look, [0.0; 3], "the post's own look stays");
        // The enemy's side moves: the post keeps the way it chose.
        a.views[0].1.enemy_from = Some([-3000.0, 0.0, 0.0]);
        a.deal(&mut kept, 50, None);
        assert_eq!(a.post(0).approach, on.approach);
    }

    /// A planted bomb, a take the HUD shows and an enemy's plant a guard
    /// hears hand the look back to the objective: the heard plant for
    /// `posts::OBJECTIVE_HEARD_MS`; then the way chosen comes back.
    #[test]
    fn the_objective_takes_the_look_back() {
        let mut a = Approach::new(&[true], crate::bots::GuardHold::Near);
        let mut kept = posts::Posts::default();
        a.deal(&mut kept, 0, None);
        let way = a.post(0).approach;
        assert!(way.is_some());
        sd_site(&mut a.views[0].1);
        a.views[0].1.sd.as_mut().unwrap().bomb = Some(crate::bots::BombView {
            origin: [0.0; 3],
            aim: [0.0, 0.0, 10.0],
        });
        a.deal(&mut kept, 50, None);
        assert_eq!(a.post(0).approach, None, "bomb planted");
        a.views[0].1.sd = None;
        dom_flag(&mut a.views[0].1, true);
        a.deal(&mut kept, 100, None);
        assert_eq!(a.post(0).approach, None, "flag being taken");
        dom_flag(&mut a.views[0].1, false);
        a.deal(&mut kept, 150, None);
        assert_eq!(a.post(0).approach, way);
        a.deal(&mut kept, 200, Some([50.0, 0.0, 0.0]));
        assert_eq!(a.post(0).approach, None, "a plant heard");
        a.deal(&mut kept, 200 + posts::OBJECTIVE_HEARD_MS - 50, None);
        assert_eq!(a.post(0).approach, None, "still heard");
        a.deal(&mut kept, 200 + posts::OBJECTIVE_HEARD_MS, None);
        assert_eq!(a.post(0).approach, way);
        // Out of earshot the plant is not heard.
        a.deal(&mut kept, 10_000, Some([0.0, 1200.0, 0.0]));
        assert_eq!(a.post(0).approach, way);
    }

    /// An outpost keeps watching its lane under `Bot::eyes`; the guard
    /// kept near the objective watches a way in.
    #[test]
    fn with_eyes_outposts_keep_their_lanes() {
        let mut a = Approach::new(&[true; 3], crate::bots::GuardHold::Far);
        let mut kept = posts::Posts::default();
        for now in (0..500).step_by(50) {
            a.deal(&mut kept, now, None);
        }
        let (mut near, mut out) = (0, 0);
        for slot in 0..3 {
            let (p, h) = (a.post(slot), kept.held[&slot]);
            if h.post.lane == posts::NO_LANE {
                assert!(p.approach.is_some(), "slot {slot}");
                near += 1;
            } else {
                assert_eq!(p.approach, None, "slot {slot}");
                assert_eq!(p.look, h.post.look.to_array());
                out += 1;
            }
        }
        assert!(near > 0 && out > 0, "{near} near, {out} out");
    }

    /// The other site, west of the ring's origin; the defenders spawn east
    /// ([`Approach`]'s `enemy_from`).
    const OTHER_SITE: [f32; 3] = [-3000.0, 0.0, 0.0];
    /// The bomb planted at the ring's origin, and its aim point.
    const BOMB: crate::bots::BombView = crate::bots::BombView {
        origin: [0.0; 3],
        aim: [0.0, 0.0, 10.0],
    };

    /// `a`'s guards attack with `PLANT` on as `plant` says: covering a
    /// planter at the origin, or with the bomb down there.
    fn attacking(a: &mut Approach, plant: bool, bomb: bool) {
        for w in a.wants.iter_mut() {
            w.plant = plant;
        }
        for (_, v) in a.views.iter_mut() {
            sd_site(v);
            let sd = v.sd.as_mut().unwrap();
            sd.role = crate::bots::ObjRole::Attack;
            if bomb {
                (sd.sites, sd.bomb) = (Vec::new(), Some(BOMB));
            } else {
                sd.cover = Some([0.0; 3]);
            }
        }
        a.sites = vec![[0.0; 3], OTHER_SITE];
    }

    /// The degrees between the bearings from `at` to `p` and to `to`.
    fn off_bearing(at: Vec3, p: Vec3, to: Vec3) -> f32 {
        let (d, t) = ((p - at).truncate(), (to - at).truncate());
        d.perp_dot(t).atan2(d.dot(t)).abs().to_degrees()
    }

    /// Round a planter, the first guard by slot watches the way in nearest
    /// the defenders' spawn, the second the one nearest the other site,
    /// eyes off. The planter killed ends the cover: the look is the post's.
    #[test]
    fn the_planters_cover_watches_the_retake_sources_in_turn() {
        let mut a = Approach::new(&[false, false], crate::bots::GuardHold::Near);
        attacking(&mut a, true, false);
        let mut kept = posts::Posts::default();
        a.deal(&mut kept, 0, None);
        let ways = kept.surveyed[&0].ways.clone();
        for (slot, from) in [
            (0, Vec3::new(3000.0, 0.0, 0.0)),
            (1, Vec3::from(OTHER_SITE)),
        ] {
            let p = a.post(slot);
            let at = Vec3::from(p.at);
            let way = Vec3::from(p.approach.expect("a way in"));
            let best = (ways.iter())
                .map(|w| off_bearing(at, *w, from))
                .fold(f32::MAX, f32::min);
            assert!(ways.contains(&way), "slot {slot}: {way}");
            assert!(
                off_bearing(at, way, from) <= best + posts::APPROACH_TIE_DEG,
                "slot {slot}"
            );
            assert!(off_bearing(at, way, from) < 90.0, "slot {slot}");
        }
        for (_, v) in a.views.iter_mut() {
            v.sd.as_mut().unwrap().cover = None;
        }
        a.deal(&mut kept, 50, None);
        assert_eq!((a.post(0).approach, a.post(1).approach), (None, None));
    }

    /// The bombzones kept from the last tick one stood carry past the
    /// plant, and a new round forgets them.
    #[test]
    fn the_sites_are_kept_past_the_plant() {
        let mut views = vec![(0, BotView::default())];
        sd_site(&mut views[0].1);
        let mut kept = None;
        assert_eq!(keep_sites(&mut kept, &views, 3), [[0.0; 3]]);
        let sd = views[0].1.sd.as_mut().unwrap();
        (sd.sites, sd.bomb) = (Vec::new(), Some(BOMB));
        assert_eq!(keep_sites(&mut kept, &views, 3), [[0.0; 3]], "bomb down");
        assert!(keep_sites(&mut kept, &views, 4).is_empty(), "next round");
        assert_eq!(
            retake_sources(
                Some([1.0, 0.0, 0.0]),
                &[[0.0; 3], OTHER_SITE],
                [5.0, 0.0, 0.0]
            ),
            [Vec3::X, Vec3::from(OTHER_SITE)]
        );
    }

    /// With the bomb down, the guard kept near by the draw stays round it,
    /// and the next by the draw holds the outpost with a line to it,
    /// watching its aim point and not patrolling; the other holds an
    /// outpost.
    #[test]
    fn a_guard_other_than_the_near_one_holds_the_bomb_line() {
        let mut a = Approach::new(&[false; 3], crate::bots::GuardHold::Far);
        attacking(&mut a, true, true);
        let mut kept = posts::Posts::default();
        for now in (0..500).step_by(50) {
            a.deal(&mut kept, now, None);
        }
        let mut order: Vec<usize> = (0..3).collect();
        order.sort_by_key(|s| (posts::draw(*s, 1, NEAR_SALT), *s));
        let (near, line, out) = (order[0], order[1], order[2]);
        assert_eq!(kept.held[&near].key.hold(), posts::Hold::Inner);
        assert_eq!(kept.held[&out].key.hold(), posts::Hold::Outer);
        let h = kept.held[&line];
        assert_eq!(h.key.hold(), posts::Hold::Line);
        let (p, d) = (a.post(line), h.post.at.distance(BOMB.aim.into()));
        assert!(
            (posts::BOMB_LINE_NEAR..=posts::BOMB_LINE_FAR).contains(&d),
            "{d}"
        );
        assert_eq!(
            (p.look, p.at, p.patrol),
            (BOMB.aim, h.post.at.to_array(), None)
        );
        assert!(
            kept.bomb_line
                .is_some_and(|(_, p)| p.is_some_and(|p| p.at == h.post.at))
        );
        // Its hold over (or its walk, the harness's feet never moving), it
        // is dealt the line post again.
        let end = h
            .reached
            .map_or(h.since + posts::OUTER.walk_ms, |r| r + h.hold);
        a.deal(&mut kept, end, None);
        let again = kept.held[&line];
        assert_eq!(
            (again.key.hold(), again.post.at),
            (posts::Hold::Line, h.post.at)
        );
        assert_eq!((again.turn, again.since), (h.turn + 1, end));
        assert_eq!(a.post(line).look, BOMB.aim);
    }

    /// One or two guards round the bomb deal no line post, though one was
    /// found: two keep the near guard round it and the other on a lane, a
    /// lone one a lane. Three deal it to one.
    #[test]
    fn the_bomb_line_post_needs_three_guards() {
        for n in 1..=3 {
            let mut a = Approach::new(&vec![false; n], crate::bots::GuardHold::Far);
            attacking(&mut a, true, true);
            let mut kept = posts::Posts::default();
            for now in (0..500).step_by(50) {
                a.deal(&mut kept, now, None);
            }
            assert!(
                kept.bomb_line.is_some_and(|(_, p)| p.is_some()),
                "{n} guards"
            );
            let held = |h| (0..n).filter(|s| kept.held[s].key.hold() == h).count();
            let (inner, line, outer) = (posts::Hold::Inner, posts::Hold::Line, posts::Hold::Outer);
            let want = [(0, 0, 1), (1, 0, 1), (1, 1, 1)][n - 1];
            assert_eq!((held(inner), held(line), held(outer)), want, "{n} guards");
        }
    }

    /// A cue round the bomb pulls the outposted back, never the bomb-line
    /// guard: it holds the line post, and the outposted one is pulled.
    #[test]
    fn no_cue_pulls_the_bomb_line_guard_back() {
        let mut a = Approach::new(&[false; 3], crate::bots::GuardHold::Far);
        attacking(&mut a, true, true);
        for w in a.wants.iter_mut() {
            w.cues = true;
        }
        let mut kept = posts::Posts::default();
        for now in (0..500).step_by(50) {
            a.deal(&mut kept, now, None);
        }
        let hold = |kept: &posts::Posts, s: usize| kept.held[&s].key.hold();
        let lined: Vec<usize> = (0..3)
            .filter(|s| hold(&kept, *s) == posts::Hold::Line)
            .collect();
        assert_eq!(lined.len(), 1);
        let line = lined[0];
        a.views[0].1.enemy = Some(seen(3, [0.0, 400.0, 40.0]));
        a.deal(&mut kept, 500, None);
        assert_eq!(kept.tally[0].cues, 1);
        assert!(!kept.collapse.contains_key(&line));
        assert_eq!(hold(&kept, line), posts::Hold::Line);
        assert_eq!(kept.collapse.len(), 1);
    }

    /// No outpost with a line to the bomb: none is dealt, the near guard
    /// keeps its post round it and the others their lanes.
    #[test]
    fn no_bomb_line_post_leaves_the_guards_on_lanes() {
        let mut a = Approach::new(&[false; 3], crate::bots::GuardHold::Far);
        attacking(&mut a, true, true);
        a.clear = |_, b| b != Vec3::from(BOMB.aim);
        let mut kept = posts::Posts::default();
        for now in (0..500).step_by(50) {
            a.deal(&mut kept, now, None);
        }
        assert_eq!(kept.bomb_line.map(|(_, p)| p), Some(None));
        let holds: Vec<posts::Hold> = (0..3).map(|s| kept.held[&s].key.hold()).collect();
        assert!(!holds.contains(&posts::Hold::Line), "{holds:?}");
        assert!(holds.contains(&posts::Hold::Inner) && holds.contains(&posts::Hold::Outer));
        // The bomb gone, the search is forgotten.
        for (_, v) in a.views.iter_mut() {
            v.sd.as_mut().unwrap().bomb = None;
        }
        a.deal(&mut kept, 550, None);
        assert_eq!(kept.bomb_line, None);
    }

    /// The bomb's watch is the attackers': a defender in a retake (its
    /// target the gather point, which has no guard ring) reads none, at
    /// the gather or at the bomb; an attacker's ring stays on the bomb's
    /// origin.
    #[test]
    fn plant_watch_reads_the_attackers_bomb_only() {
        let gather = [-600.0, 0.0, 0.0];
        let mut v = BotView::default();
        sd_site(&mut v);
        let sd = v.sd.as_mut().unwrap();
        (sd.sites, sd.bomb) = (Vec::new(), Some(BOMB));
        sd.retake = Some(crate::bots::RetakeView {
            gather,
            go: false,
            defuser: false,
            frag: None,
        });
        let sites = [[0.0; 3], OTHER_SITE];
        for centre in [gather, BOMB.origin] {
            let (cover, planted) = plant_watch(Some(&v), &sites, centre);
            assert!(cover.is_empty() && planted.is_none(), "{centre:?}");
        }
        let sd = v.sd.as_mut().unwrap();
        (sd.role, sd.retake) = (crate::bots::ObjRole::Attack, None);
        let (_, planted) = plant_watch(Some(&v), &sites, BOMB.origin);
        assert_eq!(planted.map(|(b, _)| b), Some(BOMB));
        assert!(plant_watch(Some(&v), &sites, gather).1.is_none());
    }

    /// With `Bot::plant_watch` off, an attacker's guards round a planter
    /// and round the bomb are dealt as with no S&D state at all.
    #[test]
    fn plant_watch_off_is_todays_deal() {
        for (hold, bomb) in [
            (crate::bots::GuardHold::Near, false),
            (crate::bots::GuardHold::Far, true),
        ] {
            let deal = |sd: bool| {
                let mut a = Approach::new(&[false; 3], hold);
                if sd {
                    attacking(&mut a, false, bomb);
                }
                let mut kept = posts::Posts::default();
                for now in (0..500).step_by(50) {
                    a.deal(&mut kept, now, None);
                }
                let posts: Vec<_> = (0..3).map(|s| a.views[s].1.guard_post).collect();
                let held: Vec<_> = (kept.held.values()).map(|h| (h.key, h.post)).collect();
                (posts, held, kept.bomb_line)
            };
            let (off, bare) = (deal(true), deal(false));
            assert_eq!(off, bare, "{hold:?}");
            assert!(off.0.iter().all(Option::is_some));
        }
    }

    /// The bomb's time left counts down from the tick the driver first sees
    /// it down, on every S&D view that shows it; a new round or a tick with
    /// none starts it over, and it never reads below 0.
    #[test]
    fn bomb_left_counts_down_from_the_first_tick_seen() {
        let mut views: Vec<(usize, BotView)> = (0..2).map(|s| (s, BotView::default())).collect();
        for (_, v) in &mut views {
            sd_site(v);
        }
        let mut down = None;
        let left = |views: &[(usize, BotView)]| -> Vec<Option<i32>> {
            views
                .iter()
                .map(|(_, v)| v.sd.as_ref().unwrap().bomb_left_ms)
                .collect()
        };
        let plant = |views: &mut Vec<(usize, BotView)>, on: bool| {
            for (_, v) in views.iter_mut() {
                let sd = v.sd.as_mut().unwrap();
                sd.bomb = on.then_some(crate::bots::BombView {
                    origin: [0.0; 3],
                    aim: [0.0, 0.0, 10.0],
                });
                sd.bomb_left_ms = None;
            }
        };
        bomb_left(&mut down, Some(60_000), 1_000, 7, &mut views);
        assert_eq!(left(&views), [None, None], "no bomb down");
        plant(&mut views, true);
        bomb_left(&mut down, Some(60_000), 2_000, 7, &mut views);
        assert_eq!(left(&views), [Some(60_000); 2], "first seen");
        bomb_left(&mut down, Some(60_000), 12_050, 7, &mut views);
        assert_eq!(left(&views), [Some(49_950); 2]);
        bomb_left(&mut down, Some(60_000), 70_000, 7, &mut views);
        assert_eq!(left(&views), [Some(0); 2], "past the fuse");
        bomb_left(&mut down, None, 71_000, 7, &mut views);
        assert_eq!(left(&views), [None; 2], "no fuse known");
        bomb_left(&mut down, Some(45_000), 80_000, 8, &mut views);
        assert_eq!(left(&views), [Some(45_000); 2], "a new round");
        plant(&mut views, false);
        bomb_left(&mut down, Some(45_000), 81_000, 8, &mut views);
        assert_eq!(down, None, "no bomb shown");
        plant(&mut views, true);
        bomb_left(&mut down, Some(45_000), 90_000, 8, &mut views);
        assert_eq!(left(&views), [Some(45_000); 2], "planted again");
    }

    /// A "Follow me" scene: the human leader in slot 0 on the allies at
    /// the origin, facing `yaw` 0 and still, the bots `(slot, feet, team)`,
    /// each with `Bot::follow` on, and what the deal keeps.
    struct FollowScene {
        bodies: Vec<Option<Body>>,
        teams: Vec<i32>,
        bots: BTreeMap<usize, Bot>,
        views: Vec<(usize, BotView)>,
        follows: BTreeMap<usize, Follow>,
        yes: Vec<(usize, i32)>,
        round: i32,
    }

    impl FollowScene {
        fn new(mates: &[(usize, [f32; 3], i32)]) -> Self {
            let n = mates.iter().map(|m| m.0 + 1).max().unwrap_or(1).max(8);
            let mut s = FollowScene {
                bodies: vec![None; n],
                teams: vec![crate::game::script::TEAM_NONE; n],
                bots: BTreeMap::new(),
                views: Vec::new(),
                follows: BTreeMap::new(),
                yes: Vec::new(),
                round: 1,
            };
            s.human(0, [0.0; 3], TEAM_ALLIES);
            for &(slot, at, team) in mates {
                let name = if team == TEAM_AXIS { "axis" } else { "allies" };
                let mut b = Bot::new(name, true, slot as u64);
                b.follow = true;
                s.bots.insert(slot, b);
                let mut v = crate::bots::tests::view();
                v.origin = at;
                s.views.push((slot, v));
                s.bodies[slot] = Some(body(at));
                s.teams[slot] = team;
            }
            s
        }

        /// A playing human in `slot` at `at` on `team`.
        fn human(&mut self, slot: usize, at: [f32; 3], team: i32) {
            self.bodies[slot] = Some(body(at));
            self.teams[slot] = team;
        }

        fn view(&mut self, slot: usize) -> &mut BotView {
            &mut self.views.iter_mut().find(|v| v.0 == slot).unwrap().1
        }

        /// One deal at `now` (ms) over `calls`; the views start the tick
        /// with no escort, as the game's builder leaves them.
        fn tick(&mut self, calls: &[(usize, QuickCall, i32)], now: i32) {
            for (_, v) in self.views.iter_mut() {
                v.follow = None;
            }
            let bodies = self.bodies.clone();
            let body = |s: usize| bodies.get(s).copied().flatten();
            follow_in(
                &mut self.follows,
                &mut self.yes,
                &self.bots,
                calls,
                &body,
                &mut self.views,
                &self.teams,
                (now, self.round),
            );
        }

        /// The leader of each escort, by escort slot.
        fn escorts(&self) -> Vec<(usize, usize)> {
            self.follows.iter().map(|(s, f)| (*s, f.leader)).collect()
        }

        fn follow(&self, slot: usize) -> Option<FollowView> {
            self.views
                .iter()
                .find(|v| v.0 == slot)
                .and_then(|v| v.1.follow)
        }
    }

    /// A still body standing at `at`, facing yaw 0.
    fn body(at: [f32; 3]) -> Body {
        Body {
            origin: at.into(),
            velocity: Vec3::ZERO,
            yaw: 0.0,
            playing: true,
            on_ground: true,
            on_ladder: false,
        }
    }

    /// Slot 0's "Follow me" at `t`.
    fn follow_me(t: i32) -> [(usize, QuickCall, i32); 1] {
        [(0, QuickCall::FollowMe, t)]
    }

    /// Four allied bots in a row 200 units apart along +x from 200.
    fn four_mates() -> FollowScene {
        let mates: Vec<_> = (1..=4)
            .map(|s| (s, [200.0 * s as f32, 0.0, 0.0], TEAM_ALLIES))
            .collect();
        FollowScene::new(&mates)
    }

    /// No escort answers a "Follow me" from a bot, a dead player, a
    /// spectator or a player on neither side.
    #[test]
    fn a_bot_dead_or_spectator_call_draws_no_escort() {
        use crate::game::script::{TEAM_NONE, TEAM_SPECTATOR};
        let mut s = four_mates();
        s.tick(&[(1, QuickCall::FollowMe, 0)], 0);
        assert!(s.follows.is_empty(), "a bot's own call");
        s.bodies[0].as_mut().unwrap().playing = false;
        s.tick(&follow_me(0), 0);
        assert!(s.follows.is_empty(), "a dead caller");
        s.bodies[0].as_mut().unwrap().playing = true;
        for team in [TEAM_SPECTATOR, TEAM_NONE] {
            s.teams[0] = team;
            s.tick(&follow_me(0), 0);
            assert!(s.follows.is_empty(), "a caller on team {team}");
        }
        s.bodies[0] = None;
        s.teams[0] = TEAM_ALLIES;
        s.tick(&follow_me(0), 0);
        assert!(s.follows.is_empty(), "a caller with no body");
        // And an "Enemy spotted" is no call to follow.
        s.bodies[0] = Some(body([0.0; 3]));
        s.tick(&[(0, QuickCall::EnemySpotted, 0)], 0);
        assert!(s.follows.is_empty());
        s.tick(&follow_me(0), 0);
        assert_eq!(s.escorts(), [(1, 0), (2, 0)], "the same call from a player");
    }

    /// An axis player's call draws none of the allied bots round him.
    #[test]
    fn an_enemy_call_draws_no_escort() {
        let mut s = four_mates();
        s.teams[0] = TEAM_AXIS;
        s.tick(&follow_me(0), 0);
        assert!(s.follows.is_empty());
        assert!(s.views.iter().all(|v| v.1.follow.is_none()));
    }

    /// Of five allied bots the nearest two within `FOLLOW_NEAR` are dealt,
    /// the lower slot first on a tie; the third and one past the reach are
    /// not. Only the escorts see a `follow`.
    #[test]
    fn the_nearest_free_teammates_escort() {
        let mut s = FollowScene::new(&[
            (1, [900.0, 0.0, 0.0], TEAM_ALLIES),
            (2, [0.0, 1600.0, 0.0], TEAM_ALLIES),
            (3, [0.0, 400.0, 0.0], TEAM_ALLIES),
            (4, [400.0, 0.0, 0.0], TEAM_ALLIES),
            (5, [-1400.0, 0.0, 0.0], TEAM_ALLIES),
        ]);
        s.tick(&follow_me(0), 0);
        assert_eq!(s.escorts(), [(3, 0), (4, 0)]);
        assert_eq!(
            (s.follows[&3].k, s.follows[&4].k),
            (0, 1),
            "the tie by slot"
        );
        for slot in [1, 2, 5] {
            assert_eq!(s.follow(slot), None, "{slot}");
        }
        assert!(s.follow(3).is_some_and(|f| f.leader == 0));
        // Past the reach, none at all.
        let mut s = FollowScene::new(&[(1, [1600.0, 0.0, 0.0], TEAM_ALLIES)]);
        s.tick(&follow_me(0), 0);
        assert!(s.follows.is_empty());
    }

    /// A side of fewer than four living bots sends one escort; a dead bot
    /// does not count, nor go.
    #[test]
    fn a_small_side_sends_one_escort() {
        let mut s = four_mates();
        s.view(1).dead = true;
        s.tick(&follow_me(0), 0);
        assert_eq!(s.escorts(), [(2, 0)]);
    }

    /// A bot held at a plant or defuse, the S&D lead with a bomb down and
    /// a carrier are never taken, nor one escorting another player.
    #[test]
    fn a_planter_a_defuser_and_a_carrier_are_never_taken() {
        use crate::bots::{BombView, KeyBomb, ObjRole};
        let mates: Vec<_> = (1..=6)
            .map(|s| (s, [100.0 * s as f32, 0.0, 0.0], TEAM_ALLIES))
            .collect();
        let mut s = FollowScene::new(&mates);
        s.view(1).linked = true;
        let mut lead = crate::bots::tests::sd_view(ObjRole::Defend);
        (lead.origin, lead.sd.as_mut().unwrap().lead) = ([200.0, 0.0, 0.0], true);
        lead.sd.as_mut().unwrap().bomb = Some(BombView {
            origin: [0.0; 3],
            aim: [0.0; 3],
        });
        *s.view(2) = lead;
        let mut carrier = crate::bots::tests::sd_view(ObjRole::Attack);
        carrier.origin = [300.0, 0.0, 0.0];
        carrier.sd.as_mut().unwrap().key = Some(KeyBomb {
            fetch: None,
            mine: true,
            plant_ticks: 100,
            defuse_ticks: 100,
        });
        *s.view(3) = carrier;
        s.tick(&follow_me(0), 0);
        assert_eq!(s.escorts(), [(4, 0), (5, 0)]);
        // A second player's call takes the one bot left free.
        s.human(7, [0.0, 50.0, 0.0], TEAM_ALLIES);
        s.tick(&[(7, QuickCall::FollowMe, 50)], 50);
        assert_eq!(s.escorts(), [(4, 0), (5, 0), (6, 7)]);
    }

    /// An escort that turns S&D lead with the bomb down, is held by a
    /// plant or defuse, or takes the carried bomb leaves its leader.
    #[test]
    fn the_escort_ends_when_it_becomes_lead_with_a_bomb_down() {
        use crate::bots::{BombView, KeyBomb, ObjRole};
        let cases: [Case<BotView>; 3] = [
            ("lead", |v| {
                let mut sd = crate::bots::tests::sd_view(ObjRole::Defend).sd.unwrap();
                sd.lead = true;
                sd.bomb = Some(BombView {
                    origin: [0.0; 3],
                    aim: [0.0; 3],
                });
                v.sd = Some(sd);
            }),
            ("held", |v| v.linked = true),
            ("carrier", |v| {
                let mut sd = crate::bots::tests::sd_view(ObjRole::Attack).sd.unwrap();
                sd.key = Some(KeyBomb {
                    fetch: None,
                    mine: true,
                    plant_ticks: 100,
                    defuse_ticks: 100,
                });
                v.sd = Some(sd);
            }),
        ];
        for (case, set) in cases {
            let mut s = four_mates();
            s.tick(&follow_me(0), 0);
            assert_eq!(s.escorts(), [(1, 0), (2, 0)]);
            // Defending with no bomb down, the role alone keeps it on.
            s.view(1).sd = crate::bots::tests::sd_view(ObjRole::Defend).sd;
            s.tick(&[], 50);
            assert_eq!(s.escorts(), [(1, 0), (2, 0)], "{case}: before");
            set(s.view(1));
            s.tick(&[], 100);
            assert_eq!(s.escorts(), [(2, 0)], "{case}");
            assert_eq!(s.follow(1), None, "{case}");
        }
    }

    /// The point behind a leader running +x is 150 to 350 units back,
    /// turned 20 degrees to his left for escort 0 and right for escort 1.
    /// Slowed, he keeps that heading; walked 64 units the way he faces, he
    /// heads there.
    #[test]
    fn the_escort_stands_behind_the_leaders_heading() {
        let mut s = four_mates();
        let lead = s.bodies[0].as_mut().unwrap();
        (lead.velocity, lead.yaw) = (Vec3::new(190.0, 0.0, 0.0), 90.0);
        s.tick(&follow_me(0), 0);
        let bearing = |p: [f32; 3]| p[1].atan2(p[0]).to_degrees().rem_euclid(360.0);
        let reach = |p: [f32; 3]| p[0].hypot(p[1]);
        let (a, b) = (s.follow(1).unwrap(), s.follow(2).unwrap());
        assert!(a.moving && b.moving);
        assert!((bearing(a.behind) - 160.0).abs() < 0.01, "{:?}", a.behind);
        assert!((bearing(b.behind) - 200.0).abs() < 0.01, "{:?}", b.behind);
        for f in [a, b] {
            assert!((150.0..=350.0).contains(&reach(f.behind)), "{:?}", f.behind);
        }
        // Slowed and looking elsewhere, he keeps the heading he ran.
        let lead = s.bodies[0].as_mut().unwrap();
        (lead.velocity, lead.yaw) = (Vec3::new(40.0, 0.0, 0.0), 270.0);
        s.tick(&[], 50);
        let a = s.follow(1).unwrap();
        assert!(!a.moving);
        assert!((bearing(a.behind) - 160.0).abs() < 0.01, "{:?}", a.behind);
        // Gone 64 units +y since, facing 30 degrees off it, he heads +y.
        let lead = s.bodies[0].as_mut().unwrap();
        (lead.origin, lead.yaw) = (Vec3::new(0.0, 64.0, 0.0), 120.0);
        s.tick(&[], 100);
        let a = s.follow(1).unwrap();
        let rel = [a.behind[0], a.behind[1] - 64.0, 0.0];
        assert!((bearing(rel) - 250.0).abs() < 0.01, "{:?}", a.behind);
    }

    /// A leader facing +x who strafes 80 units left and back, or backs off
    /// 200 units, keeps his heading: the point stays behind his view.
    /// Turned by every stride, it swung across him on each peek, and a
    /// back-off put his escorts in front of him.
    #[test]
    fn a_strafe_or_a_back_off_keeps_the_heading() {
        let bearing = |p: Vec3| p.y.atan2(p.x).to_degrees().rem_euclid(360.0);
        let walks: [(&str, Vec<f32>, Vec3); 2] = [
            (
                "strafe",
                (1..=10)
                    .chain((0..10).rev())
                    .map(|i| i as f32 * 8.0)
                    .collect(),
                Vec3::Y,
            ),
            (
                "back off",
                (1..=25).map(|i| i as f32 * 8.0).collect(),
                Vec3::NEG_X,
            ),
        ];
        for (case, steps, dir) in walks {
            let mut s = four_mates();
            s.tick(&follow_me(0), 0);
            for (t, d) in steps.iter().enumerate() {
                s.bodies[0].as_mut().unwrap().origin = dir * *d;
                s.tick(&[], 50 * (t as i32 + 1));
                let l = s.bodies[0].unwrap().origin;
                let a = s.follow(1).unwrap();
                let b = bearing(Vec3::from(a.behind) - l);
                assert!((b - 160.0).abs() < 0.01, "{case} at {d}: {b}");
            }
        }
    }

    /// A leader's second "Follow me" after his escort died deals a living
    /// teammate, who says yes: kept, the dead escort took the renewal and
    /// nobody followed.
    #[test]
    fn a_call_replaces_a_dead_escort() {
        let mut s = FollowScene::new(&[
            (1, [200.0, 0.0, 0.0], TEAM_ALLIES),
            (2, [400.0, 0.0, 0.0], TEAM_ALLIES),
        ]);
        s.tick(&follow_me(0), 0);
        assert_eq!(s.escorts(), [(1, 0)]);
        s.yes.clear();
        s.view(1).dead = true;
        s.view(1).playing = false;
        s.tick(&[], 50);
        assert_eq!(s.escorts(), [(1, 0)], "kept while dead");
        s.tick(&follow_me(100), 100);
        assert_eq!(s.escorts(), [(2, 0)]);
        assert_eq!(s.yes.iter().map(|y| y.0).collect::<Vec<_>>(), [2]);
        assert!(s.follow(2).is_some());
    }

    /// One of a pair dies (five on the side, four living): a call deals a
    /// living teammate on the dead one's
    /// shoulder, on the heading the survivor holds, and the survivor keeps
    /// its own escort and clock. Until then the survivor watches as a lone
    /// escort does.
    #[test]
    fn a_call_fills_a_pair_after_one_died() {
        let mates: Vec<_> = (1..=5)
            .map(|s| (s, [200.0 * s as f32, 0.0, 0.0], TEAM_ALLIES))
            .collect();
        let mut s = FollowScene::new(&mates);
        s.tick(&follow_me(0), 0);
        assert_eq!(s.escorts(), [(1, 0), (2, 0)]);
        let k1 = s.follows[&1].k;
        s.view(1).dead = true;
        s.view(1).playing = false;
        let mut watches = Vec::new();
        for t in 1..200 {
            s.tick(&[], t * 50);
            watches.push(s.follow(2).unwrap().watch_yaw);
        }
        watches.dedup();
        assert!(watches.len() > 1, "the survivor redraws: {watches:?}");
        s.tick(&follow_me(10_000), 10_000);
        assert_eq!(s.escorts(), [(2, 0), (3, 0)]);
        assert_eq!(s.follows[&3].k, k1);
        assert_eq!(s.follows[&3].heading, s.follows[&2].heading);
        assert_eq!(s.yes.iter().map(|y| y.0).collect::<Vec<_>>(), [3]);
    }

    /// The heading follows the leader while his escort is dead, so it
    /// respawns behind where he walks now.
    #[test]
    fn a_dead_escort_keeps_the_leaders_heading() {
        let mut s = FollowScene::new(&[(1, [-200.0, 0.0, 0.0], TEAM_ALLIES)]);
        s.tick(&follow_me(0), 0);
        s.view(1).dead = true;
        s.view(1).playing = false;
        s.bodies[0].as_mut().unwrap().yaw = 90.0;
        for t in 1..=10 {
            s.bodies[0].as_mut().unwrap().origin = Vec3::new(0.0, 8.0 * t as f32, 0.0);
            s.tick(&[], 50 * t);
        }
        assert_eq!(s.follows[&1].heading, 90.0);
    }

    /// A leader walks +x and stops, then looks back and forth over his
    /// shoulder. His escort behind him, walked toward its point at a run's
    /// pace and held there as the brain holds it, never turns back on its
    /// own steps. With the point read off his view while he stood, it walked
    /// up past him each time he looked back, and back again.
    #[test]
    fn an_escort_does_not_pace_while_its_leader_looks_about() {
        let mut s = four_mates();
        s.view(1).dead = true;
        s.view(2).origin = [-400.0, 0.0, 0.0];
        s.bodies[0].as_mut().unwrap().velocity = Vec3::new(190.0, 0.0, 0.0);
        let call = follow_me(0);
        let step = 190.0 * crate::server::FRAME_MS as f32 / 1000.0;
        let (mut steps, mut held_at) = (Vec::new(), None);
        for t in 0..200 {
            let lead = s.bodies[0].as_mut().unwrap();
            if t < 40 {
                lead.origin.x += step;
            } else {
                lead.velocity = Vec3::ZERO;
                lead.yaw = if (t / 20) % 2 == 0 { 0.0 } else { 180.0 };
            }
            s.tick(
                if t == 0 { &call[..] } else { &[] },
                t * crate::server::FRAME_MS,
            );
            let f = s.follow(2).expect("the lone escort");
            let v = s.view(2);
            v.follow = Some(f);
            if crate::bots::Bot::escort_holds(v) {
                held_at.get_or_insert(t);
                continue;
            }
            let (at, to) = (Vec3::from(v.origin), Vec3::from(f.behind));
            let d = (to - at).truncate();
            let d = d.clamp_length_max(step).extend(0.0);
            v.origin = (at + d).into();
            steps.push((t, d));
        }
        let held_at = held_at.expect("the escort reached its point");
        assert!(held_at >= 40, "held at {held_at} with the leader running");
        let late: Vec<_> = steps.iter().filter(|(t, _)| *t > held_at).collect();
        assert!(late.is_empty(), "it walked on after it held: {late:?}");
        for w in steps.windows(2) {
            assert!(w[0].1.dot(w[1].1) >= 0.0, "turned back: {w:?}");
        }
    }

    /// The escort's own death does not end it: it falls in again once it
    /// spawns within `FOLLOW_LOST` (`an_enemy_in_sight_outranks_the_escort`
    /// has the fight before).
    #[test]
    fn an_escort_falls_in_again_after_its_death() {
        let mut s = four_mates();
        s.tick(&follow_me(0), 0);
        let behind = s.follow(1).unwrap().behind;
        s.view(1).dead = true;
        s.view(1).playing = false;
        for t in 2..100 {
            s.tick(&[], t * 50);
            assert!(s.follows.contains_key(&1), "tick {t}");
            assert_eq!(s.follow(1), None, "a dead escort walks nowhere");
        }
        s.view(1).dead = false;
        s.view(1).playing = true;
        s.view(1).origin = [1200.0, 0.0, 0.0];
        s.tick(&[], 5000);
        let v = s.views.iter().find(|v| v.0 == 1).unwrap().1.clone();
        assert_eq!(s.follow(1).map(|f| f.behind), Some(behind));
        assert_eq!(s.bots[&1].goal(&v), crate::bots::Goal::To(behind));
        // Spawned past `FOLLOW_LOST`, it leaves him.
        s.view(1).origin = [2100.0, 0.0, 0.0];
        s.tick(&[], 5050);
        assert!(!s.follows.contains_key(&1));
    }

    /// A pair watches 45 degrees either side of straight back from the
    /// leader's view; a lone escort draws its watch within that, again
    /// every 2 to 4 s.
    #[test]
    fn the_escort_watches_opposite_the_leaders_view() {
        let mut s = four_mates();
        s.bodies[0].as_mut().unwrap().yaw = 90.0;
        s.tick(&follow_me(0), 0);
        assert_eq!(s.follow(1).unwrap().watch_yaw, 315.0);
        assert_eq!(s.follow(2).unwrap().watch_yaw, 225.0);
        let mut s = four_mates();
        s.view(1).dead = true;
        s.bodies[0].as_mut().unwrap().yaw = 90.0;
        let mut watches: Vec<(i32, f32)> = Vec::new();
        let call = follow_me(0);
        for t in 0..400 {
            let now = t * crate::server::FRAME_MS;
            s.tick(if t == 0 { &call[..] } else { &[] }, now);
            let w = s.follow(2).expect("the lone escort").watch_yaw;
            assert!((225.0..=315.0).contains(&w), "{w}");
            if watches.last().is_none_or(|l| l.1 != w) {
                watches.push((now, w));
            }
        }
        assert!(watches.len() >= 3, "{watches:?}");
        for p in watches.windows(2) {
            assert!(p[1].0 - p[0].0 >= 2000, "{watches:?}");
        }
    }

    /// The escort ends on the leader's death, team change, leaving or
    /// spectating, on his going past `FOLLOW_LOST`, on a round restart and
    /// when its time runs out.
    #[test]
    fn the_escort_ends_on_death_distance_restart_and_time() {
        use crate::game::script::TEAM_SPECTATOR;
        let cases: [Case<FollowScene>; 6] = [
            ("leader dead", |s| {
                s.bodies[0].as_mut().unwrap().playing = false
            }),
            ("leader on axis", |s| s.teams[0] = TEAM_AXIS),
            ("leader spectating", |s| s.teams[0] = TEAM_SPECTATOR),
            ("leader gone", |s| s.bodies[0] = None),
            ("leader far", |s| {
                s.bodies[0].as_mut().unwrap().origin = Vec3::new(-2000.0, 0.0, 0.0)
            }),
            ("restart", |s| s.round += 1),
        ];
        for (case, set) in cases {
            let mut s = four_mates();
            s.tick(&follow_me(0), 0);
            assert!(s.follows.contains_key(&1), "{case}");
            set(&mut s);
            s.tick(&[], 50);
            assert!(!s.follows.contains_key(&1), "{case}");
            assert_eq!(s.follow(1), None, "{case}");
        }
        // The leader 1999 from escort 1 keeps it.
        let mut s = four_mates();
        s.tick(&follow_me(0), 0);
        s.bodies[0].as_mut().unwrap().origin = Vec3::new(-1799.0, 0.0, 0.0);
        s.tick(&[], 50);
        assert!(s.follows.contains_key(&1));
        // Time: 45 to 90 s.
        let mut s = four_mates();
        s.tick(&follow_me(0), 0);
        let until = s.follows[&1].until;
        assert!((45_000..=90_000).contains(&until), "{until}");
        s.tick(&[], until - 1);
        assert!(s.follows.contains_key(&1));
        s.tick(&[], until);
        assert!(s.follows.is_empty());
    }

    /// A new call from the same leader restarts the clock and keeps the
    /// same escorts, even with a nearer teammate by then.
    #[test]
    fn a_second_call_restarts_the_clock_with_the_same_escorts() {
        let mut s = four_mates();
        s.tick(&follow_me(0), 0);
        let first = s.follows[&1].until;
        s.view(4).origin = [10.0, 0.0, 0.0];
        s.tick(&follow_me(40_000), 40_000);
        assert_eq!(s.escorts(), [(1, 0), (2, 0)]);
        let until = s.follows[&1].until;
        assert_ne!(until, first);
        assert!((85_000..=130_000).contains(&until), "{until}");
        assert_eq!(s.follows[&2].until, until);
        assert_eq!(s.yes.len(), 1, "no second yes");
    }

    /// The first escort dealt, and only it, says "Yes sir": at once past
    /// the gate's quiet, or once its team's quiet ends within 3 s; past 3
    /// s of its own quiet it gives up.
    #[test]
    fn the_first_escort_says_yes_within_3_s() {
        use crate::bots::yell::{COD1, Gate, Yell};
        let mut s = four_mates();
        s.tick(&follow_me(0), 0);
        assert_eq!(s.yes, [(1, FOLLOW_YES_MS)]);
        let playing = [true; 8];
        let (mut gate, mut yes) = (Gate::default(), s.yes.clone());
        assert_eq!(
            yes_due(&mut yes, &mut gate, &COD1, &playing, &s.teams, 0),
            [(1, 1)]
        );
        assert!(yes.is_empty());
        // Its team yelled just now: the yes waits for the team's quiet.
        let (mut gate, mut yes) = (Gate::default(), s.yes.clone());
        let yelled = (0..1000)
            .map(|t| t * 10_000)
            .find(|&t| gate.pass(3, TEAM_ALLIES, Yell::Grenade, &COD1, t).is_some())
            .unwrap();
        yes = yes.iter().map(|&(s, u)| (s, u + yelled)).collect();
        let said = (yelled..yelled + FOLLOW_YES_MS)
            .step_by(crate::server::FRAME_MS as usize)
            .find(|&t| !yes_due(&mut yes, &mut gate, &COD1, &playing, &s.teams, t).is_empty());
        assert!(said.is_some_and(|t| t - yelled < FOLLOW_YES_MS), "{said:?}");
        // Its own yell just now: quiet past 3 s, so none, and given up.
        let (mut gate, mut yes) = (Gate::default(), s.yes.clone());
        let yelled = (0..1000)
            .map(|t| t * 10_000)
            .find(|&t| gate.pass(1, TEAM_ALLIES, Yell::Grenade, &COD1, t).is_some())
            .unwrap();
        yes = yes.iter().map(|&(s, u)| (s, u + yelled)).collect();
        for t in (yelled..=yelled + FOLLOW_YES_MS).step_by(crate::server::FRAME_MS as usize) {
            assert!(yes_due(&mut yes, &mut gate, &COD1, &playing, &s.teams, t).is_empty());
        }
        assert!(yes.is_empty(), "given up");
    }

    /// With `Bot::follow` off a live call deals nothing: the views and so
    /// the brains' cmds are those of a tick with no call.
    #[test]
    fn follow_off_is_todays_brain() {
        let mut s = four_mates();
        for b in s.bots.values_mut() {
            b.follow = false;
        }
        let quiet = s.views.clone();
        s.tick(&follow_me(0), 0);
        assert!(s.follows.is_empty() && s.yes.is_empty());
        assert!(s.views == quiet);
        let mut fresh = Bot::new("allies", true, 1);
        for ((_, v), (_, q)) in s.views.iter().zip(&quiet) {
            let b = s.bots.get_mut(&1).unwrap();
            assert_eq!(b.think(v), fresh.think(q));
        }
    }

    /// A board scene: bots `(slot, feet, team)` that read their side's
    /// board, and the bodies, hits, noises and calls the game shows. The
    /// world's one wall stands at x = 1000.
    struct BoardScene {
        d: BotDriver,
        teams: Vec<i32>,
        views: Vec<(usize, BotView)>,
        bodies: Vec<Option<Body>>,
        hurts: Vec<Option<crate::bots::Hurt>>,
        noises: Vec<Noise>,
        calls: Vec<(usize, QuickCall, i32)>,
        rays: std::cell::Cell<u32>,
        now: i32,
        round: i32,
    }

    impl BoardScene {
        fn new(mates: &[(usize, [f32; 3], i32)]) -> Self {
            let mut s = BoardScene {
                d: BotDriver::default(),
                teams: vec![crate::game::script::TEAM_NONE; 8],
                views: Vec::new(),
                bodies: vec![None; 8],
                hurts: vec![None; 8],
                noises: Vec::new(),
                calls: Vec::new(),
                rays: Default::default(),
                now: 10_000,
                round: 1,
            };
            for &(slot, at, team) in mates {
                let name = if team == TEAM_AXIS { "axis" } else { "allies" };
                let mut b = Bot::new(name, true, slot as u64);
                // Eyes and the board's roam off: only `look` makes a reader
                // by its look, and `roam_scene` a roamer.
                (b.board_probe, b.eyes, b.roam_board) = (true, false, false);
                s.d.bots.insert(slot, b);
                let mut v = crate::bots::tests::view();
                v.origin = at;
                s.views.push((slot, v));
                s.bodies[slot] = Some(body(at));
                s.teams[slot] = team;
            }
            s
        }

        /// A playing human in `slot` at `at` on `team`.
        fn human(&mut self, slot: usize, at: [f32; 3], team: i32) {
            self.bodies[slot] = Some(body(at));
            self.teams[slot] = team;
        }

        fn view(&mut self, slot: usize) -> &mut BotView {
            &mut self.views.iter_mut().find(|v| v.0 == slot).unwrap().1
        }

        /// Every playing client on a side, as the pass reads them.
        fn on_side(&self) -> OnSide {
            (self.bodies.iter().enumerate())
                .filter_map(|(s, b)| {
                    let t = self.teams[s];
                    (b.is_some_and(|b| b.playing) && (t == TEAM_AXIS || t == TEAM_ALLIES))
                        .then(|| (s, t, b.unwrap().origin.into()))
                })
                .collect()
        }

        /// One write at `now`, after which who plays is kept as
        /// `deal_posts_in` keeps it.
        fn tick(&mut self) {
            let on_side = self.on_side();
            let bodies = self.bodies.clone();
            let hurts = self.hurts.clone();
            let body = |s: usize| bodies.get(s).copied().flatten();
            let hurt = |s: usize| hurts.get(s).copied().flatten();
            let rays = &self.rays;
            let ray = |a: Vec3, b: Vec3| {
                rays.set(rays.get() + 1);
                Some(match a.x < 1000.0 && b.x > 1000.0 {
                    true => Vec3::new(1000.0, b.y, b.z),
                    false => b,
                })
            };
            let tick = BoardTick {
                now: self.now,
                round: self.round,
                teams: &self.teams,
                views: &self.views,
                noises: &self.noises,
                on_side: &on_side,
            };
            self.d.calls = self.calls.clone();
            boards_in(&mut self.d, &tick, &body, &hurt, &ray);
            self.d.posts.alive = on_side.iter().map(|&(s, t, p)| (s, (t, p))).collect();
        }

        /// Turns `slot`'s probe off and its look on: it reads the board
        /// only as a still bot's look does.
        fn look(&mut self, slot: usize) {
            let b = self.d.bots.get_mut(&slot).unwrap();
            b.board_probe = false;
            b.eyes = true;
            b.eyes_parts = crate::bots::eyes::Parts {
                look: true,
                ..crate::bots::eyes::Parts::NONE
            };
        }

        /// `slot`'s [`BotView::contact`] at `now`.
        fn contact(&self, slot: usize, now: i32) -> Option<crate::bots::board::Contact> {
            let v = &self.views.iter().find(|v| v.0 == slot).unwrap().1;
            look_contact(&self.d, slot, self.teams.get(slot).copied(), v, now)
        }

        /// Side `i`'s contacts (axis 0, allies 1): kind, spot and enemy.
        fn board(&self, i: usize) -> Vec<(ContactKind, [f32; 3], Option<usize>)> {
            (self.d.boards[i].contacts().iter())
                .map(|c| (c.kind, c.at, c.enemy))
                .collect()
        }
    }

    /// An enemy in `slot` seen at `chest`.
    fn seen(slot: usize, chest: [f32; 3]) -> EnemyView {
        EnemyView {
            slot,
            origin: chest,
            eye: chest,
            velocity: [0.0; 3],
            slow: 0,
            beside: 0,
        }
    }

    /// A shot by `source` from `eye` that struck at `end`.
    fn shot_line(source: usize, eye: [f32; 3], end: [f32; 3]) -> Noise {
        Noise {
            at: eye,
            source,
            radius: crate::bots::HEAR_GUNFIRE,
            line: Some((eye, end)),
            kind: NoiseKind::Gunfire,
        }
    }

    /// A fresh hit along `dir`, `ago_ms` old.
    fn hit(dir: [f32; 3], ago_ms: i32) -> crate::bots::Hurt {
        crate::bots::Hurt {
            slot: 5,
            ago_ms,
            dir,
        }
    }

    /// A bot's fresh hit lies 500 back along its direction from the feet;
    /// a hit older than a tick or with no direction writes none.
    #[test]
    fn a_hurt_contact_lies_back_along_the_hit() {
        use ContactKind::*;
        let mut s = BoardScene::new(&[(1, [100.0, 0.0, 0.0], TEAM_ALLIES)]);
        s.view(1).hurt = Some(hit([0.0, 2.0, 0.0], 0));
        s.tick();
        assert_eq!(s.board(1), [(Hurt, [100.0, -500.0, 0.0], None)]);
        let mut s = BoardScene::new(&[(1, [100.0, 0.0, 0.0], TEAM_ALLIES)]);
        s.view(1).hurt = Some(hit([0.0, 1.0, 0.0], crate::server::FRAME_MS + 1));
        s.tick();
        s.view(1).hurt = Some(hit([0.0; 3], 0));
        s.tick();
        assert!(s.board(1).is_empty());
    }

    /// With friendly fire on, a teammate's fresh hit on a bot or a human
    /// writes no `Hurt`: it would point at a friend. The enemy's does.
    #[test]
    fn a_friendly_hit_writes_no_hurt() {
        let mut s = BoardScene::new(&[(1, [100.0, 0.0, 0.0], TEAM_ALLIES)]);
        s.human(0, [0.0; 3], TEAM_ALLIES);
        s.human(2, [0.0, 300.0, 0.0], TEAM_ALLIES);
        let by_mate = crate::bots::Hurt {
            slot: 2,
            ..hit([0.0, -1.0, 0.0], 0)
        };
        s.view(1).hurt = Some(by_mate);
        s.hurts[0] = Some(by_mate);
        s.tick();
        assert!(s.board(1).is_empty());
        s.human(5, [0.0, -900.0, 0.0], TEAM_AXIS);
        s.hurts[0] = Some(hit([0.0, 1.0, 0.0], 0));
        s.tick();
        assert_eq!(s.board(1), [(ContactKind::Hurt, [0.0, -500.0, 0.0], None)]);
    }

    /// A teammate's shot within a bot's hearing writes nothing; the
    /// enemy's does, and one beyond every bot's hearing does not.
    #[test]
    fn a_teammates_fire_is_not_an_enemy_contact() {
        let mut s = BoardScene::new(&[
            (1, [0.0; 3], TEAM_ALLIES),
            (2, [100.0, 0.0, 0.0], TEAM_ALLIES),
        ]);
        s.noises = vec![shot_line(2, [100.0, 0.0, 60.0], [900.0, 0.0, 60.0])];
        s.tick();
        assert!(s.board(1).is_empty());
        s.human(5, [600.0, 0.0, 0.0], TEAM_AXIS);
        s.human(6, [9000.0, 0.0, 0.0], TEAM_AXIS);
        s.noises.push(shot_line(5, [600.0, 0.0, 60.0], [0.0; 3]));
        s.noises.push(shot_line(6, [9000.0, 0.0, 60.0], [0.0; 3]));
        s.tick();
        assert_eq!(s.board(1), [(ContactKind::Heard, [600.0, 0.0, 60.0], None)]);
    }

    /// A teammate who died is a `Death` at his last feet, and the yell
    /// gate still credits his killer's "Enemy down" after the write, which
    /// holds the driver and so the gate.
    #[test]
    fn a_death_is_read_without_touching_the_yell_gate() {
        let mut s = BoardScene::new(&[(1, [0.0; 3], TEAM_ALLIES)]);
        s.human(3, [400.0, 0.0, 0.0], TEAM_ALLIES);
        let mut playing = vec![false; 8];
        (playing[1], playing[3]) = (true, true);
        assert!(s.d.yells.deaths(playing.clone()).is_empty());
        s.tick();
        assert!(s.board(1).is_empty());
        s.bodies[3].as_mut().unwrap().playing = false;
        s.now += crate::server::FRAME_MS;
        s.tick();
        assert_eq!(s.board(1), [(ContactKind::Death, [400.0, 0.0, 0.0], None)]);
        playing[3] = false;
        assert_eq!(s.d.yells.deaths(playing), [3]);
    }

    /// A human teammate's shot is heard where it struck, his fresh hit lies
    /// back along it, his death where he fell, and his "Enemy spotted"
    /// where one level trace along his yaw stops.
    #[test]
    fn a_humans_shot_call_hit_and_death_are_written() {
        use ContactKind::*;
        let mut s = BoardScene::new(&[(1, [0.0, 3000.0, 0.0], TEAM_ALLIES)]);
        s.human(0, [0.0; 3], TEAM_ALLIES);
        s.human(4, [0.0, -2000.0, 0.0], TEAM_ALLIES);
        s.tick();
        s.bodies[4].as_mut().unwrap().playing = false;
        s.noises = vec![shot_line(0, [0.0, 0.0, 60.0], [800.0, 0.0, 40.0])];
        s.hurts[0] = Some(hit([-1.0, 0.0, 0.0], 0));
        s.calls = vec![(0, QuickCall::EnemySpotted, s.now)];
        s.tick();
        assert_eq!(
            s.board(1),
            [
                (Death, [0.0, -2000.0, 0.0], None),
                (Heard, [800.0, 0.0, 40.0], None),
                (Hurt, [500.0, 0.0, 0.0], None),
                (Called, [1000.0, 0.0, 60.0], None),
            ]
        );
        assert_eq!(s.rays.get(), 1, "one trace a call");
    }

    /// "Enemy spotted" from a bot, a dead player, a spectator or the enemy
    /// writes nothing on the side's board and casts no trace.
    #[test]
    fn a_bot_or_dead_players_spotted_call_writes_nothing() {
        let mut s = BoardScene::new(&[(1, [0.0; 3], TEAM_ALLIES)]);
        s.human(0, [0.0; 3], TEAM_ALLIES);
        s.bodies[0].as_mut().unwrap().playing = false;
        s.human(5, [0.0; 3], TEAM_AXIS);
        s.human(6, [0.0; 3], crate::game::script::TEAM_SPECTATOR);
        s.calls = [1, 0, 5, 6]
            .map(|c| (c, QuickCall::EnemySpotted, s.now))
            .to_vec();
        s.tick();
        assert!(s.board(1).is_empty());
        assert_eq!(s.rays.get(), 0);
    }

    /// An enemy playing in `on_side` whom no bot saw, heard or was hit by
    /// is on no board, and neither is his death.
    #[test]
    fn nothing_reads_true_positions() {
        let mut s = BoardScene::new(&[(1, [0.0; 3], TEAM_ALLIES)]);
        s.human(5, [300.0, 0.0, 0.0], TEAM_AXIS);
        s.tick();
        s.bodies[5].as_mut().unwrap().playing = false;
        s.tick();
        assert!(s.board(0).is_empty() && s.board(1).is_empty());
    }

    /// A new round or a new level empties both boards.
    #[test]
    fn a_restart_clears_the_boards() {
        let mut s = BoardScene::new(&[(1, [0.0; 3], TEAM_ALLIES), (2, [0.0; 3], TEAM_AXIS)]);
        s.view(1).enemy = Some(seen(2, [300.0, 0.0, 40.0]));
        s.view(2).enemy = Some(seen(1, [0.0, 0.0, 40.0]));
        s.tick();
        assert_eq!(
            s.board(1),
            [(ContactKind::Seen, [300.0, 0.0, 40.0], Some(2))]
        );
        assert_eq!(s.board(0).len(), 1);
        s.view(1).enemy = None;
        s.view(2).enemy = None;
        s.round = 2;
        s.tick();
        assert!(s.board(0).is_empty() && s.board(1).is_empty());
        s.view(1).enemy = Some(seen(2, [300.0, 0.0, 40.0]));
        s.tick();
        s.d.new_level(true);
        assert!(s.board(1).is_empty());
    }

    /// A side none of whose bots reads the board keeps it empty, whatever
    /// they perceive.
    #[test]
    fn no_reader_on_writes_nothing() {
        let mut s = BoardScene::new(&[(1, [0.0; 3], TEAM_ALLIES), (2, [0.0; 3], TEAM_AXIS)]);
        for b in s.d.bots.values_mut() {
            (b.retake, b.push) = (false, false);
        }
        s.d.bots.get_mut(&2).unwrap().board_probe = false;
        s.view(2).enemy = Some(seen(1, [0.0, 0.0, 40.0]));
        s.view(2).step = Some([0.0, 0.0, 60.0]);
        s.view(2).hurt = Some(hit([1.0, 0.0, 0.0], 0));
        s.tick();
        assert!(s.board(0).is_empty());
        s.d.bots.get_mut(&2).unwrap().board_probe = true;
        s.tick();
        assert_eq!(s.board(0).len(), 3);
        s.d.bots.get_mut(&2).unwrap().board_probe = false;
        s.tick();
        assert!(
            s.board(0).is_empty(),
            "a side that stops reading drops its board"
        );
    }

    /// Outside S&D a side with one bot whose look is on writes what its
    /// bots see; the other side, with none, writes nothing.
    #[test]
    fn a_look_reader_writes_the_board_outside_sd() {
        let mut s = BoardScene::new(&[(1, [0.0; 3], TEAM_ALLIES), (2, [0.0; 3], TEAM_AXIS)]);
        s.d.bots.get_mut(&2).unwrap().board_probe = false;
        s.look(1);
        assert!(!sd_tick(&s.views), "a dom tick");
        s.view(1).enemy = Some(seen(5, [300.0, 0.0, 40.0]));
        s.view(2).enemy = Some(seen(1, [0.0, 0.0, 40.0]));
        s.tick();
        assert_eq!(
            s.board(1),
            [(ContactKind::Seen, [300.0, 0.0, 40.0], Some(5))]
        );
        assert!(s.board(0).is_empty());
    }

    /// The same tick with the look off, or with only S&D readers (retake,
    /// push), leaves both boards empty outside S&D.
    #[test]
    fn no_reader_writes_nothing_outside_sd() {
        let mut s = BoardScene::new(&[(1, [0.0; 3], TEAM_ALLIES), (2, [0.0; 3], TEAM_AXIS)]);
        s.look(1);
        s.d.bots.get_mut(&1).unwrap().eyes_parts.look = false;
        let b = s.d.bots.get_mut(&2).unwrap();
        (b.board_probe, b.retake, b.push) = (false, true, true);
        s.view(1).enemy = Some(seen(5, [300.0, 0.0, 40.0]));
        s.view(2).enemy = Some(seen(1, [0.0, 0.0, 40.0]));
        s.tick();
        assert!(s.board(0).is_empty() && s.board(1).is_empty());
    }

    /// A roam scene: ally 1, its roam drawn by the board, saw enemy 5 at
    /// (800, 0) a second ago.
    fn roam_scene() -> BoardScene {
        let mut s = BoardScene::new(&[(1, [0.0; 3], TEAM_ALLIES)]);
        let b = s.d.bots.get_mut(&1).unwrap();
        (b.board_probe, b.roam_board) = (false, true);
        s.view(1).enemy = Some(seen(5, [800.0, 0.0, 40.0]));
        s.tick();
        s.view(1).enemy = None;
        s
    }

    /// `slot`'s [`roam_pull`] in `s`, 1.5 s on, on a level whose gametype
    /// roams by the board or not.
    fn roam_pull_of(s: &BoardScene, slot: usize, board_roams: bool) -> Vec<Pull> {
        let v = &s.views.iter().find(|v| v.0 == slot).unwrap().1;
        let cx = Shared {
            teams: &s.teams,
            solo: &[],
            ways: &Arc::default(),
            climbers: &[],
            standing: &[],
            rounding: &[],
            rests: &BTreeMap::new(),
            danger: &[],
            board_roams,
        };
        roam_pull(&s.d, slot, v, s.now + 1500, &cx)
    }

    /// With `roam_board` on a `tdm` roam reads its side's board; off, it
    /// reads nothing, though the board is written.
    #[test]
    fn roam_off_fills_no_pulls() {
        let mut s = roam_scene();
        let pulls = roam_pull_of(&s, 1, true);
        assert!(
            pulls.iter().any(|p| p.at == Vec3::new(800.0, 0.0, 40.0)),
            "{pulls:?}"
        );
        let b = s.d.bots.get_mut(&1).unwrap();
        (b.board_probe, b.roam_board) = (true, false);
        assert!(!s.board(1).is_empty());
        assert!(roam_pull_of(&s, 1, true).is_empty());
    }

    /// A hot spot with a teammate standing within `MATE_PULL_NEAR` pulls
    /// half as hard, one with two not at all; a teammate farther off
    /// leaves it be.
    #[test]
    fn a_hot_spot_teammates_stand_at_pulls_less() {
        let pull = |x: f32| Pull {
            at: Vec3::new(x, 0.0, 0.0),
            weight: 1.0,
        };
        let mut pulls = vec![pull(0.0), pull(2000.0), pull(4000.0)];
        let mates = [
            Vec3::new(100.0, 0.0, 0.0),
            Vec3::new(2100.0, 0.0, 0.0),
            Vec3::new(1900.0, 50.0, 0.0),
            Vec3::new(4000.0 + MATE_PULL_NEAR + 1.0, 0.0, 0.0),
        ];
        spread_pulls(&mut pulls, &mates);
        assert_eq!(
            pulls,
            [
                Pull {
                    weight: 0.5,
                    ..pull(0.0)
                },
                pull(4000.0)
            ]
        );
    }

    /// A follower holding a destination picks no roam: no pulls.
    #[test]
    fn no_pulls_with_a_dest_held() {
        let mut s = roam_scene();
        let held = crate::nav::FollowerState {
            dest: Some(3),
            ..Default::default()
        };
        s.d.paths.insert(1, Follower::from_state(&held));
        assert!(roam_pull_of(&s, 1, true).is_empty());
        s.d.paths.insert(1, Follower::default());
        assert!(!roam_pull_of(&s, 1, true).is_empty());
    }

    /// Only `tdm` and `war` roam by the board: an objective level (here
    /// `sd` and `dom`) fills none with `roam_board` on, though its side's
    /// board is written, nor does a bot on no side (`dm`).
    #[test]
    fn no_pulls_outside_tdm() {
        for gt in [
            "sd", "dom", "koth", "sab", "hq", "ctf", "bas", "re", "bel", "dm",
        ] {
            assert!(!roams_by_board(gt), "{gt}");
        }
        assert!(roams_by_board("tdm") && roams_by_board("war"));
        let mut s = roam_scene();
        assert!(!s.board(1).is_empty());
        assert!(roam_pull_of(&s, 1, false).is_empty());
        s.teams[1] = crate::game::script::TEAM_NONE;
        assert!(roam_pull_of(&s, 1, true).is_empty());
    }

    /// Of five allies on one `Seen` contact 600 away, only the still
    /// reader gets it: not a roaming walker, a fighter, a linked bot nor
    /// one with its look off.
    #[test]
    fn contact_is_filled_only_for_still_readers() {
        let at = [0.0; 3];
        let mates = [1, 2, 3, 4, 6].map(|s| (s, at, TEAM_ALLIES));
        let mut s = BoardScene::new(&mates);
        for slot in [1, 2, 3, 4, 6] {
            s.look(slot);
            s.view(slot).deployed = slot != 2;
        }
        s.d.bots.get_mut(&6).unwrap().eyes_parts.look = false;
        s.view(3).enemy = Some(seen(5, [600.0, 0.0, 40.0]));
        s.view(4).linked = true;
        s.tick();
        let now = s.now + crate::bots::board::READ_DELAY_MS.1;
        let c = s.contact(1, now).expect("the still reader");
        assert_eq!((c.kind, c.at), (ContactKind::Seen, [600.0, 0.0, 40.0]));
        for slot in [2, 3, 4, 6] {
            assert_eq!(s.contact(slot, now), None, "slot {slot}");
        }
    }

    /// Two still readers on one new `Seen` contact each get it on the
    /// first tick past their own delay: the same tick only when the two
    /// delays round to it.
    #[test]
    fn two_readers_turn_on_one_contact_at_their_own_delays() {
        let frame = crate::server::FRAME_MS;
        let mut differ = 0;
        for enemy in 8..20 {
            let mut s = BoardScene::new(&[
                (1, [0.0; 3], TEAM_ALLIES),
                (2, [0.0; 3], TEAM_ALLIES),
                (3, [0.0; 3], TEAM_ALLIES),
            ]);
            for slot in [1, 2, 3] {
                s.look(slot);
            }
            s.view(1).deployed = true;
            s.view(2).deployed = true;
            s.view(3).enemy = Some(seen(enemy, [800.0, 0.0, 40.0]));
            let since = s.now;
            let mut first = [None, None];
            for tick in 0..30 {
                s.tick();
                for (i, slot) in [1, 2].into_iter().enumerate() {
                    if first[i].is_none() && s.contact(slot, s.now).is_some() {
                        first[i] = Some(tick);
                    }
                }
                s.now += frame;
            }
            let c = s.d.boards[1].contacts()[0];
            assert_eq!(c.since, since);
            let due = |slot| (crate::bots::board::delay(slot, &c) + frame - 1) / frame;
            assert_eq!(first, [Some(due(1)), Some(due(2))], "enemy {enemy}");
            differ += usize::from(due(1) != due(2));
        }
        assert!(differ > 0, "some pair turns on apart");
    }

    /// An enemy a teammate saw by the site is a pusher's first pre-aim
    /// spot at the chest the board holds, not lifted again.
    #[test]
    fn a_seen_contact_is_pre_aimed_at_its_written_height() {
        let chest = [300.0, 0.0, 40.0];
        let mut s = BoardScene::new(&[(1, [0.0; 3], TEAM_ALLIES), (3, [0.0; 3], TEAM_ALLIES)]);
        s.view(1).enemy = Some(seen(2, chest));
        s.tick();
        let p = push::Pusher {
            slot: 3,
            team: TEAM_ALLIES,
            feet: [0.0; 3],
            site: [400.0, 0.0, 0.0],
            entry: true,
            free: true,
            held: 0,
        };
        let now = s.now + crate::bots::board::READ_DELAY_MS.1;
        let seen = preaim_seen(&s.d.boards[1], &p, now);
        assert_eq!(seen, [(Vec3::from(chest), s.now)]);
        let mapped = [Vec3::new(500.0, 0.0, 40.0)];
        let path = [Vec3::ZERO];
        assert_eq!(
            push::preaim_for(Vec3::from(p.site), &path, &seen, &mapped, now),
            [chest, mapped[0].to_array()]
        );
    }
}
