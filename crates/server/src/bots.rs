//! Server-side bots: synthetic clients in `Server::clients` whose brains
//! live here. A bot joins through the stock menus like any client (the
//! driver in `server.rs` feeds this module the reliable server commands and
//! sends back the `mr` replies), then sends real usercmds through pmove.
//!
//! The brain is pure: [`Bot::observe`] consumes server commands and returns
//! `mr` replies, [`Bot::think`] returns the tick's usercmd from a read-only
//! [`BotView`] the server fills. Everything wire- and VM-shaped stays in
//! `server.rs`.

pub mod board;
pub(crate) mod bridge;
pub mod cod2;
pub mod cod4;
pub(crate) mod cover;
pub(crate) mod driver;
pub mod game_bots;
pub use driver::with_threads;
pub(crate) mod hunt;
pub(crate) mod posts;

use crate::server::FRAME_MS;
pub mod team;
pub mod trial;
use vcod_common::net::msg::{self, NULL_USERCMD, UserCmd};
pub use vehicle::{ArmorView, Crowd, GunSight, LEAVE_CONTACT_MS, SeatView, VehicleSpot};
pub(crate) use vehicle::{
    GUN_RANGE as VEHICLE_GUN_RANGE, ROCKET_CLEAR_MARGIN, ROCKET_MIN as VEHICLE_ROCKET_MIN,
    ROCKET_RANGE as VEHICLE_ROCKET_RANGE, SEEK_RANGE as VEHICLE_SEEK_RANGE, lead as shot_lead,
};

mod vehicle;

mod aim;
#[cfg(test)]
mod balance_tests;
mod eyes;
pub use eyes::CENTRAL_DEG;
pub(crate) mod retreat;
mod skill;
pub(crate) mod yell;
pub use skill::{DEFAULT_LEVEL, MAX_LEVEL, dither_seed, format_level, parse_level};

mod fight;
mod grenade;
pub(crate) mod gun;
mod menus;
#[cfg(any(test, feature = "testing"))]
mod obj_probe;
mod objective;
#[cfg(any(test, feature = "testing"))]
mod sd_probe;
mod sight;
#[cfg(any(test, feature = "testing"))]
mod state;
mod view;
mod walk;
pub(crate) use fight::HURT_MS;
use fight::{PITCH_MOST, Target};
#[cfg(any(test, feature = "testing"))]
pub(crate) use grenade::FragBlock;
#[cfg(test)]
pub(crate) use grenade::flight;
pub(crate) use grenade::{
    COOK_MEAN_MS, COOK_MOST_MS, LOB_BODY_GROW, LOB_MISS, LOB_REACH_SLACK, LOB_SLACK, Lob,
    MATE_LEAD_S, ROOM_DEPTH, ROOM_MISS, away, fuse_window, lob_counted, mate_in_blast,
};
use grenade::{GRENADE_MIN, GRENADE_RANGE, ProbedLob, Stage, ThrowFor};
use menus::WEAPON_MENUS;
pub(crate) use menus::{WEAPON_MENUS_UO, WeaponMenu, menu_weapons};
#[cfg(any(test, feature = "testing"))]
pub use obj_probe::ObjProbe;
pub(crate) use objective::{
    BAS_HIT_MS, GuardHold, PICKUP_SIDES, RADIO_HEIGHT, RADIO_HEIGHT_COD2, RADIO_MARGIN,
    inside_site, pickup_side,
};
pub use objective::{BREACH_CLEAR, BREACH_MIN, BREACH_NEAR, BREACH_RANGE};
use objective::{
    CAREFUL_CROUCH, DRY_TICKS, ObjTarget, Objective, PLAYER_HEIGHT, SHORT_GAIN, SHORT_TICKS,
    SHUN_TICKS, SITE_MARGIN,
};
#[cfg(any(test, feature = "testing"))]
pub use sd_probe::{RetakeProbe, SdProbe};
#[cfg(any(test, feature = "testing"))]
pub(crate) use sight::aim_point;
pub(crate) use sight::{
    Eyes, HEAR_BLAST, HEAR_GUNFIRE, HitFelt, Looker, Seen, WRECK_REACH, blast, chest, feel_hit,
    foe, frag_near, friend_in_line, friend_in_splash, gunfire, heard_step, held_sidestep, hurt_of,
    live_frags, loudest, notices_frag, objective_sound, read_ring, same_team, sight_enemy, step,
    tracked_and_fov, wreck_near,
};
pub use sight::{HEAR_SPRINT, LiveFrag};
use sight::{RECALL_LOOK_TICKS, Recall};
#[cfg(any(test, feature = "testing"))]
pub use state::BotState;
pub(crate) use view::Breach;
pub use view::{
    BasBaseView, BasView, BelView, BombView, BotBody, BotView, Breath, CtfFlagView, CtfView,
    DomFlagView, DomView, EnemyView, FollowView, GuardPost, HqRadioView, HqView, Hurt, KeyBomb,
    Noise, NoiseKind, ObjRole, Patrol, ReObjView, ReView, RetakeView, SdView, SiteView, TakePart,
    UoView,
};
use walk::MOST_FRAGS;
#[cfg(any(test, feature = "testing"))]
pub use walk::StepSrc;
#[cfg(test)]
pub(crate) use walk::along_face;
pub use walk::{BACK_DOWN_HEIGHT, HAZARD_LOOK, octant};
pub(crate) use walk::{FLEE_HEIGHT, FLEE_REACH, FLEE_WAIT, rekey};

/// Hip-shot range; beyond it a tap is noise anyway.
pub const SHOOT_RANGE: f32 = 1500.0;
/// An escort this near its point behind a still leader holds there, units
/// ([`Bot::escort_holds`]).
const FOLLOW_HOLD: f32 = 100.0;
/// Ticks a dead bot waits before its first use press.
const RESPAWN_DELAY: u32 = 30;
/// Ticks between use-press retries, and the press length: two ticks down,
/// then 1 s of release, repeated until the script's poll catches one.
const RESPAWN_RETRY: u32 = 20;
/// The run speed at which a moving bot's error takes all of
/// [`Skill::error_moving`]; slower, it takes that share of it.
const RUN_SPEED: f32 = 190.0;
/// A near miss's crouch: 10 ticks plus a draw under 15, 0.5 to 1.2 s.
const DUCK_TICKS: u32 = 10;
const DUCK_SPREAD: u32 = 15;
/// Ticks a near miss holds the watch on the shooter.
const DUCK_LOOK_TICKS: u32 = 40;
/// A body slower than this, units/s, is at rest: a near miss crouches it.
const DUCK_REST_SPEED: f32 = 60.0;
/// Ticks a heard step's look holds at skill levels 0 to 3 (3 to 8 s), past
/// the turn's delay ([`Bot::hear_step`]).
const STEP_HOLD_TICKS: [u32; 4] = [60, 90, 120, 160];
/// A heard step's look moves to a newer step at most this often, ticks.
const STEP_MOVE_TICKS: u32 = 10;
/// Ticks a still bot's look toward its side's contact holds at skill
/// levels 0 to 3, 3 to 8 s ([`Bot::still_yaw`]).
const BOARD_LOOK_HOLD_TICKS: [u32; 4] = [60, 90, 120, 160];
/// A contact this far from the held look's spot starts the look again,
/// units.
const BOARD_LOOK_MOVE: f32 = 256.0;
/// The `since` a walker's look toward [`BotView::enemy_from`] holds: no
/// board contact is first written then.
const FROM_SINCE: i32 = i32::MIN;
/// [`Skill::quiet_in`] at skill levels 0 to 3.
pub(crate) const QUIET_IN: [f32; 4] = [0.6, 0.9, 0.95, 1.0];

/// A heard enemy step's look ([`Bot::hear_step`]), in the bot's thinks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StepLook {
    /// The point heard, level at the eye ([`BotView::step`]).
    pub at: [f32; 3],
    /// The think the look ends on.
    pub until: u32,
    /// The think the look's first step was heard on: the view turns
    /// [`Skill::noise_turn_ticks`] after it.
    pub heard: u32,
    /// The think the point last moved on (or was first heard on): the next
    /// move waits [`STEP_MOVE_TICKS`] after it.
    pub moved: u32,
}
/// A remembered or heard spot is reached within this, horizontally.
const ARRIVE_RADIUS: f32 = 64.0;
/// ...and this vertically, so a spot one floor up is not reached from below.
const ARRIVE_HEIGHT: f32 = 96.0;

/// How well a bot fights. Ticks are 50 ms; the aim error is a miss distance
/// at the target, in units, so its angle shrinks with range on its own.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Skill {
    /// The dial value these values were made at, 0 to 3
    /// ([`Skill::at`]); per-level tables read it ([`skill::by_level`]).
    pub level: f32,
    /// Ticks from first sight of a target to the first turn toward it:
    /// `reaction_min + rand(reaction_spread)`.
    pub reaction_min: u32,
    pub reaction_spread: u32,
    /// Ticks out of sight after which a returning target counts as new,
    /// and the most a lost target is held (each loss holds it for a share
    /// of its own, [`Bot::track`]).
    pub forget_ticks: u32,
    /// The most a look turns the view in one tick (`Bot::turn_toward`),
    /// degrees; on a target, a flick's mean a tick, 1.875 times it at its
    /// peak ([`aim::Hand::steer`]).
    pub turn_deg: f32,
    /// Aim error on acquisition; each tick on the target multiplies it by
    /// `error_decay`, down to `error_floor`.
    pub error_start: f32,
    pub error_floor: f32,
    pub error_decay: f32,
    /// The range at which the error doubles.
    pub error_range: f32,
    /// Error multiplier while the bot itself moves at run speed; slower,
    /// a share of it ([`RUN_SPEED`]).
    pub error_moving: f32,
    /// Seconds the aim trails a target moving across the line: its speed
    /// across times this adds to the miss, in units.
    pub track_lag: f32,
    /// A flick's landing spread, a share of its angle.
    pub flick_spread: f32,
    /// The share of the gun's sway and recoil the view takes back, and
    /// how many ticks late.
    pub recoil_share: f32,
    pub recoil_ticks: u32,
    /// The chance a footwork spell on the sights moves (a slow strafe, a
    /// bolt rifle's back-off); a quarter of it lies down at range.
    pub footwork: f32,
    /// Past this range a weapon with sights aims down them.
    pub ads_range: f32,
    /// Ticks a lost enemy's last spot stays a goal. Longer than
    /// `forget_ticks`: the spot outlives the target's identity.
    pub memory_ticks: u32,
    /// Ticks a heard noise stays a goal; long enough to walk most of
    /// [`HEAR_GUNFIRE`] at run speed.
    pub noise_ticks: u32,
    /// Scales how far a noise carries to this bot ([`loudest`]).
    pub hearing: f32,
    /// The sight cone a new target is acquired in, degrees across, about
    /// the view. A tracked target, the attacker of a fresh hit
    /// ([`BotView::hurt`]) and what the bot hears are known outside it.
    pub fov_deg: f32,
    /// The most the walking view turns in one tick, degrees: the keys
    /// keep the path while it comes round ([`Bot::walk_turn`]).
    pub walk_turn_deg: f32,
    /// Ticks the trigger stays up past each burst or tap, as (least,
    /// spread): easy lets go between bursts, the one choice a level makes
    /// that cuts its fire.
    pub fire_pause: (u32, u32),
    /// Chance a peek from the spot and pose of the last one repeats it
    /// where a wary bot would take the spot's other way out.
    pub peek_repeat: f32,
    /// Chance a clip dropping under half is reloaded in the open, with an
    /// enemy in sight, instead of waiting for the fight to end.
    pub open_reload: f32,
    /// Ticks a heard noise is kept before the walking view turns to it.
    pub noise_turn_ticks: u32,
    /// The chance per mille a still, standing enemy near the edge of the
    /// view, or far off in a moving looker's central view, is spotted on a
    /// sight refresh, before its size and motion ([`eyes::spot`]); read
    /// only with [`Bot::eyes`] on.
    pub spot_base: u16,
    /// The share of lives that cross the last stretch to a site quietly
    /// ([`Bot::quiet_stretch`]); read only with [`Bot::quiet`] on.
    pub quiet_in: f32,
}

impl Default for Skill {
    fn default() -> Self {
        Skill {
            level: f32::from(DEFAULT_LEVEL),
            reaction_min: 4,
            reaction_spread: 4,
            forget_ticks: 20,
            turn_deg: 15.0,
            error_start: 36.0,
            error_floor: 4.0,
            error_decay: 0.85,
            error_range: 1000.0,
            error_moving: 1.75,
            track_lag: 0.06,
            flick_spread: 0.1,
            recoil_share: 0.7,
            recoil_ticks: 3,
            footwork: 0.45,
            ads_range: 400.0,
            memory_ticks: 100,
            noise_ticks: 200,
            hearing: 1.0,
            fov_deg: 120.0,
            walk_turn_deg: 24.0,
            fire_pause: (0, 0),
            peek_repeat: 0.0,
            open_reload: 0.0,
            noise_turn_ticks: 0,
            spot_base: 150,
            quiet_in: QUIET_IN[1],
        }
    }
}

/// Why the brain asks for a respawn ([`Bot::take_kill`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Respawn {
    /// Held in a crease or stranded ([`Bot::wedged`]).
    Stuck,
    /// Nothing left to fire.
    Dry,
}

/// Where a bot wants to go. The brain names it from its view; the server
/// plans the way there over the map's navigation graph (`crate::nav`) and
/// hands back the next [`BotView::waypoint`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Goal {
    /// Nowhere: dead, spectating or mid-throw with no live frag near.
    Hold,
    /// Anywhere far: the server picks a spot and keeps it until reached.
    Roam,
    /// A point, feet or chest high; the follower maps it to a node from the
    /// floor under it.
    To([f32; 3]),
    /// Anywhere far from a threat: the server picks a spot away from it and
    /// keeps it until reached or the threat moves.
    Away([f32; 3]),
    /// Out of a live frag's reach ([`Goal::cleared`]) by the shortest way
    /// there is, past the frag from a dead end (`NavGraph::way_out`).
    Clear([f32; 3]),
}

impl Goal {
    /// Whether a bot at `at` no longer runs from a frag at `frag`
    /// ([`BotView::frag_near`]).
    pub(crate) fn cleared(frag: glam::Vec3, at: glam::Vec3) -> bool {
        let off = at - frag;
        off.truncate().length() >= FLEE_REACH || off.z.abs() >= FLEE_HEIGHT
    }

    /// Whether a frag at `frag` whose blast reaches `blast` spares a body at
    /// `at`, a step to spare.
    pub(crate) fn spared(frag: glam::Vec3, blast: f32, at: glam::Vec3) -> bool {
        at.distance(frag) > blast + 24.0
    }
}

