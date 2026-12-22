//! Bots in United Offensive vehicles: walking up to one and boarding it
//! with the use key, driving it along the navigation graph's waypoints,
//! laying its guns, and getting out. Every input is a key a client sends
//! from a seat (docs/research/coduo-vehicles.md 1, 2): the use press
//! boards and exits, `forwardmove` and `rightmove` drive, the view lays the
//! seat's gun and `buttons` 0x1 fires it. The server half, what the seat
//! and the vehicles near the bot look like, is
//! `server/bot_vehicles.rs`.

use super::walk::STRAND_TICKS;
use super::{Bot, BotView, Goal, aim_angles, cmd_angles, yaw_diff};
use glam::{Quat, Vec3};
use vcod_common::collision::CollisionWorld;
use vcod_common::net::msg::{self, UserCmd};

/// A vehicle this near across is worth walking to.
pub(crate) const SEEK_RANGE: f32 = 900.0;
/// With an objective, a vehicle is boarded only this near, on the way to
/// one this far off.
const DETOUR_RANGE: f32 = 400.0;
const OBJECTIVE_FAR: f32 = 1500.0;
/// The use press goes in this near the hull, and the walk stops this near.
const PRESS_REACH: f32 = 90.0;
const STAND_OFF: f32 = 30.0;
/// How much nearer another vehicle within reach must be to replace one
/// walked to past the reach. With none, a bot between two at the reach's
/// edge swapped them each time its walk to one set off away from it.
const SWITCH_MARGIN: f32 = 128.0;
/// Ticks a walk to one vehicle may take, and the presses at its side,
/// before the bot gives it up.
const SEEK_TICKS: u32 = 400;
const PRESS_TICKS: u32 = 40;
/// Ticks after a give-up before the bot looks for one again.
const REST_TICKS: u32 = 600;
/// Ticks after an exit: a ride that ended short of its goal is not taken
/// again at once from where it left the bot.
const RIDDEN_TICKS: u32 = 1200;
/// Stranded ticks on foot from a stranded bot's pick of a vehicle as its way
/// out to the next: its presses and the strand wait, so in a pen that holds
/// the `kill`, where the bot may, comes before a second try. Not every tick:
/// a tank left rolling is read as a pen only once it has parked, and with
/// those ticks counted the bot boarded again first, ride after ride. A ride
/// that makes [`PROGRESS`] all but clears it.
const WAY_OUT_REST: u32 = PRESS_TICKS + STRAND_TICKS;
/// A ride ends after this long, so the bot gets back to the objective.
const RIDE_TICKS: u32 = 1800;
/// Ticks a seat with nothing to drive to, or a gunner's seat with nobody
/// driving, is held before the bot gets out.
const IDLE_TICKS: u32 = 100;
/// A leaving rider's use press lands on one frame in this many, its
/// seat's: no two seats of a vehicle exit on one frame.
const EXIT_FRAMES: i32 = 4;
/// A rider with nobody to shoot gets out of a vehicle nobody drives this
/// soon: the driver gave it up.
const UNDRIVEN_TICKS: u32 = 40;
/// A driven vehicle the open throttle took under `STALL_DIST` in
/// `STALL_TICKS` is stalling (30 units/s): the bot backs off for
/// `REVERSE_TICKS`, and past `STALLS` back-offs with no ground made it gets
/// out. Ground made over the window, not the speed: a hull bouncing off
/// what it is wedged on reads 40 units/s one tick and -30 the next.
const STALL_SPEED: f32 = 30.0;
const STALL_TICKS: u32 = 30;
const STALL_DIST: f32 = 45.0;
/// A tank turning in place stalls when the window turned it less than this,
/// degrees: wedged between walls, its hull shrugs a few degrees each way.
const STALL_TURN: f32 = 15.0;
/// The hull's unbroken contact (`SeatView::contact_ms`) past which the
/// driver backs off, counted from where its last back-off ended, and past
/// which every rider gets out: seven seconds of it destroy the vehicle, and
/// its riders with it.
const BACK_OFF_CONTACT_MS: i32 = 2500;
pub const LEAVE_CONTACT_MS: i32 = 5000;
const REVERSE_TICKS: u32 = 30;
const STALLS: u32 = 4;
/// Ground a ride has to make for its back-offs to start counting afresh,
/// and the driving ticks it may take to make it before the bot gets out.
const PROGRESS: f32 = 300.0;
const PROGRESS_TICKS: u32 = 160;
/// A route's last point this near the hull is reached.
const PASSED: f32 = 48.0;
/// The steer holds off inside this much heading error; a tank turns in
/// place past `TURN_IN_PLACE` and drives on only within `TURN_IN_PLACE_END`,
/// so a wall bouncing its nose across one edge does not flip its keys.
const STEER_SLACK: f32 = 6.0;
const TURN_IN_PLACE: f32 = 50.0;
const TURN_IN_PLACE_END: f32 = 30.0;
/// A four-wheel backs round toward a waypoint more than `BACK_TURN` degrees
/// off its heading, until it stands within `BACK_TURN_END` of it.
const BACK_TURN: f32 = 90.0;
const BACK_TURN_END: f32 = 45.0;
/// A driver waits this long at most for a teammate walking up to board.
const CREW_WAIT_TICKS: u32 = 200;
/// Whether a shell reaches an enemy counts as changed once it has read
/// otherwise this long on end ([`Reach`]): one at the edge of his cover reads
/// both ways every few ticks, and the turret went back and forth between him
/// and the next target.
const REACH_TICKS: u32 = 10;
/// A seat's gun fires once laid this near the enemy in yaw, within range.
const LAID_DEG: f32 = 4.0;
/// A tank shelling a `bas` base whose gun has not lain on it this long
/// gets out: its line will not come. One with no line on an enemy, a hull
/// or on foot, this long drives on.
pub(crate) const SHELL_WAIT_TICKS: u32 = 200;
pub(crate) const GUN_RANGE: f32 = 3000.0;
/// A driver held by a teammate in its way this long backs off, when the
/// way back is clear.
const BLOCKED_TICKS: u32 = 40;
/// A rider moves to the empty driver's seat with `prevvehslot` at most
/// once in this many ticks, past the 1750 ms `G_VEH_CycleSlot` holds
/// between changes, and tries this many times a seat before he gives the
/// wheel up.
const CYCLE_TICKS: u32 = 40;
const CYCLE_TRIES: u32 = 3;
/// A four-wheel's driver runs an enemy on foot this near over, within this
/// many degrees of the hull's heading; the lead counts the hull at no less
/// than this speed, units/s ([`run_over`]).
const RUN_OVER_RANGE: f32 = 500.0;
const RUN_OVER_ARC: f32 = 90.0;
const RUN_OVER_LEAD_SPEED: f32 = 150.0;
/// A rocket on foot goes at a vehicle once the view rests this near the
/// lead, and from this far at least: past the launchers' 256-unit splash
/// with a margin (`BREACH_CLEAR`).
const ROCKET_LAID_DEG: f32 = 2.0;
pub(crate) const ROCKET_MIN: f32 = super::BREACH_CLEAR;
pub(crate) const ROCKET_RANGE: f32 = super::BREACH_RANGE;
/// How far past its own splash the muzzle's cone has to be clear
/// ([`ArmorView::muzzle_clear`]): the splash is measured to the shooter's
/// box, which reaches a half width (15) round the muzzle, and this is
/// twice that, rounded up.
pub(crate) const ROCKET_CLEAR_MARGIN: f32 = 32.0;
/// A hull's [`SeatAim::key`]: its entity number past every client slot.
const HULL_KEY: u32 = 64;

/// A usable vehicle near the bot, as the server sees it this tick.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VehicleSpot {
    pub num: u32,
    pub origin: [f32; 3],
    /// Hull yaw, degrees.
    pub yaw: f32,
    /// The vehicle file's box, in the hull's frame.
    pub mins: [f32; 3],
    pub maxs: [f32; 3],
    pub tank: bool,
}

impl VehicleSpot {
    /// The box's centre in the world.
    pub fn centre(&self) -> [f32; 3] {
        let c: [f32; 3] = std::array::from_fn(|i| (self.mins[i] + self.maxs[i]) * 0.5);
        let (s, k) = self.yaw.to_radians().sin_cos();
        [
            self.origin[0] + c[0] * k - c[1] * s,
            self.origin[1] + c[0] * s + c[1] * k,
            self.origin[2] + c[2],
        ]
    }

    /// How far across `p` stands off the box, 0 inside it.
    pub fn gap(&self, p: [f32; 3]) -> f32 {
        let (s, k) = self.yaw.to_radians().sin_cos();
        let (dx, dy) = (p[0] - self.origin[0], p[1] - self.origin[1]);
        let local = [dx * k + dy * s, -dx * s + dy * k];
        let out = |i: usize| {
            (self.mins[i] - local[i])
                .max(local[i] - self.maxs[i])
                .max(0.0)
        };
        out(0).hypot(out(1))
    }
}

/// The seat the bot sits in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SeatView {
    /// 1 drives, 2 is a gunner's, 3 up ride.
    pub seat: usize,
    pub tank: bool,
    /// The vehicle's origin, the hull yaw (degrees) and its forward speed,
    /// units/s.
    pub origin: [f32; 3],
    pub yaw: f32,
    pub speed: f32,
    /// The world yaw the seat's gun points along: a tank's turret for its
    /// driver, the MG for a gunner. `None` for a seat with no gun.
    pub gun_yaw: Option<f32>,
    /// Somebody sits in the driver's seat.
    pub driven: bool,
    /// Another bot is walking up to board it.
    pub boarding: bool,
    /// The seat's gun's round speed, units/s; 0 for a bullet gun.
    pub gun_speed: f32,
    /// A teammate on foot in the hull's way (driver's seat only).
    pub crowd: Crowd,
    /// A four-wheel's driver: nothing of the world stands in the way back
    /// for a while past the hull's back probes.
    pub room_behind: bool,
    /// How long the hull has been striking something without a second's
    /// break, ms; seven seconds of it destroy the vehicle
    /// (coduo-vehicles.md 12, "Self-damage").
    pub contact_ms: i32,
    /// `level.time`, ms: which frames this seat's exit press may land on.
    pub level_ms: i32,
    /// A tank driver's main gun, when it fires a shell.
    pub sight: Option<GunSight>,
    /// For a tank driver's main gun with an enemy on foot in sight: a
    /// shell fired now along [`Self::sight`] strikes him or its blast could
    /// hurt him (`Server::bot_vehicle_views`). Else set.
    pub shell_on: bool,
    /// The same of a shell from the gun laid on him, wherever it points
    /// now.
    pub shell_reach: bool,
    /// The turret turns; the SU-152's and the Elefant's gun points the
    /// hull's way, and the hull turns to the view for it.
    pub traverse: bool,
    /// The driver is capturing the other side's tank: the stock script
    /// holds the hull and turret 15 s first (`_tankdrive_gmi.gsc`
    /// `tank_capture_think`, `level.tank_capture_time`).
    pub capturing: bool,
    /// The driver's route ran out at the node nearest a goal the hull
    /// cannot reach: nothing more to drive to (`Server::drive_waypoint`).
    pub short: bool,
    /// `vc_bot_vehicles 0`: bots keep out of vehicles, so this one gets out.
    pub off: bool,
}

/// A tank's main gun as it stands this tick (`vehicle::fire::main_gun_sight`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GunSight {
    /// Where a shell fired now leaves from, along and how fast (units/s).
    pub muzzle: [f32; 3],
    pub dir: [f32; 3],
    pub speed: f32,
    /// The chase camera the driver's view is cast from: the shell bends
    /// toward where that view meets the world (coduo-vehicles.md 2, 13).
    pub eye: [f32; 3],
    /// What the gun turns about: the turret's pivot, or the origin of a
    /// hull that turns for its gun.
    pub pivot: [f32; 3],
    /// The barrel's root, which the gun is raised and lowered about.
    pub barrel: [f32; 3],
}

impl GunSight {
    /// The gun as it would stand with the driver's view laid on `at`, and
    /// the shell it would fire then. The muzzle goes round the turret and
    /// down with the view, and the shell bends toward the ground or the
    /// wall behind `at`: a straight line from a gun turned away clears a low
    /// wall the shell strikes.
    pub(crate) fn laid_on(self, world: Option<&CollisionWorld>, at: [f32; 3]) -> GunSight {
        use crate::game::vehicle::fire;
        let [muzzle, eye, pivot, barrel, at] =
            [self.muzzle, self.eye, self.pivot, self.barrel, at].map(Vec3::from);
        let yaw = |p: Vec3| (p.y - pivot.y).atan2(p.x - pivot.x);
        let turn = Quat::from_rotation_z(yaw(at) - yaw(muzzle));
        let [eye, root] = [eye, barrel].map(|p| pivot + turn * (p - pivot));
        let view = (at - eye).normalize_or_zero();
        let muzzle = root + view * muzzle.distance(barrel);
        let dir = fire::bend(view, muzzle, fire::view_end(world, eye, view));
        GunSight {
            muzzle: muzzle.into(),
            dir: dir.into(),
            eye: eye.into(),
            barrel: root.into(),
            ..self
        }
    }
}

/// Teammates on foot round a driven hull: a body the hull rolls into is
/// crushed (`MOD_CRUSH_TANK`, `MOD_CRUSH_JEEP`), whichever side it is on.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Crowd {
    /// In the strip the hull drives into, forward or reversing.
    pub ahead: bool,
    pub behind: bool,
    /// Within reach of a corner turning in place.
    pub beside: bool,
}

/// An enemy-crewed vehicle the bot has a clear line to, for a rocket on
/// foot or a tank's gun.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ArmorView {
    pub num: u32,
    /// The hull box's middle in the world, and the vehicle's velocity.
    pub centre: [f32; 3],
    pub velocity: [f32; 3],
    /// The riders' slots, as a mask: an enemy among them is the vehicle.
    pub crew: u64,
    /// The speed of the round the bot would fire at it, units/s.
    pub shot_speed: f32,
    /// A teammate stands across the line to `centre`, or for a tank's gun
    /// within its shell's splash of the shell's path.
    pub friend_in_line: bool,
    /// For a launcher on foot: nothing within its splash and
    /// [`ROCKET_CLEAR_MARGIN`] of the muzzle along the view or the hip
    /// cone round it (`Server::armor_view`). Set for a tank's gun.
    pub muzzle_clear: bool,
    /// The same with that cone at its least, as it settles once the feet
    /// rest. Set for a tank's gun.
    pub rest_clear: bool,
    /// For a tank's gun: a shell fired now along [`SeatView::sight`]
    /// strikes the hull, or the world within reach of it
    /// (`Server::armor_view`). Set for a launcher.
    pub shell_on: bool,
    /// The same of a shell from the gun laid on the hull's middle, wherever
    /// it points now.
    pub shell_reach: bool,
}

impl ArmorView {
    pub(crate) fn carries(&self, slot: usize) -> bool {
        slot < 64 && self.crew >> slot & 1 == 1
    }
}

/// Where to aim at a body at `at` moving at `vel` (its horizontal part)
/// from `from`, for a round at `speed` units/s: ahead by the round's
/// flight. A bullet (`speed` 0) aims at the body. Neither the view's lag
/// nor a shell's fall is led: neither scored better on mp_cassino, and
/// the fall's lift scored worse.
pub(crate) fn lead(from: [f32; 3], at: [f32; 3], vel: [f32; 3], speed: f32) -> [f32; 3] {
    if speed <= 0.0 {
        return at;
    }
    let ahead = |p: [f32; 3]| {
        let t = super::dist_sq(from, p).sqrt() / speed;
        [at[0] + vel[0] * t, at[1] + vel[1] * t, at[2]]
    };
    // The flight to the led point, twice over, settles well inside a unit
    // for anything slower than the round.
    ahead(ahead(ahead(at)))
}

/// A seat's hold on what its gun shoots at, as [`Bot::track`] and
/// [`Bot::engage`] keep one on foot: the skill's reaction delay, then an
/// aim error that decays to its floor.
#[derive(Clone, Copy, Debug)]
struct SeatAim {
    /// The enemy's client slot, or [`HULL_KEY`] plus a hull's number.
    key: u32,
    react: u32,
    /// Units at the target, and its direction (pitch, yaw), unit length,
    /// drawn again every `wobble` ticks.
    error: f32,
    dir: [f32; 2],
    wobble: u32,
    /// Ticks with nothing to shoot at.
    lost: u32,
}

/// Whether a tank's shell counts as reaching the enemy it last had in sight:
/// a client's slot or a hull's number, and the ticks on end it has read
/// otherwise.
#[derive(Clone, Copy, Debug)]
struct Reach {
    key: u32,
    reached: bool,
    other: u32,
}