/// `bot_match`'s `STILL_BY`: each think records [`Bot::why`] and
/// [`Bot::step_src`]; off, the think spends nothing on them.
#[cfg(any(test, feature = "testing"))]
pub static STILL_BY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub struct Bot {
    pub name: String,
    shoot: bool,
    pub skill: Skill,
    /// Fighting from cover ([`cover`]).
    pub cover: cover::Cover,
    /// Shares out an objective round with its team ([`team`]); off, it
    /// plays as before team play did (a `bot_match` measuring arm).
    pub team_play: bool,
    /// With [`Self::team_play`], keeps apart from its team on an objective
    /// level: its own route noise, a walk behind a teammate just ahead,
    /// a staggered round start and the S&D and `re` attack's flank and
    /// rear ([`team::Squad`]); off, it moves as before
    /// (a `bot_match` measuring arm).
    pub squad: bool,
    /// With [`Self::team_play`], plays its objective by posts: guards of
    /// one objective spread over posts with cover round it and move between
    /// them ([`posts`]); off, it guards from the
    /// first spot in reach as before (a `bot_match` measuring arm).
    pub tactics: bool,
    /// With [`Self::team_play`], an S&D defender goes to the site an enemy
    /// was seen near ([`SdView::hot`]); off, it keeps its own site (a
    /// `bot_match` measuring arm).
    pub converge: bool,
    /// With [`Self::team_play`], walks to its objective by the way in the
    /// driver dealt it ([`BotView::lane`]); off, straight there as before
    /// (a `bot_match` measuring arm).
    pub lanes: bool,
    /// With [`Self::tactics`], guards an objective from the ways in, with
    /// at most one teammate near it, and leaves a post it was seen or shot
    /// on ([`GuardHold::Far`]); off, round the
    /// objective as with [`Self::tactics`] alone (a `bot_match` measuring arm).
    pub far: bool,
    /// With [`Self::far`], a share of the guards walks back to the
    /// objective with care on a cue (an enemy seen or heard near it, a
    /// teammate killed there, an enemy on it), S&D defenders make for a
    /// planted bomb with care, and on `ctf` the nearest teammates go for
    /// the enemy carrying their flag when one of them sees him; off, they hold (a `bot_match` arm).
    pub cues: bool,
    /// With [`Self::squad`], walks farther behind a teammate ahead and
    /// takes a way in from nearer its objective;
    /// off, as with [`Self::squad`] alone (a `bot_match` arm).
    pub travel: bool,
    /// A `ctf` carrier keeps for its goal through a fight, and while its
    /// own flag is away returns it from near or waits in cover near the
    /// goal; off, it closes on what it sees and
    /// stands in the goal (a `bot_match` arm).
    pub ctf_carry: bool,
    /// Experiments on a `ctf` carrier's run
    /// home, off by default (none raised captures past the seed spread),
    /// each switched on by its `bot_match` arm. `ctf_escort`: the
    /// teammates nearest the carrier, and one of his flag's holders, walk
    /// one ahead along his path and the rest behind his shoulders.
    pub ctf_escort: bool,
    /// The carrier plans round where his side saw enemies of late and
    /// round the outposts by the flag he took.
    pub ctf_route: bool,
    /// The carrier holds in cover from an enemy in sight ahead of him.
    pub ctf_hold: bool,
    /// On United Offensive the carrier sprints on from an enemy in sight
    /// behind or beside him instead of turning the gun on him.
    pub ctf_sprint: bool,
    /// Experiments on a `ctf` flag's guards
    /// once the flag is taken, off by default (none raised captures past
    /// the seed spread). `ctf_watch`: a guard near the flag's home holds
    /// the outpost nearest it that sees the carrier's way out, looking at
    /// that way, instead of making for his goal.
    pub ctf_watch: bool,
    /// The guards near the flag's home close on the carrier along his way
    /// out instead of making for his goal.
    pub ctf_close: bool,
    /// The guards of a `ctf` flag at home hold outposts from a band
    /// nearer it ([`posts::CTF_NEAR_BAND`]).
    pub ctf_near: bool,
    /// A near miss ([`BotView::near_miss`]) makes it duck where it stands,
    /// turn its watch to the shooter and leave the outpost it holds
    /// ([`Bot::hear_near_miss`]); a `bot_match` arm.
    pub duck: bool,
    /// Ticks left on a near miss's crouch, and its look: the shooter's
    /// bearing and the ticks left.
    duck_ticks: u32,
    duck_look: Option<(f32, u32)>,
    /// Hears enemy steps ([`BotView::step`]) and turns its watch, or a
    /// walker's view within its glance cap, toward them
    /// ([`Bot::hear_step`]); a `bot_match` arm, on by default. The posts'
    /// contact cue hears steps either way.
    pub steps: bool,
    /// The heard step's look under way.
    step_look: Option<StepLook>,
    /// The look at a contact, still or walking, under way or the last one
    /// over ([`Bot::still_yaw`], [`Bot::walk_look_yaw`]).
    still_look: Option<eyes::StillLook>,
    /// The walking contact look turned the view last think, or its
    /// hand-back runs: the look may go on through its own hand-back.
    contact_turned: bool,
    /// The driver probed the watch walls for this think's `enemy_from`
    /// draw ([`Bot::reads_watch_walls`], read at the think's start as the
    /// driver read it).
    from_probed: bool,
    /// Spots an enemy at the edge of its view, or past 600 units anywhere
    /// in it while it moves, by chance, by its size and its motion across
    /// the view, and reacts later to a small one or a
    /// head alone ([`eyes::spot`], [`eyes::slow`]); off, every enemy in the
    /// sight cone is spotted at once. On by default; a `bot_match` arm.
    /// Each of its parts acts only where [`Self::eyes_parts`] has it on
    /// ([`Self::sees`]).
    pub eyes: bool,
    /// [`Self::eyes`]'s parts, all on by default.
    pub eyes_parts: eyes::Parts,
    /// With [`Self::eyes`], a walker's watch on the openings beside its
    /// path ([`eyes::Openings`]).
    openings: eyes::Openings,
    /// The path's yaw while the side watch turned the view off it last
    /// think: the path ahead counts as in view too ([`Eyes::of`]).
    side_ahead: Option<f32>,
    /// The brain stood the body up on purpose this think ([`Bot::stand`]).
    stood: bool,
    /// The way in its post's watch last looked at
    /// ([`GuardPost::approach`]): another draws the watch again.
    watched_way: Option<[f32; 3]>,
    /// Answers a teammate's "Follow me": walks behind him and watches his
    /// back ([`BotView::follow`]). On by default; `vc_bot_follow` and the
    /// `bot_match` arm set it ([`Bot::follow_cvar`]).
    pub follow: bool,
    /// The `vc_bot_follow` value [`Bot::follow_cvar`] last applied.
    follow_seen: bool,
    /// An S&D attacker's guards round a planter each watch a way a retake
    /// comes by; round the planted bomb the near guard stays at it, from
    /// three guards up the next holds a post with a line to it, and the
    /// rest the retake's lanes first (`driver::deal_far`). On by default;
    /// a `bot_match` arm.
    pub plant_watch: bool,
    /// The escort's watch turned the view last think, or its hand-back
    /// runs: the watch may go on through its own hand-back.
    escort_turned: bool,
    /// Retakes a planted bomb with its side: gathers behind a way in, goes
    /// in on its go, and as the defuser goes second ([`SdView::retake`]).
    /// On by default; a `bot_match` arm.
    pub retake: bool,
    /// Attacks a site as a side: holds at its way in while a teammate goes
    /// through it ([`BotView::entry_hold`]), and looks at the spots a
    /// defender may hold on its way in ([`BotView::preaim`]). On by
    /// default; a `bot_match` arm.
    pub push: bool,
    /// [`Self::push`]'s parts, each on unless `bot_match`'s `PUSH_ENTRY=0`
    /// or `PUSH_AIM=0`: the held entry, and the pre-aim look.
    pub push_entry: bool,
    pub push_aim: bool,
    /// Ticks held for a teammate's entry this life
    /// ([`Self::entry_holds`]), against `driver::push::ENTRY_MOST_TICKS`.
    entry_held: u32,
    /// The pre-aim look under way ([`Bot::track_preaim`]).
    preaim: Option<walk::PreaimLook>,
    /// The pre-aim spots looked at this life.
    preaim_checked: Vec<[f32; 3]>,
    /// The pre-aim spots a probe found shut, each with the clock its skip
    /// runs to ([`Bot::track_preaim`]).
    preaim_shut: Vec<([f32; 3], u32)>,
    /// The pre-aim look turned the view last think, or its hand-back runs:
    /// the look may go on through its own hand-back.
    preaim_turned: bool,
    /// Crosses the last stretch to a site crouched, with no step sound, in
    /// the lives [`Skill::quiet_in`] picks ([`Bot::quiet_stretch`]). A
    /// `bot_match` arm, on by default.
    pub quiet: bool,
    /// In `tdm` and `war` a roam is drawn toward what its side's board
    /// holds: the contacts it reads and where enemies kept turning up
    /// (`board::Board::roam_pulls`). On by default; a `bot_match` arm.
    pub roam_board: bool,
    /// In `hq` and CoD4 `koth`, dealt a part by its side's takers' deal:
    /// two take a radio not its side's, the rest hold far posts round it
    /// ([`BotView::take_part`]). A `bot_match` arm, off by default.
    pub hq_take: bool,
    /// In `dom` (not CoD4 `koth`), dealt a part by its side's takers' deal:
    /// two (three on CoD4) take each flag the side does not hold, two hold
    /// far posts round each it holds (with none held, round the open flag
    /// nearest the side), and the rest play as before
    /// ([`BotView::take_part`]). On by default; a `bot_match` arm.
    pub dom_take: bool,
    /// In CoD4 `sab`, on the side whose teammate carries the bomb, dealt a
    /// part by its side's takers' deal: one escorts the carrier, one holds
    /// a far post round the site he plants at, and the rest guard its
    /// stand as before ([`BotView::take_part`]). The escort and the post
    /// are no `Near` guard, so they skip PUSH's held entry and pre-aim. A
    /// `bot_match` arm, off by default.
    pub sab_take: bool,
    /// In `bas`, dealt a part by its side's takers' deal at a charge: one
    /// plants the other side's bare breached base or defuses a charge on
    /// its own, and others hold the charge's room
    /// ([`BotView::take_part`]). Read with `shoot` on only
    /// ([`Self::deals_bas`]). On by default; a `bot_match` arm.
    pub bas_take: bool,
    /// This life crosses quietly: a hash of [`Self::slot`] and
    /// [`Self::lives`] under [`Skill::quiet_in`], never a draw.
    quiet_life: bool,
    /// Lives begun, a survivor's new round among them.
    lives: u32,
    /// Ticks with no enemy in view and no hit, this life: the quiet
    /// stretch's calm count.
    since_fight: u32,
    /// The last think against the quiet stretch's terms ([`StepSrc`]),
    /// recorded only with [`STILL_BY`] on.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) step_src: StepSrc,
    /// This think's [`Bot::gate_terms`] where the walk read its gate, with
    /// [`STILL_BY`] on.
    #[cfg(any(test, feature = "testing"))]
    gate_read: Option<(Option<u16>, bool)>,
    /// The bot's client slot.
    pub(crate) slot: usize,
    /// Reads its side's board in the tests, with no behaviour that does
    /// ([`Bot::reads_board_in`]).
    #[cfg(test)]
    pub board_probe: bool,
    /// With [`Self::tactics`], a side's guards are dealt cover posts
    /// ([`posts::Posts::covers`]): they crouch only hull down, watch the
    /// nearest way in, and step out from a corner and back
    /// ([`posts::peek`]); off, the plain posts (a `bot_match` arm).
    pub posts: bool,
    /// With [`Self::tactics`], a side's guards patrol: drawn holds
    /// ([`posts::patrol_hold`]), the next post on the same lane walked at
    /// walk pace, glances off the watch ([`Bot::patrol_watch`]), and the
    /// spare far guards on a circuit ([`posts::deal_circuit`]); off,
    /// the plain holds and watch (a `bot_match` arm).
    pub patrol: bool,
    /// The point its objective centres on, read at the top of the last
    /// think ([`Bot::objective_point`]).
    anchor: Option<[f32; 3]>,
    /// The point it guarded at the last think, a guard on its post or in
    /// its ring only ([`Bot::guard_point`]).
    guarded: Option<[f32; 3]>,
    /// [`BotView::exposure`] at the last think.
    exposure: Option<[f32; 2]>,
    /// Ticks left on the hold a one-life round starts with
    /// ([`team::START_HOLD`]).
    start_hold: u32,
    /// Moves while it fights: strafes on the sights, backs off a close
    /// enemy with a bolt rifle, lies down at range ([`Bot::footwork`]);
    /// off, it stands still on the sights as before (a `bot_match` arm).
    pub footwork: bool,
    /// Knows who shot it and keeps its target ([`pick_enemy`],
    /// [`Bot::track`], [`Bot::face_hurt`]) and sees in a cone
    /// ([`Skill::fov_deg`]); off, it fights the nearest enemy in sight all
    /// round, as before (a `bot_match` measuring arm).
    pub aware: bool,
    /// Varies its peeks from cover and comes at a lost enemy's spot from a
    /// vantage over it ([`cover`], [`hunt`]); off, it peeks the one way
    /// and walks onto the spot, as before (a `bot_match` measuring arm).
    pub wary: bool,
    /// Aims as a hand does ([`aim`]); off, the old aim:
    /// straight turns, a jittered error, every sway and kick taken back at
    /// once (a `bot_match` measuring arm).
    pub human_aim: bool,
    /// Thinks run, so the aim knows a want from last tick.
    clock: u32,
    /// The gun's offsets ([`BotView::gun_offset`]), newest first.
    gun_kept: [[f32; 2]; aim::RECOIL_KEEP],
    /// Hunts that reached the spot or its vantage (the `bot_match` column).
    hunts: u32,
    /// The ticks this bot hunts the enemy it last lost, drawn while it saw
    /// him ([`hunt::SEARCH_SPREAD`]); 0 hunts for [`Bot::hunt_ticks`].
    search_ticks: u32,
    /// The team the team menu is answered with.
    team: String,
    /// The menu retail last named in `v g_scriptMainMenu`; the `t` that
    /// follows opens it.
    main_menu: String,
    /// The menu index answered last: a script that refuses the answer
    /// reopens the menu, which gets no second one. Another menu in between
    /// makes it a new question (a team move and one back).
    answered: Option<i32>,
    /// The menu index opened while [`Self::menus_held`], still to answer.
    unanswered: Option<i32>,
    /// The script's menu loop waits out the bot's yell and would lose an
    /// answer; the driver sets it ahead of [`Self::observe`] each tick.
    menus_held: bool,
    // The tick's usercmd is stamped with the server's own clock; the driver
    // stamps it, so the brain carries only the input state below.
    /// The bot's own generator: its brain's draws and its path's
    /// (`nav::Follower::waypoint`), never the server's shared `rand()`
    /// the spread, the recoil and the melee roll take, so one bot's
    /// choices never move another's.
    pub(crate) rng: u64,
    /// Wander heading, degrees, wire convention.
    heading: f32,
    /// Ticks left on the current heading.
    heading_ticks: u32,
    /// On patrol, the watch or glance held on the post ([`Bot::patrol_watch`]).
    watch: Option<walk::Watch>,
    /// Where the bot was when it picked its heading; a heading that barely
    /// moves the origin is swapped for a new one.
    stall_origin: [f32; 3],
    /// The farthest the body has been from `stall_origin` this window,
    /// squared.
    stall_reach: f32,
    stall_ticks: u32,
    /// Ticks left on a wander heading taken to get unstuck, waypoint or not.
    unstick_ticks: u32,
    /// The last think was on a leg a bot sprints when it has the breath.
    sprint_leg: bool,
    /// The last think was a run tick ([`Bot::sprint_run`]): `Some` with
    /// whether it held the sprint button.
    sprint_run: Option<bool>,
    /// The last think steered the body along its waypoint, no unstick
    /// spell and no fight ([`BotBody::walking`]).
    walking: bool,
    /// The last think's view was the walk's, taken at once because the
    /// walk needs it on its path ([`BotBody::path_view`]).
    path_view: bool,
    /// The last think's objective had the bot stand: a plant or defuse
    /// under way, or at its objective's spot ([`BotBody::on_objective`]).
    on_objective: bool,
    /// The point goal whose plan the follower walked out this tick, set
    /// by the driver where the game gives up goals no body reaches
    /// (`BotWorld::GIVES_UP_GOALS`); `None` elsewhere.
    pub(crate) arrived_goal: Option<[f32; 3]>,
    /// The health item [`BotView`]'s vitals sent the bot to last tick
    /// (`retreat::nearest_pack`'s `held`).
    pub(crate) heal_at: Option<[f32; 3]>,
    /// The driver's follower walked out the plan to the health item this
    /// tick: the body heads straight at it (`Bot::track_heal`).
    pub(crate) heal_walked: bool,
    /// The point goal whose plan the driver's follower walked out this
    /// tick, in every game (`bel`'s markers, [`Bot::marker_short`]).
    pub(crate) walked_to: Option<[f32; 3]>,
    /// [`Self::walked_to`] was set at this think: the waypoint is the plan's
    /// last point (`Bot::at_goal`).
    walked_out: bool,
    /// The health item headed straight at, the nearest the body came to
    /// it and the ticks since it last came [`SHORT_GAIN`] nearer.
    heal_short: Option<([f32; 3], f32, u32)>,
    /// The same for a remembered or heard spot ([`Bot::track_recall`]).
    recall_short: Option<([f32; 3], f32, u32)>,
    /// The look round at a fight it does not go to ([`Bot::glance_at`]).
    glance: Option<sight::Glance>,
    /// On its way to a heard spot: where the body last got on from, and the
    /// ticks since ([`Bot::track_headway`]).
    headway: Option<([f32; 3], u32)>,
    /// A heard fight given up, and the think it is heard again on.
    quit_fight: Option<([f32; 3], u32)>,
    /// The last think's view was set by a fight, a hurt look, a cover
    /// peek, a recalled spot, a throw or a retreat, not the walk.
    view_owned: bool,
    /// The walking view is on its way back to the path's heading at
    /// `walk_turn_deg` a tick since an owner let it go ([`Bot::view_owned`]),
    /// until it faces the heading or the walk takes it there at once. False
    /// while an owner holds the view, and over a death.
    handing_back: bool,
    /// Ticks since the body was last on the rungs, and whether the spell
    /// under way began within [`RUNG_GRACE`] of them.
    rungs_ago: u32,
    /// A climb on a pressing ladder paused to strafe back to the middle of
    /// the rungs, until it stands there, and the ticks in a row the strafe
    /// moved nothing ([`Bot::steer`]).
    recentring: Option<u32>,
    rung_spell: bool,
    /// Where the last unstick spell started, and how many in a row started
    /// within [`CORNER`] of the one before.
    unstick_at: [f32; 3],
    unstick_tries: u32,
    /// Ticks until the trigger may go down again: a semi-auto's tap spacing,
    /// an automatic's pause between bursts.
    fire_cooldown: u32,
    /// Ticks an automatic's trigger stays held.
    burst_ticks: u32,
    target: Option<Target>,
    /// Where to go looking once nothing is in sight.
    recall: Option<Recall>,
    /// Engagement footwork: the strafe direction (`right`), the ticks left
    /// on it, and the ticks left on a crouch; whether the spell moves on
    /// the sights, and the ticks left lying down.
    strafe: i8,
    strafe_ticks: u32,
    crouch_ticks: u32,
    shuffle: bool,
    prone_ticks: u32,
    /// The keys `engage` left this tick, unless a clearing took them, or the
    /// stand for a rocket (`Bot::think_armor`).
    fight_left: Option<(i8, i8)>,
    /// The keys the footwork left this tick, before `engage` moves on.
    footwork_left: Option<(i8, i8)>,
    /// The strafe the footwork's spell takes this tick, halved on the
    /// sights ([`Self::footwork_strafe`]).
    footwork_side: i8,
    /// The view yaw the last think's keys run along when they are the
    /// footwork's own and move a body on the ground ([`Self::footwork_yaw`]).
    footwork_yaw: Option<f32>,
    /// The last think sent the fight's keys ([`Self::keys_off`]).
    fight_keys: bool,
    grenade_cooldown: u32,
    respawn_ticks: u32,
    stage: Stage,
    /// Ticks a throw's stage has asked for a weapon that is not in hand
    /// with the weapon machine idle: a switch that never lands
    /// ([`SWITCH_IDLE_TICKS`]).
    switch_idle: u32,
    /// The weapon a grenade throw hands back to.
    rifle: u8,
    /// The last weapon `ps.weapon` held, which the cmd keeps asking for
    /// while the hands are empty: a real client's byte is its selection,
    /// and after `enableWeapon` the pickup reads only the byte
    /// (coduo-diff.md 22).
    armed: u8,
    /// A weapon switch under way: the byte every cmd carries until
    /// `ps.weapon` reads it (docs/dev/traps.md, "Wire and netcode", "The cmd's
    /// weapon byte").
    switch_to: Option<u8>,
    /// `bas` launchers tapped for with nothing taken, and health items and
    /// heard or remembered spots no body reaches (`Bot::track_heal`,
    /// `Bot::track_recall`), and the ticks each stays passed over
    /// ([`SHUN_TICKS`]); the last launcher tapped and its taps.
    shunned: Vec<([f32; 3], u32)>,
    tapped: Option<([f32; 3], u32)>,
    /// The `bas` launcher walked to, the nearest the body has come to it
    /// and the ticks since it last came nearer.
    fetch: Option<([f32; 3], f32, u32)>,
    /// The held charge room this life has thrown its frag into, or gave
    /// up on, and the ticks it has stood for the throw.
    room_thrown: Option<[f32; 3]>,
    room_wait: u32,
    /// Frags let go into a held room this game.
    room_throws: u32,
    /// The retake frag ([`RetakeView::frag`]) this life started a throw
    /// at, and whether it left the hand.
    retake_thrown: Option<[f32; 3]>,
    retake_out: bool,
    /// What kept the last think from starting a dealt retake frag.
    #[cfg(any(test, feature = "testing"))]
    retake_block: FragBlock,
    /// Lives lost: a `bas` attacker goes for the next of the other side's
    /// bases after each, off the defender that killed it.
    deaths: u32,
    /// The weapon a pistol draw put away, and the ticks since the bot last
    /// saw an enemy with the pistol out.
    primary: u8,
    calm_ticks: u32,
    /// The weapon menu answered last and the weapon it was answered with;
    /// a reopened menu gets the same one while the cvars allow it.
    loadout: Option<(String, &'static str)>,
    /// The stock weapon menus this server's scripts open: 1.1's
    /// [`WEAPON_MENUS`] or United Offensive's [`WEAPON_MENUS_UO`].
    pub(crate) menus: &'static [WeaponMenu],
    /// The heading a back down onto a ladder holds (`crate::nav::Creep`).
    creep: crate::nav::Creep,
    /// The last cmd held the jump key; a second jump needs it released.
    jump_held: bool,
    /// Jumped on a crouched jump edge and not yet landed: crouch is held.
    crouch_air: bool,
    /// The waypoint the last cmd held a move key toward: a body is pinned
    /// only against a key held at its waypoint, as the walk always held it.
    pressed: Option<[f32; 3]>,
    /// The graph walk's jump rule on a jump edge, the origin the last cmd
    /// moved from, and whether the body is in the air off its own jump.
    pin: crate::nav::PinJump,
    pin_from: Option<[f32; 3]>,
    pin_air: bool,
    /// The yaw of a push-off still in the air: the forward key, facing the
    /// rungs left behind, brakes the flight until the body lands
    /// (`nav::push_off`).
    pushed_off: Option<f32>,
    /// An unpinning heading (`BotView::unpin`) and the ticks it is still
    /// held for.
    unpin: Option<(f32, usize)>,
    /// Where the body last moved while off the ground and off the rungs,
    /// and the ticks since (`Bot::wedged`).
    wedge_at: [f32; 3],
    wedge_ticks: u32,
    /// Ticks in a row off the ground and off the rungs, unlinked, at rest
    /// (`Bot::held`).
    held_ticks: u32,
    /// Ticks in a row [`BotView::stranded`].
    strand_ticks: u32,
    /// Ticks with no round left in any gun, launcher or pistol.
    dry_ticks: u32,
    /// A `kill` for the driver to send as a client command, and why.
    kill: Option<Respawn>,
    /// Where this life's last frag was thrown at and the thinks left
    /// before it has surely gone off ([`Bot::mark_own_frag`]); the bot
    /// killed meanwhile respawns after it.
    own_frag: Option<([f32; 3], u32)>,
    /// The live frags it remembers, nearest first ([`Bot::keep_frags`]).
    frags: Vec<LiveFrag>,
    /// A yell for the driver to send as a quick message (`yell`), and
    /// whether the body played last think and a round restart came since
    /// ([`Bot::rearm`]): the first think alive after either starts a
    /// round of a one-life gametype.
    yell: Option<yell::Yell>,
    alive: bool,
    round_start: bool,
    /// An unstick spell began this tick: the driver's follower rounds the
    /// edge it was on (`nav::Follower::stuck`).
    stuck: bool,
    /// A goal a test pins in place of the brain's own (`Bot::force_goal`).
    forced: Option<[f32; 3]>,
    obj: Objective,
    /// An LMG's bipod: ticks the sight button has been held with no deploy.
    lmg_tries: u32,
    /// Ticks left before another bipod try once one was refused or the
    /// target left the yaw cap.
    lmg_rest: u32,
    /// Ticks in sight of an enemy with no round fired at him.
    futile: u32,
    /// The enemy given up on for a while past [`FUTILE_TICKS`]
    /// ([`Bot::ignores`]).
    ignored: Option<(usize, u32)>,
    /// Ticks the bipod stays down with no enemy.
    lmg_linger: u32,
    /// A throw turned away from an enemy that came inside the blast: the
    /// yaw it goes to. And the ticks a throw has been held past its release
    /// for the view to come round onto its yaw.
    throw_away: Option<f32>,
    /// Ticks the hold has waited for the pin ([`PIN_WAIT_TICKS`]).
    pin_wait: u32,
    held_over: u32,
    /// Where the enemy a throw in hand goes at was last seen: one that left
    /// sight mid-hold is still thrown at, by a probed lob.
    throw_at: Option<[f32; 3]>,
    /// Whom a throw under way follows ([`ThrowFor`]).
    throw_for: ThrowFor,
    /// The last lob the server probed for this bot ([`Bot::kept_lob`]).
    probed_lob: Option<ProbedLob>,
    /// Grenades let go this game, for `bot_match`.
    throws: u32,
    /// Ticks since an enemy was last in sight: a tactical reload waits on
    /// [`QUIET_RELOAD_TICKS`].
    quiet_ticks: u32,
    /// Whether the clip under half in the current fight is reloaded in the
    /// open ([`Skill::open_reload`]); `None` until rolled, and again once
    /// the clip is half full or more.
    open_reload: Option<bool>,
    /// How fast the last enemy in sight moved, flat, units/s.
    seen_speed: f32,
    /// The `bel` marker this bot last stood at; it holds still for
    /// `scr_bel_positiontime` seconds, and the hunt looks round from it
    /// rather than standing on it.
    marker_reached: Option<[f32; 3]>,
    /// A marker walked out to: it, the nearest the body came, and the
    /// ticks since it came [`SHORT_GAIN`] nearer ([`Bot::marker_short`]).
    marker_near: Option<([f32; 3], f32, u32)>,
    /// The last reliable server command the bot consumed.
    pub(crate) last_seen_seq: i32,
    /// The client-command sequence the bot's own replies use.
    pub(crate) next_command_seq: i32,
    /// The retreat (`bots/retreat.rs`): whether this bot retreats at all,
    /// the one under way, the health the last hurt one started at, and
    /// whether this dry clip already had its retreat.
    retreat_on: bool,
    /// `vc_bot_retreat`, applied by the bot pass ([`Bot::allow_retreat`]).
    retreat_cvar: bool,
    retreat: Option<retreat::Retreat>,
    retreat_end: Option<retreat::RetreatEnd>,
    hurt_at: i32,
    dry_had: bool,
    /// Ticks before a `ctf` carrier may hold from an enemy ahead again
    /// (`retreat::AHEAD_REST`).
    ahead_rest: u32,
    /// Boarding, driving and leaving a vehicle (`vehicle`).
    rider: vehicle::Rider,
    /// The last cmd held the trigger.
    fired: bool,
    /// The last think's target stood behind a teammate in its line of fire.
    line_blocked: bool,
    /// The target last dropped or replaced: its slot, its aim error then,
    /// and the ticks since ([`Bot::track`]).
    prior: Option<(usize, f32, u32)>,
    /// What the last think's goal came from ([`Bot::why`]).
    #[cfg(any(test, feature = "testing"))]
    why: &'static str,
    /// The last think's fight code aimed at its target: `engage` returned
    /// an aim, the reaction delay over ([`Bot::aimed`]).
    #[cfg(any(test, feature = "testing"))]
    aimed: bool,
    /// The enemy last in sight, whose spot a seen [`Bot::recall`] is
    /// ([`Bot::recall_slot`]).
    #[cfg(any(test, feature = "testing"))]
    seen_slot: Option<usize>,
}

impl Bot {
    pub fn new(team: &str, shoot: bool, seed: u64) -> Self {
        Bot {
            name: String::new(),
            shoot,
            skill: Skill::default(),
            cover: cover::Cover::default(),
            team_play: true,
            squad: true,
            tactics: true,
            converge: true,
            lanes: true,
            far: true,
            cues: true,
            travel: true,
            ctf_carry: true,
            ctf_escort: false,
            ctf_route: false,
            ctf_hold: false,
            ctf_sprint: false,
            ctf_watch: false,
            ctf_close: false,
            ctf_near: false,
            duck: true,
            duck_ticks: 0,
            duck_look: None,
            steps: true,
            step_look: None,
            still_look: None,
            contact_turned: false,
            from_probed: false,
            eyes: true,
            eyes_parts: eyes::Parts::default(),
            openings: Default::default(),
            side_ahead: None,
            stood: false,
            watched_way: None,
            follow: true,
            follow_seen: true,
            plant_watch: true,
            escort_turned: false,
            retake: true,
            push: true,
            push_entry: true,
            push_aim: true,
            entry_held: 0,
            quiet: true,
            roam_board: true,
            hq_take: false,
            dom_take: true,
            sab_take: false,
            bas_take: true,
            quiet_life: false,
            lives: 0,
            since_fight: 0,
            #[cfg(any(test, feature = "testing"))]
            step_src: StepSrc::default(),
            #[cfg(any(test, feature = "testing"))]
            gate_read: None,
            slot: 0,
            preaim: None,
            preaim_checked: Vec::new(),
            preaim_shut: Vec::new(),
            preaim_turned: false,
            #[cfg(test)]
            board_probe: false,
            posts: true,
            patrol: true,
            anchor: None,
            guarded: None,
            exposure: None,
            start_hold: 0,
            footwork: true,
            aware: true,
            wary: true,
            human_aim: true,
            clock: 0,
            gun_kept: [[0.0; 2]; aim::RECOIL_KEEP],
            hunts: 0,
            search_ticks: 0,
            main_menu: String::new(),
            answered: None,
            unanswered: None,
            menus_held: false,
            heading: 0.0,
            heading_ticks: 0,
            watch: None,
            stall_origin: [0.0; 3],
            stall_reach: 0.0,
            stall_ticks: 0,
            unstick_ticks: 0,
            sprint_leg: false,
            sprint_run: None,
            walking: false,
            path_view: false,
            on_objective: false,
            arrived_goal: None,
            heal_at: None,
            heal_walked: false,
            walked_to: None,
            walked_out: false,
            heal_short: None,
            recall_short: None,
            glance: None,
            headway: None,
            quit_fight: None,
            view_owned: false,
            handing_back: false,
            rungs_ago: u32::MAX,
            recentring: None,
            rung_spell: false,
            unstick_at: [f32::INFINITY; 3],
            unstick_tries: 0,
            fire_cooldown: 0,
            burst_ticks: 0,
            target: None,
            recall: None,
            strafe: 0,
            strafe_ticks: 0,
            crouch_ticks: 0,
            shuffle: false,
            prone_ticks: 0,
            grenade_cooldown: 200,
            respawn_ticks: 0,
            deaths: 0,
            shunned: Vec::new(),
            tapped: None,
            fetch: None,
            room_thrown: None,
            room_wait: 0,
            room_throws: 0,
            retake_thrown: None,
            retake_out: false,
            #[cfg(any(test, feature = "testing"))]
            retake_block: FragBlock::Other,
            stage: Stage::Wander,
            switch_idle: 0,
            rifle: 0,
            armed: 0,
            switch_to: None,
            primary: 0,
            calm_ticks: 0,
            loadout: None,
            menus: &WEAPON_MENUS,
            creep: crate::nav::Creep::default(),
            jump_held: false,
            crouch_air: false,
            pressed: None,
            pin: crate::nav::PinJump::default(),
            pin_from: None,
            pin_air: false,
            pushed_off: None,
            unpin: None,
            wedge_at: [f32::INFINITY; 3],
            wedge_ticks: 0,
            held_ticks: 0,
            strand_ticks: 0,
            dry_ticks: 0,
            kill: None,
            own_frag: None,
            frags: Vec::new(),
            yell: None,
            alive: false,
            round_start: true,
            stuck: false,
            fight_left: None,
            footwork_left: None,
            footwork_side: 0,
            footwork_yaw: None,
            fight_keys: false,
            forced: None,
            obj: Objective::default(),
            lmg_tries: 0,
            lmg_rest: 0,
            futile: 0,
            ignored: None,
            lmg_linger: 0,
            throw_away: None,
            pin_wait: 0,
            throw_at: None,
            throw_for: ThrowFor::Any,
            probed_lob: None,
            throws: 0,
            quiet_ticks: 0,
            open_reload: None,
            seen_speed: 0.0,
            held_over: 0,
            marker_reached: None,
            marker_near: None,
            last_seen_seq: 0,
            next_command_seq: 1,
            rider: Default::default(),
            fired: false,
            line_blocked: false,
            prior: None,
            #[cfg(any(test, feature = "testing"))]
            why: "",
            #[cfg(any(test, feature = "testing"))]
            aimed: false,
            #[cfg(any(test, feature = "testing"))]
            seen_slot: None,
            team: team.to_string(),
            rng: seed | 1,
            retreat_on: true,
            retreat_cvar: true,
            retreat: None,
            retreat_end: None,
            hurt_at: i32::MAX,
            dry_had: false,
            ahead_rest: 0,
        }
    }

    /// xorshift64* masked to 31 bits off the bot's own state. Under the
    /// replay control (`trial::control`) each draw steps the generator once
    /// more, so every later draw differs and no rule changes.
    fn rand(&mut self) -> i32 {
        if trial::control() {
            crate::game::host::rand_int(&mut self.rng);
        }
        crate::game::host::rand_int(&mut self.rng)
    }

    /// The team the team menu is answered with.
    pub fn team(&self) -> &str {
        &self.team
    }

    /// A team move (`server/bot_admin.rs`): the team menu answers `team`
    /// from now on and the weapon menu the switch reopens is answered again.
    pub fn set_team(&mut self, team: &str) {
        self.team = team.to_string();
        self.answered = None;
        self.unanswered = None;
    }

    /// Whether `bas`'s takers' deal is on for this bot: only while it
    /// shoots. Dealt, one that does not would defuse from across the map,
    /// which `uo_target` keeps it from.
    pub(crate) fn deals_bas(&self) -> bool {
        self.bas_take && self.shoot
    }

    /// `vc_bot_shoot`, applied live.
    pub fn set_shoot(&mut self, shoot: bool) {
        self.shoot = shoot;
    }

    /// `vc_bot_follow`, every pass: a value it did not last apply sets
    /// [`Self::follow`], so the `bot_match` arm's own setting stands while
    /// the cvar holds still.
    pub fn follow_cvar(&mut self, on: bool) {
        if on != self.follow_seen {
            self.follow_seen = on;
            self.follow = on;
        }
    }

    /// With [`Self::eyes`] on, whether its part `p` is on too.
    pub(crate) fn sees(&self, p: eyes::Part) -> bool {
        self.eyes && self.eyes_parts.has(p)
    }

    /// Reads its side's threat board ([`board::Board`]) on a level that is
    /// S&D or not (`sd`): the driver writes a side's board only while one
    /// of its bots does (`driver::write_boards`). In S&D the retake prices
    /// its ways off it, and the push takes the sightings by its site first
    /// ([`BotView::preaim`]). In every mode a still bot's look reads it
    /// ([`BotView::contact`]), and with [`Self::roam_board`] its roam does
    /// (acting in `tdm` and `war` only).
    pub(crate) fn reads_board_in(&self, sd: bool) -> bool {
        #[cfg(test)]
        if self.board_probe {
            return true;
        }
        (sd && (self.retake || self.push)) || self.sees(eyes::Part::Look) || self.roam_board
    }

    /// [`Self::attack_site`], with [`Self::push`] on.
    pub(crate) fn push_site(&self, view: &BotView) -> Option<[f32; 3]> {
        self.attack_site(view).filter(|_| self.push)
    }

    /// The stand of the site the bot attacks: a site to plant at as its
    /// objective, or on a key-bomb game (CoD4) the site's stand a teammate
    /// of the carrier walks to.
    pub(crate) fn attack_site(&self, view: &BotView) -> Option<[f32; 3]> {
        match self.objective_target(view)? {
            ObjTarget::Plant(s) => Some(s.stand),
            ObjTarget::Guard {
                at,
                hold: GuardHold::Near,
                ..
            } if view.sd.as_ref().is_some_and(|sd| {
                sd.role == ObjRole::Attack
                    && sd.key.is_some_and(|k| !k.mine)
                    && sd.sites.iter().any(|s| s.stand == at)
            }) =>
            {
                Some(at)
            }
            _ => None,
        }
    }

    /// The ring a site's posts are dealt round
    /// ([`Self::counted_anchor`]'s), at [`Self::push_site`].
    pub(crate) fn push_anchor(&self, view: &BotView) -> Option<posts::Anchor> {
        self.push_site(view).map(objective::site_ring)
    }

    /// The bot may hold at its way in for a teammate's entry
    /// ([`BotView::entry_hold`]): no enemy in view, no hit since
    /// [`fight::HURT_LOOK_MS`], no seen enemy remembered (a heard noise
    /// holds), and no bomb to carry.
    pub(crate) fn entry_free(&self, view: &BotView) -> bool {
        view.enemy.is_none()
            && !view.hurt.is_some_and(|h| h.ago_ms < fight::HURT_LOOK_MS)
            && !self.recall.is_some_and(|r| r.seen)
            && !self.carrying(view)
    }

    /// Ticks held for a teammate's entry this life.
    pub(crate) fn entry_held(&self) -> u32 {
        self.entry_held
    }

    /// The bot holds for a teammate's entry ([`BotView::entry_hold`]).
    pub(super) fn entry_holds(&self, view: &BotView) -> bool {
        self.push && self.push_entry && view.entry_hold.is_some() && self.entry_free(view)
    }

    /// Where the bot wants to be this tick: the enemy it sees, else the
    /// spot it remembers or heard, else anywhere far. Asked before
    /// [`Bot::think`], which then follows the waypoint the server planned
    /// toward it.
    pub fn goal(&self, view: &BotView) -> Goal {
        match self.goal_any(view) {
            // A burning hull's second blast went off where the bot's noise
            // walk led: no walk into one.
            Goal::To(p) if wreck_near(&view.wrecks, p).is_some() => Goal::Hold,
            Goal::To(p) if Self::frag_ahead(view, p) => Goal::Hold,
            g => g,
        }
    }

    /// A live frag past the flight's reach but within [`FLEE_WAIT`], with
    /// the point goal `p` nearer it across than the bot: the bot stands
    /// until it goes off. Walked on, the bot came into the reach, ran out
    /// of it and turned back, a tick or two each.
    fn frag_ahead(view: &BotView, p: [f32; 3]) -> bool {
        view.frag_wait.is_some_and(|f| {
            let across = |a: [f32; 3]| (a[0] - f[0]).hypot(a[1] - f[1]);
            across(p) < across(view.origin)
        })
    }

    /// An escort's goal ([`BotView::follow`]): its point behind the leader,
    /// held once there with the leader still ([`Self::escort_holds`]).
    fn follow_goal(view: &BotView) -> Option<Goal> {
        let f = view.follow?;
        Some(match Self::escort_holds(view) {
            true => Goal::Hold,
            false => Goal::To(f.behind),
        })
    }

    /// An escort within [`FOLLOW_HOLD`] of its point behind a leader who
    /// stands still: it holds there and watches his back.
    pub(super) fn escort_holds(view: &BotView) -> bool {
        view.follow.is_some_and(|f| {
            !f.moving && dist_sq(view.origin, f.behind) < FOLLOW_HOLD * FOLLOW_HOLD
        })
    }

    /// [`Self::escort_holds`] where the escort is the goal: a give-way, a
    /// retreat, a fight or a heal outranks it ([`Self::goal_any`]), and the
    /// escort walks to that instead.
    pub(super) fn escort_holding(&self, view: &BotView) -> bool {
        Self::escort_holds(view) && self.goal_any(view) == Goal::Hold
    }

    /// The bot stands for a frag ahead ([`Self::frag_ahead`]).
    pub(super) fn waits_on_frag(&self, view: &BotView) -> bool {
        view.frag_wait.is_some()
            && matches!(self.goal_any(view), Goal::To(p) if Self::frag_ahead(view, p))
    }

    fn goal_any(&self, view: &BotView) -> Goal {
        if view.dead || !view.playing {
            return Goal::Hold;
        }
        // A throw under way holds, but for a live frag near.
        if !matches!(self.stage, Stage::Wander) {
            return view.frag_near.map_or(Goal::Hold, Goal::Clear);
        }
        // A plant or defuse aborts on release, so it outranks a fight.
        if self.objective_busy(view) {
            return Goal::Hold;
        }
        // Before any other way to go: [`Bot::flee`] keeps to this one's.
        if let Some(f) = view.frag_near {
            return Goal::Clear(f);
        }
        if let Some(p) = view.give_way {
            return Goal::To(p);
        }
        if let Some(p) = self.forced {
            return Goal::To(p);
        }
        if let Some(c) = Self::blast_near(view).or_else(|| wreck_near(&view.wrecks, view.origin)) {
            return Goal::Away(c);
        }
        if self.start_held(view) {
            return Goal::Hold;
        }
        // A `ctf` carrier holding in cover from an enemy ahead.
        if self.holding_ahead()
            && let Some(g) = self.retreat_goal(view)
        {
            return g;
        }
        // A carrier keeps for the goal and fights on the way.
        if self.carrying(view)
            && let Some(g) = self.objective_goal(view)
        {
            return g;
        }
        if let Some(g) = self.retreat_goal(view) {
            return g;
        }
        if let Some(e) = view.enemy {
            return Goal::To(e.origin);
        }
        if let Some(g) = self.heal_goal(view) {
            return g;
        }
        if let Some(g) = Self::follow_goal(view) {
            return g;
        }
        if let Some(g) = self.vehicle_goal(view) {
            return g;
        }
        if let Some(bel) = view.bel.as_ref() {
            return self.bel_goal(view, bel);
        }
        if self.entry_holds(view) {
            return Goal::Hold;
        }
        if let Some(g) = self.objective_goal(view) {
            return g;
        }
        if let Some(p) = self.recall_goal(view) {
            return Goal::To(p);
        }
        if let Some(p) = view.post {
            return Goal::To(p);
        }
        Goal::Roam
    }

    /// `bot_match`'s still split: what the last think's goal came from, in
    /// [`Self::goal_any`]'s order, a near miss's crouch and an unstick
    /// spell over it. A post held reads `post`, which the driver splits by
    /// kind (`BotDriver::still_why`). Recorded only with [`STILL_BY`] on.
    #[cfg(any(test, feature = "testing"))]
    pub fn why(&self) -> &'static str {
        self.why
    }

    /// `bot_match`'s S&D measures: the heard point of the step look the
    /// bot holds ([`Bot::hear_step`]).
    #[cfg(any(test, feature = "testing"))]
    pub fn test_step_look(&self) -> Option<[f32; 3]> {
        self.step_look.map(|l| l.at)
    }

    /// `bot_match`'s sight onsets: the last think's fight code aimed at the
    /// target.
    #[cfg(any(test, feature = "testing"))]
    pub fn aimed(&self) -> bool {
        self.aimed
    }

    /// `bot_match`'s sight onsets: the enemy a seen recall remembers.
    #[cfg(any(test, feature = "testing"))]
    pub fn recall_slot(&self) -> Option<usize> {
        self.recall.filter(|r| r.seen).and(self.seen_slot)
    }

    #[cfg(any(test, feature = "testing"))]
    fn why_of(&self, view: &BotView) -> &'static str {
        if view.dead || !view.playing || !matches!(self.stage, Stage::Wander) {
            return "stage";
        }
        if self.objective_busy(view) {
            return "plant or defuse";
        }
        if self.duck_ticks > 0 {
            return "duck";
        }
        if self.unstick_ticks > 0 {
            return "unstick";
        }
        if view.give_way.is_some() {
            return "give way";
        }
        if self.forced.is_some() {
            return "forced";
        }
        if view.frag_near.is_some()
            || Self::blast_near(view)
                .or_else(|| wreck_near(&view.wrecks, view.origin))
                .is_some()
        {
            return "frag";
        }
        if self.start_held(view) {
            return "start hold";
        }
        if self.holding_ahead() || self.carrying(view) {
            return "carry";
        }
        if self.retreat_goal(view).is_some() {
            return "retreat";
        }
        if view.enemy.is_some() {
            return if self.holds_cover() {
                "enemy, cover"
            } else {
                "enemy"
            };
        }
        if self.target.is_some() {
            return "target";
        }
        if self.heal_goal(view).is_some() {
            return "heal";
        }
        if view.follow.is_some() {
            return "follow";
        }
        if self.vehicle_goal(view).is_some() || view.bel.is_some() {
            return "other";
        }
        if self.entry_holds(view) {
            return "entry wait";
        }
        if let Some(t) = self.objective_target(view) {
            if matches!(t, objective::ObjTarget::Gather { .. }) {
                return "gather";
            }
            if self.retaking(view) {
                return "retake";
            }
            if matches!(self.goal(view), Goal::Hold) && view.frag_wait.is_some() {
                return "frag";
            }
            if view.lane.is_some() && self.lane_target(view) {
                return "lane";
            }
            if let Some(p) = self.post(view, &t) {
                return if Self::on_post(view, &p) {
                    "post"
                } else {
                    "to post"
                };
            }
            if Self::at_objective(view, &t) {
                return match t {
                    objective::ObjTarget::Defuse { .. } => "bomb",
                    _ => "at objective",
                };
            }
            return match t {
                objective::ObjTarget::Defuse { .. } => "to bomb",
                objective::ObjTarget::Guard { .. } => "to guard ring",
                _ => "to objective",
            };
        }
        if self.recall_goal(view).is_some() {
            return "recall";
        }
        if view.post.is_some() {
            return "roam post";
        }
        "roam"
    }

    /// The `kill` [`Bot::think`] asked for, once.
    pub(crate) fn take_kill(&mut self) -> Option<Respawn> {
        self.kill.take()
    }

    /// The seat change [`Bot::think`] asked for, once.
    pub(crate) fn take_seat_change(&mut self) -> Option<&'static str> {
        std::mem::take(&mut self.rider.cycle).then_some("prevvehslot")
    }

    /// The yell [`Bot::think`] asked for, once.
    pub(crate) fn take_yell(&mut self) -> Option<yell::Yell> {
        self.yell.take()
    }

    /// Asks for `y` unless this think already asked for another.
    fn want_yell(&mut self, y: yell::Yell) {
        self.yell.get_or_insert(y);
    }

    /// Whether an unstick spell began since the last call.
    pub(crate) fn take_stuck(&mut self) -> bool {
        std::mem::take(&mut self.stuck)
    }

    /// One life over: the next is a new round, from the first site again,
    /// and no switch carries over.
    fn end_life(&mut self) {
        if self.obj.live {
            self.obj = Objective::default();
        }
        self.switch_to = None;
        self.calm_ticks = 0;
        self.retreat = None;
        self.hurt_at = i32::MAX;
        self.dry_had = false;
        self.prior = None;
        self.room_thrown = None;
        self.room_wait = 0;
        self.retake_thrown = None;
        self.retake_out = false;
        self.watch = None;
        self.step_look = None;
        self.glance = None;
        self.quit_fight = None;
        self.still_look = None;
        self.contact_turned = false;
        self.openings = Default::default();
        self.side_ahead = None;
        self.escort_turned = false;
        self.entry_held = 0;
        self.preaim = None;
        self.preaim_checked.clear();
        self.preaim_shut.clear();
        self.preaim_turned = false;
        self.quiet_life = false;
        self.since_fight = 0;
        // A new life's view is the spawn's: nothing to hand back.
        self.view_owned = false;
        self.handing_back = false;
        self.cover.end_life();
    }

    /// The live frags the bot remembers ([`Self::keep_frags`]).
    pub(crate) fn frags(&self) -> &[LiveFrag] {
        &self.frags
    }

    /// Remembers the frags of `view` within the bot's reach ([`FLEE_WAIT`]
    /// across, [`FLEE_HEIGHT`] up or down), each where it last saw it, until
    /// it has gone off or the bot is dead or out of the play: the next view
    /// starts from them ([`live_frags`]). The driver does it as it builds the
    /// view. One it knows of is kept at any distance, or it would know anew
    /// where that one rolled to.
    pub(crate) fn keep_frags(&mut self, view: &BotView) {
        self.frags.clear();
        if view.dead || !view.playing {
            return;
        }
        let o = glam::Vec3::from(view.origin);
        let near = |f: &LiveFrag| frag_near(o, [f], FLEE_WAIT).is_some();
        (self.frags).extend(view.frags.iter().filter(|f| f.known || near(f)));
        (self.frags).sort_by(|a, b| a.at.distance(o).total_cmp(&b.at.distance(o)));
        self.frags.truncate(MOST_FRAGS);
    }

    /// Marks this life's frag in the air ([`Self::own_frag`]) in `view` as a
    /// live one at its target, the nearest where the view holds none. The
    /// driver does it as it builds the view, so the way the server plans and
    /// the think run from the same frags. Why: `docs/dev/traps.md`, Bots.
    pub(crate) fn mark_own_frag(&self, view: &mut BotView) {
        let Some((at, _)) = (self.own_frag).filter(|f| f.1 > 0 && view.playing && !view.dead)
        else {
            return;
        };
        let mark = [LiveFrag {
            id: vcod_gsc::EntId(0, 0),
            at: at.into(),
            blast: grenade::MOST_BLAST,
            known: true,
        }];
        let near = |reach| frag_near(view.origin.into(), &mark, reach);
        view.frag_near = view.frag_near.or_else(|| near(FLEE_REACH));
        view.frag_wait = view.frag_wait.or_else(|| near(FLEE_WAIT));
        view.frags.extend(mark);
    }

    /// The tick's usercmd. The driver stamps `server_time` and pushes the
    /// cmd into the client's queue.
    pub(crate) fn think(&mut self, view: &BotView) -> UserCmd {
        self.own_frag = (self.own_frag)
            .filter(|&(_, left)| left > 0 && (view.playing || view.dead))
            .map(|(at, left)| (at, left - 1));
        self.clock = self.clock.wrapping_add(1);
        // Read before any tracking moves the bot's state: the driver's
        // watch-wall probe read this state just ahead of the think.
        self.from_probed = self.sees(eyes::Part::Look)
            && view.enemy_from.is_some()
            && self.reads_watch_walls(view);
        #[cfg(any(test, feature = "testing"))]
        {
            self.aimed = false;
            self.gate_read = None;
        }
        self.track_reach(view);
        self.track_heal(view);
        self.track_recall(view);
        self.track_headway(view);
        // A life begins (read again at the end of the think): its quiet draw.
        let begins = view.playing && !view.dead && (self.round_start || !self.alive);
        if begins {
            self.lives = self.lives.wrapping_add(1);
            self.quiet_life = self.draws_quiet_life();
        }
        // Read before the think moves the objective's state, as the goal was.
        let target = self.objective_target(view);
        self.on_objective =
            self.objective_busy(view) || target.is_some_and(|t| self.at_post(view, &t));
        self.anchor = target.map(|t| Self::anchor_point(&t));
        self.guarded = match target {
            Some(ObjTarget::Guard { at, .. }) if self.on_objective => Some(at),
            _ => None,
        };
        self.exposure = view.exposure;
        self.heal_at = view.survive.heal;
        self.stood = false;
        #[cfg(any(test, feature = "testing"))]
        if STILL_BY.load(std::sync::atomic::Ordering::Relaxed) {
            self.why = self.why_of(view);
        }
        self.hear_near_miss(view);
        self.hear_step(view);
        self.track_preaim(view);
        self.entry_held += u32::from(self.entry_holds(view));
        self.since_fight = if view.enemy.is_some() || view.hurt.is_some() {
            0
        } else {
            self.since_fight.saturating_add(1)
        };
        self.side_ahead = None;
        let mut cmd = self.think_body(view);
        self.duck_crouch(&mut cmd);
        let yaw = (cmd.angles[1] + view.delta_angles[1]) as f32 / ANGLE2SHORT;
        let keys = (cmd.forward, cmd.right);
        fight::keep_off_brink(view, yaw, &mut cmd);
        // The brink's stop or brake is still the fight's keys: no stall.
        if self.fight_left == Some(keys) {
            self.fight_left = Some((cmd.forward, cmd.right));
        }
        // Overlapping a terrain patch the move lets it walk into, a body
        // that ducked could never stand again: mp_cassino's ledge at
        // (5779, -1990, 82) held one prone for 100 s.
        if Self::no_rise(view) {
            cmd.wbuttons &= !(msg::WBUTTON_CROUCH | msg::WBUTTON_PRONE);
            cmd.up = cmd.up.max(0);
        }
        self.count_futile(view, &cmd);
        self.fired = cmd.buttons & msg::BUTTON_ATTACK != 0;
        self.line_blocked = view.enemy.is_some() && view.friend_in_line;
        let living = view.playing && !view.dead;
        self.start_hold = if living && view.enemy.is_none() {
            self.start_hold.saturating_sub(1)
        } else {
            0
        };
        if begins {
            self.round_start = false;
            if view.one_life {
                self.want_yell(yell::Yell::Advance);
                self.start_hold = self.start_draw(view);
            }
        }
        self.alive = living;
        // The walk asks for the contact look only while the bot stands or
        // walks in, so its end is read here, on the state the next tick's
        // contact reads.
        if self.still_looks() && !(self.still_free(view) && self.reads_contact(view)) {
            self.end_still_look();
        }
        self.fight_keys = self.fight_left.take() == Some((cmd.forward, cmd.right));
        let footwork = self.footwork_left.take() == Some((cmd.forward, cmd.right));
        let moves = cmd.forward != 0 || cmd.right != 0;
        self.footwork_yaw =
            (self.fight_keys && footwork && moves && view.on_ground && !view.on_ladder)
                .then_some(yaw);
        #[cfg(any(test, feature = "testing"))]
        if STILL_BY.load(std::sync::atomic::Ordering::Relaxed) {
            self.step_src = self.step_src_of(view, &cmd);
        }
        cmd
    }

    /// Whether the near-miss reaction ([`Bot::duck`]) may act: playing,
    /// on the ground, not on the rungs, a mantle, a mounted gun or a seat.
    fn duck_free(view: &BotView) -> bool {
        view.playing
            && !view.dead
            && view.on_ground
            && !view.on_ladder
            && !view.mantle
            && !view.climbing
            && !view.mounted
            && view.seat.is_none()
    }

    /// With [`Bot::duck`] on, ahead of the brain: a near miss starts the
    /// crouch of a body standing at rest ([`DUCK_REST_SPEED`]),
    /// [`DUCK_TICKS`] plus a draw of [`DUCK_SPREAD`], and turns the
    /// standing watch to the shooter's eye for [`DUCK_LOOK_TICKS`]
    /// ([`Bot::duck_watch`]); the driver burns the outpost it holds. Both
    /// run out by the tick, used or not. A body on the move keeps its pace
    /// (docs/dev/traps.md, "Bots").
    fn hear_near_miss(&mut self, view: &BotView) {
        if !self.duck {
            return;
        }
        if !Self::duck_free(view) {
            self.duck_ticks = 0;
            self.duck_look = None;
            return;
        }
        self.duck_look = self
            .duck_look
            .filter(|l| l.1 > 1)
            .map(|(yaw, n)| (yaw, n - 1));
        let Some(eye) = view.near_miss else {
            return;
        };
        if self.duck_ticks == 0
            && view.eye_height >= vcod_common::pmove::VIEW_STAND
            && view.speed < DUCK_REST_SPEED
        {
            self.duck_ticks = DUCK_TICKS + self.rand_below(DUCK_SPREAD);
        }
        self.duck_look = Some((flat_yaw(view.origin, eye), DUCK_LOOK_TICKS));
    }

    /// With [`Bot::steps`] on, ahead of the brain: a heard step
    /// ([`BotView::step`]) starts a look at it held [`STEP_HOLD_TICKS`] by
    /// skill past the turn's delay, and a later one moves it, at most every
    /// [`STEP_MOVE_TICKS`]. Off the ground's play, or with the arm off, it
    /// ends.
    fn hear_step(&mut self, view: &BotView) {
        if !self.steps {
            self.step_look = None;
            return;
        }
        if !view.playing || view.dead {
            self.step_look = None;
            return;
        }
        let now = self.clock;
        self.step_look = self.step_look.filter(|l| now < l.until);
        let Some(at) = view.step else {
            return;
        };
        let turn = self.skill.noise_turn_ticks;
        let hold = skill::by_level(&STEP_HOLD_TICKS, self.skill.level);
        self.step_look = match self.step_look {
            None => Some(StepLook {
                at,
                until: now + turn + hold,
                heard: now,
                moved: now,
            }),
            Some(l) if now >= l.moved + STEP_MOVE_TICKS => Some(StepLook {
                at,
                until: now + turn + hold,
                moved: now,
                ..l
            }),
            kept => kept,
        };
    }

    /// The yaw toward the heard step once the turn's delay is over
    /// ([`Bot::hear_step`]).
    fn step_yaw(&self, view: &BotView) -> Option<f32> {
        let l = self
            .step_look
            .filter(|l| self.clock >= l.heard + self.skill.noise_turn_ticks)?;
        Some(flat_yaw(view.origin, l.at))
    }

    /// The yaw a still bot watches this think, `None` to keep the walk's
    /// own: toward the contact its side met the enemy at
    /// ([`BotView::contact`]), held [`BOARD_LOOK_HOLD_TICKS`] by skill
    /// ([`Self::start_look`]). A walker's look toward `enemy_from` ends
    /// here: a still bot draws its heading toward it instead. The walk asks
    /// only while the bot stands; [`Self::still_free`] ends it, and so does
    /// [`Self::think`] once the bot neither stands nor walks in
    /// ([`Self::reads_contact`]).
    fn still_yaw(&mut self, view: &BotView) -> Option<f32> {
        let free = self.still_free(view);
        if !free || self.still_look.is_some_and(|l| l.since == FROM_SINCE) {
            self.end_still_look();
        }
        if !free {
            return None;
        }
        if let Some(c) = view.contact {
            self.start_look(c.at, c.since);
        }
        self.look_yaw(view)
    }

    /// The yaw a walker to its post or along its lane ([`Self::walks_in`])
    /// glances toward this think: its side's contact, else where the enemy
    /// comes from, under [`Self::start_look`]'s rules. `glance` maps a yaw
    /// to the one the walk turns to, `None` where it cannot turn to it; a
    /// cue it cannot turn to starts no look, so the bot still looks at it
    /// once still, and a look already held runs out first. `None` keeps
    /// the walk's own look.
    fn walk_look_yaw(
        &mut self,
        view: &BotView,
        glance: impl Fn(f32) -> Option<f32>,
    ) -> Option<f32> {
        if !self.still_free(view) {
            self.end_still_look();
            return None;
        }
        let cue = (view.contact.map(|c| (c.at, c.since)))
            .or_else(|| view.enemy_from.map(|f| (f, FROM_SINCE)));
        if let Some((at, since)) = cue
            && self.starts_look(at, since)
            && glance(flat_yaw(view.origin, at)).is_some()
        {
            self.start_look(at, since);
        }
        self.look_yaw(view).and_then(glance)
    }

    /// A cue first written at another time than the held look's, or
    /// [`BOARD_LOOK_MOVE`] from its spot, starts a look held
    /// [`BOARD_LOOK_HOLD_TICKS`] by skill; the one already looked at starts
    /// none. A walker starts only a look it can turn to
    /// ([`Self::walk_look_yaw`]).
    fn start_look(&mut self, at: [f32; 3], since: i32) {
        if self.starts_look(at, since) {
            let hold = skill::by_level(&BOARD_LOOK_HOLD_TICKS, self.skill.level);
            self.still_look = Some(eyes::StillLook {
                at,
                since,
                until: self.clock + hold,
            });
        }
    }

    /// A cue at `at` first written at `since` is not the held look's
    /// ([`Self::start_look`]).
    fn starts_look(&self, at: [f32; 3], since: i32) -> bool {
        self.still_look.is_none_or(|l| {
            l.since != since || dist_sq(l.at, at) > BOARD_LOOK_MOVE * BOARD_LOOK_MOVE
        })
    }

    /// The flat yaw toward the look under way, if one is.
    fn look_yaw(&self, view: &BotView) -> Option<f32> {
        let l = self.still_look.filter(|l| self.clock < l.until)?;
        Some(flat_yaw(view.origin, l.at))
    }

    /// A still look may run: the look is on, no enemy in view, not planting
    /// or defusing ([`BotView::linked`]) and no recall look under way.
    fn still_free(&self, view: &BotView) -> bool {
        self.sees(eyes::Part::Look)
            && view.playing
            && !view.dead
            && view.enemy.is_none()
            && !view.linked
            && !self.recall.is_some_and(|r| r.look.is_some_and(|n| n > 0))
    }

    /// A still look is under way ([`Self::still_yaw`]).
    fn still_looks(&self) -> bool {
        self.still_look.is_some_and(|l| self.clock < l.until)
    }

    /// Ends a still look under way, keeping its contact as looked at.
    fn end_still_look(&mut self) {
        if let Some(l) = self.still_look.as_mut() {
            l.until = l.until.min(self.clock);
        }
    }

    /// A heard step's look is under way: the driver deals the bot no new
    /// post meanwhile ([`posts::Held::waits`]).
    pub(crate) fn listens(&self) -> bool {
        self.step_look.is_some()
    }

    /// The near miss's crouch over the brain's cmd, unless the brain chose
    /// the stance itself this tick: stood up on purpose ([`Bot::stand`]),
    /// a jump or prone.
    fn duck_crouch(&mut self, cmd: &mut UserCmd) {
        if self.duck_ticks == 0 {
            return;
        }
        self.duck_ticks -= 1;
        if self.stood || cmd.up > 0 || cmd.wbuttons & msg::WBUTTON_PRONE != 0 {
            return;
        }
        cmd.wbuttons |= msg::WBUTTON_CROUCH;
        cmd.up = -127;
    }

    /// The yaw a standing watch looks along while a near miss's look runs
    /// ([`Bot::hear_near_miss`]); the walking heading is left alone.
    fn duck_watch(&self) -> Option<f32> {
        self.duck_look.map(|l| l.0)
    }

    /// Stands the body up on purpose this tick (a sidestep, a give way, a
    /// cover pose, a flight from a frag): the near miss's crouch yields.
    fn stand(&mut self, cmd: &mut UserCmd) {
        cmd.wbuttons &= !(msg::WBUTTON_CROUCH | msg::WBUTTON_PRONE);
        cmd.up = 0;
        self.stood = true;
    }

    /// The hold a one-life round starts with on an objective level
    /// ([`team::START_HOLD`]), drawn off the bot's generator without
    /// moving it, so the brain's own draws stay where they were.
    fn start_draw(&self, view: &BotView) -> u32 {
        if !(self.team_play && self.squad && driver::team_objective(view)) {
            return 0;
        }
        let mut z = self.rng ^ 0x5851_f42d_4c95_7f2d;
        let r = (vcod_common::rng::xorshift(&mut z) >> 33) as u32;
        let (lo, hi) = match view.squad {
            team::Squad::Main => (0, team::START_HOLD),
            team::Squad::Flank => (team::FLANK_HOLD, team::START_HOLD),
            team::Squad::Rear => (team::REAR_HOLD, 2 * team::REAR_HOLD),
        };
        lo + r % (hi - lo)
    }

    /// Out of a fight, the bot still holds at the start of its round; a
    /// carrier handed CoD4's bomb after the draw goes at once.
    fn start_held(&self, view: &BotView) -> bool {
        self.start_hold > 0 && view.enemy.is_none() && !self.carrying(view)
    }

    fn think_body(&mut self, view: &BotView) -> UserCmd {
        #[cfg(any(test, feature = "testing"))]
        {
            self.retake_block = FragBlock::Other;
        }
        self.fire_cooldown = self.fire_cooldown.saturating_sub(1);
        self.sprint_leg = false;
        self.sprint_run = None;
        self.walking = false;
        self.path_view = false;
        for s in &mut self.shunned {
            s.1 -= 1;
        }
        self.shunned.retain(|s| s.1 > 0);
        if view.rocket.is_some() {
            self.tapped = None;
        }
        self.rider.at_armor = false;
        let mut cmd = NULL_USERCMD;
        if view.weapon != 0 {
            self.armed = view.weapon;
        } else if view.weapons_held >> self.armed.min(63) & 1 == 0
            && let Some(w) = view.gun.or(view.rocket).or(view.pistol)
        {
            // Empty hands after a use pickup swapped the armed weapon away:
            // the byte asks for one still carried, or nothing comes up.
            self.armed = w;
        }
        cmd.weapon = self.armed;
        // Death and spectatorship outrank the stage machine: a corpse still
        // in a grenade phase must reach the respawn press below, not sit in
        // `think_cook` forever.
        if view.dead {
            if self.respawn_ticks == 0 {
                self.deaths = self.deaths.wrapping_add(1);
                // Killed with the pin out, it drops the frag live, in all four
                // games (cod11-combat.md 5.1 step 5). On CoD2 and CoD4 the pin
                // follows the key to the frag.
                let live = match self.stage {
                    Stage::Cook { .. } => true,
                    Stage::ToGrenade => !view.frag_put_back,
                    _ => false,
                };
                if live {
                    self.own_frag = Some((view.origin, grenade::OWN_FRAG_TICKS));
                }
            }
            // Not while its own frag is live: the spawn the script picks may
            // lie beside it (traps.md, Bots).
            if self.own_frag.is_none() || self.respawn_ticks < RESPAWN_DELAY - 1 {
                self.respawn_ticks += 1;
            }
            // Whatever the death interrupted, the new life starts clean: no
            // throw resumes on respawn.
            self.stage = Stage::Wander;
            self.end_throw();
            self.disengage();
            self.recall = None;
            self.end_life();
            self.vehicle_life_over();
            // The stock death flow polls the use key only after its own
            // `wait 2` (dm.gsc, `waitRespawnButton`), so a one-shot press
            // lands before any poll reads it; retry every second, the way
            // the probe's target does.
            let since_death = self.respawn_ticks.saturating_sub(RESPAWN_DELAY);
            if self.respawn_ticks >= RESPAWN_DELAY && since_death % RESPAWN_RETRY < 2 {
                cmd.buttons = msg::BUTTON_USE;
            }
            return cmd;
        }
        if !view.playing {
            // Spectator or intermission camera: nothing to press, and no
            // throw carries into the next level or round.
            self.respawn_ticks = 0;
            self.stage = Stage::Wander;
            self.end_throw();
            self.disengage();
            self.recall = None;
            self.end_life();
            return cmd;
        }
        self.respawn_ticks = 0;
        // A seat ends any retreat: the vehicle is the bot's cover now.
        if view.seat.is_some() {
            self.retreat = None;
        }
        // The memory runs in a seat and on the walk to one too: without it a
        // driver's goal was the tick's raw noise, gone on the next, and each
        // flip planned the hull a new route.
        self.remember(view);
        if let Some(cmd) = self.think_vehicle(view, cmd) {
            return cmd;
        }
        if self.wedged(view) && !view.one_life {
            self.kill = Some(Respawn::Stuck);
        }
        // Nothing left to fire: a respawn brings the kit back. A `bas`
        // defender stood dry at its base for twenty minutes, an attacker
        // in its sight. Not while a `bas` bot fetches a weapon lying near.
        self.dry_ticks = if Self::dry(view) {
            self.dry_ticks + 1
        } else {
            0
        };
        if self.dry_ticks >= DRY_TICKS && !view.one_life && self.fetch.is_none() {
            self.dry_ticks = 0;
            self.kill = Some(Respawn::Dry);
        }
        self.obj.live = true;
        self.quiet_ticks = match view.enemy {
            Some(e) => {
                self.seen_speed = e.velocity[0].hypot(e.velocity[1]);
                0
            }
            None => self.quiet_ticks.saturating_add(1),
        };
        let walked = self.walked_to.take();
        self.walked_out = walked.is_some();
        if let Some(bel) = view.bel.as_ref()
            && let Some(m) = self.next_marker(view, bel)
            && (arrived(view.origin, m) || self.marker_short(view, m, walked))
        {
            self.marker_reached = Some(m);
            self.marker_near = None;
        }
        // A switch the weapon machine sits idle on never lands: the rungs
        // hold the hands empty (`ps.weapon` 0) for as long as the body is on
        // them, and a throw that waited there with its keys off hung on
        // mp_ship's hold ladder for 3000 ticks, out of reach of the stall
        // circle below. Give the throw up.
        let want = match self.stage {
            Stage::ToGrenade | Stage::Cook { .. } => view.grenade,
            Stage::BackToRifle { weapon } => Some(weapon),
            Stage::Wander => None,
        };
        self.switch_idle = match want {
            Some(w) if view.weapon != w && view.busy_ms == 0 => self.switch_idle + 1,
            _ => 0,
        };
        if self.switch_idle > SWITCH_IDLE_TICKS {
            self.switch_idle = 0;
            self.stage = Stage::Wander;
            self.end_throw();
        }
        if !matches!(self.stage, Stage::Wander) {
            if let Some(e) = self.throw_enemy(view) {
                self.throw_at = Some(e.origin);
            }
            cmd.angles = self.lob_angles(view);
        }
        // A throw under way runs from a live frag too: one that came back
        // off a wall rolled to a bot standing through the switch back to
        // its rifle.
        let mut staged = match self.stage {
            Stage::ToGrenade => self.think_grenade(view, cmd),
            Stage::Cook { left, spoon } => self.think_cook(view, cmd, left, spoon),
            Stage::BackToRifle { weapon } => self.think_back(view, cmd, weapon),
            Stage::Wander => {
                return self.think_wander(view, cmd);
            }
        };
        let yaw = (staged.angles[1] + view.delta_angles[1]) as f32 / ANGLE2SHORT;
        self.flee(view, &mut staged, yaw, None);
        self.take_view();
        staged
    }

    /// A mistake with chance `p`: no draw from the bot's rng at 0.
    fn slips(&mut self, p: f32) -> bool {
        p > 0.0 && (self.rand() & 0xffff) as f32 / 65536.0 < p
    }

    /// `0..n`, 0 when `n` is 0.
    fn rand_below(&mut self, n: u32) -> u32 {
        if n == 0 { 0 } else { self.rand() as u32 % n }
    }

    /// Test-facing: walk to `p` whatever the brain would want, until
    /// cleared with `None`.
    pub fn force_goal(&mut self, p: Option<[f32; 3]>) {
        self.forced = p;
    }

    /// On the random heading a stuck bot takes ([`BotBody::unsticking`]).
    pub fn unsticking(&self) -> bool {
        self.unstick_ticks > 0
    }

    /// On a leg it sprints when it has the breath ([`BotBody::sprint_leg`]).
    pub fn sprint_leg(&self) -> bool {
        self.sprint_leg
    }

    /// A run tick last think on UO or CoD4, and whether it asked to sprint: on
    /// the ground at the full forward key, no enemy in view and the breath
    /// to sprint. `bot_match`'s sprint share is the held ones of these.
    pub fn sprint_run(&self) -> Option<bool> {
        self.sprint_run
    }

    /// Steered along its waypoint last think ([`BotBody::walking`]).
    pub fn walking(&self) -> bool {
        self.walking
    }

    /// The last think's view was the path's, the walk's need
    /// ([`BotBody::path_view`]).
    pub fn path_view(&self) -> bool {
        self.path_view
    }

    /// A teammate stood in its line to the target last think
    /// ([`BotBody::line_blocked`]).
    pub fn line_blocked(&self) -> bool {
        self.line_blocked
    }

    /// Stood at its objective last think ([`BotBody::on_objective`]).
    pub fn on_objective(&self) -> bool {
        self.on_objective
    }

    /// Switching to its frag or holding it for the throw.
    pub fn in_throw(&self) -> bool {
        matches!(self.stage, Stage::ToGrenade | Stage::Cook { .. })
    }

    /// Grenades let go this game ([`BotBody::throws`]).
    pub fn throws(&self) -> u32 {
        self.throws
    }

    /// Of [`Bot::throws`], those into a held room ([`Bot::room_frag`]).
    pub fn room_throws(&self) -> u32 {
        self.room_throws
    }

    /// Peeks from cover started, those that repeated the spot and pose of
    /// the one before, and hunts that reached their spot or vantage.
    pub fn tactics(&self) -> [u32; 3] {
        [self.cover.peeks, self.cover.repeeks, self.hunts]
    }

    /// A standing body on the ground whose standing box at the feet starts
    /// solid ([`BotView::stand_room`]): once down, crouched or prone, it
    /// could not rise again, so it takes no stance key and no prone deploy.
    fn no_rise(view: &BotView) -> bool {
        !view.stand_room && view.on_ground && view.eye_height >= vcod_common::pmove::VIEW_STAND
    }

    /// Tracking an enemy ([`BotBody::engaged`]), on foot or from a seat.
    pub fn engaged(&self) -> bool {
        self.target.is_some() || self.seated_fight()
    }

    /// The last think's keys were off the path on purpose: a held cover
    /// spot, or the fight's own (its footwork, standing still on the
    /// sights included). Neither the stall circle nor the follower
    /// ([`crate::nav::Follower::keys_off`]) reads them as stuck.
    pub fn keys_off(&self) -> bool {
        self.holds_cover() || self.fight_keys
    }

    /// The client slot of the enemy the bot tracks, reaction delay and all.
    pub fn target_slot(&self) -> Option<usize> {
        self.target.as_ref().map(|t| t.slot)
    }

    /// Whether the last cmd held the trigger.
    pub fn fired(&self) -> bool {
        self.fired
    }
}
/// Ticks a throw's switch may sit with the weapon machine idle and the
/// weapon it asked for not in hand before the throw is given up: a switch
/// lands a server frame or two after the putaway ends.
const SWITCH_IDLE_TICKS: u32 = 20;
use vcod_common::pmove::cmd::ANGLE2SHORT;