impl Reach {
    /// Takes this tick's reading (`reads`) of the enemy `key` into `last`:
    /// one just come in sight counts as it reads, one there before as it has
    /// read for [`REACH_TICKS`]. A shell that would hurt him this tick is no
    /// exception: the gun's line crosses him as it turns away.
    fn read(last: &mut Option<Reach>, key: u32, reads: bool) -> bool {
        let r = match *last {
            Some(r) if r.key == key && r.reached != reads && r.other + 1 < REACH_TICKS => Reach {
                other: r.other + 1,
                ..r
            },
            _ => Reach {
                key,
                reached: reads,
                other: 0,
            },
        };
        *last = Some(r);
        r.reached
    }
}

/// The bot's own vehicle state, carried across ticks.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Rider {
    /// The vehicle walked to, and the ticks spent on it.
    target: Option<VehicleSpot>,
    seek_ticks: u32,
    press_ticks: u32,
    /// Ticks before another vehicle is looked for.
    rest: u32,
    /// The vehicle walked to is a stranded bot's way out
    /// ([`Bot::way_out`]), or the seat is, left once the ride makes
    /// [`PROGRESS`]; and the stranded ticks before it picks another.
    way_out: bool,
    way_out_rest: u32,
    /// Ticks in the seat, and the ticks with nothing to do there.
    seated: u32,
    idle: u32,
    /// A use press goes in on every other tick: the server boards and exits
    /// on the press's edge.
    pressed: bool,
    /// The seat is being left.
    leaving: bool,
    /// An enemy in the seat's gun range this tick.
    fighting: bool,
    /// The driver holds this tick for a teammate walking up to board.
    crew_wait: bool,
    /// Ticks shelling a `bas` base since the gun last lay on it.
    shell_wait: u32,
    /// Ticks laying the gun on an enemy, a hull or on foot, with no
    /// shell's line on him.
    line_wait: u32,
    /// The enemy on foot and the hull last in sight from a tank's driver's
    /// seat, and whether its shell reaches them.
    reach_foot: Option<Reach>,
    reach_hull: Option<Reach>,
    /// Stall bookkeeping: ticks stalling, back-off ticks left and the way
    /// it steers, back-offs since the ride last made [`PROGRESS`], from
    /// where.
    stall: u32,
    /// Where the hull stood, and its yaw, as the stall window opened.
    stall_from: [f32; 3],
    stall_yaw: f32,
    /// The window opened turning in place (no throttle).
    stall_pivot: bool,
    /// Keyed ticks a tank has spent in contact, and its spot and yaw as the
    /// contact began.
    wall_ticks: u32,
    wall_from: [f32; 3],
    wall_yaw: f32,
    /// The hull's contact clock as its last back-off ended, ms.
    backed_contact: i32,
    /// Where the back-off under way set off from, and whether the last
    /// one ended in contact short of [`STALL_DIST`] from there.
    reverse_from: [f32; 3],
    backed_nowhere: bool,
    /// A four-wheel backing round toward a waypoint behind it.
    backing: bool,
    /// A tank turning in place toward its waypoint.
    turning: bool,
    /// Ticks a driver has been held by a teammate in its way.
    blocked: u32,
    reverse: u32,
    reverse_right: i8,
    /// The throttle a back-off holds: back, or ahead for a hull hemmed in
    /// behind.
    reverse_forward: i8,
    stalls: u32,
    progress_from: [f32; 3],
    /// Driving ticks (a rider's: ticks with nobody to shoot) since the
    /// ride last made [`PROGRESS`].
    unmade: u32,
    /// Boardings and exits, for the gates.
    pub(crate) boarded: u32,
    /// Rockets fired on foot at an enemy vehicle, for the gates; and the
    /// last tick's trigger, which a launcher wants released between shots.
    pub(crate) rockets: u32,
    /// Ticks a tank's driver held the gun on an enemy, a hull or on foot,
    /// with no shell's line on him, for the measurement.
    pub(crate) shell_held: u32,
    /// A tank driver's flips between a turn in place and a drive while in
    /// contact, for the measurement, and the last tick's keys in contact
    /// (a turn in place) when that tick reached the choice.
    pub(crate) edge_flips: u32,
    edge_turn: Option<bool>,
    /// The enemy on foot the seat's trigger was last held on, `None` for a
    /// hull or a base, for the measurement.
    gun_foe: Option<usize>,
    rocket_tap: bool,
    /// This tick's fight is a vehicle: the launcher stays out.
    pub(crate) at_armor: bool,
    /// The seat held last tick, the tries at the driver's seat from it,
    /// the ticks before the next, and whether this tick sends
    /// `prevvehslot`.
    seat_was: usize,
    cycles: u32,
    cycle_wait: u32,
    pub(crate) cycle: bool,
    /// The seat gun's target.
    aim: Option<SeatAim>,
}

impl Rider {
    /// The vehicle the bot walks to, for [`Bot::goal`].
    pub(crate) fn heading_to(&self) -> Option<[f32; 3]> {
        self.target.map(|t| t.origin)
    }
}

impl Bot {
    /// The entity number of the vehicle the bot walks to board.
    pub(crate) fn vehicle_target(&self) -> Option<u32> {
        self.rider.target.map(|t| t.num)
    }
}

impl Bot {
    /// Where the bot walks to board a vehicle, ahead of its objective. A
    /// stranded bot's way out by vehicle drives anywhere its hull fits: the
    /// hull's route to the objective can end in the pocket it leaves.
    pub(crate) fn vehicle_goal(&self, view: &BotView) -> Option<Goal> {
        if view.seat.is_some() {
            return self.rider.way_out.then_some(Goal::Roam);
        }
        self.rider.heading_to().map(Goal::To)
    }

    /// The tick's cmd in or around a vehicle; `None` to play on foot as
    /// usual.
    pub(crate) fn think_vehicle(&mut self, view: &BotView, cmd: UserCmd) -> Option<UserCmd> {
        self.rider.rest = self.rider.rest.saturating_sub(1);
        if let Some(seat) = view.seat {
            if self.rider.seated == 0 {
                self.rider.boarded += 1;
                self.rider.target = None;
                self.rider.progress_from = seat.origin;
            }
            // Out of the pocket: on foot from here, and free to ride out of
            // the next one at once. Two ticks, not none: the first on foot
            // still reads the pen the ride left.
            if self.rider.way_out
                && super::dist_sq(seat.origin, self.rider.progress_from) > PROGRESS * PROGRESS
            {
                self.rider.leaving = true;
                self.rider.way_out_rest = 2;
            }
            self.rider.seated += 1;
            if self.rider.seat_was != seat.seat {
                (self.rider.seat_was, self.rider.cycles) = (seat.seat, 0);
            }
            // Whatever the walk was doing starts afresh once out.
            self.disengage();
            self.restart_stall(view.origin);
            return Some(self.think_seat(view, seat, cmd));
        }
        if self.rider.seated > 0 {
            // Out, by choice or by the vehicle's death.
            self.rider = Rider {
                rest: RIDDEN_TICKS,
                boarded: self.rider.boarded,
                rockets: self.rider.rockets,
                shell_held: self.rider.shell_held,
                edge_flips: self.rider.edge_flips,
                way_out_rest: self.rider.way_out_rest,
                ..Rider::default()
            };
        }
        self.think_boarding(view, cmd)
    }

    /// A death drops the walk and the seat.
    pub(crate) fn vehicle_life_over(&mut self) {
        self.rider = Rider {
            boarded: self.rider.boarded,
            rockets: self.rider.rockets,
            shell_held: self.rider.shell_held,
            edge_flips: self.rider.edge_flips,
            ..Rider::default()
        };
    }

    /// Rockets fired on foot at enemy vehicles.
    pub fn rockets_at_armor(&self) -> u32 {
        self.rider.rockets
    }

    /// Ticks a tank's driver held its fire on an enemy, a hull or on foot,
    /// for want of a shell's line on him.
    pub fn shell_held_ticks(&self) -> u32 {
        self.rider.shell_held
    }

    /// A tank driver's flips between a turn in place and a drive while in
    /// contact ([`Rider::edge_flips`]).
    pub fn edge_flips(&self) -> u32 {
        self.rider.edge_flips
    }

    /// The enemy on foot it last held a seat gun's trigger on.
    pub fn gun_foe(&self) -> Option<usize> {
        self.rider.gun_foe
    }

    /// On foot with a loaded launcher and an enemy-crewed vehicle in its
    /// line, nearer than any other enemy (or carrying him): the launcher
    /// comes out, the feet stop, the view lays on the hull's lead and a
    /// rocket goes once it rests there. The view to hold, `None` with no
    /// such fight. `path_yaw` is the view the walk's keys in `cmd` were
    /// set for.
    pub(crate) fn think_armor(
        &mut self,
        view: &BotView,
        cmd: &mut UserCmd,
        path_yaw: f32,
    ) -> Option<[f32; 2]> {
        self.rider.at_armor = false;
        let rocket = view.rocket?;
        let a = view.armor?;
        if view.seat.is_some() || view.deployed {
            return None;
        }
        let d = super::dist_sq(view.origin, a.centre);
        if view
            .enemy
            .is_some_and(|e| !a.carries(e.slot) && super::dist_sq(view.origin, e.origin) < d)
        {
            return None;
        }
        self.rider.at_armor = true;
        if view.weapon != rocket && self.switch_to.is_none() {
            self.switch_to = Some(rocket);
        }
        let eye = [
            view.origin[0],
            view.origin[1],
            view.origin[2] + view.eye_height,
        ];
        let (pitch, yaw) = aim_angles(view, lead(eye, a.centre, a.velocity, a.shot_speed));
        let aim = self.turn_toward(view, [pitch, yaw]);
        // A wall, a prop or a hull in the cone by the muzzle takes the
        // rocket's splash back on the shooter: on mp_foy a bot fired at an
        // enemy vehicle 1300 off and died of its own rocket (seed 7). No round then, and the feet keep the
        // walk, which may carry the line clear. Where only the walk's own
        // wide cone meets something (level ground), they rest until it
        // has settled.
        if a.rest_clear {
            cmd.forward = 0;
            cmd.right = 0;
        } else {
            (cmd.forward, cmd.right) = super::rekey(cmd.forward, cmd.right, path_yaw, aim[1]);
        }
        let off = yaw_diff(yaw, view.view[1])
            .abs()
            .max(yaw_diff(pitch, view.view[0]).abs());
        let fire = view.weapon == rocket
            && view.busy_ms == 0
            && view.clip > 0
            && !a.friend_in_line
            && a.muzzle_clear
            && !self.rider.rocket_tap
            && off < ROCKET_LAID_DEG;
        self.rider.rocket_tap = fire;
        if fire {
            cmd.buttons |= msg::BUTTON_ATTACK;
            self.rider.rockets += 1;
        }
        Some(aim)
    }

    /// Keeps [`Rider::aim`] on this tick's target `key`: a new one starts
    /// with the full reaction delay and aim error, one gone for
    /// `forget_ticks` is dropped.
    fn seat_track(&mut self, key: Option<u32>) {
        match (key, self.rider.aim.as_mut()) {
            (Some(k), Some(a)) if a.key == k => a.lost = 0,
            (Some(key), _) => {
                let react = self.skill.reaction_min + self.rand_below(self.skill.reaction_spread);
                self.rider.aim = Some(SeatAim {
                    key,
                    react,
                    error: self.skill.error_start,
                    dir: [0.0, 1.0],
                    wobble: 0,
                    lost: 0,
                });
            }
            (None, Some(a)) => {
                a.lost += 1;
                if a.lost > self.skill.forget_ticks {
                    self.rider.aim = None;
                }
            }
            (None, None) => {}
        }
    }

    /// The seat gun's miss this tick, (pitch, yaw) degrees off the aim at
    /// `at` moving at `vel` from `from`, by [`Bot::engage`]'s rule with the
    /// hull's `speed` for the body's; `None` while the reaction delay runs.
    fn seat_miss(
        &mut self,
        speed: f32,
        from: [f32; 3],
        at: [f32; 3],
        vel: [f32; 3],
    ) -> Option<[f32; 2]> {
        if !self.shoot {
            return Some([0.0; 2]);
        }
        let mut a = self.rider.aim?;
        if a.react > 0 {
            a.react -= 1;
            self.rider.aim = Some(a);
            return None;
        }
        a.error = (a.error * self.skill.error_decay).max(self.skill.error_floor);
        if a.wobble == 0 {
            let d = ((self.rand() % 360) as f32).to_radians();
            a.dir = [d.sin(), d.cos()];
            a.wobble = 4 + self.rand_below(5);
        }
        a.wobble -= 1;
        self.rider.aim = Some(a);
        let dist = super::dist_sq(from, at).sqrt().max(1.0);
        let to: [f32; 3] = std::array::from_fn(|i| (at[i] - from[i]) / dist);
        let along: f32 = (0..3).map(|i| vel[i] * to[i]).sum();
        let across = (0..3)
            .map(|i| (vel[i] - along * to[i]).powi(2))
            .sum::<f32>()
            .sqrt();
        let s = &self.skill;
        let moving =
            1.0 + (s.error_moving - 1.0) * (speed.abs() / super::RUN_SPEED).min(1.0).powi(2);
        let miss = (a.error + across * s.track_lag) * (1.0 + dist / s.error_range) * moving;
        let deg = (miss / dist).atan().to_degrees();
        Some([a.dir[0] * deg, a.dir[1] * deg])
    }

    /// In a seat with an enemy in its gun's range: a tank holds still
    /// for the shot on purpose.
    pub(crate) fn seated_fight(&self) -> bool {
        self.rider.seated > 0 && self.rider.fighting
    }

    /// In the driver's seat holding for a teammate on his way in: the hull
    /// stands still on purpose.
    pub(crate) fn waiting_for_crew(&self) -> bool {
        self.rider.seated > 0 && self.rider.crew_wait
    }

    /// Times the bot got into a seat.
    pub fn boardings(&self) -> u32 {
        self.rider.boarded
    }

    /// The vehicle a stranded bot at `view` gets into, the nearest in the
    /// press's reach: a rider let out between a parked hull and a wall, or
    /// two hulls, has no walk out, and a one-life round no `kill`. Picked
    /// whatever the rest after a ride and the way to the objective, kept
    /// while the strand read lapses, and once in [`WAY_OUT_REST`].
    fn way_out(&mut self, view: &BotView) -> Option<VehicleSpot> {
        let r = &mut self.rider;
        if !r.way_out {
            if !view.stranded || r.way_out_rest > 0 {
                return None;
            }
            let gap = |s: &VehicleSpot| s.gap(view.origin);
            let near = (view.vehicles.iter())
                .filter(|s| gap(s) < PRESS_REACH)
                .min_by(|a, b| gap(a).total_cmp(&gap(b)))?;
            r.target = Some(*near);
            (r.seek_ticks, r.press_ticks) = (0, 0);
            (r.way_out, r.way_out_rest) = (true, WAY_OUT_REST);
        }
        let num = r.target?.num;
        view.vehicles.iter().find(|s| s.num == num).copied()
    }

    /// Picks a vehicle to walk to, walks there and presses use at its side.
    fn think_boarding(&mut self, view: &BotView, mut cmd: UserCmd) -> Option<UserCmd> {
        self.rider.way_out_rest = (self.rider.way_out_rest).saturating_sub(view.stranded.into());
        let free = view.enemy.is_none()
            && matches!(self.stage, super::Stage::Wander)
            && view.frag_near.is_none()
            && !self.objective_busy(view)
            && self.forced.is_none();
        // A vehicle is a ride to an objective far off, near the way; with
        // the objective close the bot walks on.
        let reach = match self.objective_goal(view) {
            None | Some(Goal::Roam) => SEEK_RANGE,
            Some(Goal::To(p)) if super::dist_sq(view.origin, p) > OBJECTIVE_FAR * OBJECTIVE_FAR => {
                DETOUR_RANGE
            }
            _ => 0.0,
        };
        // In `bas` a bot fetching a launcher, or walking to a stand to fire
        // one, takes a tank near instead: its gun breaches a base too.
        let breaching = matches!(view.uo, Some(super::UoView::Bas(_)))
            && matches!(
                self.objective_target(view),
                Some(super::ObjTarget::Pickup { .. } | super::ObjTarget::Breach { aim: None, .. })
            );
        let reach_of = |s: &VehicleSpot| {
            if breaching && s.tank {
                SEEK_RANGE
            } else {
                reach
            }
        };
        // Inside a burning hull's reach the bot runs from it
        // ([`Bot::goal`]): its blast takes the vehicles beside it too.
        let burning = super::wreck_near(&view.wrecks, view.origin).is_some();
        if burning && self.rider.way_out {
            self.rider.target = None;
        }
        let way_out = if free && !burning {
            self.way_out(view)
        } else {
            None
        };
        self.rider.way_out = way_out.is_some();
        if !free || reach == 0.0 && !breaching && way_out.is_none() {
            self.rider.target = None;
            return None;
        }
        // The pick is refreshed off this tick's list: a vehicle somebody
        // else took, or one driven off, drops out of it.
        let near = |s: &VehicleSpot| s.gap(view.origin) < reach_of(s);
        let nearest = || {
            view.vehicles
                .iter()
                .filter(|s| near(s))
                .min_by(|a, b| a.gap(view.origin).total_cmp(&b.gap(view.origin)))
                .copied()
        };
        let target = match self.rider.target {
            Some(_) if way_out.is_some() => way_out,
            // One walked to past the pick's reach is listed still, until one
            // [`SWITCH_MARGIN`] nearer comes within it.
            Some(t) => {
                view.vehicles
                    .iter()
                    .find(|s| s.num == t.num)
                    .copied()
                    .map(|s| match nearest() {
                        Some(n)
                            if !near(&s)
                                && n.gap(view.origin) + SWITCH_MARGIN < s.gap(view.origin) =>
                        {
                            n
                        }
                        _ => s,
                    })
            }
            None if self.rider.rest == 0 => nearest(),
            None => None,
        };
        let Some(t) = target else {
            self.rider.target = None;
            self.rider.seek_ticks = 0;
            self.rider.press_ticks = 0;
            return None;
        };
        if self.rider.target.is_some_and(|o| o.num != t.num) {
            (self.rider.seek_ticks, self.rider.press_ticks) = (0, 0);
        }
        self.rider.target = Some(t);
        self.rider.seek_ticks += 1;
        let gap = t.gap(view.origin);
        if gap > PRESS_REACH {
            if self.rider.seek_ticks > SEEK_TICKS {
                self.give_up_vehicle();
            }
            // The graph's waypoint takes it there (`Bot::goal`).
            return None;
        }
        self.rider.press_ticks += 1;
        if self.rider.press_ticks > PRESS_TICKS {
            self.give_up_vehicle();
            return None;
        }
        let (pitch, yaw) = aim_angles(view, t.centre());
        cmd.angles = cmd_angles(view, self.turn_toward(view, [pitch, yaw]));
        cmd.forward = if gap > STAND_OFF { 127 } else { 0 };
        self.rider.pressed = !self.rider.pressed;
        if self.rider.pressed {
            cmd.buttons |= msg::BUTTON_USE;
        }
        self.restart_stall(view.origin);
        Some(cmd)
    }