/// Whether a body at `origin` (feet) has reached the chest-high `spot`.
fn arrived(origin: [f32; 3], spot: [f32; 3]) -> bool {
    let h = (spot[0] - origin[0]).hypot(spot[1] - origin[1]);
    h < ARRIVE_RADIUS && (spot[2] - origin[2]).abs() < ARRIVE_HEIGHT
}

pub(crate) fn dist_sq(a: [f32; 3], b: [f32; 3]) -> f32 {
    let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    d[0] * d[0] + d[1] * d[1] + d[2] * d[2]
}

/// The flat bearing from `from` to `to`, degrees in 0 to 360.
pub(crate) fn flat_yaw(from: [f32; 3], to: [f32; 3]) -> f32 {
    (to[1] - from[1])
        .atan2(to[0] - from[0])
        .to_degrees()
        .rem_euclid(360.0)
}

/// The flat heading from the body to its waypoint, degrees; none with no
/// waypoint or one straight over or under the body.
pub(crate) fn path_yaw(view: &BotView) -> Option<f32> {
    let w = view.waypoint?;
    let (dx, dy) = (w[0] - view.origin[0], w[1] - view.origin[1]);
    (dx.hypot(dy) > 1.0).then(|| dy.atan2(dx).to_degrees())
}

/// Wire pitch is positive down (protocol doc, "View angles"), so a target
/// below the eye aims positive.
fn aim_angles(view: &BotView, at: [f32; 3]) -> (f32, f32) {
    let l = view.lean_offset;
    let dx = at[0] - (view.origin[0] + l[0]);
    let dy = at[1] - (view.origin[1] + l[1]);
    let dz = at[2] - (view.origin[2] + view.eye_height + l[2]);
    let horiz = (dx * dx + dy * dy).sqrt().max(1.0);
    let pitch = (-dz.atan2(horiz).to_degrees()).clamp(-80.0, 80.0);
    let yaw = dy.atan2(dx).to_degrees();
    (pitch, yaw)
}