    fn give_up_vehicle(&mut self) {
        self.rider.target = None;
        self.rider.seek_ticks = 0;
        self.rider.press_ticks = 0;
        self.rider.rest = self.rider.rest.max(REST_TICKS);
    }

    /// One tick in a seat: drive, lay the gun, or get out.
    fn think_seat(&mut self, view: &BotView, seat: SeatView, mut cmd: UserCmd) -> UserCmd {
        // A capture under way: nothing the keys do counts until it ends.
        // Read as a stall, it got the driver out before the hull was his.
        if seat.capturing && !self.rider.leaving {
            let r = &mut self.rider;
            (r.idle, r.stall, r.unmade, r.shell_wait) = (0, 0, 0, 0);
            r.progress_from = seat.origin;
            (cmd.forward, cmd.right, cmd.up) = (0, 0, 0);
            cmd.angles = cmd_angles(view, [view.view[0], view.view[1]]);
            return cmd;
        }
        // The view stays where it is unless a gun or the walk-in turns it.
        let mut aim = [view.view[0], view.view[1]];
        let in_range = |p: [f32; 3]| super::dist_sq(seat.origin, p) < GUN_RANGE * GUN_RANGE;
        // A tank's driver lays its gun on an enemy on foot, with none on an
        // enemy vehicle, and with neither on a `bas` base it has a shot at.
        // One no shell would reach gives way to the next one would.
        let base = seat
            .sight
            .filter(|_| seat.seat == 1)
            .and_then(|g| Some((g, bas_shot(view)?)));
        let r = &mut self.rider;
        let foot = view.enemy.filter(|e| in_range(e.origin));
        let armor = view
            .armor
            .filter(|a| seat.seat == 1 && seat.tank && in_range(a.centre));
        let foot_reached =
            foot.is_some_and(|e| Reach::read(&mut r.reach_foot, e.slot as u32, seat.shell_reach));
        let hull_reached =
            armor.is_some_and(|a| Reach::read(&mut r.reach_hull, a.num, a.shell_reach));
        let foot = foot.filter(|_| foot_reached || !hull_reached && base.is_none());
        let armor = armor.filter(|_| foot.is_none() && (hull_reached || base.is_none()));
        let enemy = foot
            .map(|e| (e.origin, e.velocity))
            .or(armor.map(|a| (a.centre, a.velocity)));
        if self.shoot {
            let hull = armor.map(|a| HULL_KEY + a.num);
            self.seat_track(foot.map(|e| e.slot as u32).or(hull));
        }
        let friend_in_line = match foot {
            Some(_) => view.friend_in_line,
            None => armor.is_some_and(|a| a.friend_in_line),
        };
        // The shell goes only along a line that meets the hull or reaches
        // the enemy on foot. A gun with none for `SHELL_WAIT_TICKS` holds
        // the tank no longer: it drives on. By then `Bot::count_futile`
        // has given up on one man it had no shot at all that while.
        let line_on = match foot {
            Some(_) => seat.shell_on,
            None => armor.is_none_or(|a| a.shell_on),
        };
        self.rider.line_wait = if line_on {
            0
        } else {
            self.rider.shell_held += 1;
            self.rider.line_wait + 1
        };
        let held = self.rider.line_wait <= SHELL_WAIT_TICKS;
        let shell = base.filter(|_| enemy.is_none());
        self.rider.shell_wait = match shell {
            Some((_, (_, true))) | None => 0,
            Some(_) => self.rider.shell_wait + 1,
        };
        self.rider.fighting = enemy.is_some() && held || shell.is_some();
        if seat.seat == 1 {
            self.drive(view, seat, &mut cmd);
        } else if enemy.is_some() || seat.driven && seat.speed.abs() >= STALL_SPEED {
            // A rider with nobody to shoot is idle while the vehicle
            // stands, whoever drives it.
            self.rider.idle = 0;
        } else {
            self.rider.idle += 1;
        }
        // A rider gives up a ride that makes no headway as its driver does:
        // a gunner who waited for the driver to leave first, then out the
        // undriven seat's wait, sat 10 s in a hull shuffling round one spot
        // and walked off it past the 12 s stall gate (seed 45).
        if seat.seat > 1 {
            let r = &mut self.rider;
            if super::dist_sq(seat.origin, r.progress_from) > PROGRESS * PROGRESS {
                r.progress_from = seat.origin;
                r.unmade = 0;
            }
            if enemy.is_none() {
                r.unmade += 1;
            }
        }
        let headless = seat.seat > 1 && self.rider.unmade > PROGRESS_TICKS;
        // A seat's gun leads a moving target by its round's flight; a
        // passenger's own weapon aims as on foot. A tank's main gun aims
        // from the chase camera, as onto a base: its shell bends toward
        // where that view meets the world.
        let sight = seat.sight.filter(|_| seat.seat == 1);
        let eye = [
            view.origin[0],
            view.origin[1],
            view.origin[2] + view.eye_height,
        ];
        let from = sight.map_or(eye, |g| g.eye);
        // Through the reaction delay the gun is not laid on the target.
        let miss =
            enemy.and_then(|(at, vel)| Some((at, vel, self.seat_miss(seat.speed, from, at, vel)?)));
        if let Some((at, vel, miss)) = miss {
            let (pitch, yaw) = match sight {
                Some(g) => {
                    let [p, y] = angles_from(g.eye, lead(g.eye, at, vel, seat.gun_speed));
                    (p, y)
                }
                None if seat.gun_yaw.is_some() => {
                    aim_angles(view, lead(eye, at, vel, seat.gun_speed))
                }
                None => aim_angles(view, at),
            };
            let (pitch, yaw) = (pitch + miss[0], yaw + miss[1]);
            aim = [pitch, yaw];
            // A four-wheel's driver has no gun (0x1 sounds the horn); a
            // passenger fires his own weapon, a tap at a time.
            let laid = match seat.gun_yaw {
                Some(g) => yaw_diff(yaw, g).abs() < LAID_DEG,
                None => seat.seat > 2 && yaw_diff(yaw, view.view[1]).abs() < LAID_DEG,
            };
            let gun = seat.gun_yaw.is_some() || seat.seat > 2;
            if self.shoot && gun && laid && !friend_in_line && line_on {
                let tap =
                    seat.gun_yaw.is_some() || view.automatic || self.rider.seated.is_multiple_of(2);
                if tap {
                    cmd.buttons |= msg::BUTTON_ATTACK;
                    self.rider.gun_foe = foot.map(|e| e.slot);
                }
            }
        } else if let Some((g, (spot, laid))) = shell {
            // The view from the chase camera onto the base: the shell
            // bends toward where it meets the world (coduo-vehicles.md 13),
            // and goes when the server finds its line on the base.
            aim = angles_from(g.eye, spot);
            // A base is no player: the shell goes with shooting off, as
            // a breach rocket does.
            if laid {
                cmd.buttons |= msg::BUTTON_ATTACK;
                self.rider.gun_foe = None;
            }
            // The SU-152's and the Elefant's hull turns to the view.
            if !seat.traverse {
                cmd.up = 127;
            }
        } else if seat.gun_yaw.is_some() && seat.seat == 1 {
            // A tank's turret looks the way it drives.
            aim = [0.0, seat.yaw];
        }
        // The view turns at the bot's rate, a seat's gun as a hand would.
        cmd.angles = cmd_angles(view, self.turn_toward(view, aim));
        // A hull that has struck something for seconds on end, driven or
        // sliding, is about to destroy itself and everyone in it.
        let wedged = seat.contact_ms >= LEAVE_CONTACT_MS;
        // A rider whose driver's seat stands empty moves to it: a tank's
        // holds the main gun as well as the wheel, and a jeep's gunner
        // with nobody to shoot drives on. `prevvehslot` steps down to the
        // nearest free seat. Not with under a
        // change's wait of the ride's headway window left: the window
        // carries into the seat, and a gunner 8 s in a hull that made none
        // took the wheel and got out after the change's 1.5 s.
        let r = &mut self.rider;
        let wheel = seat.seat > 1
            && !seat.driven
            && !seat.off
            && !wedged
            && !r.leaving
            && (seat.tank || enemy.is_none())
            && r.cycles < CYCLE_TRIES
            && r.unmade + CYCLE_TICKS < PROGRESS_TICKS;
        r.cycle_wait = r.cycle_wait.saturating_sub(1);
        if wheel && r.cycle_wait == 0 {
            r.cycle = true;
            r.cycles += 1;
            r.cycle_wait = CYCLE_TICKS;
        }
        let abandoned = seat.seat > 1 && !seat.driven && self.rider.idle > UNDRIVEN_TICKS && !wheel;
        // A ride ends on its clock, but not while the gun breaches a base:
        // 35 shells take one, three seconds apart.
        let done = self.rider.seated > RIDE_TICKS && shell.is_none()
            || self.rider.shell_wait > SHELL_WAIT_TICKS
            || self.rider.idle > IDLE_TICKS
            || wedged
            || abandoned
            || headless
            || seat.off;
        if done || self.rider.leaving {
            self.rider.leaving = true;
            cmd.forward = 0;
            cmd.right = 0;
            cmd.buttons &= !msg::BUTTON_ATTACK;
            // Each seat presses on its own frames, one in `EXIT_FRAMES`:
            // two riders out of one tank on one frame lose the second's
            // `deactivated` to stock `_tankdrive_gmi::deactivated`'s loop,
            // whose old HUD thread then reads the destroyed fire icons
            // (seed 15).
            let frame = seat.level_ms / super::FRAME_MS;
            self.rider.pressed =
                frame.rem_euclid(EXIT_FRAMES) == (seat.seat as i32 - 1) % EXIT_FRAMES;
            if self.rider.pressed {
                cmd.buttons |= msg::BUTTON_USE;
            }
        }
        cmd
    }

    /// The driver's keys toward the waypoint: `rightmove` steers both
    /// kinds, a tank turns in place, a four-wheel only rolling
    /// (coduo-vehicles.md 2, 12).
    fn drive(&mut self, view: &BotView, seat: SeatView, cmd: &mut UserCmd) {
        let r = &mut self.rider;
        let edge_was = r.edge_turn.take();
        // A new contact's clock starts under the last back-off's.
        if seat.contact_ms < r.backed_contact {
            r.backed_contact = 0;
        }
        let to = run_over(view, seat)
            .or(view.waypoint)
            .filter(|w| (w[0] - seat.origin[0]).hypot(w[1] - seat.origin[1]) > PASSED);
        // A fight holds a tank still for the gun; a four-wheel drives on.
        // Both wait for a teammate on his way in.
        let crew = seat.boarding && r.seated < CREW_WAIT_TICKS;
        r.crew_wait = crew;
        let hold = seat.tank && r.fighting || crew;
        let Some(to) = to.filter(|_| !hold) else {
            // Short of a goal the hull cannot reach, the driver gets out
            // at once and walks on: idle, it sat 5 s at the route's end
            // first.
            if !hold && to.is_none() && seat.short {
                r.leaving = true;
            }
            let there = !hold && to.is_none() && !seat.short;
            r.backing = false;
            r.turning = false;
            r.stall = 0;
            r.wall_ticks = 0;
            r.idle = if hold { 0 } else { r.idle + 1 };
            // Ground made counts from where a hold left the hull: from an
            // older spot, the way back across it after a fight read as
            // headway and a tank dithered 12 s round one place (seed 25).
            if hold {
                r.progress_from = seat.origin;
            }
            if there {
                self.hull_at_recall(view);
                // The objective's spot is a body's: a ride there ends where
                // the hull's route does and the hull stops, not 5 s later.
                let goal = self.goal(view);
                if seat.speed.abs() < STALL_SPEED
                    && matches!(goal, Goal::To(_) | Goal::Hold)
                    && self.objective_goal(view) == Some(goal)
                {
                    self.rider.leaving = true;
                }
            }
            return;
        };
        r.idle = 0;
        if super::dist_sq(seat.origin, r.progress_from) > PROGRESS * PROGRESS {
            r.progress_from = seat.origin;
            r.stalls = 0;
            r.unmade = 0;
        }
        // A hull that backs, turns and creeps round one tight spot without
        // ever stalling outright is let go of too.
        r.unmade += 1;
        if r.unmade > PROGRESS_TICKS {
            r.leaving = true;
        }
        if seat.contact_ms == 0 {
            r.backed_nowhere = false;
        }
        if r.reverse > 0 {
            r.reverse -= 1;
            r.backed_contact = seat.contact_ms;
            if r.reverse == 0 {
                r.backed_nowhere = seat.contact_ms > 0
                    && super::dist_sq(seat.origin, r.reverse_from) < STALL_DIST * STALL_DIST;
            }
            // Nobody is run over: the back-off waits on him.
            let clear = if r.reverse_forward < 0 {
                !seat.crowd.behind
            } else {
                !seat.crowd.ahead
            };
            if clear {
                cmd.forward = r.reverse_forward;
                cmd.right = r.reverse_right;
            }
            return;
        }
        let want = (to[1] - seat.origin[1])
            .atan2(to[0] - seat.origin[0])
            .to_degrees();
        let off = yaw_diff(want, seat.yaw);
        // A four-wheel does not turn in place: with the waypoint far behind
        // it backs round on the opposite lock rather than sweep a wide circle
        // into what stands beside it.
        r.backing = !seat.tank
            && seat.room_behind
            && off.abs() > if r.backing { BACK_TURN_END } else { BACK_TURN };
        // Positive `rightmove` turns the hull clockwise, the yaw down; a
        // four-wheel rolling back turns the other way on the same lock.
        let steer = if off > STEER_SLACK {
            -127
        } else if off < -STEER_SLACK {
            127
        } else {
            0
        };
        cmd.right = if r.backing && seat.speed <= 0.0 {
            -steer
        } else {
            steer
        };
        r.turning = seat.tank
            && off.abs()
                > if r.turning {
                    TURN_IN_PLACE_END
                } else {
                    TURN_IN_PLACE
                };
        cmd.forward = if r.backing {
            -127
        } else if r.turning {
            0
        } else {
            127
        };
        if seat.tank && seat.contact_ms > 0 {
            let turn = cmd.forward == 0;
            r.edge_flips += u32::from(edge_was.is_some_and(|t| t != turn));
            r.edge_turn = Some(turn);
        }
        // A teammate in the way: the hull holds rather than run him over,
        // and backs off when he stays (a bot walking the same route).
        if cmd.forward > 0 && seat.crowd.ahead
            || cmd.forward < 0 && seat.crowd.behind
            || cmd.forward == 0 && seat.crowd.beside
        {
            cmd.forward = 0;
            cmd.right = 0;
            r.stall = 0;
            r.wall_ticks = 0;
            r.blocked += 1;
            // Backed off straight, or rolled on when somebody stands behind
            // too: a turn in place held by a teammate at its back corner.
            let way = if !seat.crowd.behind {
                Some(-127)
            } else if !seat.crowd.ahead {
                Some(127)
            } else {
                None
            };
            if let Some(way) = way.filter(|_| r.blocked >= BLOCKED_TICKS) {
                r.blocked = 0;
                r.reverse = REVERSE_TICKS;
                r.reverse_from = seat.origin;
                r.reverse_right = 0;
                r.reverse_forward = way;
            }
            return;
        }
        // A teammate milling round the hull clears it for a tick at a time:
        // the hold's count runs down rather than starting over.
        r.blocked = r.blocked.saturating_sub(1);
        let keyed = cmd.forward != 0 || cmd.right != 0;
        // A window is judged by the keys it opened under: a tank that
        // pivoted most of it and drove the last tick read as stalled on
        // ground, and one that drove and then pivoted on its turn.
        let pivot = cmd.forward == 0;
        // A turn in place out of contact is judged from where the hull
        // stopped rolling: braking from a drive or a back-off and spinning
        // its turn round took most of a window opened at speed, and an open
        // turn read as blocked.
        let rolling = pivot && seat.speed.abs() >= STALL_SPEED && seat.contact_ms == 0;
        if !keyed || r.stall == 0 || pivot != r.stall_pivot || rolling {
            r.stall_from = seat.origin;
            r.stall_yaw = seat.yaw;
            r.stall_pivot = pivot;
            r.stall = 0;
        }
        r.stall = if keyed { r.stall + 1 } else { 0 };
        let stalled = r.stall >= STALL_TICKS && {
            r.stall = 0;
            if cmd.forward != 0 {
                super::dist_sq(seat.origin, r.stall_from) < STALL_DIST * STALL_DIST
            } else {
                yaw_diff(seat.yaw, r.stall_yaw).abs() < STALL_TURN
            }
        };
        // A tank in contact is judged over its contact ticks whatever the
        // keys: a key flip at `TURN_IN_PLACE` restarted both other windows.
        let walled = seat.tank && keyed && seat.contact_ms > 0;
        if r.wall_ticks == 0 {
            r.wall_from = seat.origin;
            r.wall_yaw = seat.yaw;
        }
        r.wall_ticks = if walled { r.wall_ticks + 1 } else { 0 };
        let wedged = r.wall_ticks >= STALL_TICKS && {
            r.wall_ticks = 0;
            yaw_diff(seat.yaw, r.wall_yaw).abs() < STALL_TURN
                && super::dist_sq(seat.origin, r.wall_from) < STALL_DIST * STALL_DIST
        };
        // The contact back-off counts the contact since the last back-off
        // ended: one that ends still grinding gets its turn tried and judged
        // again, where it backed off again at once.
        let pressed = seat.contact_ms - r.backed_contact >= BACK_OFF_CONTACT_MS;
        // A turn blocked again after a back-off that made no ground, in
        // contact all along: the hull is wedged front and back, and its
        // riders sat on to the 5 s of contact that gets them out.
        if pivot && (wedged || stalled) && r.backed_nowhere {
            r.leaving = true;
        }
        if stalled || wedged || pressed {
            r.stall = 0;
            r.wall_ticks = 0;
            r.stalls += 1;
            r.reverse = REVERSE_TICKS;
            r.reverse_from = seat.origin;
            // A hull stalled backing round drives off forward.
            r.reverse_forward = if cmd.forward < 0 { 127 } else { -127 };
            // Backing out steers the other way round the obstacle.
            r.reverse_right = if cmd.right == 0 { 127 } else { cmd.right };
            if r.stalls >= STALLS {
                r.leaving = true;
            }
        }
    }
}