/// An absolute (pitch, yaw) as the cmd carries it, net of `delta_angles`:
/// CoD1 and CoD2 truncate, 1.7 rounds off its float delta ([`BotView::delta_deg`]).
pub(crate) fn cmd_angles(view: &BotView, aim: [f32; 2]) -> [i32; 3] {
    if let Some(d) = view.delta_deg {
        let a = |i: usize, aim: f32| cod4::cmd_angle(f64::from(aim) - f64::from(d[i]));
        return [a(0, aim[0]), a(1, aim[1]), a(2, 0.0)];
    }
    [
        deg_short(aim[0]) - view.delta_angles[0],
        deg_short(aim[1]) - view.delta_angles[1],
        -view.delta_angles[2],
    ]
}

/// The shorter signed way round, degrees.
fn yaw_diff(to: f32, from: f32) -> f32 {
    (to - from + 180.0).rem_euclid(360.0) - 180.0
}

fn deg_short(deg: f32) -> i32 {
    (deg * ANGLE2SHORT) as i32
}

#[cfg(test)]
mod tests {
    use super::*;
    use vcod_common::net::msg::{BUTTON_ATTACK, BUTTON_USE};

    pub(super) fn all(_: &str) -> bool {
        true
    }

    /// A shooting bot with no reaction delay, already looking at an enemy
    /// 100 units down +x.
    pub(super) fn engaged(seed: u64) -> (Bot, BotView) {
        let mut bot = Bot::new("allies", true, seed);
        bot.skill.reaction_min = 0;
        bot.skill.reaction_spread = 0;
        let mut v = view();
        v.view = [0.0, 0.0, 0.0];
        v.enemy = Some(EnemyView {
            slot: 3,
            origin: [100.0, 0.0, 124.0],
            eye: [100.0, 0.0, 124.0],
            velocity: [0.0; 3],
            slow: 0,
            beside: 0,
        });
        (bot, v)
    }