/// A four-wheel's driver with an enemy on foot in sight within
/// [`RUN_OVER_RANGE`] and [`RUN_OVER_ARC`] of the bonnet steers at him,
/// ahead by the time the hull takes to reach him, off the route: the
/// point to drive at.
fn run_over(view: &BotView, seat: SeatView) -> Option<[f32; 3]> {
    let e = view.enemy.filter(|_| !seat.tank)?;
    let d = (e.origin[0] - seat.origin[0]).hypot(e.origin[1] - seat.origin[1]);
    let bearing = (e.origin[1] - seat.origin[1])
        .atan2(e.origin[0] - seat.origin[0])
        .to_degrees();
    if d >= RUN_OVER_RANGE || yaw_diff(bearing, seat.yaw).abs() >= RUN_OVER_ARC {
        return None;
    }
    let t = d / seat.speed.abs().max(RUN_OVER_LEAD_SPEED);
    Some([
        e.origin[0] + e.velocity[0] * t,
        e.origin[1] + e.velocity[1] * t,
        e.origin[2],
    ])
}

/// The other side's standing `bas` base nearest the bot that its tank's
/// gun has a shot at: the aim point, and whether a shell fired now bursts
/// on it.
fn bas_shot(view: &BotView) -> Option<([f32; 3], bool)> {
    let Some(super::UoView::Bas(b)) = view.uo.as_ref() else {
        return None;
    };
    b.bases
        .iter()
        .filter(|x| !x.ours && !x.breached)
        .filter_map(|x| Some((x.shot?, x.laid)))
        .min_by(|a, b| {
            super::dist_sq(view.origin, a.0).total_cmp(&super::dist_sq(view.origin, b.0))
        })
}

/// The view (pitch, yaw) from `from` onto `at`.
pub(crate) fn angles_from(from: [f32; 3], at: [f32; 3]) -> [f32; 2] {
    let d: [f32; 3] = std::array::from_fn(|i| at[i] - from[i]);
    let pitch = -d[2].atan2(d[0].hypot(d[1]).max(1.0)).to_degrees();
    [pitch.clamp(-80.0, 80.0), d[1].atan2(d[0]).to_degrees()]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Getting out keeps the gates' rockets-at-armor count, as a death
    /// does (BUG-106).
    #[test]
    fn getting_out_keeps_the_rocket_count() {
        let mut bot = Bot::new("allies", true, 1);
        bot.rider.seated = 5;
        bot.rider.rockets = 3;
        let _ = bot.think_vehicle(&crate::bots::tests::view(), UserCmd::default());
        assert_eq!(bot.rider.seated, 0);
        assert_eq!(bot.rockets_at_armor(), 3);
    }

    /// A tank `x` ahead of the origin, broadside on: its near side at
    /// `x - 60`.
    fn tank_ahead(x: f32) -> VehicleSpot {
        VehicleSpot {
            num: 7,
            origin: [x, 0.0, 0.0],
            yaw: 90.0,
            mins: [-100.0, -60.0, 0.0],
            maxs: [100.0, 60.0, 80.0],
            tank: true,
        }
    }

    /// The driver's seat of [`tank_ahead`] at 80.
    fn driving() -> SeatView {
        SeatView {
            seat: 1,
            tank: true,
            origin: [80.0, 0.0, 0.0],
            yaw: 90.0,
            speed: 0.0,
            gun_yaw: Some(90.0),
            driven: true,
            boarding: false,
            gun_speed: 10000.0,
            crowd: Crowd::default(),
            room_behind: false,
            contact_ms: 0,
            level_ms: 0,
            sight: None,
            shell_on: true,
            shell_reach: true,
            traverse: true,
            capturing: false,
            short: false,
            off: false,
        }
    }

    /// Whether the bot presses use at `v` within a few ticks.
    fn presses(bot: &mut Bot, v: &BotView) -> bool {
        (0..4).any(|_| {
            bot.think_vehicle(v, UserCmd::default())
                .is_some_and(|c| c.buttons & msg::BUTTON_USE != 0)
        })
    }

    /// A bot just out of a ride keeps off vehicles, but not once it is
    /// stranded beside one: it gets back in. One past its reach is no way
    /// out, nor any inside a burning hull's reach, whose blast takes it too,
    /// one that starts to burn while the bot boards included.
    #[test]
    fn a_stranded_bot_boards_the_vehicle_beside_it() {
        let mut bot = Bot::new("allies", true, 1);
        bot.rider.seated = 5;
        let mut v = crate::bots::tests::view();
        v.origin = [0.0; 3];
        v.vehicles = vec![tank_ahead(80.0)];
        assert!(!presses(&mut bot, &v), "still resting from its ride");
        v.stranded = true;
        v.vehicles = vec![tank_ahead(400.0)];
        assert!(!presses(&mut bot, &v), "out of reach");
        v.vehicles = vec![tank_ahead(80.0)];
        v.wrecks = vec![[0.0, 200.0, 0.0]];
        assert!(!presses(&mut bot, &v), "beside a burning hull");
        v.wrecks.clear();
        assert!(presses(&mut bot, &v));
        assert_eq!(bot.vehicle_target(), Some(7));
        v.wrecks = vec![[0.0, 200.0, 0.0]];
        assert!(!presses(&mut bot, &v), "a hull burns while it boards");
    }

    /// With its objective near a bot boards nothing, but stranded it gets
    /// into the vehicle beside it, and goes on boarding while the strand
    /// read lapses for a few ticks, as it does when a hull parks or moves
    /// off.
    #[test]
    fn a_stranded_bot_near_its_objective_boards_all_the_same() {
        let mut bot = Bot::new("allies", true, 1);
        let mut v = crate::bots::tests::sd_view(crate::bots::ObjRole::Attack);
        v.origin = [600.0, 0.0, 0.0];
        v.vehicles = vec![tank_ahead(680.0)];
        let Some(Goal::To(site)) = bot.objective_goal(&v) else {
            panic!("no site to walk to");
        };
        assert!(crate::bots::dist_sq(v.origin, site) < OBJECTIVE_FAR * OBJECTIVE_FAR);
        assert!(!presses(&mut bot, &v), "a ride to a site this near");
        v.stranded = true;
        assert!(presses(&mut bot, &v));
        v.stranded = false;
        assert!(presses(&mut bot, &v), "dropped as the strand read lapsed");
    }

    /// A stranded bot whose way out by vehicle failed, not let in or let
    /// out stranded again, gets its `kill` before it tries a second one:
    /// also where the pen is read only once the hull it left has rolled to
    /// a stop. Not let in costs it none of its rest after a ride.
    #[test]
    fn a_way_out_that_fails_still_ends_in_the_kill() {
        let mut v = crate::bots::tests::view();
        (v.origin, v.on_ground, v.stranded) = ([0.0; 3], true, true);
        v.vehicles = vec![tank_ahead(80.0)];
        // Never let in.
        let mut bot = Bot::new("allies", false, 1);
        bot.rider.seated = 5;
        let killed = (0..400).position(|_| {
            bot.think(&v);
            bot.take_kill() == Some(crate::bots::Respawn::Stuck)
        });
        let killed = killed.expect("no kill beside a tank it cannot board") as u32;
        assert_eq!(bot.rider.rest, RIDDEN_TICKS - killed);
        // Let out where it got in, the pen read `late` ticks after.
        for late in [0, 66] {
            v.stranded = true;
            let mut bot = Bot::new("allies", false, 1);
            bot.think(&v);
            assert_eq!(bot.vehicle_target(), Some(7));
            bot.rider.seated = 5;
            for t in 0.. {
                v.stranded = t >= late;
                bot.think(&v);
                assert_eq!(
                    bot.vehicle_target(),
                    None,
                    "boarded again at tick {t}, the pen read at {late}"
                );
                if bot.take_kill().is_some() {
                    break;
                }
                assert!(t < late + 220, "no kill, the pen read at {late}");
            }
        }
    }

    /// The ride a stranded bot takes as its way out roams, whatever its
    /// objective, and ends once it has made ground.
    #[test]
    fn a_way_out_drives_anywhere_and_ends_once_clear() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = crate::bots::tests::view();
        (v.origin, v.on_ground, v.stranded) = ([0.0; 3], true, true);
        v.vehicles = vec![tank_ahead(80.0)];
        v.post = Some([5000.0, 0.0, 0.0]);
        bot.think(&v);
        assert_eq!(bot.vehicle_target(), Some(7));
        let mut seat = driving();
        v.stranded = false;
        v.waypoint = Some([80.0, 2000.0, 0.0]);
        let mut gets_out = |seat: SeatView| {
            v.seat = Some(seat);
            assert_eq!(bot.goal(&v), Goal::Roam);
            bot.think(&v).buttons & msg::BUTTON_USE != 0
        };
        assert!(!gets_out(seat));
        seat.origin[1] = PROGRESS + 1.0;
        assert!(gets_out(seat));
    }

    /// A ride out that made ground leaves no wait for the next: shut in
    /// again in the same life, the bot boards at once.
    #[test]
    fn a_way_out_that_worked_leaves_no_wait() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = crate::bots::tests::view();
        (v.origin, v.on_ground, v.stranded) = ([0.0; 3], true, true);
        v.vehicles = vec![tank_ahead(80.0)];
        assert!(presses(&mut bot, &v));
        let mut seat = driving();
        v.stranded = false;
        v.seat = Some(seat);
        bot.think(&v);
        seat.origin[1] = PROGRESS + 1.0;
        v.seat = Some(seat);
        bot.think(&v);
        // Out beside the hull: the first tick still reads the old pen.
        (v.seat, v.stranded) = (None, true);
        bot.think(&v);
        assert!(!bot.rider.way_out, "back in on the old pen's read");
        v.stranded = false;
        v.vehicles.clear();
        (0..100).for_each(|_| _ = bot.think(&v));
        v.stranded = true;
        v.vehicles = vec![tank_ahead(80.0)];
        assert!(presses(&mut bot, &v), "the wait of a ride that worked");
    }

    /// A vehicle walked to past the pick's reach is kept, until another
    /// comes within the reach.
    #[test]
    fn a_vehicle_in_reach_wins_over_one_walked_to_past_it() {
        let spot = |num, x| VehicleSpot {
            num,
            origin: [x, 0.0, 0.0],
            yaw: 0.0,
            mins: [-100.0, -60.0, 0.0],
            maxs: [100.0, 60.0, 80.0],
            tank: true,
        };
        let mut bot = Bot::new("allies", true, 1);
        let mut v = crate::bots::tests::view();
        v.origin = [0.0; 3];
        let mut target = |vehicles| {
            v.vehicles = vehicles;
            let _ = bot.think_vehicle(&v, UserCmd::default());
            bot.vehicle_target()
        };
        assert_eq!(target(vec![spot(7, 800.0)]), Some(7));
        assert_eq!(target(vec![spot(7, 1500.0)]), Some(7));
        assert_eq!(target(vec![spot(7, 1500.0), spot(8, 600.0)]), Some(8));
        assert_eq!(target(vec![spot(7, 700.0), spot(8, 600.0)]), Some(8));
    }

    /// Two vehicles about [`SEEK_RANGE`] off on either side: the one walked
    /// to is kept as the walk's detour takes it just past the reach. On UO
    /// mp_berlin a bot between two swapped them every 8 ticks and paced
    /// one spot for 12 s.
    #[test]
    fn a_vehicle_walked_to_is_kept_over_one_barely_nearer() {
        let spot = |num, x| VehicleSpot {
            num,
            origin: [x, 0.0, 0.0],
            yaw: 0.0,
            mins: [-100.0, -60.0, 0.0],
            maxs: [100.0, 60.0, 80.0],
            tank: true,
        };
        let mut bot = Bot::new("allies", true, 1);
        let mut v = crate::bots::tests::view();
        v.origin = [0.0; 3];
        let mut target = |vehicles| {
            v.vehicles = vehicles;
            let _ = bot.think_vehicle(&v, UserCmd::default());
            bot.vehicle_target()
        };
        assert_eq!(target(vec![spot(7, 990.0), spot(8, -1000.0)]), Some(7));
        assert_eq!(target(vec![spot(7, 1005.0), spot(8, -985.0)]), Some(7));
        assert_eq!(target(vec![spot(7, 1005.0), spot(8, -870.0)]), Some(8));
    }

    /// A seat gun's new target waits out the reaction delay, then the miss
    /// starts at `error_start` and decays to `error_floor`, as on foot; the
    /// same target out of sight past `forget_ticks` is a new one.
    #[test]
    fn a_seat_gun_reacts_and_settles_by_the_skill() {
        let mut bot = Bot::new("allies", true, 1);
        bot.skill.reaction_min = 3;
        bot.skill.reaction_spread = 0;
        let (from, at) = ([0.0; 3], [1000.0, 0.0, 0.0]);
        let miss = |b: &mut Bot| {
            b.seat_miss(0.0, from, at, [0.0; 3])
                .map(|m| m[0].hypot(m[1]))
        };
        bot.seat_track(Some(3));
        for _ in 0..3 {
            assert_eq!(miss(&mut bot), None, "laid through the reaction delay");
        }
        let deg = |error: f32| (error * 2.0 / 1000.0).atan().to_degrees();
        let s = bot.skill;
        let first = miss(&mut bot).unwrap();
        assert!(
            (first - deg(s.error_start * s.error_decay)).abs() < 1e-3,
            "{first}"
        );
        let later = (0..40).map(|_| miss(&mut bot).unwrap()).last().unwrap();
        assert!((later - deg(s.error_floor)).abs() < 1e-3, "{later}");
        for _ in 0..=s.forget_ticks {
            bot.seat_track(None);
        }
        bot.seat_track(Some(3));
        assert_eq!(miss(&mut bot), None, "a forgotten target reacts again");
    }
}