    /// A switch to a weapon past the 64-bit held mask (a modded level's
    /// `a <n>`) ends as a weapon not held, with no shift overflow
    /// (BUG-156).
    #[test]
    fn a_switch_past_the_held_mask_ends() {
        let mut bot = Bot::new("allies", true, 1);
        let mut v = view();
        v.playing = true;
        bot.switch_to = Some(70);
        bot.think(&v);
        assert_eq!(bot.switch_to, None);
    }

    /// On the rungs a near miss neither crouches the bot nor turns it.
    #[test]
    fn a_bot_on_a_ladder_ignores_a_near_miss() {
        let mut bot = Bot::new("allies", true, 1);
        bot.duck = true;
        let mut v = view();
        v.on_ladder = true;
        v.near_miss = Some([0.0, 800.0, 124.0]);
        for _ in 0..3 {
            let cmd = bot.think(&v);
            assert_eq!(cmd.wbuttons & msg::WBUTTON_CROUCH, 0);
            assert!(cmd.up >= 0);
        }
        assert_eq!(bot.duck_watch(), None);
    }

    /// A body running at the graph's pace keeps it: a near miss turns its
    /// standing watch but starts no crouch. At rest, the same miss does.
    #[test]
    fn a_running_bot_is_not_crouched_by_a_near_miss() {
        let mut bot = Bot::new("allies", true, 1);
        bot.duck = true;
        let mut v = view();
        v.near_miss = Some([0.0, 800.0, 124.0]);
        v.speed = RUN_SPEED;
        for _ in 0..3 {
            let cmd = bot.think(&v);
            assert_eq!(cmd.wbuttons & msg::WBUTTON_CROUCH, 0);
            assert!(cmd.up >= 0);
        }
        assert_eq!(bot.duck_ticks, 0);
        assert!(bot.duck_watch().is_some());
        v.speed = 0.0;
        let cmd = bot.think(&v);
        assert_ne!(cmd.wbuttons & msg::WBUTTON_CROUCH, 0);
    }

    /// On a mounted gun the gun step owns the keys and the view: no
    /// crouch, no look, no draw off the bot's generator.
    #[test]
    fn a_bot_on_a_mounted_gun_ignores_a_near_miss() {
        let mut bot = Bot::new("allies", true, 1);
        bot.duck = true;
        let rng = bot.rng;
        let mut v = view();
        v.mounted = true;
        v.near_miss = Some([0.0, 800.0, 124.0]);
        bot.hear_near_miss(&v);
        assert_eq!((bot.duck_ticks, bot.duck_look, bot.rng), (0, None, rng));
    }

    /// Dead, spectating, in a seat, on a mounted gun or mantling, a bot
    /// takes no near miss ([`Bot::duck_free`], which also gates the
    /// driver's `near_miss` and so the burn): no crouch, no look, no draw
    /// off its generator, and the crouch it had drawn is dropped.
    #[test]
    fn a_body_not_free_takes_no_near_miss() {
        for case in ["dead", "spectating", "seat", "mounted", "mantle"] {
            let mut bot = Bot::new("allies", true, 1);
            let mut v = view();
            v.near_miss = Some([0.0, 800.0, 124.0]);
            bot.hear_near_miss(&v);
            assert!(
                bot.duck_ticks > 0 && bot.duck_look.is_some(),
                "{case}: free first"
            );
            match case {
                "dead" => v.dead = true,
                "spectating" => v.playing = false,
                "seat" => v.seat = shelling(true).seat,
                "mounted" => v.mounted = true,
                _ => v.mantle = true,
            }
            assert!(!Bot::duck_free(&v), "{case}");
            let rng = bot.rng;
            bot.hear_near_miss(&v);
            let left = (bot.duck_ticks, bot.duck_look, bot.rng);
            assert_eq!(left, (0, None, rng), "{case}");
        }
    }

    /// A bot stepping aside off a teammate in its line stands for it: a
    /// near miss that tick neither crouches it nor holds its keys up.
    #[test]
    fn a_sidestep_is_not_crouched_by_a_near_miss() {
        let (mut bot, mut v) = engaged(1);
        bot.duck = true;
        v.friend_in_line = true;
        v.sidestep = Some([0.0, 100.0, 64.0]);
        v.near_miss = Some([100.0, 0.0, 124.0]);
        for _ in 0..3 {
            let cmd = bot.think(&v);
            assert_eq!(cmd.wbuttons & msg::WBUTTON_CROUCH, 0);
            assert_eq!(cmd.up, 0);
        }
        assert!(bot.duck_ticks > 0, "the crouch was drawn and yields");
    }

    /// A heard step's look starts on the tick heard, holds 90 ticks at
    /// level 1 (60 at level 0, 160 at level 3), and a later step moves it
    /// at most every 10 ticks, each move holding it afresh.
    #[test]
    fn a_heard_step_is_looked_at_for_its_hold() {
        for (level, hold) in [(0, 60), (1, 90), (3, 160)] {
            let mut bot = Bot::new("allies", true, 1);
            bot.skill = Skill::level(level);
            bot.steps = true;
            let turn = bot.skill.noise_turn_ticks;
            let mut v = view();
            v.step = Some([100.0, 0.0, 124.0]);
            bot.think(&v);
            let first = bot.step_look.unwrap();
            assert_eq!(first.until - first.heard, turn + hold, "level {level}");
            v.step = Some([0.0, 100.0, 124.0]);
            for _ in 1..STEP_MOVE_TICKS {
                bot.think(&v);
                assert_eq!(bot.step_look.unwrap().at, first.at, "level {level}");
            }
            bot.think(&v);
            let moved = bot.step_look.unwrap();
            assert_eq!(moved.at, [0.0, 100.0, 124.0]);
            assert_eq!(
                (moved.heard, moved.until),
                (first.heard, first.until + STEP_MOVE_TICKS)
            );
            v.step = None;
            while bot.clock + 1 < moved.until {
                bot.think(&v);
                assert!(bot.listens(), "level {level}");
            }
            bot.think(&v);
            assert!(!bot.listens(), "level {level}: over");
        }
    }

    /// A re-arm (a new level or round) and a death end a heard step's look.
    #[test]
    fn rearm_and_death_clear_the_step_look() {
        let heard = || {
            let mut bot = Bot::new("allies", true, 1);
            bot.steps = true;
            let mut v = view();
            v.step = Some([100.0, 0.0, 124.0]);
            bot.think(&v);
            assert!(bot.listens());
            (bot, v)
        };
        let (mut bot, _) = heard();
        bot.rearm();
        assert!(!bot.listens(), "re-armed");
        let (mut bot, mut v) = heard();
        v.dead = true;
        bot.think(&v);
        assert!(!bot.listens(), "dead");
        // Off and on again: a corpse's last think left none behind.
        let (mut bot, mut v) = heard();
        v.dead = true;
        bot.steps = false;
        bot.think(&v);
        assert!(!bot.listens(), "dead with the arm off");
    }

    /// A re-arm (a new level or round) and a death forget the still look,
    /// so a new life looks at the same contact again.
    #[test]
    fn death_and_restart_clear_the_still_look() {
        let looking = || {
            let (mut bot, mut v) = still_guard(false);
            v.contact = Some(seen_contact([-150.0, 900.0, 64.0], 1000));
            bot.think(&v);
            assert!(bot.still_looks());
            (bot, v)
        };
        let (mut bot, _) = looking();
        bot.rearm();
        assert_eq!(bot.still_look, None, "re-armed");
        let (mut bot, mut v) = looking();
        v.dead = true;
        bot.think(&v);
        assert_eq!(bot.still_look, None, "dead");
        v.dead = false;
        bot.think(&v);
        assert!(bot.still_looks(), "a new life");
    }

    /// A level changed mid-look (`vc_bot_skill`) keeps the point's move
    /// pace: the move reads the think the look last moved on, not the
    /// live skill's hold.
    #[test]
    fn a_skill_change_mid_look_keeps_the_moves_pace() {
        let mut bot = Bot::new("allies", true, 1);
        (bot.skill, bot.steps) = (Skill::level(0), true);
        let mut v = view();
        v.step = Some([100.0, 0.0, 124.0]);
        bot.think(&v);
        let first = bot.step_look.unwrap();
        // `vc_bot_skill` raises the level live: a longer hold than the look's.
        bot.skill = Skill::level(3);
        v.step = Some([0.0, 100.0, 124.0]);
        for _ in 1..STEP_MOVE_TICKS {
            bot.think(&v);
            assert_eq!(bot.step_look.unwrap().at, first.at);
        }
        bot.think(&v);
        assert_eq!(bot.step_look.unwrap().at, [0.0, 100.0, 124.0]);
    }

    /// An arm turned off mid-look ends the look, so a guard holding for it
    /// takes its next post.
    #[test]
    fn an_arm_turned_off_ends_the_step_look() {
        let mut bot = Bot::new("allies", true, 1);
        bot.steps = true;
        let mut v = view();
        v.step = Some([100.0, 0.0, 124.0]);
        bot.think(&v);
        assert!(bot.listens());
        bot.steps = false;
        bot.think(&v);
        assert!(!bot.listens());
    }

    /// With [`Bot::steps`] off a heard step changes nothing: the cmds match
    /// a bot's with no step, standing and walking.
    #[test]
    fn steps_off_is_todays_brain() {
        for walking in [false, true] {
            let mut heard = Bot::new("allies", true, 3);
            let mut quiet = Bot::new("allies", true, 3);
            (heard.steps, quiet.steps) = (false, false);
            let mut v = view();
            if walking {
                v.waypoint = Some([0.0, 500.0, 64.0]);
                v.speed = vcod_common::pmove::SPEED_RUN;
            } else {
                heard.start_hold = 100;
                quiet.start_hold = 100;
            }
            let mut q = v.clone();
            v.step = Some([200.0, 50.0, 124.0]);
            for tick in 0..120 {
                let cmd = heard.think(&v);
                assert_eq!(cmd, quiet.think(&q), "tick {tick}");
                v.view[1] = cmd.angles[1] as f32 / ANGLE2SHORT;
                q.view[1] = v.view[1];
            }
            assert!(!heard.listens());
        }
    }

    /// A wandering bot walks on along its heading: the near miss turns
    /// only the standing watch. Standing (the round's start hold), the
    /// view comes round to the shooter.
    #[test]
    fn a_near_miss_leaves_the_walking_heading_alone() {
        let mut bot = Bot::new("allies", true, 1);
        bot.duck = true;
        bot.heading = 200.0;
        bot.heading_ticks = 30;
        let mut v = view();
        v.near_miss = Some([0.0, 800.0, 124.0]);
        bot.think(&v);
        assert_eq!(bot.heading, 200.0);
        assert!(bot.duck_watch().is_some_and(|w| (w - 90.0).abs() < 0.01));

        let mut bot = Bot::new("allies", true, 1);
        bot.duck = true;
        bot.start_hold = 100;
        let mut yaw = 0.0;
        for _ in 0..10 {
            let cmd = bot.think(&v);
            yaw = (cmd.angles[1] + v.delta_angles[1]) as f32 / ANGLE2SHORT;
        }
        assert!((yaw.rem_euclid(360.0) - 90.0).abs() < 1.0, "{yaw}");
    }

    pub(super) fn view() -> BotView {
        BotView {
            origin: [0.0, 0.0, 64.0],
            eye_height: vcod_common::pmove::VIEW_STAND,
            eye_settled: true,
            view: [0.0, 90.0, 0.0],
            weapon: 10,
            weapons_held: (1 << 10) | (1 << 6),
            clip: 8,
            fire_time_ms: 300,
            has_ads: true,
            playing: true,
            grenade: Some(6),
            grenade_ready: true,
            frag_put_back: true,
            stand_room: true,
            tops_out: false,
            on_ground: true,
            move_scale: 1.0,
            primaries: [10, 0],
            reload_ms: 2500,
            draw_ms: 750,
            loaded: (1 << 10) | (1 << 6),
            ..Default::default()
        }
    }

    /// A view standing in the middle of one bombzone, with a second far off.
    pub(super) fn sd_view(role: ObjRole) -> BotView {
        let mut v = view();
        v.sd = Some(SdView {
            role,
            sites: vec![
                SiteView {
                    mins: [-100.0, -100.0, 0.0],
                    maxs: [100.0, 100.0, 128.0],
                    stand: [0.0, 0.0, 64.0],
                },
                SiteView {
                    mins: [1900.0, -100.0, 0.0],
                    maxs: [2100.0, 100.0, 128.0],
                    stand: [2000.0, 0.0, 64.0],
                },
            ],
            bomb: None,
            bomb_left_ms: None,
            rank: 0,
            lead: true,
            cover: None,
            key: None,
            hot: None,
            retake: None,
            sab: false,
        });
        v
    }

    /// A still guard on its post at (-150, 0), watching the site east of it
    /// (yaw 0), its view on it and its look on; on patrol or not.
    pub(super) fn still_guard(patrol: bool) -> (Bot, BotView) {
        let at = [-150.0, 0.0, 64.0];
        let mut bot = Bot::new("axis", true, 7);
        bot.eyes = true;
        let mut v = sd_view(ObjRole::Defend);
        (v.origin, v.view) = (at, [0.0; 3]);
        v.guard_post = Some(GuardPost {
            at,
            crouch: false,
            look: [0.0, 0.0, 64.0],
            careful: None,
            exact: false,
            patrol: patrol.then_some(Patrol {
                post: at,
                walk: false,
                glance: None,
            }),
            approach: None,
        });
        (bot, v)
    }

    /// An enemy seen at `at`, its contact first written at `since`.
    pub(super) fn seen_contact(at: [f32; 3], since: i32) -> board::Contact {
        board::Contact {
            at,
            kind: board::ContactKind::Seen,
            enemy: Some(3),
            since,
            ms: since,
        }
    }

    /// A view on an `re` level: one objective lying 30 units ahead (its
    /// pickup trigger's middle on the floor), its goal far off.
    pub(super) fn re_view(role: ObjRole) -> BotView {
        let mut v = view();
        v.view = [0.0, 0.0, 0.0];
        v.re = Some(ReView {
            role,
            rank: 0,
            holds_goal: true,
            escort: true,
            objectives: vec![ReObjView {
                pickup: Some([30.0, 0.0, 72.0]),
                goal: [3000.0, 0.0, 64.0],
                goal_clear: 300.0,
                carried: false,
                mine: false,
                carrier_at: None,
                laid: Some([30.0, 0.0, 64.0]),
                returns: None,
                buried: false,
                sides: 0,
            }],
        });
        v
    }

    #[test]
    fn the_goal_is_the_seen_enemy_else_anywhere() {
        let bot = Bot::new("allies", true, 1);
        let mut v = view();
        assert_eq!(bot.goal(&v), Goal::Roam);
        v.enemy = Some(EnemyView {
            slot: 3,
            origin: [500.0, 0.0, 40.0],
            eye: [500.0, 0.0, 40.0],
            velocity: [0.0; 3],
            slow: 0,
            beside: 0,
        });
        assert_eq!(bot.goal(&v), Goal::To([500.0, 0.0, 40.0]));
        v.dead = true;
        assert_eq!(bot.goal(&v), Goal::Hold);
    }

    /// A shooting bot that has just seen an enemy at `at`, moving at
    /// `velocity`, and then lost it.
    pub(super) fn lost(at: [f32; 3], velocity: [f32; 3]) -> (Bot, BotView) {
        let mut bot = Bot::new("allies", true, 1);
        let mut v = view();
        v.enemy = Some(EnemyView {
            slot: 3,
            origin: at,
            eye: at,
            velocity,
            slow: 0,
            beside: 0,
        });
        bot.think(&v);
        v.enemy = None;
        (bot, v)
    }

    /// A switch whose weapon leaves the kit before it lands stops riding
    /// the cmds; the byte would otherwise read as a holster for good.
    #[test]
    fn a_switch_to_a_weapon_no_longer_held_is_dropped() {
        let (mut bot, mut v) = engaged(21);
        v.pistol = Some(2);
        v.weapons_held |= 1 << 2;
        v.loaded |= 1 << 2;
        v.clip = 0;
        assert_eq!(bot.think(&v).weapon, 2);
        v.pistol = None;
        v.weapons_held &= !(1 << 2);
        v.loaded &= !(1 << 2);
        assert_eq!(bot.think(&v).weapon, 10);
    }

    #[test]
    fn a_dead_bot_presses_use_after_a_beat() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.dead = true;
        v.playing = false;
        for _ in 0..RESPAWN_DELAY + 2 {
            let cmd = bot.think(&v);
            if cmd.buttons & BUTTON_USE != 0 {
                return;
            }
        }
        panic!("a dead bot never pressed use");
    }

    /// "Enemy spotted" on a new target, not on one the bot let go of a
    /// moment ago, nor every tick it keeps the same one.
    #[test]
    fn a_new_target_is_yelled_and_a_reacquired_one_is_not() {
        let mut bot = Bot::new("allies", true, 1);
        let mut v = view();
        let at = |slot| EnemyView {
            slot,
            origin: [300.0, 0.0, 40.0],
            eye: [300.0, 0.0, 40.0],
            velocity: [0.0; 3],
            slow: 0,
            beside: 0,
        };
        bot.think(&v);
        bot.take_yell();
        v.enemy = Some(at(3));
        bot.think(&v);
        assert_eq!(bot.take_yell(), Some(yell::Yell::Spotted));
        bot.think(&v);
        assert_eq!(bot.take_yell(), None, "the same target");
        v.enemy = Some(at(4));
        bot.think(&v);
        assert_eq!(bot.take_yell(), Some(yell::Yell::Spotted), "a second enemy");
        // Back to the first, given up on a moment ago.
        v.enemy = Some(at(3));
        bot.think(&v);
        assert_eq!(bot.take_yell(), None, "reacquired");
    }

    /// "Follow me" or "Move in" on the first think alive of a one-life
    /// round: after a death, and after a restart that never killed the
    /// body. Not on a respawn gametype.
    #[test]
    fn a_one_life_round_start_is_yelled() {
        let mut bot = Bot::new("allies", true, 1);
        let mut v = view();
        v.one_life = true;
        bot.think(&v);
        assert_eq!(bot.take_yell(), Some(yell::Yell::Advance));
        bot.think(&v);
        assert_eq!(bot.take_yell(), None, "the same life");
        v.dead = true;
        bot.think(&v);
        v.dead = false;
        bot.think(&v);
        assert_eq!(bot.take_yell(), Some(yell::Yell::Advance), "after a death");
        bot.rearm();
        bot.think(&v);
        assert_eq!(
            bot.take_yell(),
            Some(yell::Yell::Advance),
            "after a restart"
        );
        v.one_life = false;
        v.dead = true;
        bot.think(&v);
        v.dead = false;
        bot.think(&v);
        assert_eq!(bot.take_yell(), None, "a respawn");
    }

    /// An S&D bot away from its site holds still at the start of a round
    /// for a draw of its own (`team::START_HOLD`), the rear guard for
    /// longer; an enemy in sight ends it, and with `Bot::squad` off there
    /// is none.
    #[test]
    fn a_one_life_round_starts_with_a_staggered_hold() {
        let held = |seed: u64, squad: team::Squad, on: bool| {
            let mut bot = Bot::new("allies", true, seed);
            bot.squad = on;
            let mut v = sd_view(ObjRole::Attack);
            v.origin = [1000.0, 800.0, 64.0];
            v.one_life = true;
            v.squad = squad;
            bot.think(&v);
            let n = (0..200)
                .take_while(|_| {
                    let hold = bot.goal(&v) == Goal::Hold;
                    bot.think(&v);
                    hold
                })
                .count() as u32;
            assert_eq!(bot.goal(&v), Goal::To([0.0, 0.0, 64.0]), "then to the site");
            n
        };
        let main: Vec<u32> = (1..=16).map(|s| held(s, team::Squad::Main, true)).collect();
        assert!(main.iter().all(|&n| n < team::START_HOLD), "{main:?}");
        assert!(main.iter().any(|&n| n != main[0]), "each its own: {main:?}");
        for s in 1..=16 {
            let rear = held(s, team::Squad::Rear, true);
            assert!((team::REAR_HOLD..2 * team::REAR_HOLD).contains(&rear));
            let flank = held(s, team::Squad::Flank, true);
            assert!((team::FLANK_HOLD..team::START_HOLD).contains(&flank));
            assert_eq!(held(s, team::Squad::Rear, false), 0);
        }
        let mut bot = Bot::new("allies", true, 1);
        let mut v = sd_view(ObjRole::Attack);
        v.origin = [1000.0, 800.0, 64.0];
        v.one_life = true;
        v.squad = team::Squad::Rear;
        bot.think(&v);
        assert_eq!(bot.goal(&v), Goal::Hold);
        v.enemy = Some(EnemyView {
            slot: 3,
            origin: [1000.0, 1500.0, 64.0],
            eye: [1000.0, 1500.0, 64.0],
            velocity: [0.0; 3],
            slow: 0,
            beside: 0,
        });
        bot.think(&v);
        v.enemy = None;
        assert_ne!(bot.goal(&v), Goal::Hold, "a fight ends the hold");
    }

    /// A burning hull: inside its reach the goal is away from it, fight or
    /// no fight; outside, a point goal inside its reach waits and one past
    /// it stands.
    #[test]
    fn a_bot_keeps_out_of_a_burning_hull() {
        let (mut bot, mut v) = engaged(3);
        v.wrecks = vec![[200.0, 0.0, 64.0]];
        assert_eq!(bot.goal(&v), Goal::Away([200.0, 0.0, 64.0]));
        v.wrecks = vec![[1000.0, 0.0, 64.0]];
        bot.force_goal(Some([900.0, 0.0, 64.0]));
        assert_eq!(bot.goal(&v), Goal::Hold);
        bot.force_goal(Some([500.0, 0.0, 64.0]));
        assert_eq!(bot.goal(&v), Goal::To([500.0, 0.0, 64.0]));
    }

    /// A live frag past the flight's reach with the point goal on its side:
    /// the bot stands until it goes off, past the stall check's ten ticks.
    /// A goal the other way is walked to.
    #[test]
    fn a_bot_waits_for_a_live_frag_on_its_goals_side() {
        let mut bot = Bot::new("allies", true, 1);
        let mut v = view();
        v.frag_wait = Some([450.0, 0.0, 64.0]);
        bot.force_goal(Some([600.0, 0.0, 64.0]));
        assert_eq!(bot.goal(&v), Goal::Hold);
        for _ in 0..20 {
            assert_eq!(bot.think(&v).forward, 0, "it stands");
        }
        bot.force_goal(Some([-600.0, 0.0, 64.0]));
        assert_eq!(bot.goal(&v), Goal::To([-600.0, 0.0, 64.0]));
    }

    /// A hull's blast heard from outside its reach is not remembered, and
    /// a spot remembered before the hull burned is let go: the bot roams
    /// instead of holding short of the hull for the noise's memory.
    #[test]
    fn a_noise_at_a_burning_hull_is_not_remembered() {
        let (mut bot, mut v) = engaged(3);
        v.enemy = None;
        v.noise = Some([1000.0, 0.0, 244.0]);
        bot.think(&v);
        v.noise = None;
        assert_eq!(bot.goal(&v), Goal::To([1000.0, 0.0, 244.0]));
        v.wrecks = vec![[1000.0, 0.0, 64.0]];
        bot.think(&v);
        assert_eq!(bot.goal(&v), Goal::Roam);
        v.noise = Some([1000.0, 0.0, 244.0]);
        bot.think(&v);
        v.noise = None;
        assert_eq!(bot.goal(&v), Goal::Roam);
    }

    /// Base assault with the bot's one base at home and the other side's
    /// standing 2000 units off down +x, a launcher lying in its bunker and
    /// another near the bot.
    pub(super) fn bas_view() -> BotView {
        let mut v = view();
        let base = |at: [f32; 3], ours: bool| BasBaseView {
            at,
            ours,
            breached: false,
            hit: false,
            planted: false,
            blows_in: None,
            charge: None,
            shot: None,
            stands: Vec::new(),
            laid: false,
        };
        v.uo = Some(UoView::Bas(BasView {
            bases: vec![
                base([-2000.0, 0.0, 0.0], true),
                base([2000.0, 0.0, 0.0], false),
            ],
            launchers: vec![[2100.0, 50.0, 8.0], [300.0, 200.0, 8.0]],
            guns: Vec::new(),
            rank: 0,
        }));
        v
    }

    pub(super) fn their_base(v: &mut BotView) -> &mut BasBaseView {
        let Some(UoView::Bas(b)) = v.uo.as_mut() else {
            unreachable!()
        };
        &mut b.bases[1]
    }

    /// In a tank's driver's seat at `bas`: the hull at the origin, its gun's
    /// muzzle 100 ahead and the chase camera 100 behind and 100 up.
    pub(super) fn shelling(traverse: bool) -> BotView {
        let mut v = bas_view();
        v.seat = Some(SeatView {
            seat: 1,
            tank: true,
            origin: [0.0, 0.0, 0.0],
            yaw: 0.0,
            speed: 0.0,
            gun_yaw: Some(0.0),
            driven: true,
            boarding: false,
            gun_speed: 10000.0,
            crowd: Crowd::default(),
            room_behind: false,
            contact_ms: 0,
            level_ms: 0,
            sight: Some(GunSight {
                muzzle: [100.0, 0.0, 60.0],
                dir: [1.0, 0.0, 0.0],
                speed: 10000.0,
                eye: [-100.0, 0.0, 160.0],
            }),
            shell_on: true,
            loaded: true,
            traverse,
            capturing: false,
            short: false,
            off: false,
        });
        v.waypoint = Some([1000.0, 0.0, 0.0]);
        v
    }

    /// `vc_bot_vehicles 0` gets a seated bot out: the keys go, and use
    /// lands on the seat's own exit frame.
    #[test]
    fn vehicles_off_gets_a_seated_bot_out() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = shelling(true);
        assert_eq!(bot.think(&v).buttons & BUTTON_USE, 0, "rides on");
        if let Some(seat) = v.seat.as_mut() {
            seat.off = true;
        }
        let cmd = bot.think(&v);
        assert_eq!((cmd.forward, cmd.right), (0, 0), "the keys go");
        assert_ne!(cmd.buttons & BUTTON_USE, 0, "presses use on frame 0");
    }

    /// A tank's driver drives at the other side's standing base, and with a
    /// shot at it holds the hull, lays the view from the chase camera on
    /// the aim and fires once the server finds the shell's line on the
    /// base, shooting off or on.
    #[test]
    fn a_bas_tank_driver_shells_a_standing_base() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = shelling(true);
        // Facing the target: a seat's view turns at `turn_deg` a tick.
        v.view = [0.0; 3];
        assert_eq!(bot.goal(&v), Goal::To([2000.0, 0.0, 0.0]));
        assert_eq!(bot.think(&v).forward, 127, "drives on");

        their_base(&mut v).shot = Some([2000.0, 0.0, 40.0]);
        assert_eq!(bot.goal(&v), Goal::Hold);
        let cmd = bot.think(&v);
        assert_eq!((cmd.forward, cmd.right, cmd.up), (0, 0, 0), "holds");
        assert_eq!(cmd.buttons & BUTTON_ATTACK, 0, "the line is not on it");
        let want = vehicle::angles_from([-100.0, 0.0, 160.0], [2000.0, 0.0, 40.0]);
        assert_eq!(cmd.angles, cmd_angles(&v, want), "the view from the camera");
        assert!(want[0] > 0.0, "looks down onto the base");

        their_base(&mut v).laid = true;
        assert_ne!(bot.think(&v).buttons & BUTTON_ATTACK, 0, "fires");
        // Breached, the gun has nothing to do there.
        their_base(&mut v).breached = true;
        assert_eq!(bot.think(&v).buttons & BUTTON_ATTACK, 0);
    }

    /// The SU-152's and the Elefant's gun points the hull's way: the
    /// driver holds `upmove`, which turns the hull to the view
    /// (coduo-vehicles.md 2).
    #[test]
    fn a_turretless_tank_turns_its_hull_onto_the_base() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = shelling(false);
        their_base(&mut v).shot = Some([2000.0, 0.0, 40.0]);
        assert_eq!(bot.think(&v).up, 127);
        let mut v = shelling(true);
        their_base(&mut v).shot = Some([2000.0, 0.0, 40.0]);
        assert_eq!(bot.think(&v).up, 0);
    }

    /// A gun that never lies on the base gets the driver out after
    /// `SHELL_WAIT_TICKS`; the 90 s ride clock does not while it shells.
    #[test]
    fn a_tank_whose_line_never_comes_gets_out() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = shelling(true);
        their_base(&mut v).shot = Some([2000.0, 0.0, 40.0]);
        let out = (0..400).find(|f| {
            v.seat.as_mut().unwrap().level_ms = f * 50;
            bot.think(&v).buttons & msg::BUTTON_USE != 0
        });
        assert!(out.is_some_and(|f| f >= 200), "{out:?}");
        let mut bot = Bot::new("allies", false, 1);
        their_base(&mut v).laid = true;
        let out = (0..2400).find(|f| {
            v.seat.as_mut().unwrap().level_ms = f * 50;
            bot.think(&v).buttons & msg::BUTTON_USE != 0
        });
        assert_eq!(out, None, "left a tank laid on the base");
    }

    /// The stock script holds the other side's tank 15 s for its capture:
    /// its new driver sends no keys and does not give it up meanwhile.
    #[test]
    fn a_driver_waits_out_a_tank_capture() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = driving(Crowd::default());
        v.seat.as_mut().unwrap().speed = 0.0;
        v.seat.as_mut().unwrap().capturing = true;
        for f in 0..320 {
            v.seat.as_mut().unwrap().level_ms = f * 50;
            let cmd = bot.think(&v);
            assert_eq!((cmd.forward, cmd.right, cmd.buttons), (0, 0, 0), "tick {f}");
        }
        v.seat.as_mut().unwrap().capturing = false;
        assert_eq!(bot.think(&v).forward, 127, "drives once it is his");
    }

    /// A `bas` bot on its way to fetch a launcher walks to a tank 800 units
    /// off; another vehicle that far it passes by.
    #[test]
    fn a_bas_attacker_takes_a_tank_over_a_launcher() {
        let mut v = bas_view();
        let mut spot = VehicleSpot {
            num: 70,
            origin: [-800.0, 0.0, 0.0],
            yaw: 0.0,
            mins: [-100.0, -50.0, 0.0],
            maxs: [100.0, 50.0, 80.0],
            tank: true,
        };
        v.vehicles = vec![spot];
        let mut b = Bot::new("allies", false, 1);
        b.think(&v);
        assert_eq!(b.goal(&v), Goal::To([-800.0, 0.0, 0.0]));
        spot.tank = false;
        v.vehicles = vec![spot];
        let mut b = Bot::new("allies", false, 1);
        b.think(&v);
        assert_eq!(b.goal(&v), Goal::To([300.0, 200.0, 8.0]), "the launcher");
    }

    pub(super) fn driving(crowd: Crowd) -> BotView {
        let mut v = view();
        v.waypoint = Some([1000.0, 0.0, 64.0]);
        v.seat = Some(SeatView {
            seat: 1,
            tank: true,
            origin: [0.0, 0.0, 64.0],
            yaw: 0.0,
            speed: 100.0,
            gun_yaw: Some(0.0),
            driven: true,
            boarding: false,
            gun_speed: 10000.0,
            crowd,
            room_behind: true,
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
        v
    }

    /// A jeep's driver steers off its route at an enemy on foot ahead, and
    /// keeps the route for one behind it.
    #[test]
    fn a_jeep_driver_runs_an_enemy_ahead_over() {
        let mut v = driving(Crowd::default());
        let seat = v.seat.as_mut().unwrap();
        (seat.tank, seat.gun_yaw, seat.gun_speed) = (false, None, 0.0);
        let mut bot = Bot::new("allies", false, 1);
        assert_eq!(bot.think(&v).right, 0, "the route");
        v.enemy = engaged(1).1.enemy;
        v.enemy.as_mut().unwrap().origin = [300.0, 200.0, 64.0];
        let cmd = bot.think(&v);
        assert_eq!((cmd.forward, cmd.right), (127, -127), "toward him");
        v.enemy.as_mut().unwrap().origin = [-300.0, 0.0, 64.0];
        assert_eq!(bot.think(&v).right, 0, "behind: the route");
    }

    /// A driver remembers a noise as a bot on foot does: its goal holds on
    /// the ticks the noise is not heard, and the hull's route with it.
    #[test]
    fn a_driver_keeps_a_noise_it_heard_as_its_goal() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = driving(Crowd::default());
        v.noise = Some([2000.0, 500.0, 64.0]);
        bot.think(&v);
        v.noise = None;
        assert_eq!(bot.goal(&v), Goal::To([2000.0, 500.0, 64.0]));
    }

    #[test]
    fn a_driver_holds_for_a_teammate_in_its_way_and_then_backs_off() {
        let mut bot = Bot::new("allies", false, 1);
        assert_eq!(bot.think(&driving(Crowd::default())).forward, 127);
        let ahead = Crowd {
            ahead: true,
            ..Crowd::default()
        };
        let cmd = bot.think(&driving(ahead));
        assert_eq!((cmd.forward, cmd.right), (0, 0));
        let backs = (0..60).find(|_| bot.think(&driving(ahead)).forward < 0);
        assert!(backs.is_some(), "the driver never backed off");
        // One behind as well: it waits.
        let mut bot = Bot::new("allies", false, 1);
        let both = Crowd {
            ahead: true,
            behind: true,
            ..Crowd::default()
        };
        assert!((0..100).all(|_| bot.think(&driving(both)).forward == 0));
    }

    #[test]
    fn a_tank_turning_in_place_holds_for_a_teammate_at_its_side() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = driving(Crowd::default());
        v.waypoint = Some([0.0, 1000.0, 64.0]);
        let cmd = bot.think(&v);
        assert_eq!((cmd.forward, cmd.right), (0, -127), "a turn in place");
        v.seat.as_mut().unwrap().crowd.beside = true;
        assert_eq!(bot.think(&v).right, 0);
    }

    /// Hemmed in at a back corner, a turn in place rolls on ahead when the
    /// way ahead is clear (seed 1 of `uo_bots_fight_and_sprint_in_tdm`).
    #[test]
    fn a_turn_held_from_behind_rolls_on_ahead() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = driving(Crowd {
            beside: true,
            behind: true,
            ..Crowd::default()
        });
        v.waypoint = Some([0.0, 1000.0, 64.0]);
        let rolls = (0..60).find(|_| bot.think(&v).forward > 0);
        assert!(rolls.is_some(), "the hull never rolled on");
    }

    /// At a route's end short of a goal the hull cannot reach, the driver
    /// gets out at once; at a route's end on its goal it sits out the idle
    /// wait first.
    #[test]
    fn a_driver_short_of_a_goal_it_cannot_reach_gets_out() {
        let out = |short: bool| {
            let mut bot = Bot::new("allies", false, 1);
            let mut v = driving(Crowd::default());
            v.waypoint = None;
            let seat = v.seat.as_mut().unwrap();
            seat.speed = 0.0;
            seat.short = short;
            (0..200).find(|i| {
                v.seat.as_mut().unwrap().level_ms = *i * 50;
                bot.think(&v).buttons & msg::BUTTON_USE != 0
            })
        };
        assert!(out(true).is_some_and(|i| i < 4), "{:?}", out(true));
        assert!(out(false).is_some_and(|i| i >= 100), "{:?}", out(false));
    }

    /// A driver whose route ran out by a `dom` zone, short of its stand or
    /// in the zone, gets out once the hull stops and walks it; out of the
    /// objective's goal it sits out the idle wait.
    #[test]
    fn a_driver_at_the_end_of_its_route_by_the_objective_gets_out() {
        let out = |at: [f32; 3], dom: bool, speed: f32| {
            let mut bot = Bot::new("allies", true, 1);
            let mut v = driving(Crowd::default());
            v.origin = at;
            v.waypoint = None;
            v.seat.as_mut().unwrap().speed = speed;
            v.uo = dom.then(|| {
                UoView::Dom(DomView {
                    flags: vec![DomFlagView {
                        site: SiteView {
                            mins: [100.0, -100.0, 0.0],
                            maxs: [300.0, 100.0, 128.0],
                            stand: [200.0, 0.0, 0.0],
                        },
                        ours: false,
                        contested: false,
                        losing: false,
                    }],
                    rank: 0,
                    koth: false,
                })
            });
            (0..200).find(|i| {
                v.seat.as_mut().unwrap().level_ms = *i * 50;
                bot.think(&v).buttons & BUTTON_USE != 0
            })
        };
        let short = out([0.0, 0.0, 64.0], true, 0.0);
        assert!(short.is_some_and(|i| i < 4), "short of the zone: {short:?}");
        let inside = out([200.0, 0.0, 64.0], true, 0.0);
        assert!(inside.is_some_and(|i| i < 4), "in the zone: {inside:?}");
        let rolling = out([0.0, 0.0, 64.0], true, 100.0);
        assert!(rolling.is_none_or(|i| i >= 100), "rolling: {rolling:?}");
        let roam = out([0.0, 0.0, 64.0], false, 0.0);
        assert!(roam.is_some_and(|i| i >= 100), "a roam's end: {roam:?}");
    }

    /// A tank whose route ran out by a lost enemy's spot, out of a body's
    /// arrival there, gives the spot up at once rather than sit idle by it.
    #[test]
    fn a_driver_at_the_end_of_its_route_by_a_lost_enemys_spot_gives_it_up() {
        let mut bot = Bot::new("allies", true, 1);
        let mut v = driving(Crowd::default());
        v.enemy = Some(EnemyView {
            slot: 3,
            origin: [150.0, 0.0, 64.0],
            eye: [150.0, 0.0, 64.0],
            velocity: [0.0; 3],
            slow: 0,
            beside: 0,
        });
        bot.think(&v);
        v.enemy = None;
        v.waypoint = None;
        v.seat.as_mut().unwrap().speed = 0.0;
        assert_eq!(bot.goal(&v), Goal::To([150.0, 0.0, 64.0]));
        bot.think(&v);
        assert_eq!(bot.goal(&v), Goal::Roam, "the hull sat by the spot");
    }

    /// A hull wedged on something bounces off it, so its speed never
    /// reads stalled: its unbroken contact backs it off, and gets the
    /// driver out before the seven seconds that destroy it (seed 9).
    #[test]
    fn a_driver_backs_off_and_then_leaves_a_hull_wedged_in_contact() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = driving(Crowd::default());
        v.seat.as_mut().unwrap().contact_ms = 2600;
        assert!((0..2).any(|_| bot.think(&v).forward < 0), "no back-off");
        v.seat.as_mut().unwrap().contact_ms = 5000;
        let out = (0..4).any(|_| bot.think(&v).buttons & msg::BUTTON_USE != 0);
        assert!(out, "the driver stays in");
    }

    /// A four-wheel's driver with the waypoint behind, at rest.
    fn jeep_backing(room_behind: bool) -> BotView {
        let mut v = driving(Crowd::default());
        v.waypoint = Some([-1000.0, 300.0, 64.0]);
        let seat = v.seat.as_mut().unwrap();
        (seat.tank, seat.gun_yaw, seat.gun_speed, seat.speed) = (false, None, 0.0, 0.0);
        seat.room_behind = room_behind;
        v
    }

    /// A four-wheel with its waypoint far behind backs round on the
    /// opposite lock when the way back is clear, and drives round it when
    /// not.
    #[test]
    fn a_four_wheel_backs_round_toward_a_waypoint_behind_it() {
        let cmd = Bot::new("allies", false, 1).think(&jeep_backing(true));
        // Behind on the left: rolling back, the right lock swings the bonnet left.
        assert_eq!((cmd.forward, cmd.right), (-127, 127));
        let cmd = Bot::new("allies", false, 1).think(&jeep_backing(false));
        assert_eq!((cmd.forward, cmd.right), (127, -127));
    }

    /// A four-wheel whose contact runs on while it backs round backs off
    /// forward.
    #[test]
    fn a_four_wheel_in_contact_backing_round_backs_off_forward() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = jeep_backing(true);
        v.seat.as_mut().unwrap().contact_ms = 2600;
        assert_eq!(bot.think(&v).forward, -127);
        assert_eq!(bot.think(&v).forward, 127);
    }

    /// A gunner with nobody to shoot gets out of a hull that makes no
    /// headway with its driver, not after him (seed 45 of
    /// `uo_bots_fight_and_sprint_in_tdm`).
    #[test]
    fn a_gunner_leaves_a_ride_that_makes_no_headway() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = driving(Crowd::default());
        let seat = v.seat.as_mut().unwrap();
        seat.seat = 2;
        // Shuffling back and forth at speed, never 300 units from the start.
        let out = (0..200).find(|i| {
            let seat = v.seat.as_mut().unwrap();
            seat.origin[0] = if i % 40 < 20 { 0.0 } else { 150.0 };
            seat.level_ms = *i * 50;
            bot.think(&v).buttons & msg::BUTTON_USE != 0
        });
        assert!(out.is_some_and(|i| i > 150), "{out:?}");
        // A ride on the move keeps him.
        let mut bot = Bot::new("allies", false, 1);
        let out = (0..200).find(|i| {
            let seat = v.seat.as_mut().unwrap();
            seat.origin[0] = *i as f32 * 10.0;
            seat.level_ms = *i * 50;
            bot.think(&v).buttons & msg::BUTTON_USE != 0
        });
        assert_eq!(out, None);
    }

    /// A tank's ground made counts from where a fight's hold left it: the
    /// way back across an older spot is no headway (seed 25).
    #[test]
    fn a_tank_counts_its_headway_from_where_a_fight_held_it() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = driving(Crowd::default());
        let at = |v: &mut BotView, x: f32, f: i32| {
            let seat = v.seat.as_mut().unwrap();
            seat.origin[0] = x;
            seat.level_ms = f * 50;
        };
        for f in 0..150 {
            at(&mut v, -100.0 + (f % 2) as f32, f);
            bot.think(&v);
        }
        at(&mut v, 250.0, 150);
        v.enemy = Some(EnemyView {
            slot: 3,
            origin: [900.0, 0.0, 64.0],
            eye: [900.0, 0.0, 64.0],
            velocity: [0.0; 3],
            slow: 0,
            beside: 0,
        });
        bot.think(&v);
        v.enemy = None;
        let out = (151..200).find(|&f| {
            at(&mut v, if f % 2 == 0 { 250.0 } else { 0.0 }, f);
            bot.think(&v).buttons & msg::BUTTON_USE != 0
        });
        assert!(out.is_some_and(|f| f < 175), "{out:?}");
    }

    /// Leaving riders press use on their own seat's frames: two never get
    /// out of one vehicle on one frame (seed 15).
    #[test]
    fn riders_leave_a_vehicle_on_frames_of_their_own() {
        let presses = |seat: usize| -> Vec<i32> {
            let mut bot = Bot::new("allies", false, 1);
            let mut v = driving(Crowd::default());
            v.seat.as_mut().unwrap().seat = seat;
            v.seat.as_mut().unwrap().contact_ms = 5000;
            (0..12)
                .filter(|&f| {
                    v.seat.as_mut().unwrap().level_ms = f * 50;
                    bot.think(&v).buttons & msg::BUTTON_USE != 0
                })
                .collect()
        };
        let (d, g) = (presses(1), presses(2));
        assert!(!d.is_empty() && !g.is_empty());
        assert!(d.iter().all(|f| !g.contains(f)), "{d:?} {g:?}");
    }

    /// A tank turning in place between walls shrugs a few degrees each
    /// way: a window that turned it under 15 degrees backs it off.
    #[test]
    fn a_tank_that_cannot_turn_in_place_backs_off() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = driving(Crowd::default());
        v.waypoint = Some([0.0, 1000.0, 64.0]);
        v.seat.as_mut().unwrap().speed = 0.0;
        let backs = (0..40).find(|_| bot.think(&v).forward < 0);
        assert!(backs.is_some(), "the turn in place never backed off");
        // Turning, it does not.
        let mut bot = Bot::new("allies", false, 1);
        let backs = (0..40).find(|i| {
            v.seat.as_mut().unwrap().yaw = -2.0 * *i as f32;
            bot.think(&v).forward < 0
        });
        assert_eq!(backs, None);
    }

    /// A gunner whose driver's seat stands empty asks for it with
    /// `prevvehslot`, every 2 s for three tries, and gets out only once
    /// they are spent; a jeep's gunner with an enemy to shoot stays on the
    /// gun.
    #[test]
    fn a_gunner_moves_to_an_empty_drivers_seat() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = driving(Crowd::default());
        let seat = v.seat.as_mut().unwrap();
        (seat.seat, seat.driven, seat.speed) = (2, false, 0.0);
        let mut asked = Vec::new();
        let out = (0..300).find(|&i| {
            v.seat.as_mut().unwrap().level_ms = i * 50;
            let cmd = bot.think(&v);
            if bot.take_seat_change() == Some("prevvehslot") {
                asked.push(i);
            }
            cmd.buttons & msg::BUTTON_USE != 0
        });
        assert_eq!(asked, [0, 40, 80]);
        assert!(out.is_some_and(|i| i > 80), "{out:?}");
        let mut bot = Bot::new("allies", false, 1);
        let seat = v.seat.as_mut().unwrap();
        (seat.tank, seat.gun_speed) = (false, 0.0);
        v.enemy = engaged(1).1.enemy;
        bot.think(&v);
        assert_eq!(bot.take_seat_change(), None);
    }

    /// A gunner 6.5 s in a hull that made no ground gets out when the
    /// driver's seat empties rather than take a wheel its headway window
    /// would get it out of past the change's hold.
    #[test]
    fn a_gunner_with_its_rides_headway_spent_leaves_the_empty_wheel() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = driving(Crowd::default());
        v.seat.as_mut().unwrap().seat = 2;
        let out = (0..300).find(|&i| {
            let seat = v.seat.as_mut().unwrap();
            seat.level_ms = i * 50;
            if i == 130 {
                (seat.driven, seat.speed) = (false, 0.0);
            }
            let cmd = bot.think(&v);
            assert_eq!(bot.take_seat_change(), None, "asked on tick {i}");
            cmd.buttons & msg::BUTTON_USE != 0
        });
        assert!(out.is_some_and(|i| i > 130), "{out:?}");
    }

    /// A turn in place is judged from where the hull stopped rolling: a
    /// tank braking from a drive while its spin comes round, then turning
    /// freely, is no stall.
    #[test]
    fn a_tank_turning_in_place_from_a_drive_is_judged_once_it_stops() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = driving(Crowd::default());
        v.waypoint = Some([0.0, 1000.0, 64.0]);
        for i in 0..60 {
            let seat = v.seat.as_mut().unwrap();
            // 200 units/s down to a stop on tick 15, yawing the wrong way
            // until 12 and then 1.5 degrees a tick its key's way.
            seat.speed = (200.0 - 14.0 * i as f32).max(0.0);
            seat.yaw = if i < 12 {
                -(i as f32)
            } else {
                -12.0 + 1.5 * (i - 12) as f32
            };
            let cmd = bot.think(&v);
            assert_eq!(cmd.right, -127, "tick {i}");
            assert!(cmd.forward >= 0, "backed off on tick {i}");
        }
    }

    /// A turn in place that strikes a wall is judged on its ticks in
    /// contact: the free swing before it does not carry the window, and the
    /// tank backs off 1.5 s into the contact, not at 2.5 s.
    #[test]
    fn a_tank_whose_turn_a_wall_stops_backs_off_before_its_contact_runs_out() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = driving(Crowd::default());
        v.waypoint = Some([0.0, 1000.0, 64.0]);
        let backs = (0..60).find(|&i| {
            let seat = v.seat.as_mut().unwrap();
            seat.speed = 0.0;
            // 2.5 degrees a tick until the wall on tick 8, then a creep.
            seat.yaw = if i < 8 {
                2.5 * i as f32
            } else {
                17.5 + 0.1 * (i - 7) as f32
            };
            seat.contact_ms = 50 * (i - 7).max(0);
            bot.think(&v).forward < 0
        });
        // Judged on tick 37, backing on the next.
        assert_eq!(backs, Some(38));
        // Grinding round along the wall at 18 degrees a window, it turns on
        // to the contact's 2.5 s.
        let mut bot = Bot::new("allies", false, 1);
        let backs = (0..60).find(|&i| {
            let seat = v.seat.as_mut().unwrap();
            seat.yaw = 0.6 * i as f32;
            seat.contact_ms = 50 * (i + 1);
            bot.think(&v).forward < 0
        });
        assert_eq!(backs, Some(50));
    }

    /// A tank whose keys flip between turning and driving against a wall,
    /// its waypoint swinging across both edges of `TURN_IN_PLACE`, is judged
    /// on its contact ticks whatever the keys: it backs off 1.5 s into the
    /// contact, not at 2.5 s.
    #[test]
    fn a_tank_flipping_between_turn_and_drive_against_a_wall_backs_off() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = driving(Crowd::default());
        let mut keys = Vec::new();
        let backs = (0..60).find(|&i| {
            let want = if i / 5 % 2 == 0 { 55f32 } else { 25.0 }.to_radians();
            v.waypoint = Some([1000.0 * want.cos(), 1000.0 * want.sin(), 64.0]);
            let seat = v.seat.as_mut().unwrap();
            seat.speed = 0.0;
            seat.contact_ms = 50 * (i + 1);
            let cmd = bot.think(&v);
            keys.push(cmd.forward);
            cmd.forward < 0
        });
        assert!(keys.contains(&0) && keys.contains(&127), "{keys:?}");
        assert_eq!(backs, Some(30));
    }

    /// A tank turns in place past `TURN_IN_PLACE` and drives on only once
    /// within `TURN_IN_PLACE_END`: a wall bouncing its nose a few degrees
    /// each way of the first edge no longer flips its keys.
    #[test]
    fn a_tank_turning_in_place_drives_on_only_well_inside_the_edge() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = driving(Crowd::default());
        let want = 50f32.to_radians();
        v.waypoint = Some([1000.0 * want.cos(), 1000.0 * want.sin(), 64.0]);
        let keys: Vec<i8> = [-3.0, 3.0, -3.0, 3.0, 21.0, 3.0, -3.0]
            .into_iter()
            .map(|yaw| {
                let seat = v.seat.as_mut().unwrap();
                (seat.yaw, seat.speed) = (yaw, 0.0);
                bot.think(&v).forward
            })
            .collect();
        assert_eq!(keys, [0, 0, 0, 0, 127, 127, 0]);
    }

    /// A tank driving along a wall in contact, 60 units in a window, is no
    /// stall: it backs off only at the contact's 2.5 s. One held to 30
    /// units backs off on its window.
    #[test]
    fn a_tank_sliding_along_a_wall_in_contact_is_no_stall() {
        let backs = |step: f32| {
            let mut bot = Bot::new("allies", false, 1);
            let mut v = driving(Crowd::default());
            (0..60).find(|&i| {
                let seat = v.seat.as_mut().unwrap();
                seat.origin[0] = step * i as f32;
                seat.contact_ms = 50 * (i + 1);
                bot.think(&v).forward < 0
            })
        };
        assert_eq!(backs(2.0), Some(50));
        assert_eq!(backs(1.0), Some(30));
    }

    /// A four-wheel keeps the drive's own window in contact: one that ran
    /// free into a wall backs off when that window closes, where a tank's
    /// contact window closes first.
    #[test]
    fn a_four_wheel_in_contact_is_judged_on_its_drive_window() {
        let backs = |tank: bool| {
            let mut bot = Bot::new("allies", false, 1);
            let mut v = driving(Crowd::default());
            let seat = v.seat.as_mut().unwrap();
            (seat.tank, seat.gun_yaw, seat.gun_speed) = (tank, tank.then_some(0.0), 0.0);
            (0..80).find(|&i| {
                let seat = v.seat.as_mut().unwrap();
                // 3 units a tick until the wall on tick 20.
                seat.origin[0] = 3.0 * i.min(20) as f32;
                seat.contact_ms = 50 * (i - 19).max(0);
                bot.think(&v).forward < 0
            })
        };
        assert_eq!(backs(true), Some(50));
        assert_eq!(backs(false), Some(60));
    }

    /// A drive into a wall blocked again after a back-off that made no
    /// ground backs off again: only a blocked turn in place gets the crew
    /// out early.
    #[test]
    fn a_tank_whose_drive_a_wall_blocks_again_backs_off_again() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = driving(Crowd::default());
        v.seat.as_mut().unwrap().speed = 0.0;
        let cmds: Vec<UserCmd> = (0..96)
            .map(|i| {
                let seat = v.seat.as_mut().unwrap();
                (seat.contact_ms, seat.level_ms) = (50 * (i + 1), 50 * i);
                bot.think(&v)
            })
            .collect();
        assert!(cmds[30].forward < 0 && cmds[90].forward < 0);
        assert!(cmds.iter().all(|c| c.buttons & msg::BUTTON_USE == 0));
    }

    /// A back-off that ends with the hull still in contact is followed by
    /// its turn, not by another back-off at once: the contact back-off
    /// counts from where the last one ended.
    #[test]
    fn a_tank_still_in_contact_after_a_back_off_tries_its_turn_again() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = driving(Crowd::default());
        v.waypoint = Some([0.0, 1000.0, 64.0]);
        v.seat.as_mut().unwrap().speed = 0.0;
        // A turn that a wall holds from its first tick: backed off at 1.5 s
        // of contact, it ends the back-off 90 units back at 3 s still in
        // contact.
        let keys: Vec<i8> = (0..91)
            .map(|i| {
                let seat = v.seat.as_mut().unwrap();
                seat.contact_ms = 50 * (i + 1);
                let forward = bot.think(&v).forward;
                if forward < 0 {
                    v.seat.as_mut().unwrap().origin[0] -= 3.0;
                }
                forward
            })
            .collect();
        assert!(keys[..30].iter().all(|&f| f == 0), "{keys:?}");
        assert!(keys[30..60].iter().all(|&f| f < 0), "{keys:?}");
        assert!(keys[60..90].iter().all(|&f| f == 0), "{keys:?}");
        assert!(keys[90] < 0, "{keys:?}");
    }

    /// A tank whose turn a wall holds, and whose back-off made no ground in
    /// contact all along, is wedged front and back: its driver gets out on
    /// the next blocked turn, short of the 5 s of contact that gets every
    /// rider out.
    #[test]
    fn a_tank_wedged_front_and_back_gets_out_on_its_next_blocked_turn() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = driving(Crowd::default());
        v.waypoint = Some([0.0, 1000.0, 64.0]);
        v.seat.as_mut().unwrap().speed = 0.0;
        let out = (0..120).find(|&i| {
            let seat = v.seat.as_mut().unwrap();
            (seat.contact_ms, seat.level_ms) = (50 * (i + 1), 50 * i);
            bot.think(&v).buttons & msg::BUTTON_USE != 0
        });
        // Judged on tick 89, out on its frame, a second before the 5 s.
        assert_eq!(out, Some(92));
    }

    /// A stall window is judged by the keys it opened under: a tank that
    /// turns in place and then drives off is no stall when the window
    /// closes on its first units of ground.
    #[test]
    fn a_tank_that_pivots_and_then_drives_off_is_no_stall() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = driving(Crowd::default());
        v.waypoint = Some([0.0, 1000.0, 64.0]);
        v.seat.as_mut().unwrap().speed = 0.0;
        for i in 0..60 {
            let cmd = bot.think(&v);
            assert!(cmd.forward >= 0, "backed off on tick {i}");
            let seat = v.seat.as_mut().unwrap();
            seat.yaw -= 3.0 * f32::from(cmd.right.signum());
            if cmd.forward > 0 {
                let (s, c) = seat.yaw.to_radians().sin_cos();
                seat.origin[0] += 2.0 * c;
                seat.origin[1] += 2.0 * s;
            }
        }
    }

    fn armored(at: [f32; 3]) -> BotView {
        let mut v = view();
        v.rocket = Some(20);
        v.weapons_held |= 1 << 20;
        v.loaded |= 1 << 20;
        v.armor = Some(ArmorView {
            num: 90,
            centre: at,
            velocity: [0.0; 3],
            crew: 1 << 5,
            shot_speed: 2800.0,
            friend_in_line: false,
            muzzle_clear: true,
            rest_clear: true,
            shell_on: true,
        });
        let (pitch, yaw) = aim_angles(&v, at);
        v.view = [pitch, yaw, 0.0];
        v
    }

    #[test]
    fn a_bot_with_a_launcher_draws_it_and_fires_at_an_enemy_vehicle() {
        let mut bot = Bot::new("allies", true, 1);
        let v = armored([800.0, 300.0, 100.0]);
        let cmd = bot.think(&v);
        assert_eq!(cmd.weapon, 20, "the launcher is not drawn");
        assert_eq!(cmd.buttons & BUTTON_ATTACK, 0);
        let mut v = armored([800.0, 300.0, 100.0]);
        v.weapon = 20;
        v.clip = 1;
        let cmd = bot.think(&v);
        assert_ne!(cmd.buttons & BUTTON_ATTACK, 0, "no rocket at the hull");
        assert_eq!((cmd.forward, cmd.right), (0, 0));
        assert_eq!(bot.rockets_at_armor(), 1);
        // A teammate across the line holds it.
        let mut bot = Bot::new("allies", true, 1);
        v.armor.as_mut().unwrap().friend_in_line = true;
        assert_eq!(bot.think(&v).buttons & BUTTON_ATTACK, 0);
    }

    /// A wall in the cone by the muzzle holds the rocket, and the feet keep
    /// walking: the view lies on the hull and the keys still run the path.
    #[test]
    fn a_launcher_with_a_wall_by_its_muzzle_holds_its_rocket() {
        let mut bot = Bot::new("allies", true, 1);
        let mut v = armored([800.0, 300.0, 100.0]);
        v.weapon = 20;
        v.clip = 1;
        let a = v.armor.as_mut().unwrap();
        (a.muzzle_clear, a.rest_clear) = (false, false);
        v.waypoint = Some([0.0, 400.0, 0.0]);
        let cmd = bot.think(&v);
        assert_eq!(cmd.buttons & BUTTON_ATTACK, 0, "fired into the wall");
        assert_ne!((cmd.forward, cmd.right), (0, 0), "stood still behind it");
        assert_eq!(bot.rockets_at_armor(), 0);
    }

    /// The feet's own walk opens the hip cone onto the ground by the
    /// muzzle: a bot whose cone would lie clear at rest stands still until
    /// it does, and fires then.
    #[test]
    fn a_launcher_whose_cone_settles_clear_stands_for_it_and_fires() {
        let mut bot = Bot::new("allies", true, 1);
        let mut v = armored([800.0, 300.0, 100.0]);
        v.weapon = 20;
        v.clip = 1;
        v.armor.as_mut().unwrap().muzzle_clear = false;
        v.waypoint = Some([0.0, 400.0, 0.0]);
        let cmd = bot.think(&v);
        assert_eq!((cmd.forward, cmd.right), (0, 0), "walked the cone open");
        assert_eq!(cmd.buttons & BUTTON_ATTACK, 0, "fired into the ground");
        v.armor.as_mut().unwrap().muzzle_clear = true;
        assert_ne!(bot.think(&v).buttons & BUTTON_ATTACK, 0, "no rocket");
    }

    /// A view of a hull in the launcher's line, the launcher in hand and
    /// loaded, with the walk going across it.
    fn launching() -> BotView {
        let mut v = armored([800.0, 300.0, 100.0]);
        (v.weapon, v.clip, v.on_ground) = (20, 1, true);
        v.waypoint = Some([0.0, 400.0, 0.0]);
        v
    }

    /// Behind a teammate in the rocket's line a bot walks on, its view on the
    /// hull: standing, it would wait there as long as he does.
    #[test]
    fn a_launcher_behind_a_teammate_walks_on() {
        let mut bot = Bot::new("allies", true, 1);
        let mut v = launching();
        v.armor.as_mut().unwrap().friend_in_line = true;
        for tick in 0..8 {
            let cmd = bot.think(&v);
            assert_ne!((cmd.forward, cmd.right), (0, 0), "stood at {tick}");
            assert_eq!(cmd.buttons & BUTTON_ATTACK, 0, "fired at {tick}");
        }
        v.armor.as_mut().unwrap().friend_in_line = false;
        let cmd = bot.think(&v);
        assert_eq!((cmd.forward, cmd.right), (0, 0));
        assert_ne!(cmd.buttons & BUTTON_ATTACK, 0, "no rocket");
    }

    /// In the air a bot keeps its walk's keys: a jump or a fall opens the
    /// cone too, and it settles only on the ground.
    #[test]
    fn a_launcher_in_the_air_keeps_the_walks_keys() {
        let mut bot = Bot::new("allies", true, 1);
        let mut v = launching();
        v.armor.as_mut().unwrap().muzzle_clear = false;
        v.on_ground = false;
        let cmd = bot.think(&v);
        assert_ne!((cmd.forward, cmd.right), (0, 0), "let go in mid-jump");
        v.on_ground = true;
        let cmd = bot.think(&v);
        assert_eq!((cmd.forward, cmd.right), (0, 0));
    }

    /// The stand for a rocket is no stall, however long the reload keeps it.
    #[test]
    fn a_bot_standing_for_its_rocket_is_not_stuck() {
        let mut bot = Bot::new("allies", true, 1);
        let mut v = launching();
        v.busy_ms = 6000;
        for tick in 0..60 {
            bot.think(&v);
            assert!(!bot.unsticking(), "reads as stuck at {tick}");
        }
    }

    #[test]
    fn a_nearer_enemy_on_foot_comes_before_a_vehicle() {
        let mut bot = Bot::new("allies", true, 1);
        bot.skill.reaction_min = 0;
        bot.skill.reaction_spread = 0;
        let mut v = armored([1200.0, 0.0, 100.0]);
        v.enemy = Some(EnemyView {
            slot: 3,
            origin: [300.0, 0.0, 124.0],
            eye: [300.0, 0.0, 124.0],
            velocity: [0.0; 3],
            slow: 0,
            beside: 0,
        });
        assert_eq!(bot.think(&v).weapon, 10, "the launcher came out");
        // The same enemy riding in the vehicle is the vehicle.
        let mut bot = Bot::new("allies", true, 1);
        v.armor.as_mut().unwrap().crew |= 1 << 3;
        assert_eq!(bot.think(&v).weapon, 20);
    }

    /// A shooting bot whose seat gun reacts at once and never misses.
    fn steady() -> Bot {
        let mut bot = Bot::new("allies", true, 1);
        bot.skill.reaction_min = 0;
        bot.skill.reaction_spread = 0;
        bot.skill.error_start = 0.0;
        bot.skill.error_floor = 0.0;
        bot
    }

    /// A tank's gun waits out the reaction delay before it lays on a new
    /// enemy hull and fires.
    #[test]
    fn a_tank_gun_holds_through_the_reaction_delay() {
        let mut bot = steady();
        bot.skill.reaction_min = 4;
        let mut v = driving(Crowd::default());
        // Facing the target: a seat's view turns at `turn_deg` a tick.
        v.view = [0.0; 3];
        let at = [1500.0, 0.0, 100.0];
        v.armor = Some(ArmorView {
            num: 90,
            centre: at,
            velocity: [0.0; 3],
            crew: 1 << 5,
            shot_speed: 10000.0,
            friend_in_line: false,
            muzzle_clear: true,
            rest_clear: true,
            shell_on: true,
        });
        for tick in 0..4 {
            let cmd = bot.think(&v);
            assert_eq!(cmd.buttons & BUTTON_ATTACK, 0, "fired at {tick}");
            assert_eq!(cmd.angles, cmd_angles(&v, [0.0, 0.0]), "laid at {tick}");
        }
        let (pitch, yaw) = aim_angles(&v, at);
        let cmd = bot.think(&v);
        assert_eq!(cmd.angles, cmd_angles(&v, [pitch, yaw]));
        assert_ne!(cmd.buttons & BUTTON_ATTACK, 0);
    }

    #[test]
    fn a_tank_driver_lays_its_gun_on_an_enemy_vehicle() {
        let mut bot = steady();
        let mut v = driving(Crowd::default());
        let at = [1500.0, 0.0, 100.0];
        v.armor = Some(ArmorView {
            num: 90,
            centre: at,
            velocity: [0.0; 3],
            crew: 1 << 5,
            shot_speed: 10000.0,
            friend_in_line: false,
            muzzle_clear: true,
            rest_clear: true,
            shell_on: true,
        });
        let cmd = bot.think(&v);
        assert_eq!(cmd.forward, 0, "the tank does not hold for the shot");
        assert_ne!(cmd.buttons & BUTTON_ATTACK, 0, "the laid gun did not fire");
    }

    /// A tank's main gun lays the view from the chase camera onto the hull,
    /// as onto a base: the shell bends toward where that view meets the
    /// world.
    #[test]
    fn a_tank_gun_aims_at_a_hull_from_the_chase_camera() {
        let mut bot = steady();
        let mut v = shelling(true);
        // Facing the target: a seat's view turns at `turn_deg` a tick.
        v.view = [0.0; 3];
        let at = [1500.0, 300.0, 100.0];
        v.armor = Some(ArmorView {
            num: 90,
            centre: at,
            velocity: [0.0; 3],
            crew: 1 << 5,
            shot_speed: 10000.0,
            friend_in_line: false,
            muzzle_clear: true,
            rest_clear: true,
            shell_on: true,
        });
        let want = vehicle::angles_from([-100.0, 0.0, 160.0], at);
        assert_eq!(bot.think(&v).angles, cmd_angles(&v, want));
        let (pitch, _) = aim_angles(&v, at);
        assert!(want[0] > pitch, "the camera's view looks further down");
    }

    /// A gun laid on an enemy hull in yaw whose shell would miss it (over
    /// it, into a wall past it: mp_cassino) holds
    /// its fire, and after 10 s the tank drives on with the gun still on
    /// the hull, firing once the line meets it.
    #[test]
    fn a_tank_gun_with_no_line_on_an_enemy_hull_holds_its_fire() {
        let mut bot = steady();
        let mut v = driving(Crowd::default());
        // Facing the target: a seat's view turns at `turn_deg` a tick.
        v.view = [0.0; 3];
        v.armor = Some(ArmorView {
            num: 90,
            centre: [1500.0, 300.0, 100.0],
            velocity: [0.0; 3],
            crew: 1 << 5,
            shot_speed: 10000.0,
            friend_in_line: false,
            muzzle_clear: true,
            rest_clear: true,
            shell_on: false,
        });
        let (_, yaw) = aim_angles(&v, [1500.0, 300.0, 100.0]);
        v.seat.as_mut().unwrap().gun_yaw = Some(yaw);
        for tick in 0..vehicle::SHELL_WAIT_TICKS {
            let cmd = bot.think(&v);
            assert_eq!(
                cmd.buttons & BUTTON_ATTACK,
                0,
                "fired off the hull at {tick}"
            );
            assert_eq!(cmd.forward, 0, "drove off the fight at {tick}");
        }
        let cmd = bot.think(&v);
        assert_eq!(cmd.buttons & BUTTON_ATTACK, 0);
        assert_ne!(cmd.forward, 0, "still held for a shot that never comes");
        let (pitch, yaw) = aim_angles(&v, [1500.0, 300.0, 100.0]);
        assert_eq!(
            cmd.angles,
            cmd_angles(&v, [pitch, yaw]),
            "the gun left the hull"
        );
        v.armor.as_mut().unwrap().shell_on = true;
        let cmd = bot.think(&v);
        assert_ne!(cmd.buttons & BUTTON_ATTACK, 0, "the line came and no shell");
        // The shell starts the ten seconds again.
        assert_eq!(bot.think(&v).forward, 0, "drives on past its shot");
    }

    /// An enemy on foot in the driver's sight whom a shell fired now would
    /// neither strike nor hurt with its blast (it meets a wall beside the
    /// tank: mp_berlin) gets none, and after 10 s the tank drives on. While
    /// the view still names him the gun stays on him and fires once the
    /// line reaches him; in a match the driver gives him up about then
    /// (`count_futile`).
    #[test]
    fn a_tank_gun_with_no_line_on_an_enemy_on_foot_holds_its_fire() {
        let mut bot = steady();
        let mut v = driving(Crowd::default());
        // Facing him: a seat's view turns at `turn_deg` a tick.
        v.view = [0.0; 3];
        v.enemy = engaged(1).1.enemy;
        v.enemy.as_mut().unwrap().origin = [1500.0, 0.0, 124.0];
        v.enemy.as_mut().unwrap().velocity = [0.0; 3];
        v.seat.as_mut().unwrap().shell_on = false;
        for tick in 0..vehicle::SHELL_WAIT_TICKS {
            let cmd = bot.think(&v);
            assert_eq!(cmd.buttons & BUTTON_ATTACK, 0, "a wasted shell at {tick}");
            assert_eq!(cmd.forward, 0, "drove off the fight at {tick}");
        }
        let cmd = bot.think(&v);
        assert_eq!(cmd.buttons & BUTTON_ATTACK, 0);
        assert_ne!(cmd.forward, 0, "still held for a shot that never comes");
        let (pitch, yaw) = aim_angles(&v, [1500.0, 0.0, 124.0]);
        assert_eq!(cmd.angles, cmd_angles(&v, [pitch, yaw]), "the gun left him");
        v.seat.as_mut().unwrap().shell_on = true;
        let cmd = bot.think(&v);
        assert_ne!(cmd.buttons & BUTTON_ATTACK, 0, "the line came and no shell");
        // The shell starts the ten seconds again.
        assert_eq!(bot.think(&v).forward, 0, "drives on past its shot");
    }

    /// The longest a driver holds his tank still with something in his gun's
    /// range and no shell sent, however his targets come and go.
    fn longest_silent_hold(mut view: impl FnMut(u32, &mut BotView)) -> u32 {
        let mut bot = steady();
        let mut v = shelling(true);
        v.view = [0.0; 3];
        let (mut held, mut longest) = (0, 0);
        for tick in 0..1000 {
            v.seat.as_mut().unwrap().level_ms = tick as i32 * 50;
            view(tick, &mut v);
            let cmd = bot.think(&v);
            let sends = cmd.buttons & BUTTON_ATTACK != 0 && v.seat.unwrap().loaded;
            held = if bot.seated_fight() && !sends {
                held + 1
            } else {
                0
            };
            longest = longest.max(held);
        }
        longest
    }

    /// Ten seconds with no shell end a driver's hold for an enemy, whatever
    /// keeps the shell in the gun. A teammate in the line counted on no
    /// clock, a line the gun was not laid along or had no shell for began
    /// the ten seconds again, and so did each change between an enemy and a
    /// `bas` base.
    #[test]
    fn a_tank_holds_ten_seconds_at_most_with_no_shell_sent() {
        // Dead ahead, where the gun lies.
        let hull = |line: bool| {
            let mut a = armored([1500.0, 0.0, 100.0]).armor.unwrap();
            a.shell_on = line;
            Some(a)
        };
        let mate = longest_silent_hold(|_, v| {
            v.armor = hull(true);
            v.armor.as_mut().unwrap().friend_in_line = true;
        });
        assert_eq!(mate, vehicle::SHELL_WAIT_TICKS, "a teammate in the line");
        let off = longest_silent_hold(|_, v| {
            v.armor = hull(true);
            v.seat.as_mut().unwrap().gun_yaw = Some(10.0);
        });
        assert_eq!(off, vehicle::SHELL_WAIT_TICKS, "a gun that never lies");
        // The line comes only while the gun reloads.
        let reloads = longest_silent_hold(|tick, v| {
            let on = tick % 150 == 149;
            v.armor = hull(on);
            v.seat.as_mut().unwrap().loaded = !on;
        });
        assert_eq!(reloads, vehicle::SHELL_WAIT_TICKS, "a gun that reloads");
        // An enemy who comes and goes before a base whose line never comes:
        // ten seconds in all, then the base's own.
        let turns = longest_silent_hold(|tick, v| {
            v.armor = hull(false).filter(|_| tick / 50 % 2 == 0);
            their_base(v).shot = Some([2000.0, 0.0, 40.0]);
        });
        assert!(turns <= 2 * vehicle::SHELL_WAIT_TICKS, "{turns} ticks");
    }

    /// The time a driver's gun has lain on a `bas` base with no line is not
    /// taken from an enemy tank that comes into the open: he turns the gun to
    /// it, 60 degrees at 1.5 a tick, and fires. On the enemy's own clock he
    /// got out of the tank in front of it.
    #[test]
    fn time_on_a_base_is_not_taken_from_an_enemy() {
        const HULL: [f32; 3] = [1000.0, 1905.0, 100.0];
        let mut bot = steady();
        bot.skill.turn_deg = 90.0;
        let mut v = shelling(true);
        v.view = [0.0; 3];
        their_base(&mut v).shot = Some([2000.0, 0.0, 40.0]);
        let bearing = vehicle::angles_from([-100.0, 0.0, 160.0], HULL)[1];
        assert!((bearing - 60.0).abs() < 0.1, "{bearing}");
        for tick in 0..240 {
            let seat = v.seat.as_mut().unwrap();
            seat.level_ms = tick * 50;
            if tick >= 190 {
                let gun = (1.5 * (tick - 190) as f32).min(bearing);
                seat.gun_yaw = Some(gun);
                v.armor = armored(HULL).armor;
                v.armor.as_mut().unwrap().shell_on = bearing - gun < 1.0;
            }
            let buttons = bot.think(&v).buttons;
            assert_eq!(buttons & BUTTON_USE, 0, "got out at tick {tick}");
            if buttons & BUTTON_ATTACK != 0 {
                return;
            }
        }
        panic!("no shell at the enemy");
    }

    /// A driver whose ten seconds are over holds again for a line that comes
    /// once he has moved, his gun not laid along it yet; where he stood he
    /// drives on.
    #[test]
    fn a_tank_that_drove_on_holds_again_for_a_line_from_a_new_spot() {
        let mut bot = steady();
        let mut v = shelling(true);
        v.view = [0.0; 3];
        v.uo = None;
        v.armor = armored([1500.0, 0.0, 100.0]).armor;
        v.seat.as_mut().unwrap().gun_yaw = Some(10.0);
        let mut line = |v: &mut BotView, x: f32, on: bool| {
            v.seat.as_mut().unwrap().origin[0] = x;
            v.armor.as_mut().unwrap().shell_on = on;
            bot.think(v).forward
        };
        for tick in 0..vehicle::SHELL_WAIT_TICKS {
            assert_eq!(line(&mut v, 0.0, true), 0, "tick {tick}");
        }
        assert_eq!(line(&mut v, 0.0, true), 127, "where he stood");
        assert_eq!(line(&mut v, 60.0, false), 127, "no line");
        assert_eq!(line(&mut v, 60.0, true), 0, "a line from a new spot");
    }

    /// A driver with a `bas` base in shot turns to it once an enemy has had
    /// his ten seconds, with ten of its own for its line to come. He got out
    /// of the tank beside it: with a base in shot he has nowhere to drive.
    #[test]
    fn a_tank_driver_takes_a_base_after_ten_silent_seconds_at_an_enemy() {
        const HULL: [f32; 3] = [1500.0, 300.0, 100.0];
        const BASE: [f32; 3] = [2000.0, 0.0, 40.0];
        let mut bot = steady();
        bot.skill.turn_deg = 90.0;
        let mut v = shelling(true);
        v.view = [0.0; 3];
        v.armor = armored(HULL).armor;
        v.armor.as_mut().unwrap().shell_on = false;
        their_base(&mut v).shot = Some(BASE);
        let onto = |v: &BotView, at| cmd_angles(v, vehicle::angles_from([-100.0, 0.0, 160.0], at));
        for tick in 0..2 * vehicle::SHELL_WAIT_TICKS {
            v.seat.as_mut().unwrap().level_ms = tick as i32 * 50;
            let cmd = bot.think(&v);
            let at = if tick < vehicle::SHELL_WAIT_TICKS {
                HULL
            } else {
                BASE
            };
            assert_eq!(cmd.angles, onto(&v, at), "tick {tick}");
            assert_eq!(cmd.buttons, 0, "got out or fired at tick {tick}");
        }
        // The line comes at the last moment. The shell starts the clocks
        // again, and the gun goes back to the enemy.
        their_base(&mut v).laid = true;
        assert_ne!(bot.think(&v).buttons & BUTTON_ATTACK, 0, "no shell");
        assert_eq!(bot.think(&v).angles, onto(&v, HULL));
    }

    /// An escort's view behind a leader at the origin: its point `behind`.
    fn escorting(behind: [f32; 3], moving: bool) -> FollowView {
        FollowView {
            leader: 0,
            behind,
            watch_yaw: 270.0,
            moving,
        }
    }

    /// An enemy in sight comes before the escort's point; with none the
    /// escort walks to the point, and holds there once the leader stands.
    #[test]
    fn an_enemy_in_sight_outranks_the_escort() {
        let (bot, mut v) = engaged(1);
        v.follow = Some(escorting([0.0, -300.0, 64.0], true));
        assert_eq!(bot.goal(&v), Goal::To([100.0, 0.0, 124.0]));
        v.enemy = None;
        assert_eq!(bot.goal(&v), Goal::To([0.0, -300.0, 64.0]));
        v.follow = Some(escorting([0.0, -99.0, 64.0], true));
        assert_eq!(
            bot.goal(&v),
            Goal::To([0.0, -99.0, 64.0]),
            "the leader runs"
        );
        v.follow = Some(escorting([0.0, -99.0, 64.0], false));
        assert_eq!(bot.goal(&v), Goal::Hold);
    }

    /// An escort is no guard: no post, no near role and no lane while the
    /// driver deals it a leader, whatever its objective.
    #[test]
    fn an_escort_gets_no_post_lane_or_near_role() {
        let bot = Bot::new("allies", true, 1);
        let mut v = sd_view(ObjRole::Defend);
        assert!(bot.guard_anchor(&v).is_some());
        v.follow = Some(escorting([0.0, -300.0, 64.0], false));
        assert!(bot.guard_anchor(&v).is_none());
        let mut v = sd_view(ObjRole::Attack);
        v.origin = [3000.0, 0.0, 64.0];
        assert!(bot.lane_target(&v));
        v.follow = Some(escorting([0.0, -300.0, 64.0], false));
        assert!(!bot.lane_target(&v));
    }

    /// `vc_bot_follow` sets `Bot::follow` when it moves; while it holds
    /// still the arm's own setting stands.
    #[test]
    fn vc_bot_follow_sets_follow() {
        let mut bot = Bot::new("allies", true, 1);
        assert!(bot.follow, "on by default");
        bot.follow_cvar(true);
        assert!(bot.follow, "the default cvar leaves it");
        bot.follow_cvar(false);
        assert!(!bot.follow);
        bot.follow_cvar(true);
        assert!(bot.follow);
        bot.follow = false;
        bot.follow_cvar(true);
        assert!(!bot.follow, "the arm's setting stands");
        bot.follow_cvar(false);
        assert!(!bot.follow);
        bot.follow = true;
        bot.follow_cvar(false);
        assert!(bot.follow, "the arm's setting stands");
        bot.follow_cvar(true);
        bot.follow_cvar(false);
        assert!(!bot.follow);
    }

    /// An attacker making for site A from 700 west of it, its way in
    /// dealt and passed: the driver's entry hold at that way.
    fn entry_view() -> BotView {
        let mut v = sd_view(ObjRole::Attack);
        v.origin = [-700.0, 0.0, 64.0];
        v.entry_hold = Some([-650.0, 0.0, 64.0]);
        v.preaim = vec![[-200.0, 300.0, 104.0], [100.0, -400.0, 90.0]];
        v
    }

    #[test]
    fn a_push_bot_turns_the_board_on() {
        let mut bot = Bot::new("axis", true, 1);
        (bot.retake, bot.push, bot.eyes, bot.roam_board) = (false, false, false, false);
        assert!(!bot.reads_board_in(true));
        bot.push = true;
        assert!(bot.reads_board_in(true));
        assert!(!bot.reads_board_in(false), "in S&D only");
    }

    #[test]
    fn a_board_roamer_turns_the_board_on_in_any_mode() {
        let mut bot = Bot::new("axis", true, 1);
        (bot.eyes, bot.roam_board) = (false, false);
        assert!(!bot.reads_board_in(false));
        bot.roam_board = true;
        assert!(bot.reads_board_in(false) && bot.reads_board_in(true));
    }

    /// A pusher held at its way in stands there (`entry wait`), and turns
    /// to the nearest pre-aim spot; contact, a fresh hit or a seen enemy's
    /// recall end the hold.
    #[test]
    fn an_entry_hold_reads_entry_wait() {
        let mut bot = Bot::new("allies", true, 1);
        bot.push = true;
        let v = entry_view();
        assert_eq!(bot.goal(&v), Goal::Hold);
        assert_eq!(bot.why_of(&v), "entry wait");
        let toward = (300.0f32).atan2(500.0).to_degrees();
        let mut v = v;
        for _ in 0..60 {
            let cmd = bot.think(&v);
            assert_eq!((cmd.forward, cmd.right), (0, 0));
            v.view[1] = cmd.angles[1] as f32 / ANGLE2SHORT;
        }
        assert!(yaw_diff(v.view[1], toward).abs() < 0.5, "{}", v.view[1]);
        let mut hit = entry_view();
        hit.hurt = Some(Hurt {
            slot: 4,
            ago_ms: 100,
            dir: [1.0, 0.0, 0.0],
        });
        assert_ne!(bot.why_of(&hit), "entry wait", "a fresh hit");
        hit.hurt = hit.hurt.map(|h| Hurt { ago_ms: 5000, ..h });
        assert_eq!(bot.why_of(&hit), "entry wait", "an old hit");
        let mut bot = Bot::new("allies", true, 1);
        bot.push = true;
        bot.recall = Some(Recall {
            at: [300.0, -300.0, 64.0],
            eye: [300.0, -300.0, 64.0],
            ticks: 100,
            seen: true,
            look: None,
        });
        assert_ne!(bot.goal(&entry_view()), Goal::Hold, "a recall");
    }

    /// A heard noise's recall leaves the bot free to hold for an entry; a
    /// seen enemy's does not.
    #[test]
    fn only_a_seen_recall_ends_an_entry_hold() {
        let mut bot = Bot::new("allies", true, 1);
        bot.push = true;
        let v = entry_view();
        let recall = |seen| Recall {
            at: [300.0, -300.0, 64.0],
            eye: [300.0, -300.0, 64.0],
            ticks: 100,
            seen,
            look: None,
        };
        bot.recall = Some(recall(false));
        assert!(bot.entry_free(&v));
        assert_eq!(bot.goal(&v), Goal::Hold, "a heard noise");
        bot.recall = Some(recall(true));
        assert!(!bot.entry_free(&v));
        assert_ne!(bot.goal(&v), Goal::Hold, "a seen enemy");
    }

    /// The ticks held count on the bot for its life, a tick the driver
    /// deals no hold included; death clears them.
    #[test]
    fn an_entry_hold_counts_its_life_on_the_bot() {
        let mut bot = Bot::new("allies", true, 1);
        bot.push = true;
        let mut v = entry_view();
        for _ in 0..3 {
            bot.think(&v);
        }
        let mut off = v.clone();
        off.entry_hold = None;
        bot.think(&off);
        bot.think(&v);
        assert_eq!(bot.entry_held(), 4);
        v.dead = true;
        bot.think(&v);
        assert_eq!(bot.entry_held(), 0, "a new life");
    }

    /// A CoD4 key bomb: its carrier is never free to hold for an entry, a
    /// teammate is.
    #[test]
    fn a_carrier_is_never_free_to_hold() {
        let mut bot = Bot::new("allies", true, 1);
        bot.push = true;
        let key = |mine| KeyBomb {
            fetch: None,
            mine,
            carrier: None,
            plant_ticks: 100,
            defuse_ticks: 100,
        };
        let mut v = entry_view();
        v.sd.as_mut().unwrap().key = Some(key(true));
        assert!(!bot.entry_free(&v));
        assert_ne!(bot.why_of(&v), "entry wait");
        v.sd.as_mut().unwrap().key = Some(key(false));
        assert!(bot.entry_free(&v));
    }

    /// On a key-bomb game the carrier's teammates walk to its site's stand
    /// as guards: that is their push site, on the carrier's ring of
    /// posts, and they pre-aim on the way. A guard covering the carrier
    /// is not.
    #[test]
    fn a_key_bomb_teammate_pushes_the_carriers_site() {
        let key = |mine| KeyBomb {
            fetch: None,
            mine,
            carrier: None,
            plant_ticks: 100,
            defuse_ticks: 100,
        };
        let mut bot = Bot::new("allies", true, 1);
        bot.push = true;
        let mut v = sd_view(ObjRole::Attack);
        v.origin = [-700.0, 0.0, 64.0];
        v.sd.as_mut().unwrap().key = Some(key(false));
        assert_eq!(bot.push_site(&v), Some([0.0, 0.0, 64.0]));
        let mut carrier = v.clone();
        carrier.sd.as_mut().unwrap().key = Some(key(true));
        assert_eq!(bot.push_site(&carrier), Some([0.0, 0.0, 64.0]));
        assert_eq!(
            bot.push_anchor(&v).map(|a| a.key()),
            bot.counted_anchor(&carrier).map(|a| a.key()),
            "the carrier's ring"
        );
        (v.waypoint, v.speed) = (Some([-100.0, 100.0, 64.0]), vcod_common::pmove::SPEED_RUN);
        v.preaim = vec![[-200.0, 300.0, 104.0]];
        assert!(
            (0..5).any(|s| bot.reads_preaim(&v, s).is_some()),
            "the pre-aim"
        );
        let mut cover = v.clone();
        cover.sd.as_mut().unwrap().cover = Some([-300.0, 0.0, 64.0]);
        assert_eq!(bot.push_site(&cover), None, "a cover guard");
        bot.push = false;
        assert_eq!(bot.push_site(&v), None, "push off");
    }

    /// `PUSH_ENTRY=0` leaves the pre-aim, `PUSH_AIM=0` the held entry.
    #[test]
    fn push_entry_and_push_aim_turn_off_alone() {
        let mut bot = Bot::new("allies", true, 1);
        (bot.push, bot.eyes) = (true, false);
        bot.push_entry = false;
        let mut v = entry_view();
        assert_ne!(bot.goal(&v), Goal::Hold);
        assert_ne!(bot.why_of(&v), "entry wait");
        v.waypoint = Some([-100.0, 100.0, 64.0]);
        v.speed = vcod_common::pmove::SPEED_RUN;
        assert!(
            (0..5).any(|s| bot.reads_preaim(&v, s).is_some()),
            "the pre-aim"
        );
        let mut bot = Bot::new("allies", true, 1);
        (bot.push, bot.push_aim, bot.eyes) = (true, false, false);
        assert!((0..5).all(|s| bot.reads_preaim(&v, s).is_none()));
        v.preaim_clear = Some((v.preaim[0], true));
        bot.think(&v);
        assert_eq!(bot.preaim, None, "no look");
        assert!(!bot.reads_footing(&v));
        assert_eq!(bot.goal(&entry_view()), Goal::Hold, "the held entry");
    }

    /// With the arm off, what the push deals changes nothing: the bot
    /// thinks as one dealt none, probes nothing and reads no board.
    #[test]
    fn push_off_is_todays_attack() {
        let mut off = Bot::new("allies", true, 7);
        let mut today = Bot::new("allies", true, 7);
        for b in [&mut off, &mut today] {
            (b.retake, b.push, b.eyes, b.roam_board) = (false, false, false, false);
        }
        let mut dealt = entry_view();
        dealt.waypoint = Some([-100.0, 100.0, 64.0]);
        dealt.speed = vcod_common::pmove::SPEED_RUN;
        dealt.preaim_clear = Some((dealt.preaim[0], true));
        let mut bare = dealt.clone();
        (bare.entry_hold, bare.preaim, bare.preaim_clear) = (None, Vec::new(), None);
        assert_eq!(off.goal(&dealt), today.goal(&bare));
        assert!(!off.reads_board_in(true));
        for tick in 0..40 {
            assert!((0..5).all(|s| off.reads_preaim(&dealt, s).is_none()));
            assert_eq!(off.reads_footing(&dealt), today.reads_footing(&bare));
            assert_eq!(off.think(&dealt), today.think(&bare), "tick {tick}");
        }
    }
}
