//! Server-side client state: usercmds in, wire playerstate out.

use crate::game::host::SimOp;
use crate::push::Rider;
use glam::Vec3;
use vcod_common::fguard;
use vcod_common::movetrace::{Body, CONTENTS_BODY, CONTENTS_CORPSE, MoveWorld};
use vcod_common::net::flags::{
    EF_CROUCH, EF_DEAD, EF_MOUNTED_DUCK, EF_MOUNTED_PRONE, EF_MOUNTED_STAND, EF_PRONE,
    PMF_BACKWARDS_RUN, PMF_DUCKED, PMF_JUMP_HELD, PMF_LADDER, PMF_MELEE_HELD, PMF_OWN_VIEW,
    PMF_PRONE, PMF_PRONE_BLOCKED, PMF_PRONE_DIVE, PMF_PRONE_STILL, PMF_RESPAWNED,
};
pub use vcod_common::net::flags::{
    EF_TELEPORT_BIT, PM_DEAD, PM_DEAD_LINKED, PM_INTERMISSION, PM_NORMAL_LINKED, PM_SPECTATOR,
};
use vcod_common::net::msg::{self, EsField, PsField, UserCmd};
use vcod_common::net::protocol::{Cod1Wire, ENTITYNUM_NONE};
use vcod_common::net::trajectory;
use vcod_common::pmove::cmd::{self, ANGLE2SHORT, EventRing, view_angles};
use vcod_common::pmove::{self, PmEvent};
use vcod_common::weapon::WeaponDef;
// Event ids: docs/research/cod11-events-and-fx.md.
use vcod_common::net::event_ids::{
    EV_BULLET_HIT_CLIENT_LARGE, EV_BULLET_HIT_CLIENT_SMALL, EV_DEATH, EV_PAIN,
    EV_PLAYER_TELEPORT_IN, EV_PLAYER_TELEPORT_OUT, EV_STANCE_FORCE_CROUCH, EV_STANCE_FORCE_PRONE,
    EV_STANCE_FORCE_STAND, EV_STEP_VIEW,
};
// `ET_PLAYER`, what another client sees a player as
// (`crates/client/src/entities.rs` carries the table).
use vcod_common::net::flags::ET_PLAYER;
use vcod_common::net::flags::{EF_FIRING, EF_TALK};
// `pingPlayer`'s bits (docs/research/cod11-hud-protocol.md, "Compass
// friendlies").
use vcod_common::net::flags::{EF_FRIEND_PING, EF_PING};

/// A player entity's `eFlags` and `pos.trDuration`, off the retail two-probe
/// capture.
const PLAYER_EFLAGS: i32 = 16;
const PLAYER_TR_DURATION: i32 = 50;

/// How far behind the frame `ClientSpawn` puts `commandTime` before its own
/// think runs the client up to it (0x42a48).
const SPAWN_THINK_MS: f32 = 100.0;

/// What `linkTo` left on a client: the parent, the gap to it and the velocity
/// at the link, which retail holds under it (object-model doc 23.2). `Server`
/// applies all three every tick.
#[derive(Debug, Clone, PartialEq)]
pub struct Link {
    pub to: crate::game::link::ClientLink,
    pub velocity: [f32; 3],
}

/// A rider's animscript conditions: `mounted` names the seat, `vehicle`
/// the kind and `vehicle_motion` the hull's (condition slots 2, 3 and 4 of
/// `BG_AnimUpdatePlayerStateConditions`, game.mp.uo 0x1c973).
fn seat_conditions(seat: Option<Seat>) -> (Option<String>, Option<String>, Option<String>) {
    let Some(s) = seat else {
        return (None, None, None);
    };
    let mounted = match s.pos {
        1 => "vehdriver".to_string(),
        2 => "vehgunner".to_string(),
        n => format!("vehpassenger{}", n - 2),
    };
    let vehicle = match s.kind {
        2 => "tank",
        5 => "flak88",
        _ => "jeep",
    };
    // Slot 4's value table opens on `** UNUSED **`: a first boarding's cmds before the end
    // frame sets the motion match no `vehicle_motion` clause (coduo-vehicles.md 11.4).
    let motion = match s.motion {
        1 => Some("idle"),
        2 => Some("forward"),
        3 => Some("reversing"),
        _ => None,
    };
    (
        Some(mounted),
        Some(vehicle.to_string()),
        motion.map(str::to_string),
    )
}

/// A seated rider's playerstate half: `viewlocked_entNum`, `vehPos`, `vehType`,
/// `vehMotion`, the hull's angles pmove clamps the view about, and the
/// hull-view bit (UO `eFlags` 0x200000).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Seat {
    pub vehicle: u32,
    pub pos: i32,
    pub kind: i32,
    pub motion: i32,
    pub angles: [f32; 3],
    pub hull_view: bool,
    /// The gunner's MG is overheated (`pm_flags` 0x800000).
    pub overheated: bool,
    /// The offset `VEH_LinkPlayer` linked the player at, in the seat tag's
    /// axes: `BG_GetVehiclePosOffset` of the slot it asked for, which a use
    /// asks as 0 (coduo-vehicles.md 13.7, "The tank driver's link offset").
    pub link_offset: [f32; 3],
}

/// One `EV_PAIN` per 700 ms (combat doc, section 6, step 9).
const PAIN_DEBOUNCE_MS: i32 = 700;
/// `finishPlayerDamage`'s knockback (combat doc, 4.5): the stance scales,
/// the cap, and `g_knockback / 250` ([`ClientSim::knockback`]).
const KNOCKBACK_STAND: f32 = 0.3;
const KNOCKBACK_DUCKED: f32 = 0.15;
const KNOCKBACK_PRONE: f32 = 0.02;
const KNOCKBACK_MAX: i32 = 60;
const KNOCKBACK_MASS: f32 = 250.0;

/// `finishPlayerDamage`'s per-frame accumulator (combat doc, 4.5): what the
/// frame's hits added up to and where the last one came from, which
/// `P_DamageFeedback` turns into the four wire fields at end-frame.
#[derive(Clone, Copy, Default)]
struct DamageAccum {
    taken: i32,
    /// The normalised damage direction, or `None` for a hit that carried
    /// no direction, which the feedback marks with 255/255.
    from: Option<Vec3>,
}

/// `ps.damageEvent`, `damageCount`, `damageYaw`, `damagePitch`. They keep
/// their last values between hits: the client detects a hit by
/// `damageEvent` changing (combat doc, section 6).
#[derive(Clone, Copy, Default)]
struct DamageFeedback {
    event: i32,
    count: i32,
    yaw: i32,
    pitch: i32,
}

/// `serverCursorHintString`'s no-hint sentinel, which is retail's -1 in an
/// 8-bit netfield. A different field from `serverCursorHint`, whose own
/// no-hint value is 0. Object model doc, section 20.
const NO_CURSOR_HINT_STRING: i32 = 0xff;

/// `stats[3]`'s "no teammate": retail's -1 in six raw bits, so the wire
/// cannot tell it from client 63 (docs/protocol-1.1.md, "Block 1").
const NO_TEAMMATE: i32 = 63;

/// `ANGLE2SHORT(spawn_angle) - cmd.angles`, RTCW's `SetClientViewAngle`
/// (protocol-1.1.md, "View angles"). `cmd_angles` are the client's last ones:
/// only a fresh connect's are zero.
fn spawn_delta_angles(angles: [f32; 3], cmd_angles: [i32; 3]) -> [i32; 3] {
    std::array::from_fn(|i| ((angles[i] * ANGLE2SHORT) as i32 & 0xffff) - cmd_angles[i])
}

/// The movement path a client is on, and with it the half of the wire
/// playerstate that a spectator and a player disagree about.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PmType {
    /// `pm_type` 0 on the wire.
    Normal,
    /// `pm_type` 4 on the wire, the value every client carries before it
    /// answers the team menu.
    Spectator,
    /// `pm_type` 5, the camera a level's end parks every client at
    /// (docs/research/cod11-map-cycle.md section 6.2). Nothing moves it and
    /// nothing it presses is read.
    Intermission,
}

/// The end frame [`ClientSim::commit_pose`] runs in.
#[derive(Clone, Copy, Debug)]
pub struct EndFrame {
    pub frametime_ms: i32,
    /// The client's last processed cmd's serverTime.
    pub command_time: i32,
    /// `level.time`, which the DObj's clocks are kept in.
    pub now_ms: i32,
    pub client_num: i32,
}

/// What [`ClientSim::vehicle_overlap`] found of a body inside a vehicle's hull
/// (coduo-vehicles.md 11.6), all at `at`, the body's origin ahead of the pmove.
#[derive(Clone, Copy, Debug)]
pub struct VehicleOverlap {
    pub entity: u32,
    pub unlink: bool,
    pub struck: Option<crate::game::vehicle::physics::PlayerPush>,
    pub prone: bool,
    pub at: Vec3,
}

/// A gunner's turret group and the one his legs left, each with its rows
/// and leaves (`ClientSim::gunner_leaves`, `gunner_left`).
pub type TurretLegs = (
    Option<(usize, Vec<vcod_common::turretpose::TurretRow>)>,
    Option<(usize, Vec<vcod_common::turretpose::TurretRow>)>,
);

/// The events the event copy skips, played only for the client they belong to:
/// 1.1d's and 1.5b's `iSingleClientEvents`, UO's in its own numbering
/// (cod11-events-and-fx.md 2.1).
const PS_ONLY_EVENTS: [i32; 6] = [
    EV_STANCE_FORCE_STAND,
    EV_STANCE_FORCE_CROUCH,
    EV_STANCE_FORCE_PRONE,
    EV_STEP_VIEW,
    EV_BULLET_HIT_CLIENT_SMALL,
    EV_BULLET_HIT_CLIENT_LARGE,
];

/// One client's simulated state. `pm_type` selects the movement path, the way
/// retail's own `playerState_t` does: a client is a spectator before the menu
/// and a player after, within one connection.
pub struct ClientSim {
    pub ps: pmove::PlayerState,
    pub pm_type: PmType,
    /// `ps.eventSequence`, `ps.events` and `ps.eventParms`. Cleared at a
    /// respawn: retail's own respawn frame reads an empty ring at sequence 0
    /// (`docs/research/cod11-combat.md` 9.2).
    pub ring: EventRing,
    /// The entity's own `eventSequence`, `events` and `eventParms`, which
    /// [`Self::write_entity`] fills off `ring`. A spawn keeps it: its memset
    /// is the client's, not the entity's (cod11-events-and-fx.md 2.1).
    pub body_ring: EventRing,
    /// How far `ring` was copied onto `body_ring`: the playerstate word at
    /// +0xa8, which the spawn's memset clears with the ring. Counts as
    /// [`EventRing::count`] does, past the wire's eight bits.
    body_mark: i32,
    /// The entity's `eventParm`, one event's parm off `ring` per
    /// [`Self::write_entity`] (cod11-events-and-fx.md 2.1.1).
    body_parm: i32,
    /// How far that walk got: playerstate +0x3d0 (UO +0x620), cleared at a
    /// spawn with the ring.
    parm_mark: i32,
    /// The model configstring index `setViewmodel` left on the client,
    /// mirrored from the script host every frame the way the weapons are.
    pub viewmodel_index: i32,
    /// `ps.shellshockIndex`, `shellshockTime`, `shellshockDuration`, from
    /// `ClientLife::shellshock`.
    pub shellshock: [i32; 3],
    /// The body, head and helmet the character script dressed this client in,
    /// mirrored the same way: the locational trace poses the grafted rig they
    /// make (`crate::game::hitrig`).
    pub assembly: crate::game::hitrig::Assembly,
    /// The DObj those models were last built into, whose ignoreCollision
    /// bits the hit walk reads until a rebuild.
    dobj: crate::game::hitrig::PlayerDObj,
    /// The pose [`Self::commit_pose`] took at the last end frame, which every
    /// locational trace until the next one meets.
    pose: crate::game::combat::BodyPose,
    /// The client's per-axis view offset, added back onto each cmd's angle
    /// by both `step` and the connected client itself.
    /// docs/protocol-1.1.md, "View angles".
    delta_angles: [i32; 3],
    /// `ps.viewangles`: the sum of the two above with the roll. A dead or
    /// intermission client's holds, since both return before
    /// `PM_UpdateViewAngles`.
    view_angles: [f32; 3],
    /// `serverTime` the running eye-height lerp started at, cleared when it
    /// settles. The client runs the lerp from it (protocol-1.1.md, "The
    /// view-height lerp").
    view_lerp_start: Option<i32>,
    /// The animation channels, driven by `update_anims` after each frame's
    /// moves and read straight into the wire playerstate.
    anim: vcod_common::animscript::AnimState,
    /// Whether the sim was off the ground last frame, so `update_anims` can
    /// raise `jump` and `land` on the edges rather than every frame.
    was_airborne: bool,
    /// The animscript's `strafing` condition: only a cmd that asks for movement
    /// changes it (`game.mp.i386.so` 0x32504).
    strafing: Option<vcod_common::animscript::Side>,
    /// The movetype `update_anims` last selected by: pmove's write of the
    /// record's `movetype` condition, which the end frame's angle updater
    /// reads (combat doc 16.4).
    movetype: vcod_common::animscript::Movetype,
    /// The `movetype` condition as the last pmove's `PM_Footsteps` wrote it,
    /// cmd by cmd: what a weapon event raised in the next pmove selects by
    /// on 1.1 (player-model-anim-system.md, "The weapon event's movetype").
    pub footsteps_movetype: vcod_common::animscript::Movetype,
    /// The turret group the placement last set, with its rows and leaves
    /// for the gun this client mans, which its legs pose by while mounted.
    pub gunner_leaves: Option<(usize, Vec<vcod_common::turretpose::TurretRow>)>,
    /// The turret group the placement last set before the current one, with
    /// its leaves: what the legs blend out of on an aim-fire change.
    pub gunner_left: Option<(usize, Vec<vcod_common::turretpose::TurretRow>)>,
    /// A 1.5 or UO gunner's turret rows and leaves as the anim info carries
    /// them from frame to frame (cod11-turrets.md 13.9).
    gunner_tree: vcod_common::turretpose::GunnerTree,
    /// The last takeoff a move raised since `update_anims`, the hold-clock time
    /// its timer was set on ([`pmove::Takeoff`]) and the `movetype` the last
    /// pmove's `PM_Footsteps` left.
    jumped: Option<(pmove::Takeoff, i32, vcod_common::animscript::Movetype)>,
    /// What each cmd since the last `update_anims` did to the torso outside
    /// the weapon events, with the cmd's serverTime: a prone flip's clear
    /// and UO's `LMG_BREAKDOWN` continue ([`TorsoCmd`]).
    torso_cmds: Vec<(i32, TorsoCmd)>,
    /// `ps.jumpTime`: the serverTime of the step the last jump took, 0 since
    /// the spawn. The client's own prediction refuses a jump inside 500 ms
    /// of it (docs/research/cod11-mantle.md, "Jumps").
    jump_time: i32,
    /// The serverTime of the cmd whose landing since the last
    /// `update_anims` was fast enough for the land anim
    /// (`PlayerState::land_anim`).
    land_anim: Option<i32>,
    /// `ps.stats[0]` and `stats[2]`, mirrored from the host's vitals every
    /// frame; the host is where the script's `self.health` lands.
    pub health: i32,
    pub max_health: i32,
    /// Killed and not yet respawned: no entity, no feedback, no anims.
    pub dead: bool,
    /// `ps.pm_type > 5` as the last end frame wrote it (`ClientEndFrame`
    /// 0x41079): the cmds a death lands ahead of still run the live move
    /// (cod11-combat.md 9.2).
    pm_dead: bool,
    /// `player_die`'s 30-unit `r.maxs[2]`, which holds until the next cmd's
    /// think copies `pm.maxs` over it ([`ClientSim::box_height`]).
    died_box: bool,
    /// The script's `sessionstate` at the frame's end frame, which keys its
    /// arms on it and not on the health (cod11-combat.md 5.1.2). `None` with no
    /// script client, where `dead` stands in.
    pub session: Option<crate::follow::SessionState>,
    /// The last move ran the dead arm, whose `PM_CheckDuck` targets
    /// `deadViewHeight`.
    dead_eye: bool,
    /// `linkTo`'s record, `gentity_t+0x2e4`. Not `linked()`, which is about
    /// whether the other clients are sent an entity for this one.
    pub link_to: Option<Link>,
    /// United Offensive: the vehicle seat this client rides
    /// (docs/research/coduo-vehicles.md 11), `None` on foot.
    pub seat: Option<Seat>,
    /// The seat tag's world angles as the last end frame placed the body
    /// (`G_PlayerVehiclePositionAndBlend`'s `r.currentAngles`), `None` on
    /// foot or before the first placement.
    pub seat_angles: Option<[f32; 3]>,
    /// The vehicle's steer (`s.leanf`) as the last end frame read it, which
    /// a four-wheel's driver and passenger blend by.
    pub seat_steer: f32,
    /// The entity fields the controllers' hook reads, as the last
    /// `BG_PlayerStateToEntityState` wrote them ([`Self::write_entity`]).
    hook_es: crate::game::combat::HookEs,
    /// The record's seat angles (`+0x3f4`): the last placement's, kept past
    /// an exit.
    ci_seat_angles: [f32; 3],
    /// `ps.vehType` and `ps.vehMotion`, which an exit leaves as they were.
    pub veh_type: i32,
    pub veh_motion: i32,
    /// `pers.cmd`: the last cmd that ran, what a vehicle's think reads its
    /// driver's and gunner's input off (a cmd repeating the last one's
    /// time never runs, so never lands here).
    pub pers_cmd: UserCmd,
    /// The last link was a `setOrigin`'s or `TeleportPlayer`'s, at the
    /// unsnapped `ps.origin`; the next cmd's link clears it.
    linked_unsnapped: bool,
    /// Out of a seat since the last `G_RunClient` or end frame: `pm_type` stays
    /// 1 (7 dead), so the cmds left in an exit's frame move nothing
    /// (coduo-vehicles.md 11.2).
    unseated: bool,
    /// `ps.serverCursorHint`, written every frame by the end-of-frame pass
    /// (`ScriptRuntime::cursor_hint_pass`).
    pub cursor_hint: i32,
    /// `ps.serverCursorHintVal`, the same pass's: a mount's crouch flag.
    pub cursor_hint_val: i32,
    /// `ps.serverCursorHintString`, -1 for none: the same pass writes it,
    /// and leaves it alone for a dead player or a gunner (turrets doc 4.3).
    pub cursor_hint_string: i32,
    /// `iHeadIcon` and `iHeadIconTeam`, which script's `.headicon` and
    /// `.headiconteam` own; the end frame mirrors them here.
    pub head_icon: i32,
    pub head_icon_team: i32,
    damage: DamageAccum,
    feedback: DamageFeedback,
    /// UO's `fdc <entnum>` (`Cmd_FlameDamageClient_f`, game.mp.uo 0x4ee2c):
    /// whose flame the client says it stands in and the `level.time` it
    /// said so.
    pub flame: Option<(u32, i32)>,
    /// The last hit another client dealt this life: his slot, the `sv_time` and
    /// the direction from him to this body (zero without one). Read by the bots
    /// (`bots::Hurt`).
    pub last_hit: Option<(usize, i32, [f32; 3])>,
    /// `ps.stats[1]`, the yaw toward the killer (combat doc, 5.1, item 11).
    dead_yaw: i32,
    /// When the next `EV_PAIN` may fire.
    pain_after_ms: i32,
    /// The aim block's state between cmds (`pmove::aim`, combat doc 15).
    aim_state: pmove::aim::AimState,
    /// `ps.viewangles` as `ClientSpawn`'s `SetClientViewAngle` leaves them for its think's aim block,
    /// not quantized (180 stays 180 where a cmd's view reads -180), until the client's own next cmd
    /// ([`Self::looks_along`]).
    spawn_view: Option<[f32; 3]>,
    /// The last damage's kick, which the aim block plays out
    /// (`P_DamageFeedback` step 6, combat doc 6).
    kick: pmove::aim::DamageKick,
    /// The gun-kick spring the aim block adds down the sight. Only 1.5's and
    /// UO's servers kick it, off each fire event (`BG_WeaponFireRecoil`,
    /// cod15-movement.md 6); on 1.1 it stays zero (combat doc 15.2).
    gun_kick: pmove::aim::GunKick,
    /// `client+0x220c/0x2210`: where this client's next shot, swing or
    /// throw goes, computed once per cmd ahead of its moves.
    aim: [f32; 2],
    /// [`Self::aim`] less the view it was built from, wrapped to ±180.
    gun_offset: [f32; 2],
    /// `EF_TELEPORT_BIT`'s current state, flipped by every spawn of any
    /// mode (docs/research/cod11-map-cycle.md, 8.2).
    teleport_bit: bool,
    /// `ps.stats[5]`, the spawn counter `ClientSpawn` carries across its memset
    /// (protocol-1.1.md, "Block 1"). A byte on the wire; every spawn of any
    /// mode bumps it.
    spawn_count: u8,
    /// `ps.viewlocked` (0 free, 1 on a turret, 2 on a frame the turret
    /// fired), `ps.viewlocked_entNum` (the turret; 0 after a spawn,
    /// `ENTITYNUM_NONE` after a release, turrets doc 12.7) and `ps.gunfx`.
    pub viewlocked: u8,
    pub viewlocked_ent: u32,
    pub gunfx: u8,
    /// The turret this client mans: `s.otherEntityNum` and the gun's stance
    /// as `eFlags` 0xC000/0x8000/0x4000 (turrets doc, 4.4).
    pub mounted_on: Option<(u32, crate::game::turret::TurretStance)>,
    /// `ps.eFlags` 0x400, on a frame the gun this client mans fired (turrets
    /// doc 12.4).
    pub firing: bool,
    /// `ps.eFlags` 0x400 as `PmoveSingle` writes it every cmd: attack held
    /// with the weapon ready or firing and a loaded clip ([`attack_flag`];
    /// combat doc 16.5).
    pub attacking: bool,
    /// `ps.eFlags` 0x40000 as `PmoveSingle` writes it every cmd: the cmd's
    /// talk bit (1.1 0x33f6a, 1.5b 0x281d4; UO's 0x20000 at 0x2d8af).
    pub talking: bool,
    /// `eFlags` 0x80000, `pingPlayer`'s chat flash on teammates' compasses,
    /// held until the stamp the builtin left (`ClientLife::ping_until`).
    pub ping: bool,
    /// `eFlags` 0x20000, this client's vote in on the running vote
    /// (`HostClient::voted`, docs/research/cod11-votes.md).
    pub voted: bool,
    /// `ps.iCompassFriendInfo`, the out-of-view teammate the end frame packs
    /// (`crate::compass`), 0 for none.
    pub compass_friend: i32,
    /// `stats[3]` and `stats[4]`: the client under the crosshair and his health
    /// (`game::identify`).
    pub identify: Option<(u8, i32)>,
    /// `client + 0x2264`: the slot of the last answer, where the next scan
    /// starts after.
    pub last_friend: u32,
    /// `ps.eFlags` 0x100000: that teammate's `pingPlayer` bit, which the
    /// compass flashes on.
    pub friend_ping: bool,
    /// Whether this client's entity read as a compass candidate when its
    /// last end frame wrote it (`s.eType` 1, no `s.eFlags` 2): what a lower
    /// slot's compass reads of it, its own end frame not yet run.
    pub compass_candidate: bool,
    /// The last cmd's angles, retail's `pers.cmd.angles`, which
    /// `set_view_angle` rewrites `delta_angles` against.
    last_cmd_angles: [i32; 3],
    /// `r.contents`: `CONTENTS_BODY` while alive and playing, `CONTENTS_CORPSE`
    /// after a death or a stuck push until the next end frame, else 0.
    pub contents: u32,
    /// The entity `solid`, packed at the last link from the box and contents
    /// then, never at end frame (docs/research/cod11-player-clip.md).
    pub linked_solid: i32,
    /// Who this spectator's view rides (`crate::follow`).
    pub follow: crate::follow::Follow,
    /// `pm_flags` 0x40000 as the last end frame left it: a playing or dead
    /// client, which is what a follow may copy. `ClientSpawn`'s own end
    /// frame sets it for a player and clears it for anyone else.
    pub own_view: bool,
    /// 1.5's spectator permission bits as the last end frame left them,
    /// `flags::PMF_MAY_CYCLE` and `PMF_MAY_FREE`, ORed into the frame's
    /// `pm_flags`.
    pub spectate_flags: i32,
    /// The buttons of the last cmd this client ran, `client+0x21e8`, which
    /// the next cmd's edges are taken against. The spawn's memset zeroes it.
    pub last_buttons: u8,
    /// This frame's `ClientEndFrame` spawned the client out of a follow's
    /// copy, whose memset leaves the frame's HUD arrays empty; the snapshot
    /// consumes it.
    pub hud_cleared: bool,
    /// `pm_flags` 0x800 ([`PMF_RESPAWNED`]).
    respawned: bool,
    /// UO's spawn built the DObj inside the frame's script threads, so the
    /// clips the spawn set advance in that frame's anim update, a frame ahead
    /// of 1.1's and 1.5's (cod11-turrets.md 13.7). The next end frame takes it.
    pub dobj_ahead: bool,
    /// `aimSpreadScale / 255` as the last `ClientEndFrame` stored it (1.1d
    /// 0x410f1): what a shot's cone reads, so a hip shot's `hipSpreadFireAdd`
    /// widens only the next one (combat doc 2.1).
    pub spread_frac: f32,
    /// 1.5's and UO's `ci+0x4a4` / `ci+0x4c0`: until when a crouch or
    /// prone change stretches every blend (`animclock::update_body`).
    stance_window_ms: i32,
    /// What `ClientEndFrame` stores in a playing body's `ps.speed`: `g_speed`
    /// on 1.1, the client's `maxspeed` on 1.5 and UO, mirrored off the host
    /// every frame (cod15-movement.md, "ps.speed").
    pub max_speed: i32,
    /// What `ClientEndFrame` stores in a playing body's `ps.gravity`:
    /// `(int)g_gravity`, mirrored off the host every frame
    /// (cod15-movement.md, "ps.gravity").
    pub gravity: i32,
    /// `g_knockback.value`, mirrored off the host every frame: the
    /// knockback's velocity is `knockback * g_knockback / 250`
    /// (cod11-combat.md 4.5).
    pub knockback: f32,
    /// The last frame a follow sent this spectator, the copy with its flags
    /// patched: the playerstate `StopFollowing` writes over.
    pub follow_wire: Option<msg::PlayerState>,
    /// What a stopped follow left in the playerstate, until the next spawn.
    residue: Option<Residue>,
    /// This client's own frame as its last `ClientEndFrame` left it, `None`
    /// since a spawn, whose own end frame is this frame's.
    pub end_frame_wire: Option<msg::PlayerState>,
    /// The ring as it stood before this frame's end frame put `EV_PAIN` on
    /// it, which a follower numbered below this client copies; `None` on a
    /// frame without one. Dropped after the frame's snapshots.
    pub ring_before_pain: Option<EventRing>,
    /// The entity state this client's own `ClientEndFrame` left, with the
    /// frame's time; `None` when it went out unlinked. A client a higher
    /// slot kills later in the frame is still sent it (combat doc 5.4).
    pub end_frame_entity: Option<(i32, msg::EntityState)>,
    /// The intermission camera's `ps.commandTime`: `ClientSpawn` puts it
    /// 100 ms behind the spawn's frame and nothing on that arm moves it
    /// (`docs/research/cod11-spectator-follow.md` 13).
    frozen_command_time: Option<i32>,
}

/// A stopped follow's copy, under the fields a spectator's own frame writes.
struct Residue {
    wire: msg::PlayerState,
    /// A cmd has run `SpectatorThink`'s free-flight arm since the stop, which
    /// writes `pm_type` and `speed` (0x3fb94, 0x3fb9b).
    moved: bool,
}

/// What a free spectator's frame writes over a stopped follow's copy:
/// `StopFollowing`'s stores (0x46a28), `SpectatorThink`'s flight and
/// `SpectatorClientEndFrame`'s (spectator-follow doc, 7 and 5).
const SPECTATOR_OWNED: [PsField; 24] = [
    PsField::CommandTime,
    PsField::ClientNum,
    PsField::Origin0,
    PsField::Origin1,
    PsField::Origin2,
    PsField::Velocity0,
    PsField::Velocity1,
    PsField::Velocity2,
    PsField::Viewangles0,
    PsField::Viewangles1,
    PsField::Viewangles2,
    PsField::DeltaAngles0,
    PsField::DeltaAngles1,
    PsField::DeltaAngles2,
    PsField::FWeaponPosFrac,
    PsField::ViewHeightTarget,
    PsField::ViewHeightCurrent,
    PsField::ViewmodelIndex,
    PsField::Viewlocked,
    PsField::ViewlockedEntNum,
    PsField::Gunfx,
    PsField::ShellshockIndex,
    PsField::ShellshockTime,
    PsField::ShellshockDuration,
];

/// Everything the animscript needs that the sim does not own: the script
/// itself, the name-to-index lookup, and the weapon the client holds.
pub struct AnimInputs<'a> {
    pub anims: &'a vcod_common::animtree::PlayerAnims,
    pub weapon: &'a str,
    pub weapon_class: &'a str,
    /// The weapon and class the continuous selection reads, where not
    /// `weapon`'s: 1.5's and UO's `PM_Footsteps` selects before `PM_Weapon`
    /// picks up a new weapon (cod11-movers.md 15.8.2).
    pub selects_by: Option<(&'a str, &'a str)>,
}

/// The `weapons` condition's name: weapon 0 is `none`, which the file's
/// `weapons none` clauses select (player-model-anim-system.md, "Unarmed").
fn condition_weapon(weapon: &str) -> String {
    if weapon.is_empty() {
        "none".to_string()
    } else {
        weapon.to_ascii_lowercase()
    }
}

/// The `EVENTS` block a weapon event raises, `None` for one the script has
/// nothing for (`BG_AnimScriptEvent`; cod11-combat.md 1.5, 1.7, 1.8, 1.10).
fn weapon_anim_event(event: i32) -> Option<&'static str> {
    use vcod_common::net::event_ids::{EV_UO_BREAKDOWN_WEAPON, EV_UO_DEPLOY_WEAPON};
    use vcod_common::pmove::weapon::{
        EV_FIRE_WEAPON, EV_FIRE_WEAPON_LASTSHOT, EV_MELEE_SWIPE, EV_PUTAWAY_WEAPON,
        EV_RAISE_WEAPON, EV_RELOAD, EV_RELOAD_FROM_EMPTY, EV_RELOAD_START,
    };
    Some(match event {
        EV_FIRE_WEAPON | EV_FIRE_WEAPON_LASTSHOT => "fireweapon",
        EV_RELOAD | EV_RELOAD_FROM_EMPTY | EV_RELOAD_START => "reload",
        EV_PUTAWAY_WEAPON => "dropweapon",
        EV_RAISE_WEAPON => "raiseweapon",
        // The swing carries the anim; `EV_FIRE_MELEE`, the damage frame
        // 150 ms later, maps to nothing (combat doc, 1.10).
        EV_MELEE_SWIPE => "meleeattack",
        // UO's deploy and breakdown raise their own blocks beside the
        // event, forced (0x447aa, 0x4484c in Ghidra's numbering).
        EV_UO_DEPLOY_WEAPON => "lmg_deploy",
        EV_UO_BREAKDOWN_WEAPON => "lmg_breakdown",
        _ => return None,
    })
}

/// A weapon event one pmove raised: the event, its cmd's `serverTime` and
/// the `movetype` condition it selects by ([`ClientSim::note_footsteps`]).
pub type AnimEvent = (PmEvent, i32, vcod_common::animscript::Movetype);

/// A move's write to the torso that is not a weapon event, in the order a
/// cmd runs them: `PM_CheckDuck`'s, then `PM_Weapon`'s.
#[derive(Clone, Copy, Debug)]
enum TorsoCmd {
    /// 1.5's and UO's prone flip ([`pmove::PlayerState`]'s
    /// `prone_flip_clears_torso`): index 0 as a forced continue, no timer.
    ProneFlipClear,
    /// UO's `LMG_BREAKDOWN` continue (`breakdown_continue`), with the
    /// `movetype` its `PM_Footsteps` left, which UO runs ahead of
    /// `PM_Weapon`.
    BreakdownContinue(vcod_common::animscript::Movetype),
}

/// Horizontal speed below which the animscript sees an idle player, whatever
/// the input: between the capture's 8 u/s run into geometry, which stands, and
/// its 13 u/s prone crawl.
pub const ANIM_IDLE_SPEED: f32 = 10.0;

/// Horizontal speed at or under which a crouched or prone body with no move key
/// held reselects its idle (`PM_Footsteps` 0x3282a;
/// player-model-anim-system.md, "How retail picks the movetype").
pub const ANIM_STOP_SPEED: f32 = 120.0;

/// What `SpectatorThink` stores in `ps.speed`: 0 where `allowSpectateTeam` refuses the free camera.
fn free_flight_speed(no_spectate: u8) -> f32 {
    if crate::follow::can_spectate(no_spectate, crate::follow::FREELOOK) {
        pmove::SPEED_SPECTATOR
    } else {
        0.0
    }
}

impl ClientSim {
    /// Alive in the world: `PM_NORMAL` and not dead.
    pub fn playing(&self) -> bool {
        self.pm_type == PmType::Normal && !self.dead
    }

    /// A client entering the world as a flying spectator. `cmd_angles` are
    /// those of the cmd that brought it in (`SV_ClientEnterWorld`'s `cmds[0]`,
    /// else zero), so its view survives the entry.
    pub fn spectator(origin: [f32; 3], yaw_deg: f32, cmd_angles: [i32; 3]) -> Self {
        let delta_angles = spawn_delta_angles([0.0, yaw_deg, 0.0], cmd_angles);
        let view = view_angles(cmd_angles, delta_angles);
        let mut ps = pmove::PlayerState::spawn(Vec3::from(origin), yaw_deg);
        ps.speed = pmove::SPEED_SPECTATOR;
        ClientSim {
            ps,
            pm_type: PmType::Spectator,
            ring: EventRing::default(),
            body_ring: EventRing::default(),
            body_mark: 0,
            body_parm: 0,
            parm_mark: 0,
            viewmodel_index: 0,
            shellshock: [0; 3],
            assembly: Default::default(),
            pose: Default::default(),
            delta_angles,
            view_angles: view,
            aim_state: Default::default(),
            spawn_view: None,
            kick: Default::default(),
            gun_kick: Default::default(),
            aim: [view[0], view[1]],
            gun_offset: [0.0; 2],
            view_lerp_start: None,
            anim: Default::default(),
            was_airborne: false,
            strafing: None,
            movetype: Default::default(),
            footsteps_movetype: Default::default(),
            gunner_leaves: None,
            gunner_left: None,
            gunner_tree: Default::default(),
            jumped: None,
            torso_cmds: Vec::new(),
            jump_time: 0,
            land_anim: None,
            link_to: None,
            seat: None,
            seat_angles: None,
            seat_steer: 0.0,
            hook_es: Default::default(),
            ci_seat_angles: [0.0; 3],
            veh_type: 0,
            veh_motion: 0,
            pers_cmd: msg::NULL_USERCMD,
            linked_unsnapped: false,
            unseated: false,
            cursor_hint: 0,
            cursor_hint_val: 0,
            cursor_hint_string: -1,
            head_icon: 0,
            head_icon_team: 0,
            health: 0,
            max_health: 0,
            dead: false,
            pm_dead: false,
            died_box: false,
            session: None,
            dead_eye: false,
            damage: DamageAccum::default(),
            feedback: DamageFeedback::default(),
            flame: None,
            last_hit: None,
            dead_yaw: 0,
            pain_after_ms: 0,
            // Clear, as `ClientConnect`'s memset leaves it: the connect's own
            // `spawnSpectator` flips it.
            teleport_bit: false,
            // The constructor is the connect, before any spawn: the script's
            // own `spawnSpectator` is what takes it to the capture's 1.
            spawn_count: 0,
            viewlocked: 0,
            viewlocked_ent: 0,
            gunfx: 0,
            mounted_on: None,
            firing: false,
            attacking: false,
            talking: false,
            ping: false,
            voted: false,
            compass_friend: 0,
            identify: None,
            last_friend: 0,
            friend_ping: false,
            compass_candidate: false,
            last_cmd_angles: cmd_angles,
            contents: 0,
            linked_solid: 0,
            follow: Default::default(),
            own_view: false,
            spectate_flags: 0,
            last_buttons: 0,
            hud_cleared: false,
            respawned: false,
            dobj_ahead: false,
            dobj: Default::default(),
            spread_frac: 0.0,
            stance_window_ms: 0,
            max_speed: pmove::SPEED_RUN as i32,
            gravity: pmove::GRAVITY as i32,
            knockback: 1000.0,
            follow_wire: None,
            residue: None,
            end_frame_wire: None,
            ring_before_pain: None,
            end_frame_entity: None,
            frozen_command_time: None,
        }
    }

    /// `spawnPlayer()`: the same sim, restarted at the spawn point the script
    /// chose. `cmd_angles` are the client's last ones: a spectator can have
    /// turned before he answered the menu.
    pub fn become_player(&mut self, origin: [f32; 3], yaw_deg: f32, cmd_angles: [i32; 3]) {
        self.respawn(PmType::Normal, origin, yaw_deg, cmd_angles);
        self.spawn_think(None);
    }

    /// The same builtin for a spectator (`spawnSpectator()`). `no_spectate` is
    /// [`Self::spectator_think`]'s, which the spawn's think is.
    pub fn become_spectator(
        &mut self,
        origin: [f32; 3],
        yaw_deg: f32,
        cmd_angles: [i32; 3],
        no_spectate: u8,
    ) {
        self.respawn(PmType::Spectator, origin, yaw_deg, cmd_angles);
        self.ps.speed = free_flight_speed(no_spectate);
        self.spawn_think(None);
        // The spectator arm copies no health: a spectator reads 0 where its
        // entity still holds 100.
        self.health = 0;
    }

    /// `ClientEndFrame`'s spawn arm (0x40f82): a client whose playerstate is still a follow's copy
    /// is spawned at the copy's feet and yaw. The spawn flips the copy's teleport bit; a dead one
    /// has no contents, and its eye starts to drop in the spawn's think.
    pub fn spawn_from_copy(
        &mut self,
        copied: &crate::follow::Copied,
        playing: bool,
        cmd_angles: [i32; 3],
        world: Option<MoveWorld<'_>>,
    ) {
        self.teleport_bit = copied.teleport_bit;
        self.respawn(PmType::Normal, copied.origin, copied.angles[1], cmd_angles);
        self.hud_cleared = true;
        if !playing {
            self.dead = true;
            self.pm_dead = true;
            self.contents = 0;
            self.relink();
        }
        self.spawn_think(world);
    }

    /// `eFlags` 0x8 as the wire carries it.
    pub fn teleport_bit(&self) -> bool {
        self.teleport_bit
    }

    /// `spawnIntermission()` parks the client at the map's intermission point
    /// (map-cycle doc 6). `now_ms` is the spawn's frame.
    pub fn become_intermission(
        &mut self,
        origin: [f32; 3],
        yaw_deg: f32,
        cmd_angles: [i32; 3],
        now_ms: i32,
    ) {
        self.respawn(PmType::Intermission, origin, yaw_deg, cmd_angles);
        self.frozen_command_time = Some(now_ms.wrapping_sub(SPAWN_THINK_MS as i32));
        self.spawn_think(None);
        // `ClientSpawn` zeroes the `gclient_t`, and the intermission arm never copies the
        // health back.
        self.health = 0;
    }

    /// `ClientSpawn`'s `SetClientViewAngle` (0x429e2) with the spot's whole angles, where a spawn
    /// above took the yaw alone. Ahead of [`Self::spawn_think_on`].
    pub fn set_spawn_view(&mut self, angles: [f32; 3], cmd_angles: [i32; 3]) {
        self.delta_angles = spawn_delta_angles(angles, cmd_angles);
        self.spawn_view = Some(angles);
        self.view_angles = cmd::apply_view(&mut self.ps, cmd_angles, self.delta_angles);
        self.aim = [self.view_angles[0], self.view_angles[1]];
    }

    /// Whether the other clients are sent an entity for it: retail links no
    /// spectator and no intermission client, and a dead one is `SVF_NOCLIENT`
    /// (combat doc 5.4; map-cycle doc 6.2).
    pub fn linked(&self) -> bool {
        self.pm_type == PmType::Normal && !self.hidden()
    }

    /// Off the wire with no contents: every `ClientEndFrame` arm but the
    /// playing one sets `SVF_NOCLIENT` (dead 0x41057, intermission 0x40ef0,
    /// spectator `SpectatorClientEndFrame` 0x40760).
    fn hidden(&self) -> bool {
        use crate::follow::SessionState;
        self.session
            .map_or(self.dead, |s| s != SessionState::Playing)
    }

    /// `pm_type` 6: the dead arm (0x41079); a sim whose session is neither
    /// playing nor dead keeps the health rule.
    fn dead_arm(&self) -> bool {
        use crate::follow::SessionState;
        match self.session {
            Some(SessionState::Playing) => false,
            Some(SessionState::Dead) => true,
            _ => self.dead,
        }
    }

    /// The height of `r.maxs`, which the touch pass and `isTouching` read: 30
    /// from `player_die` to the next cmd's think, the standing 70 after a dead
    /// think, a live one's stance box (cod11-gsc-object-model.md 22.3).
    pub fn box_height(&self) -> f32 {
        if self.died_box {
            crate::game::host::PLAYER_DIE_HEIGHT
        } else if self.pm_dead {
            pmove::HEIGHT_STAND
        } else {
            self.ps.box_height()
        }
    }

    /// `ps.groundEntityNum != ENTITYNUM_NONE`, what `isOnGround` answers. False
    /// under a link from the first frame whose cmds ran linked
    /// (cod11-gsc-object-model.md 23.2, 23.5).
    pub fn on_ground(&self) -> bool {
        self.ps.on_ground
    }

    /// `ps.pm_type` as the wire carries it. The touch pass gates on it, so it
    /// is read outside `to_wire` too.
    pub fn wire_pm_type(&self) -> i32 {
        match (self.pm_type, self.pm_dead) {
            (PmType::Normal, true)
                if self.link_to.is_some() || self.seat.is_some() || self.unseated =>
            {
                PM_DEAD_LINKED
            }
            (PmType::Normal, false)
                if self.link_to.is_some() || self.seat.is_some() || self.unseated =>
            {
                PM_NORMAL_LINKED
            }
            (PmType::Normal, true) => PM_DEAD,
            (PmType::Normal, false) => 0,
            (PmType::Intermission, _) => PM_INTERMISSION,
            (PmType::Spectator, _) => PM_SPECTATOR,
        }
    }

    /// `ClientSpawn`: its memset is the connect's sim ([`Self::spectator`]),
    /// with what the spawn carries across it or writes after it named here.
    /// A field left out is cleared.
    fn respawn(&mut self, mode: PmType, origin: [f32; 3], yaw_deg: f32, cmd_angles: [i32; 3]) {
        // A fresh sim holds the place until the memset below replaces it.
        let old = std::mem::replace(self, Self::spectator(origin, yaw_deg, cmd_angles));
        let rules = old.ps.rules;
        let mut ps = pmove::PlayerState::spawn(Vec3::from(origin), yaw_deg);
        ps.rules = rules;
        ps.bg = old.ps.bg;
        // The spawn's `ClientEndFrame` stores a player's speed ahead of its
        // think (0x42a75); a spectator's think is `SpectatorThink`'s 400.
        ps.speed = match mode {
            PmType::Spectator => pmove::SPEED_SPECTATOR,
            _ => old.max_speed as f32,
        };
        ps.gravity = old.gravity as f32;
        // The memset leaves `groundEntityNum` 0, not 0x3ff, and `PM_CheckDuck` runs ahead
        // of the ground trace: the think's first step takes 1.5's prone press (0x237d6).
        ps.on_ground = rules.v15();
        // Every other field is cleared by the memset (combat doc 8.4 and 9.2,
        // object-model doc 23.2, turrets doc 12.7, coduo-vehicles.md 11.7).
        *self = ClientSim {
            ps,
            pm_type: mode,
            // `SetClientViewAngle`'s view for the think's aim block.
            spawn_view: Some([0.0, yaw_deg, 0.0]),
            spawn_count: old.spawn_count.wrapping_add(1),
            // Every spawn flips it, a spectator's and the intermission camera's
            // included (map-cycle doc 8.2).
            teleport_bit: !old.teleport_bit,
            respawned: true,
            // `G_SetClientContents`, then the spawn's link below.
            contents: if mode == PmType::Normal {
                CONTENTS_BODY
            } else {
                0
            },
            body_ring: old.body_ring,
            // Mirrored off the script host every frame or end frame.
            viewmodel_index: old.viewmodel_index,
            shellshock: old.shellshock,
            assembly: old.assembly,
            head_icon: old.head_icon,
            head_icon_team: old.head_icon_team,
            health: old.health,
            max_health: old.max_health,
            session: old.session,
            ping: old.ping,
            voted: old.voted,
            max_speed: old.max_speed,
            gravity: old.gravity,
            knockback: old.knockback,
            // vcod's caches, rebuilt off the models and the next end frame.
            dobj: old.dobj,
            pose: old.pose,
            // `pers.cmd`, which the spawn keeps.
            pers_cmd: old.pers_cmd,
            // What the last end frame left, read before the next one.
            compass_candidate: old.compass_candidate,
            own_view: old.own_view,
            spectate_flags: old.spectate_flags,
            hud_cleared: old.hud_cleared,
            dobj_ahead: old.dobj_ahead,
            ring_before_pain: old.ring_before_pain,
            end_frame_entity: old.end_frame_entity,
            // Whether the memset takes these is not measured.
            view_lerp_start: old.view_lerp_start,
            movetype: old.movetype,
            footsteps_movetype: old.footsteps_movetype,
            stance_window_ms: old.stance_window_ms,
            gunner_leaves: old.gunner_leaves,
            gunner_left: old.gunner_left,
            hook_es: old.hook_es,
            ci_seat_angles: old.ci_seat_angles,
            seat: old.seat,
            seat_angles: old.seat_angles,
            seat_steer: old.seat_steer,
            ..Self::spectator(origin, yaw_deg, cmd_angles)
        };
        self.relink();
    }

    /// `ClientSpawn`'s closing `ClientThink_real` (0x42a82), 100 ms on. The intermission
    /// arm runs no pmove and a dead one keeps the flag, so only a live or spectating spawn
    /// loses `PMF_RESPAWNED`. The live arm's pmove is [`Self::spawn_move`].
    fn spawn_think(&mut self, world: Option<MoveWorld<'_>>) {
        // The spawn's own `ClientEndFrame` (0x42a75) ahead of the think: its
        // playing and dead arm gives the client its own view at once.
        self.own_view = self.pm_type == PmType::Normal;
        match (self.pm_type, self.dead) {
            (PmType::Intermission, _) => {}
            (PmType::Normal, true) => {
                if let Some(w) = world {
                    for dt in [pmove::MAX_FRAME_MS, SPAWN_THINK_MS - pmove::MAX_FRAME_MS] {
                        for e in pmove::dead_move(&mut self.ps, &w, dt / 1000.0) {
                            self.ring.add(e.event, e.parm);
                        }
                    }
                    self.dead_eye = true;
                }
            }
            _ => self.respawned = false,
        }
    }

    /// UO's `ClientThink_real` ahead of `Pmove` (0x415e4..0x419c3, coduo-vehicles.md 11.6): a
    /// client on foot whose box starts inside a vehicle gets out of it. `vehicle` gives a
    /// vehicle's `r.currentOrigin` and velocity; a strike's damage and sound are the caller's.
    pub fn vehicle_overlap(
        &mut self,
        world: MoveWorld<'_>,
        vehicle: impl Fn(u32) -> Option<(Vec3, Vec3)>,
    ) -> Option<VehicleOverlap> {
        if self.seat.is_some() || self.pm_type == PmType::Intermission {
            return None;
        }
        let mask = if self.pm_dead {
            vcod_common::movetrace::MASK_DEADSOLID
        } else {
            vcod_common::collision::MASK_PLAYERSOLID
        };
        let mut maxs = self.ps.maxs();
        maxs.z = match self.ps.stance {
            pmove::Stance::Prone => pmove::HEIGHT_PRONE,
            pmove::Stance::Crouch => pmove::HEIGHT_CROUCH,
            _ => maxs.z,
        };
        let at = self.ps.origin;
        let t = world.box_trace(at, at, self.ps.mins(), maxs, mask);
        if !t.startsolid && !t.allsolid {
            return None;
        }
        let ent = world.entity_num(&t);
        let (origin, velocity) = vehicle(ent)?;
        // Both `VectorNormalize`d whole, then their z dropped unrenormalized.
        let unit = |v: Vec3| {
            let l = (f64::from(v.x).powi(2) + f64::from(v.y).powi(2) + f64::from(v.z).powi(2))
                .sqrt() as f32;
            (if l != 0.0 { v * (1.0 / l) } else { v }, l)
        };
        let (mut dir, _) = unit(at - origin);
        let (mut along, speed) = unit(self.ps.velocity);
        dir.z = 0.0;
        along.z = 0.0;
        let dot = f64::from(dir.x) * f64::from(along.x) + f64::from(dir.y) * f64::from(along.y);
        let prone = self.ps.stance == pmove::Stance::Prone;
        let mut out = VehicleOverlap {
            entity: ent,
            unlink: speed < 1.0 || dot > f64::from(0.8f32),
            struck: None,
            prone,
            at,
        };
        if !out.unlink {
            return Some(out);
        }
        if !prone && speed < 1.0 {
            if unit(velocity).1 > 1.0 {
                out.struck = crate::game::vehicle::physics::player_push(
                    origin,
                    velocity,
                    at,
                    self.ps.velocity,
                );
                if let Some(push) = out.struck {
                    self.ps.velocity = push.velocity;
                }
                let (v, l) = unit(self.ps.velocity);
                if l < 200.0 {
                    self.ps.velocity = v * 200.0;
                }
            } else {
                self.ps.velocity = dir * 200.0;
            }
            self.ps.knockback_ms = 200.0;
            self.ps.knockback_flags |= pmove::PMF_TIME_DAMAGE;
        }
        Some(out)
    }

    /// The live and spectating arms of the spawn's think: 100 ms of pmove up to `now_ms` on
    /// [`Self::spawn_cmd`], which puts the standing idle on the spawn frame (combat doc
    /// 9.2). Returns what it touched, for `ClientImpacts`.
    pub fn spawn_move(&mut self, world: MoveWorld<'_>, cmd: &UserCmd) -> Vec<u32> {
        if self.pm_type == PmType::Intermission || self.pm_dead {
            return Vec::new();
        }
        let own = (self.last_cmd_angles, self.spawn_view);
        let start = cmd.server_time.wrapping_sub(SPAWN_THINK_MS as i32);
        let pm = vcod_common::movetrace::Pm::default();
        let world = world.in_pmove(&pm);
        cmd::chop(start, cmd, |step, dt| {
            self.step(step, dt, Some(world), &[]);
            self.ps.jump_latched
        });
        (self.last_cmd_angles, self.spawn_view) = own;
        if self.pm_type == PmType::Normal {
            pm.touched()
        } else {
            Vec::new()
        }
    }

    /// The spawn's think on [`Self::spawn_cmd`] of `last`, in `world` when
    /// there is one; returns the cmd it ran and what its move touched. Both
    /// the `spawn` builtin's fresh sim and the frame's spawn pass run it.
    pub fn spawn_think_on(
        &mut self,
        last: &UserCmd,
        now_ms: i32,
        world: Option<MoveWorld<'_>>,
    ) -> (UserCmd, Vec<u32>) {
        let think = self.spawn_cmd(last, now_ms);
        // The think's aim block runs ahead of its `Pmove`, on the spawn's own
        // view and weapon 0 (combat doc 15.3, "The spawn's view").
        let view = self.spawn_view.unwrap_or(self.view_angles);
        self.aim_on(view, SPAWN_THINK_MS as i32, now_ms, &[]);
        let touched = world.map_or_else(Vec::new, |w| self.spawn_move(w, &think));
        (think, touched)
    }

    /// The cmd the spawn's think runs, stamped `now_ms`: zeroed on 1.1, its angles the
    /// negated `delta_angles` (0x42a2f..0x42a69); the client's last one, keys and stance
    /// included, at the spawn's view on 1.5 and UO (cod15-movement.md 4.2).
    pub fn spawn_cmd(&self, last: &UserCmd, now_ms: i32) -> UserCmd {
        if self.ps.rules.v15() {
            UserCmd {
                server_time: now_ms,
                ..*last
            }
        } else {
            UserCmd {
                server_time: now_ms,
                angles: self.delta_angles.map(|a| a.wrapping_neg() & 0xffff),
                ..msg::NULL_USERCMD
            }
        }
    }

    /// `ClientEndFrame`'s contents write, once per frame before `end_frame`.
    pub fn update_contents(&mut self) {
        self.contents = if self.pm_type == PmType::Normal && !self.hidden() {
            CONTENTS_BODY
        } else {
            0
        };
    }

    /// The death edge. `player_die` writes `CONTENTS_CORPSE`, outside every
    /// mover's mask, so the body stops blocking before the next end frame
    /// zeroes it.
    pub fn die(&mut self) {
        if !self.dead {
            self.dead = true;
            self.contents = CONTENTS_CORPSE;
            // `ps.viewangles` takes the entity's angles (combat doc 5.1 step
            // 12): the corpse's view loses its pitch.
            self.view_angles = [0.0, self.view_angles[1], 0.0];
            self.ps.pitch = 0.0;
            self.died_box = true;
            // `player_die`'s relink (combat doc 5.1 step 13): `solid` 0 until
            // the next link.
            self.relink();
        }
    }

    /// `SV_LinkEntity`'s `solid`, off the box and contents at the link.
    fn relink(&mut self) {
        self.linked_unsnapped = false;
        self.linked_solid = if self.contents & (CONTENTS_BODY | 1) != 0 {
            Body::pack_solid(self.ps.mins(), self.ps.maxs())
        } else {
            0
        };
    }

    /// What the other movers clip against, `None` while the contents are 0.
    pub fn body(&self, slot: u32) -> Option<Body> {
        (self.contents != 0).then(|| Body {
            entity: slot,
            origin: self.ps.origin,
            mins: self.ps.mins(),
            maxs: self.ps.maxs(),
            contents: self.contents,
            capsule: true,
        })
    }

    /// The wire word: the base, the teleport bit, the mounted-gun bits and the
    /// gun's firing bit. The stance bits ride on a live player's playerstate
    /// copy only.
    fn eflags(&self) -> i32 {
        use crate::game::turret::TurretStance;
        let mounted = match self.mounted_on {
            None => 0,
            Some((_, TurretStance::Stand)) => EF_MOUNTED_STAND,
            Some((_, TurretStance::Duck)) => EF_MOUNTED_DUCK,
            Some((_, TurretStance::Prone)) => EF_MOUNTED_PRONE,
        };
        PLAYER_EFLAGS
            | mounted
            | if self.teleport_bit {
                EF_TELEPORT_BIT
            } else {
                0
            }
            | if self.firing || self.attacking {
                EF_FIRING
            } else {
                0
            }
            | if self.talking { EF_TALK } else { 0 }
            | if self.ping { EF_PING } else { 0 }
            | if self.voted {
                vcod_common::net::flags::EF_VOTED
            } else {
                0
            }
            | if self.friend_ping { EF_FRIEND_PING } else { 0 }
            | match self.seat {
                Some(s) if s.hull_view => {
                    vcod_common::net::flags::EF_IN_VEHICLE_V22
                        | vcod_common::net::flags::EF_HULL_VIEW_V22
                }
                Some(_) => vcod_common::net::flags::EF_IN_VEHICLE_V22,
                None => 0,
            }
    }

    /// `VEH_LinkPlayer`'s player half (UO 0x8998d): the origin at the seat tag
    /// (+1 z, the teleport bit), the view at the view tag and locked on the
    /// vehicle, the seat bits on, the sight flag off.
    pub fn enter_seat(&mut self, seat: Seat, origin: [f32; 3], view: [f32; 3]) {
        self.ps.origin = Vec3::from(origin) + Vec3::Z;
        self.teleport_bit = !self.teleport_bit;
        // `SetClientOrigin` copies the entity ahead of the seat bits.
        self.write_entity();
        self.linked_unsnapped = true;
        self.set_view_angle(view);
        self.seat = Some(seat);
        self.unseated = false;
        self.veh_type = seat.kind;
        self.veh_motion = seat.motion;
        self.viewlocked_ent = seat.vehicle;
        self.ps.ads_active = false;
    }

    /// `G_RunClient`'s step down (game.mp.uo 0x41f39): an unlinked
    /// client's `pm_type` 1 or 7 drops to 0 or 6 on its entity-pass turn.
    pub fn run_client(&mut self) {
        self.unseated = false;
    }

    /// `VEH_UnlinkPlayer`'s (0x89fb2): the seat bits off, the view free,
    /// the sight dropped; a voluntary exit lands at `origin` (+1 z) and may
    /// pop up at `velocity`.
    pub fn leave_seat(&mut self, origin: Option<[f32; 3]>, velocity: Option<[f32; 3]>) {
        self.seat = None;
        self.seat_angles = None;
        self.ps.seat = None;
        self.unseated = true;
        self.viewlocked_ent = ENTITYNUM_NONE;
        self.ps.ads_active = false;
        self.ps.weapon_pos_frac = 0.0;
        if let Some(o) = origin {
            self.ps.origin = Vec3::from(o) + Vec3::Z;
            self.teleport_bit = !self.teleport_bit;
            // `SetClientOrigin`, past the seat bits' clear.
            self.write_entity();
            self.linked_unsnapped = true;
        }
        if let Some(v) = velocity {
            self.ps.velocity = Vec3::from(v);
        }
    }

    /// `ps.eFlags`: [`Self::eflags`] and, on a live player's word only, the
    /// stance bits; a spectator and the intermission camera carry the base
    /// and the teleport bit alone.
    pub(crate) fn ps_eflags(&self) -> i32 {
        if self.pm_type != PmType::Normal {
            return self.eflags();
        }
        // 1.5's follow the stepped eye target (cod15-movement.md 3).
        self.eflags()
            | match self.ps.eflags_stance() {
                pmove::Stance::Stand => 0,
                pmove::Stance::Crouch => EF_CROUCH,
                pmove::Stance::Prone => EF_PRONE,
            }
    }

    /// The entity's `fTorsoHeight`, `fTorsoPitch` and `fWaistPitch`, off the
    /// same eye-leg stamp the playerstate carries.
    fn entity_prone_body(&self, command_time: i32) -> pmove::ProneBody {
        let lerp_time = if self.dead_eye {
            0
        } else {
            self.view_lerp_start.unwrap_or(0)
        };
        self.ps.entity_prone_body(lerp_time, command_time)
    }

    /// The entity's `eFlags`: `BG_PlayerStateToEntityState` copies `ps.eFlags` whole
    /// (0x2cd8b), then sets 0x1 on `pm_type > 5` (0x2cda6) and 0x200 on `pm_flags` 0x20
    /// (0x2cdb6). That wipes the quiet-client 0x1000 (handshake doc, "A quiet client").
    fn entity_eflags(&self) -> i32 {
        let dead = if self.wire_pm_type() > PM_INTERMISSION {
            EF_DEAD
        } else {
            0
        };
        let ads = if self.ps.ads_active {
            vcod_common::playerpose::EF_ADS
        } else {
            0
        };
        self.ps_eflags() | dead | ads
    }

    /// `SpectatorThink`'s buttons (0x3fab8) for one cmd after `prev`: a sight edge ends a free
    /// follow, attack cycles forward, else melee backward. A `forced` follow does neither.
    /// `no_spectate` (1.5's mask) keeps the follow on the sight edge (1.5 0x389eb).
    pub fn spectator_think(
        &mut self,
        forced: i32,
        no_spectate: u8,
        prev: u8,
        buttons: u8,
        max_clients: usize,
        followable: impl Fn(usize) -> bool,
        collision: Option<&vcod_common::collision::CollisionWorld>,
    ) {
        let freelook = crate::follow::can_spectate(no_spectate, crate::follow::FREELOOK);
        self.ps.speed = free_flight_speed(no_spectate);
        if forced < 0
            && freelook
            && self.follow.target.is_some()
            && (buttons ^ prev) & msg::BUTTON_ADS != 0
        {
            self.stop_following(collision);
        }
        let pressed = |bit: u8| buttons & bit != 0 && prev & bit == 0;
        let dir = if pressed(msg::BUTTON_ATTACK) {
            1
        } else if pressed(msg::BUTTON_MELEE) {
            -1
        } else {
            return;
        };
        if forced < 0
            && let Some(t) = crate::follow::cycle(self.follow.target, dir, max_clients, followable)
        {
            self.follow.target = Some(t);
        }
    }

    /// `StopFollowing` (0x46a28): a spectator whose last frame was a copy is left behind
    /// and above the followed eye (`follow::stop_spot`), with the copy's velocity and the
    /// rest of the copy under its own fields ([`SPECTATOR_OWNED`]).
    pub fn stop_following(&mut self, collision: Option<&vcod_common::collision::CollisionWorld>) {
        if let (true, Some(c)) = (self.follow.on, self.follow.copied) {
            let (spot, angles) = crate::follow::stop_spot(collision, c.eye, c.angles);
            self.ps.origin = spot.into();
            self.ps.velocity = c.velocity.into();
            self.teleport_bit = c.teleport_bit;
            self.set_view_angle(angles);
            self.residue = self
                .follow_wire
                .take()
                .map(|wire| Residue { wire, moved: false });
        }
        self.follow = Default::default();
    }

    /// `setOrigin` on a player: the origin moves and the teleport bit flips,
    /// so a client snaps rather than smearing across the gap; velocity and
    /// the rest of the playerstate stay.
    pub fn teleport(&mut self, origin: [f32; 3]) {
        self.ps.origin = origin.into();
        self.teleport_bit = !self.teleport_bit;
        self.linked_unsnapped = true;
    }

    /// The client in `slot` as `G_MoverPush` reads him.
    pub fn rider(&self, slot: usize) -> Rider {
        Rider {
            slot,
            origin: self.ps.origin,
            linked_at: self.link_origin(),
            mins: self.ps.mins(),
            maxs: self.ps.maxs(),
            contents: self.contents,
            ground: self.ps.ground_entity_num(),
            delta_yaw: self.delta_angles[1] as f32,
            owner: self.seat.map(|seat| seat.vehicle),
            pushable: self.linked() && self.link_to.is_none(),
        }
    }

    /// `G_TryPushingEntity`'s and `G_MoverTeam`'s writes on a client that was `was`: `ps.origin`,
    /// which they link at unsnapped, the ground and the view's yaw
    /// (docs/research/cod11-movers.md, section 12).
    pub fn take_push(&mut self, r: &Rider, was: &Rider) {
        if r.linked_at != was.linked_at {
            self.ps.origin = r.origin;
            self.linked_unsnapped = true;
        }
        self.ps.on_ground &= r.ground != ENTITYNUM_NONE;
        self.delta_angles[1] = r.delta_yaw as i32;
    }

    /// `G_SetFixedLink`'s write of a seated UO rider's `ps.origin` and
    /// `r.currentOrigin` in `G_RunClient`, which relinks there unsnapped
    /// (coduo-vehicles.md 13.7, "The tank driver's link offset").
    pub fn seat_linked_at(&mut self, origin: Vec3) {
        self.ps.origin = origin;
        self.linked_unsnapped = true;
    }

    /// `SetClientViewAngle` (0x41e30): the view becomes `angles` (degrees, wire
    /// convention), held to a prone player's cone, and `delta_angles` follows
    /// so that the last cmd's angles land on it.
    pub fn set_view_angle(&mut self, angles: [f32; 3]) {
        let angles = vcod_common::pmove::prone_view_angle(&self.ps, angles);
        for (i, a) in angles.iter().enumerate() {
            self.delta_angles[i] = vcod_common::pmove::angle_shorts(*a) - self.last_cmd_angles[i];
        }
        self.view_angles = angles;
        self.ps.yaw = angles[1].to_radians();
        self.ps.pitch = -angles[0].to_radians();
    }

    /// `TeleportPlayer` (0x51380, turrets doc 8 and 12.7). Returns
    /// `EV_PLAYER_TELEPORT_OUT` at the old origin and `_IN` at the new one for
    /// the caller to queue; `client_num` is the slot both carry.
    pub fn teleport_player(
        &mut self,
        client_num: usize,
        origin: [f32; 3],
        angles: [f32; 3],
    ) -> Vec<crate::game::temp_entity::TempEntity> {
        use crate::game::temp_entity::{Scope, TempEntity};
        let temp = |event: i32, at: [f32; 3]| TempEntity {
            client_num: client_num as i32,
            ..TempEntity::at(event, 0, at, Scope::Pvs)
        };
        let temps = if self.pm_type == PmType::Normal && !self.dead {
            vec![
                temp(EV_PLAYER_TELEPORT_OUT, self.origin()),
                temp(EV_PLAYER_TELEPORT_IN, origin),
            ]
        } else {
            Vec::new()
        };
        self.ps.origin = Vec3::from(origin) + Vec3::Z;
        self.teleport_bit = !self.teleport_bit;
        self.linked_unsnapped = true;
        self.set_view_angle(angles);
        temps
    }

    pub fn add_event(&mut self, event: i32, parm: i32) {
        self.ring.add(event, parm);
    }

    /// `pain_debounce_time` set outright, as `ClientEvents` sets it for a
    /// fall: no `EV_PAIN` from an end frame at or before `until_ms`.
    pub fn debounce_pain(&mut self, until_ms: i32) {
        self.pain_after_ms = until_ms;
    }

    /// A cmd `ClientThink_real` drops as stale: `ClientThink` (UO 0x51d13) has
    /// already moved it into `pers.cmd` and `pers.oldcmd`, which the next cmd's
    /// turn spread reads (cod11-combat.md 2.1).
    pub fn stale_cmd(&mut self, cmd: &UserCmd) {
        self.last_cmd_angles = cmd.angles;
        cmd::keep_cmd(&mut self.ps, cmd);
    }

    /// Advance one frame, returning the events the move raised, already in the
    /// ring. The axes arrive quantized to ±127/0 and dt comes off the cmd
    /// clocks. `weapons` is the map's weapon table, which only a player reads.
    pub fn step(
        &mut self,
        cmd: &UserCmd,
        dt: f32,
        world: Option<MoveWorld<'_>>,
        weapons: &[Option<WeaponDef>],
    ) -> Vec<PmEvent> {
        // `pers.cmd` takes every cmd, ahead of the dead and intermission returns.
        self.last_cmd_angles = cmd.angles;
        self.spawn_view = None;
        // Pmove's per-cmd torso requests: a cmd that runs no pmove (dead,
        // intermission) raises none, whatever the last live one left.
        self.ps.prone_flip_clears_torso = false;
        self.ps.breakdown_continue = false;
        // `PmoveSingle` sets the bit off the state the cmd starts from, and its only `pm_type`
        // test is against 5: a dead body's first cmd, which still holds the weapon, can set it.
        self.attacking = self.pm_type != PmType::Intermission
            && !self.respawned
            && attack_flag(&self.ps, cmd.buttons, weapons);
        self.talking = self.pm_type != PmType::Intermission && cmd.buttons & msg::BUTTON_TALK != 0;
        // A dead player's view is frozen; his body falls and slides (combat doc
        // 1.12 and 6).
        if self.pm_dead {
            self.died_box = false;
            // `pm_type` 7 takes the linked arm (`cmd::dead_step`).
            self.ps.linked = self.link_to.is_some() || self.seat.is_some() || self.unseated;
            if let Some(w) = world {
                // A corpse's landing event; nothing in it is `ClientEvents`'.
                cmd::dead_step(
                    &mut self.ps,
                    &mut self.ring,
                    cmd,
                    dt,
                    &w,
                    weapons,
                    self.respawned,
                );
                self.dead_eye = true;
            } else if !self.respawned {
                // `PM_Weapon`'s `pm_type > 5` arm (`cmd::dead_step`).
                self.ps.weapon = 0;
            }
            self.relink();
            return Vec::new();
        }
        // `ClientThink_real` leaves past the view angles and the mover alike
        // (map-cycle doc 6.2).
        if self.pm_type == PmType::Intermission {
            return Vec::new();
        }
        self.died_box = false;
        match (self.pm_type, world) {
            // Taken by the early return above.
            (PmType::Intermission, _) => {}
            // `(Normal, None)`: a player with no world flies as a spectator
            // does.
            (PmType::Spectator, _) | (PmType::Normal, None) => {
                if let Some(r) = &mut self.residue {
                    r.moved = true;
                }
                let spectator = self.pm_type == PmType::Spectator;
                let w = world.filter(|_| spectator);
                self.view_angles = cmd::spectator_step(
                    &mut self.ps,
                    self.delta_angles,
                    &mut self.ring,
                    cmd,
                    dt,
                    w.as_ref(),
                    spectator,
                );
            }
            (PmType::Normal, Some(w)) => {
                self.dead_eye = false;
                // The linking frame's cmds run free, the unlinking frame's linked
                // (object-model doc 23.2). A seat is `pm_type` 1 too (coduo-vehicles.md 3).
                self.ps.linked = self.link_to.is_some() || self.seat.is_some() || self.unseated;
                self.ps.seat = self.seat.map(|s| pmove::VehicleSeat {
                    kind: s.kind,
                    pos: s.pos,
                    angles: s.angles,
                });
                let out = cmd::player_step(
                    &mut self.ps,
                    &mut self.delta_angles,
                    &mut self.ring,
                    cmd,
                    dt,
                    &w,
                    weapons,
                );
                self.view_angles = out.view;
                self.view_lerp_start = (out.view_lerp_start != 0).then_some(out.view_lerp_start);
                if self.ps.jumped {
                    self.jump_time = cmd.server_time;
                }
                if let Some(t) = self.ps.takeoff {
                    let msec = (dt * 1000.0).round() as i32;
                    let at = cmd.server_time - if t.before_timers { msec } else { 0 };
                    self.jumped = Some((t, at, self.footsteps_movetype));
                }
                if self.ps.land_anim {
                    self.land_anim = Some(cmd.server_time);
                }
                self.relink();
                return out.events;
            }
        }
        self.relink();
        // A spectator's step event is in the ring already; `ClientEvents`
        // has nothing to do for one.
        Vec::new()
    }

    /// The movetype `PM_Footsteps` (1.1 0x322c8, 1.5 0x24ae8, UO 0x297e4)
    /// selects off the state the moves left and the cmd behind them
    /// (player-model-anim-system.md, "How retail picks the movetype").
    fn footsteps_movetype_of(&self, cmd: &UserCmd) -> vcod_common::animscript::Movetype {
        use vcod_common::animscript::Movetype;
        let linked_idle = self.ps.linked && self.ps.rules.v15();
        // Retail's compare is `xyspeed < 10.0`, on what the footsteps read,
        // before the clamp and the snap.
        let xyspeed = self.ps.footsteps_xyspeed;
        let moving = xyspeed >= ANIM_IDLE_SPEED;
        let stopping = cmd.forward == 0 && cmd.right == 0 && xyspeed <= ANIM_STOP_SPEED;
        let back = self.ps.backwards_run;
        // `pm_flags` 0x80, the ADS walk (0x32499; 1.5 adds a lean, 0x24e6f): it picks the
        // `walk` family (player-model-anim-system.md, "Walk against run").
        let walk =
            self.ps.walking || self.ps.rules == pmove::MoveRules::V1_5 && self.ps.lean != 0.0;
        // 1.5 and UO take the stance off the stepped eye target for both; 1.1 moves off its
        // effective stance and idles off `viewHeightLerpTarget` (0x324c8, 0x3284b; same section).
        let (stance, idle_stance) = match self.ps.rules {
            pmove::MoveRules::V1_1 => {
                let t = self.ps.view_lerp_target;
                let idle = if t == pmove::VIEW_PRONE {
                    pmove::Stance::Prone
                } else if t == pmove::VIEW_CROUCH {
                    pmove::Stance::Crouch
                } else {
                    pmove::Stance::Stand
                };
                (self.ps.effective_stance(), idle)
            }
            pmove::MoveRules::V1_5 | pmove::MoveRules::Uo => {
                let s = self.ps.effective_stance();
                (s, s)
            }
        };
        let idle = match idle_stance {
            pmove::Stance::Prone => Movetype::IdleProne,
            pmove::Stance::Crouch => Movetype::IdleCr,
            pmove::Stance::Stand => Movetype::Idle,
        };
        let movetype = match (stance, moving, back) {
            // A mounted player's stance comes off `eFlags & 0xC000` ahead of the ladder flag and
            // the speed test, on 1.1 off `pm_flags` 0x1 and 0x2 (0x3230a; turrets doc 10).
            _ if self.mounted_on.is_some() || linked_idle => match self.ps.rules {
                pmove::MoveRules::V1_1 => match self.ps.stance {
                    pmove::Stance::Prone => Movetype::IdleProne,
                    pmove::Stance::Crouch => Movetype::IdleCr,
                    pmove::Stance::Stand => Movetype::Idle,
                },
                _ => idle,
            },
            // A climber is off the ground and still selects: retail's ladder
            // flag bypasses the airborne early-out (@0x323af).
            _ if self.ps.on_ladder && self.ps.velocity.z >= 0.0 => Movetype::ClimbUp,
            _ if self.ps.on_ladder => Movetype::ClimbDown,
            (_, false, _) => idle,
            // A body slowing under 120 with no move key: the idle over the move
            // clip. Standing only where the move clip found no clause.
            _ if stopping && idle != Movetype::Idle => idle,
            (pmove::Stance::Prone, true, true) => Movetype::WalkProneBk,
            (pmove::Stance::Prone, true, false) => Movetype::WalkProne,
            (pmove::Stance::Crouch, true, true) if walk => Movetype::WalkCrBk,
            (pmove::Stance::Crouch, true, false) if walk => Movetype::WalkCr,
            (pmove::Stance::Crouch, true, true) => Movetype::RunCrBk,
            (pmove::Stance::Crouch, true, false) => Movetype::RunCr,
            (pmove::Stance::Stand, true, true) if walk => Movetype::WalkBk,
            (pmove::Stance::Stand, true, false) if walk => Movetype::Walk,
            (pmove::Stance::Stand, true, true) => Movetype::RunBk,
            (pmove::Stance::Stand, true, false) => Movetype::Run,
        };
        // A rider's legs come off its seat (`BG_AnimUpdatePlayerStateConditions`
        // game.mp.uo 0x1c973): it stands idle in it.
        if self.seat.is_some() {
            Movetype::Idle
        } else {
            movetype
        }
    }

    /// Whether the moves just run reach `PM_Footsteps`' selection: not off the ground,
    /// unless climbing, mounted or seated. 1.5 and UO also select for an airborne body
    /// whose eye target is not its flags' stance (1.5 0x24e51).
    fn footsteps_select(&self) -> bool {
        let linked = self.ps.linked;
        let v15 = self.ps.rules.v15();
        linked && v15
            || !linked
                && (self.ps.on_ground
                    || self.ps.on_ladder
                    || self.mounted_on.is_some()
                    || self.seat.is_some()
                    || v15 && self.ps.effective_stance() != self.ps.stance)
    }

    /// After one pmove of `cmd`: the `movetype` its `PM_Footsteps` left. Returns the one a
    /// weapon event of the same pmove selects by: 1.1 runs `PM_Weapon` first (0x34331), so
    /// its events read the last pmove's; 1.5 and UO the footsteps (0x28889, 0x2e04e).
    pub fn note_footsteps(&mut self, cmd: &UserCmd) -> vcod_common::animscript::Movetype {
        let before = self.footsteps_movetype;
        if self.pm_type == PmType::Normal && !self.dead && self.footsteps_select() {
            self.footsteps_movetype = self.footsteps_movetype_of(cmd);
        }
        if self.ps.prone_flip_clears_torso {
            self.torso_cmds
                .push((cmd.server_time, TorsoCmd::ProneFlipClear));
        }
        if self.ps.breakdown_continue {
            self.torso_cmds.push((
                cmd.server_time,
                TorsoCmd::BreakdownContinue(self.footsteps_movetype),
            ));
        }
        match self.ps.rules {
            pmove::MoveRules::V1_1 => before,
            _ => self.footsteps_movetype,
        }
    }

    /// Picks the anims after each cmd's move (combat doc 1.14); a spectator has none.
    /// `hold_ms` is the cmd's `serverTime`, the clock `torsoTimer` and `legsTimer` run on,
    /// and each event carries its cmd's (`BG_PlayAnim`, 1.1d 0x3c338).
    pub fn update_anims(
        &mut self,
        inputs: &AnimInputs,
        cmd: &UserCmd,
        (now_ms, hold_ms): (i32, i32),
        events: &[AnimEvent],
        rng: &mut crate::engine::core::LibcRand,
    ) {
        use vcod_common::animscript::{Conditions, Side};
        // Retail's selection returns on `pm_type > 5`: the body keeps the death
        // anim `take_damage` chose.
        if self.pm_type != PmType::Normal || self.dead {
            return;
        }
        // 1.1's linked arm never calls the selection (object-model doc 23.2). 1.5 and UO select
        // the stance's idle: a rider leaves a seat standing (coduo-vehicles.md 11.2).
        let linked = self.ps.linked;
        // Condition 8 (0x32504): any forward component clears the strafe,
        // sideways only sets the side, neither leaves it.
        if linked {
            // held
        } else if cmd.forward != 0 {
            self.strafing = None;
        } else if cmd.right != 0 {
            self.strafing = Some(if cmd.right < 0 {
                Side::Left
            } else {
                Side::Right
            });
        }
        let movetype = self.footsteps_movetype_of(cmd);
        self.movetype = movetype;
        let (seat_mounted, vehicle, vehicle_motion) = seat_conditions(self.seat);
        let conditions = Conditions {
            movetype,
            weapon: condition_weapon(inputs.weapon),
            weapon_class: inputs.weapon_class.to_ascii_lowercase(),
            // Slot 7 is `pm_flags & 0x20`, the gated flag, not the raw bit
            // (combat doc 1.13).
            ads: self.ps.ads_active,
            strafing: self.strafing,
            mounted: seat_mounted.or_else(|| self.mounted_on.map(|_| "mg42".to_string())),
            vehicle,
            vehicle_motion,
            // The turret never runs the weapon state machine: a gunner's
            // `firing` reads the cmd's raw attack bit (turrets doc 10).
            firing: if self.mounted_on.is_some() || self.seat.is_some() {
                cmd.buttons & msg::BUTTON_ATTACK != 0
            } else {
                self.ps.weaponstate == vcod_common::pmove::weapon::WEAPON_FIRING
            },
        };
        let resolve = |name: &str| inputs.anims.wire_of(name);
        let length = |name: &str| inputs.anims.length_ms(name);
        // Before the continuous state: an event holds the channel, so the restart toggle flips
        // once a landing. The takeoff is pmove's ([`pmove::Takeoff`]); a fall raises none.
        let jumped = std::mem::take(&mut self.jumped);
        let land_anim = std::mem::take(&mut self.land_anim);
        let script = &inputs.anims.script;
        // Every `BG_AnimScriptEvent` draws one `rand()` for a clause that
        // matched, forced or not (map-cycle doc 4.8.1).
        let mut rand = || rng.rand();
        match (self.ps.on_ground, self.was_airborne) {
            _ if linked => {}
            // `PM_CrashLand` raises it only on a fast landing with `legsTimer`
            // 0 (cod11-sound-system.md, "Landing").
            (true, true)
                if let Some(at) = land_anim
                    && !self.anim.legs_held(at) =>
            {
                // The landing writes the legs alone, `both` clause or not
                // (combat doc, 1.14).
                let mut sel = script.select_event_random("land", &conditions, &mut rand);
                sel.torso = None;
                Self::play_event(&mut self.anim, &sel, (now_ms, at), resolve, length);
            }
            (_, _) if let Some((t, at, movetype)) = jumped => {
                let event = if t.back { "jumpbk" } else { "jump" };
                let conditions = Conditions {
                    movetype,
                    ..conditions.clone()
                };
                let sel = script.select_event_random(event, &conditions, &mut rand);
                if t.forced || !self.anim.legs_held(at) {
                    Self::play_event(&mut self.anim, &sel, (now_ms, at), resolve, length);
                }
            }
            _ => {}
        }
        // `PM_Weapon`'s script events (player-model-anim-system.md, "The weapon channel").
        // A cmd's prone flip clear and breakdown continue run ahead of them.
        let mut torso_cmds = std::mem::take(&mut self.torso_cmds).into_iter().peekable();
        for &(e, at, movetype) in events {
            while let Some((t, c)) = torso_cmds.next_if(|&(t, _)| t <= at) {
                self.torso_cmd(c, (now_ms, t), &conditions, inputs, &mut rand);
            }
            let Some(name) = weapon_anim_event(e.event) else {
                continue;
            };
            let conditions = Conditions {
                movetype,
                ..conditions.clone()
            };
            // `meleeattack` is the one weapon clause that lists several anims
            // per channel; every one draws (animscript.rs).
            let sel = script.select_event_random(name, &conditions, &mut rand);
            // The weapon change's two events are raised unforced (1.1d
            // game.mp 0x3c338's callers, UO's), every other one forced.
            if matches!(name, "dropweapon" | "raiseweapon") {
                self.anim.event_unforced(&sel, now_ms, at, resolve, length);
            } else {
                Self::play_event(&mut self.anim, &sel, (now_ms, at), resolve, length);
            }
        }
        for (t, c) in torso_cmds {
            self.torso_cmd(c, (now_ms, t), &conditions, inputs, &mut rand);
        }
        // Off the ground only a climber, past the early return (0x323a2), and a gunner,
        // ahead of it (turrets doc 10), select: a jump owns the legs until the landing.
        let mut continuous_torso = false;
        if self.footsteps_select() {
            let conditions = match inputs.selects_by {
                Some((weapon, class)) => Conditions {
                    weapon: condition_weapon(weapon),
                    weapon_class: class.to_ascii_lowercase(),
                    ..conditions
                },
                None => conditions,
            };
            let mut sel = script.select("combat", &conditions);
            // A settled pose's `torsoAnim` is 0 although its clauses are `both`: a weapon event
            // gives the channel back to it. A `torso` line writes (coduo-vehicles.md 13).
            sel.torso = sel.torso.filter(|a| !a.both);
            continuous_torso = sel.torso.is_some();
            self.anim.set(&sel, now_ms, hold_ms, resolve);
        }
        // Outside the airborne early-out: a shot fired in the air would
        // otherwise hold its torso until the landing.
        if !continuous_torso {
            self.anim.clear_torso(now_ms, hold_ms);
        }
        if !linked {
            self.was_airborne = !self.ps.on_ground;
        }
    }

    /// One [`TorsoCmd`] at `at` on the hold clock. The breakdown continue restarts the
    /// torso only on another anim than the one playing; on the same one it sets the timer
    /// again when the clip loops (`BG_PlayAnim`'s flag 0x80, UO 0x1c122).
    fn torso_cmd(
        &mut self,
        c: TorsoCmd,
        (now_ms, at): (i32, i32),
        conditions: &vcod_common::animscript::Conditions,
        inputs: &AnimInputs,
        rand: &mut dyn FnMut() -> i32,
    ) {
        let resolve = |name: &str| inputs.anims.wire_of(name);
        let length = |name: &str| inputs.anims.length_ms(name);
        match c {
            TorsoCmd::ProneFlipClear => self.anim.clear_torso_held(now_ms),
            TorsoCmd::BreakdownContinue(movetype) => {
                let conditions = vcod_common::animscript::Conditions {
                    movetype,
                    ..conditions.clone()
                };
                let sel =
                    inputs
                        .anims
                        .script
                        .select_event_random("lmg_breakdown", &conditions, rand);
                let playing = self.anim.torso() & !vcod_common::net::flags::ANIM_TOGGLEBIT;
                match sel.torso.as_ref().and_then(|a| resolve(&a.name)) {
                    Some(index) if index == playing => {
                        if inputs.anims.motion(index).is_some_and(|m| m.looping) {
                            self.anim.reset_torso_timer(&sel, at, length);
                        }
                    }
                    _ => Self::play_event(&mut self.anim, &sel, (now_ms, at), resolve, length),
                }
            }
        }
    }

    /// One event clause on the two channels: a `both` clause plays on the legs
    /// and restarts the torso on 0 (cod11-movers.md 15.8). The landing's `both`
    /// arm writes the legs alone; its caller clears the torso first.
    fn play_event(
        anim: &mut vcod_common::animscript::AnimState,
        sel: &vcod_common::animscript::Selection,
        (now_ms, hold_ms): (i32, i32),
        resolve: impl Fn(&str) -> Option<i32>,
        length: impl Fn(&str) -> Option<u32>,
    ) {
        if sel.legs.is_some() && sel.torso.is_some() {
            let legs_only = vcod_common::animscript::Selection {
                legs: sel.legs.clone(),
                torso: None,
            };
            anim.event(&legs_only, now_ms, hold_ms, resolve, length);
            anim.restart_torso_empty(now_ms);
            return;
        }
        anim.event(sel, now_ms, hold_ms, resolve, length);
    }

    /// The sim's half of `finishPlayerDamage` (combat doc 4.5) and, on a killing hit, of
    /// `player_die` (5.1). The health is the host's. `now_ms` starts the death clip, `cmd_ms`, the
    /// last cmd's serverTime, its timers (16.4.1); `rng` is the process's `rand()`.
    pub fn take_damage(
        &mut self,
        op: &SimOp,
        anims: Option<&AnimInputs>,
        rng: &mut crate::engine::core::LibcRand,
        (now_ms, cmd_ms): (i32, i32),
    ) {
        let SimOp::Damaged {
            damage,
            dir,
            knockback,
            dead_yaw,
            fatal,
            ..
        } = *op
        else {
            unreachable!("take_damage is the Damaged arm of the sim-op drain");
        };
        let dir = Vec3::from(dir);
        let has_dir = dir.length_squared() > 0.0;
        // The conditions the last pmove left (`BG_UpdateConditionValue`), its
        // walk under ADS included.
        let conditions = anims.map(|inputs| vcod_common::animscript::Conditions {
            movetype: self.footsteps_movetype,
            weapon: condition_weapon(inputs.weapon),
            weapon_class: inputs.weapon_class.to_ascii_lowercase(),
            strafing: self.strafing,
            mounted: self.mounted_on.map(|_| "mg42".to_string()),
            ..Default::default()
        });
        if knockback {
            let scale = if self.ps.stance == pmove::Stance::Prone {
                KNOCKBACK_PRONE
            } else if self.ps.ducked {
                KNOCKBACK_DUCKED
            } else {
                KNOCKBACK_STAND
            };
            let kb = ((damage as f32 * scale) as i32).min(KNOCKBACK_MAX);
            if kb > 0 && has_dir {
                let units = self.knockback * kb as f32 / KNOCKBACK_MASS;
                let kvel = dir * units;
                let x = self.ps.velocity.x;
                self.ps.velocity += kvel;
                // 1.1d keeps x's product on the stack into its add (0x439e7..0x439fb), 1.5b
                // and UO store it (cod11-combat.md 4.5).
                if self.ps.rules == pmove::MoveRules::V1_1 {
                    let s = f64::from(units);
                    self.ps.velocity.x = (f64::from(x) + f64::from(dir.x) * s) as f32;
                }
            }
            // The slide it starts, when no timer runs yet (0x43a22-0x43a4a).
            if kb > 0 && self.ps.knockback_ms == 0.0 {
                self.ps.knockback_ms = (kb * 2).clamp(50, 200) as f32;
                self.ps.knockback_flags |= pmove::PMF_TIME_DAMAGE;
            }
        }
        self.damage.taken += damage;
        self.damage.from = has_dir.then_some(dir);
        if !fatal {
            // No `pain` animscript event: no server game module raises one
            // (combat doc 16.4).
            return;
        }
        self.die();
        // `fire_grenade` clears `grenadeTimeLeft` on the thrower (combat doc
        // 11.1 and 5.1 step 5).
        self.ps.grenade_time_left_ms = 0;
        self.add_event(EV_DEATH, 0);
        // 5.1 item 11, which the host worked out off the entities.
        self.dead_yaw = dead_yaw;
        // The torso restarts on 0 (combat doc 8.1, 8.4). Nothing selects for
        // this sim again: the drawn index is what the corpse clone carries.
        if let (Some(inputs), Some(c)) = (anims, &conditions) {
            let mut sel = inputs
                .anims
                .script
                .select_event_random("death", c, &mut || rng.rand());
            sel.torso = None;
            let resolve = |name: &str| inputs.anims.wire_of(name);
            let length = |name: &str| inputs.anims.length_ms(name);
            self.anim.event(&sel, now_ms, cmd_ms, resolve, length);
        }
        self.anim.restart_torso_empty(now_ms);
    }

    /// UO's `viewKick` (game.mp.uo 0x6db55): `damage_blood` set to 0.
    pub fn view_kick(&mut self) {
        self.damage.taken = 0;
    }

    /// UO's `Scr_Vehicle_Pain` (game.mp.uo 0x8d1ca) on the vehicle's
    /// driver: `damage_blood` up by the vehicle's damage and `damage_from`
    /// as given, not normalised (coduo-vehicles.md 13).
    pub fn vehicle_pain(&mut self, damage: i32, from: Option<[f32; 3]>) {
        self.damage.taken += damage;
        self.damage.from = from.map(Vec3::from);
    }

    /// `P_DamageFeedback` (combat doc 6), once per frame after the ops. It
    /// never runs for a dead player: the four fields stay as the last surviving
    /// hit left them (8.4).
    pub fn end_frame(&mut self, now_ms: i32) {
        // Retail writes `pm_type` (0x41079) and `ps.speed` (0x41100) ahead of `P_DamageFeedback`
        // (0x41128), off the link alone (UO 0x52f59; coduo-vehicles.md 11.2).
        self.pm_dead = self.dead_arm();
        self.unseated = false;
        if self.pm_type == PmType::Normal {
            self.ps.speed = self.max_speed as f32;
            self.ps.gravity = self.gravity as f32;
        }
        // Ahead of `P_DamageFeedback`, so a hit's spread add waits a frame.
        self.spread_frac = self.ps.aim_spread_scale / 255.0;
        if self.pm_dead || self.damage.taken <= 0 || self.max_health <= 0 {
            return;
        }
        let count = (self.damage.taken * 100 / self.max_health).min(127);
        self.ps.aim_spread_scale = (self.ps.aim_spread_scale + count as f32).min(255.0);
        // Step 6's kick, split along and across the view (steps 7 and 8);
        // the aim block plays it out from step 11's stamp.
        let kick = fguard::clamp(self.ps.aim_spread_scale * 0.2, 5.0, 90.0);
        match self.damage.from {
            None => {
                self.feedback.yaw = 255;
                self.feedback.pitch = 255;
                self.kick.side = 0.0;
                self.kick.pitch = -kick;
            }
            Some(d) => {
                // Both angles in [0, 360), the pitch down positive; the
                // scale runs on the x87 stack and truncates (combat doc 6).
                let [pitch, yaw, _] = crate::game::builtins::math::vectoangles(d.into());
                self.feedback.pitch = (f64::from(pitch) / 360.0 * 256.0) as i32;
                self.feedback.yaw = (f64::from(yaw) / 360.0 * 256.0) as i32;
                let axis = vcod_common::x87::angles_to_axis(self.view_angles.into());
                self.kick.side = -kick * d.dot(axis[1]);
                self.kick.pitch = kick * d.dot(axis[0]);
            }
        }
        self.kick.time_ms = now_ms.wrapping_sub(20);
        if now_ms.wrapping_sub(self.pain_after_ms) > 0 {
            self.ring_before_pain = Some(self.ring);
            let percent = (self.health as f32 * 100.0 / self.max_health as f32) as i32;
            self.add_event(EV_PAIN, percent.clamp(0, 100));
            self.pain_after_ms = now_ms.wrapping_add(PAIN_DEBOUNCE_MS);
        }
        self.feedback.event = self.feedback.event.wrapping_add(1);
        self.feedback.count = count;
        self.damage.taken = 0;
    }

    /// Where the player is: the sim owns it, the script mirrors it.
    pub fn origin(&self) -> [f32; 3] {
        self.ps.origin.into()
    }

    /// `r.currentOrigin` at the last link: snapped by `ClientThink_real`,
    /// anchored by a linked client's `G_RunClient`, unsnapped after a
    /// `setOrigin` or `TeleportPlayer` with no cmd since (combat doc 14.3).
    pub fn link_origin(&self) -> Vec3 {
        if self.link_to.is_some() || self.linked_unsnapped {
            self.ps.origin
        } else {
            self.ps.origin.trunc()
        }
    }

    /// The clip time, in seconds, of the legs anim now playing at level
    /// time `now_ms`; 0 when its clock has none.
    pub fn legs_seconds(&self, now_ms: i32) -> f32 {
        self.pose.legs_clock.seconds_of(self.anim.legs(), now_ms)
    }

    /// The wire `legsAnim`, restart bit included.
    pub fn legs_anim(&self) -> i32 {
        self.anim.legs()
    }

    /// The eye off the feet, lean included.
    pub fn eye_offset(&self) -> Vec3 {
        self.ps.view().eye - self.ps.origin
    }

    /// This client as a blast candidate, where its last cmd left it.
    pub fn blast_victim(&self, slot: usize) -> crate::game::combat::BlastVictim {
        crate::game::combat::BlastVictim {
            slot,
            origin: self.ps.origin,
            link_origin: self.link_origin(),
            mins: self.ps.mins(),
            maxs: self.ps.maxs(),
            eye: self.ps.view().eye,
        }
    }

    /// This client's body as a locational trace meets it, `None` unless its
    /// contents hold `CONTENTS_BODY`: linked where its last cmd left it, posed
    /// as its last end frame did (cod11-combat.md 16.1, 5.1).
    pub fn hit_body(&self, slot: usize) -> Option<crate::game::combat::HitBody> {
        if self.contents & CONTENTS_BODY == 0 {
            return None;
        }
        self.dobj(slot)
    }

    /// The posed model a tag lookup reads, which a dead player still has:
    /// [`Self::hit_body`] without the death gate.
    pub fn dobj(&self, slot: usize) -> Option<crate::game::combat::HitBody> {
        if self.pm_type != PmType::Normal {
            return None;
        }
        let mut pose = self.pose.clone();
        pose.es = self.hook_es;
        pose.ci_seat_angles = self.ci_seat_angles;
        Some(crate::game::combat::HitBody {
            slot,
            origin: self.ps.origin,
            mins: self.ps.mins(),
            maxs: self.ps.maxs(),
            pose,
        })
    }

    /// `BG_PlayerStateToEntityState`'s copy of what the controllers' hook reads: whether
    /// and where he rides, and his weapon. After each cmd's move, `SetClientOrigin` and
    /// `ClientEndFrame` (coduo-vehicles.md 13.7, "The weapon-swap frame").
    pub fn write_entity(&mut self) {
        self.take_body_parm();
        self.copy_body_events();
        self.hook_es = crate::game::combat::HookEs {
            seat: self.seat.map(|s| (s.kind, s.pos)),
            weapon: self.ps.weapon.into(),
            eflags: Some(self.entity_eflags()),
        };
    }

    /// The same function's event copy (1.1d 0x2cf1d..0x2cfde): each event
    /// past the mark not in [`PS_ONLY_EVENTS`] goes onto the body's ring,
    /// and the mark comes up to `eventSequence`.
    fn copy_body_events(&mut self) {
        let seq = self.ring.count();
        while self.body_mark != seq {
            let k = (self.body_mark & 3) as usize;
            if !PS_ONLY_EVENTS.contains(&self.ring.events[k]) {
                self.body_ring.add(self.ring.events[k], self.ring.parms[k]);
            }
            self.body_mark = self.body_mark.wrapping_add(1);
        }
    }

    /// The parm step ahead of it (1.1d 0x2cece..0x2cf1a): the parm byte of
    /// the event at its own mark, held at most 4 behind, unfiltered, or 0
    /// once the mark is caught up.
    fn take_body_parm(&mut self) {
        let seq = self.ring.count();
        if self.parm_mark.wrapping_sub(seq) >= 0 {
            self.body_parm = 0;
            return;
        }
        if seq.wrapping_sub(self.parm_mark) > 4 {
            self.parm_mark = seq.wrapping_sub(4);
        }
        self.body_parm = self.ring.parms[(self.parm_mark & 3) as usize] & 0xff;
        self.parm_mark = self.parm_mark.wrapping_add(1);
    }

    /// `G_PlayerVehiclePositionAndBlend`'s seat tag angles: into the
    /// placement and into the record (`+0x3f4`), which keeps them past an
    /// exit.
    pub fn place_seat_angles(&mut self, angles: [f32; 3]) {
        self.seat_angles = Some(angles);
        self.ci_seat_angles = angles;
    }

    /// The turret placement's leaf blend at `now_ms`, `None` off a `turretanim`
    /// anim and at the release. The rows are the weights (`gunner_tree`) the
    /// pose reads until the next end frame's step (cod11-turrets.md 13.9).
    pub fn set_gunner_blend(
        &mut self,
        placed: Option<&vcod_common::turretpose::GunnerPlacement>,
        now_ms: i32,
    ) {
        if let Some(g) = placed
            && self
                .gunner_leaves
                .as_ref()
                .is_some_and(|(n, _)| *n != g.node)
        {
            self.gunner_left = self.gunner_leaves.take();
        }
        match placed {
            Some(g) => {
                if self.gunner_left.as_ref().is_some_and(|(n, _)| *n == g.node) {
                    self.gunner_left = None;
                }
                self.gunner_tree.place(g, crate::server::FRAME_MS);
                self.gunner_leaves = Some((g.node, Vec::new()));
                self.gunner_rows_from_tree();
                self.pose.turret_leaves.clone_from(&self.gunner_leaves);
                self.pose.turret_left.clone_from(&self.gunner_left);
            }
            // The release: the group fades out under the next legs anim on the
            // rows it carried (13.9, "The dismount").
            None => {
                if self.gunner_leaves.is_some() {
                    self.gunner_left = self.gunner_leaves.take();
                }
                self.pose.turret_leaves = None;
                self.pose.turret_left.clone_from(&self.gunner_left);
            }
        }
        if let Some(g) = placed {
            let legs = self.anim.legs();
            self.pose
                .legs_clock
                .set_sync_frequency(legs, now_ms, g.frequency, g.looping);
        }
    }

    /// The weight step of `G_DObjUpdateServerTime` (1.1d 0x80bb130) and `G_XAnimUpdate` (UO
    /// 0x59983), after the thread passes and before any end frame: a lower slot's round meets the
    /// new weights (cod11-turrets.md 13.9, 13.10). Returns the turret group and the one left.
    pub fn land_gunner_goals(&mut self) -> Option<TurretLegs> {
        let dt = (f64::from(0.001f32) * f64::from(crate::server::FRAME_MS)) as f32;
        self.gunner_tree.step(dt);
        self.gunner_rows_from_tree();
        if self.gunner_leaves.is_none() && self.gunner_left.is_none() {
            return None;
        }
        self.pose.turret_leaves.clone_from(&self.gunner_leaves);
        self.pose.turret_left.clone_from(&self.gunner_left);
        Some((self.gunner_leaves.clone(), self.gunner_left.clone()))
    }

    /// `gunner_leaves` and `gunner_left` as `gunner_tree` holds them now.
    fn gunner_rows_from_tree(&mut self) {
        let tree = &self.gunner_tree;
        for (n, rows) in self.gunner_leaves.iter_mut().chain(&mut self.gunner_left) {
            *rows = tree.rows(*n);
        }
    }

    /// One `G_UpdateClientInfo` on the models `now`: the end frame's, and on UO each
    /// `G_DObjUpdate`'s (0x87df9). Its weapon is the entity's, 0 for a rider barred from
    /// one: 1.5b `eFlags & 0xc000` (0x1afc9), UO `& 0x106000` (0x1f556).
    pub fn update_dobj(
        &mut self,
        now: &crate::game::hitrig::Assembly,
    ) -> &std::rc::Rc<crate::game::hitrig::Assembly> {
        use vcod_common::net::flags::{EF_IN_VEHICLE_V22, EF_MOUNTED};
        let rides = self.entity_eflags() & (EF_MOUNTED | EF_IN_VEHICLE_V22) != 0;
        let armed_seat = self.seat.is_some_and(|s| s.kind == 1 && s.pos == 3);
        let weapon = if rides && !armed_seat {
            0
        } else {
            i32::from(self.ps.weapon)
        };
        self.dobj.update(now, weapon, self.anim.torso())
    }

    /// The controls the last skeleton build eased to, which the record
    /// keeps for the next build's ease (coduo-vehicles.md 13).
    pub fn keep_eased(&mut self, c: vcod_common::playerpose::Controllers) {
        if self.pose.eased.is_some() {
            self.pose.eased = Some(c);
        }
    }

    /// `ClientEndFrame`'s `BG_UpdatePlayerDObj` and `BG_PlayerAnimation`: the models, the
    /// two anims with their start phase, and the controllers' swings over `frametime_ms`
    /// (cod11-combat.md 16.3, 16.4). Without `anims` no anim is a strafe one.
    pub fn commit_pose(
        &mut self,
        frame: EndFrame,
        swing_speed: f32,
        anims: Option<&vcod_common::animtree::PlayerAnims>,
    ) {
        use vcod_common::animclock::{self, ChannelClock, Seen, Times};
        use vcod_common::playerpose::{BodyInput, BodySlope, SeatWeapon};
        let EndFrame {
            frametime_ms,
            command_time,
            now_ms,
            client_num,
        } = frame;
        let legs = self.anim.legs();
        let torso = self.anim.torso();
        // The DObj's clocks, fed the snapped `pos.trBase` (combat doc 14.3).
        // Without the anim records every clip plays at rate 1.
        let (mut legs_clock, mut torso_clock) = (self.pose.legs_clock, self.pose.torso_clock);
        // The legs nodes still weighted after the frame's step: the seat
        // leaves under one at 0 stand still (`SeatRamp::fade_held`).
        let weighted: Vec<i32> = match self.seat {
            Some(_) => legs_clock.layers(now_ms).iter().map(|l| l.index).collect(),
            None => Vec::new(),
        };
        let ahead = if std::mem::take(&mut self.dobj_ahead) {
            frametime_ms
        } else {
            0
        };
        match anims {
            Some(a) => {
                let seen = Seen {
                    client_num,
                    tr_base: self.ps.origin.trunc(),
                    eflags: self.entity_eflags(),
                };
                let at = Times {
                    clock_ms: now_ms.wrapping_sub(ahead),
                    snapshot_ms: now_ms,
                };
                let flavour = match self.ps.rules {
                    vcod_common::pmove::MoveRules::V1_1 => animclock::Flavour::V1_1,
                    _ => animclock::Flavour::Server15,
                };
                let window = &mut self.stance_window_ms;
                let clocks = (&mut legs_clock, &mut torso_clock);
                animclock::update_body(clocks, a, (legs, torso), &seen, at, flavour, window);
            }
            None => {
                legs_clock = ChannelClock::started(legs, self.anim.legs_start_ms());
                torso_clock = ChannelClock::started(torso, self.anim.torso_start_ms());
            }
        }
        let body = self.entity_prone_body(command_time);
        let input = BodyInput {
            view: self.view_angles,
            movement_dir: self.ps.movement_dir as f32,
            eflags: self.entity_eflags(),
            legs: anims.map(|a| a.record(legs)).unwrap_or_default(),
            seat_weapon: self.seat.map_or(SeatWeapon::Barred, |s| {
                SeatWeapon::of(s.kind, s.pos, self.ps.weapon.into(), self.ci_seat_angles[1])
            }),
        };
        let mut angles = self.pose.angles;
        // Pmove writes the movetype condition each cmd, ahead of the end
        // frame's updater; the anim's own record lands after it.
        angles.movetype = self.movetype.bit();
        angles.step(&input, frametime_ms, swing_speed);
        angles.update_conditions(&input);
        let (eased, mut seat_ramp) = (self.pose.eased, self.pose.seat_ramp.clone());
        let now = std::mem::take(&mut self.assembly);
        let assembly = self.update_dobj(&now).clone();
        self.assembly = now;
        self.pose = crate::game::combat::BodyPose {
            assembly,
            legs,
            torso,
            legs_clock,
            torso_clock,
            input,
            angles,
            // The entity's copy, which the controllers read (combat doc 16.4).
            slope: BodySlope {
                lean: self.ps.lean,
                torso_height: body.torso_height,
                torso_pitch: body.torso_pitch,
                waist_pitch: body.waist_pitch,
            },
            turret_leaves: self.gunner_leaves.clone(),
            turret_left: self.gunner_left.clone(),
            seat: self.seat.zip(self.seat_angles).map(|(s, a)| {
                vcod_common::playerpose::BodySeat::new(a, s.kind, s.pos, self.seat_steer)
                    .armed(self.ps.weapon.into())
            }),
            rules: self.ps.rules,
            eased: None,
            seat_ramp: Default::default(),
            ease_ms: frametime_ms,
            // `dobj` fills both in as the entity stands when it is asked.
            es: Default::default(),
            ci_seat_angles: [0.0; 3],
        };
        self.write_entity();
        // The end frame only sets the targets: each skeleton build after it eases toward
        // them (`combat::DobjStamps`; coduo-vehicles.md 14, "The controllers").
        if vcod_common::playerpose::Controllers::eased(self.ps.rules) {
            self.pose.eased = Some(eased.unwrap_or_default());
        }
        if let Some(a) = anims {
            let goal = self
                .pose
                .seat
                .as_ref()
                .and_then(|seat| vcod_common::playerpose::seat_inputs(a, legs, seat));
            seat_ramp.fade_held(|node| weighted.iter().any(|&i| a.index.node_id(i) == Some(node)));
            seat_ramp.set(goal, now_ms, |leaf| a.leaf_motion(leaf));
            self.pose.seat_ramp = seat_ramp;
        }
    }

    /// `ps.delta_angles`, what a bot's absolute cmd angles must subtract to
    /// aim right after a spawn.
    pub fn delta_angles(&self) -> [i32; 3] {
        self.delta_angles
    }

    /// `ps.viewangles`, degrees, wire convention (pitch positive down).
    pub fn view_angles(&self) -> [f32; 3] {
        self.view_angles
    }

    /// The view the client itself has: [`Self::view_angles`], but the spawn's while 1.1's zeroed
    /// [`Self::spawn_cmd`] is the last one that ran.
    pub fn looks_along(&self) -> [f32; 3] {
        let spawn = self.spawn_view.filter(|_| !self.ps.rules.v15());
        spawn.unwrap_or(self.view_angles)
    }

    /// `ClientThink_real`'s aim block (`pmove::aim`), once per cmd ahead of its
    /// moves: the view the previous cmd left. `msec` is the cmd's whole length,
    /// capped at 200.
    pub fn update_aim(&mut self, msec: i32, now_ms: i32, weapons: &[Option<WeaponDef>]) {
        self.aim_on(self.view_angles, msec, now_ms, weapons);
    }

    /// [`Self::update_aim`] on `view` for `ps.viewangles`.
    fn aim_on(&mut self, view: [f32; 3], msec: i32, now_ms: i32, weapons: &[Option<WeaponDef>]) {
        if self.pm_type != PmType::Normal || self.dead {
            return;
        }
        let def = weapons
            .get(self.ps.weapon as usize)
            .and_then(Option::as_ref);
        let msec = msec.min(200);
        if let Some(def) = def {
            self.gun_kick
                .step(def, self.ps.weapon_pos_frac, msec as f32 * 0.001);
        }
        let input = pmove::aim::AimInput {
            def,
            view,
            msec,
            now_ms,
            kick: self.kick,
            gun_kick: self.gun_kick.angles,
            sway_scale: 1.0,
        };
        self.aim = pmove::aim::aim_angles(&self.ps, &mut self.aim_state, &input);
        let wrap = |d: f32| (d + 180.0).rem_euclid(360.0) - 180.0;
        self.gun_offset = [wrap(self.aim[0] - view[0]), wrap(self.aim[1] - view[1])];
    }

    /// `G_PlayerEvent`'s fire arm (1.5b 0x3b2e4, UO 0x435cc): four `rand()`s in `0..=0x7fff_ffff`,
    /// two for the view kick, which the server drops, then two for the gun kick. The ranges are
    /// the sight's when its fraction is above 0 (cod15-movement.md 6). Nothing on 1.1.
    pub fn fire_recoil(&mut self, weapons: &[Option<WeaponDef>], mut rand: impl FnMut() -> i32) {
        if !self.ps.rules.v15() {
            return;
        }
        let Some(def) = weapons
            .get(self.ps.weapon as usize)
            .and_then(Option::as_ref)
        else {
            return;
        };
        let mut draw = |[min, max]: [f32; 2]| min + (max - min) * (rand() as f32 / 2_147_483_648.0);
        let a = &def.aim;
        let view = usize::from(self.ps.weapon_pos_frac == 1.0);
        draw(a.view_kick_pitch[view]);
        draw(a.view_kick_yaw[view]);
        let gun = usize::from(self.ps.weapon_pos_frac > 0.0);
        let pitch = draw(a.gun_kick_pitch[gun]);
        let yaw = draw(a.gun_kick_yaw[gun]);
        self.gun_kick.kick(pitch, yaw);
    }

    /// The gun-kick spring's speeds, which a fire event adds to and the
    /// next cmd's aim step spends.
    #[cfg(any(test, feature = "testing"))]
    pub fn gun_kick_speed(&self) -> [f32; 2] {
        self.gun_kick.speed
    }

    /// How far the last cmd's shot left off the view it was aimed from,
    /// (pitch, yaw) degrees: the sight sway, the turn lag and the kicks
    /// (combat doc 15). The bots aim it the way a player aims the reticle.
    pub fn gun_offset(&self) -> [f32; 2] {
        self.gun_offset
    }

    /// Where the next shot, swing or throw goes: `client+0x220c/0x2210`,
    /// degrees in the wire convention, as the last `update_aim` left it.
    pub fn aim_angles(&self) -> [f32; 2] {
        self.aim
    }

    /// The point a snapshot is built from: the eye with its lean
    /// (`SV_BuildClientSnapshot` 0x808f288, 0x808f2d4).
    pub fn eye_origin(&self) -> [f32; 3] {
        self.ps.view().eye.into()
    }

    /// What other clients are sent about this one: a client is sent no entity
    /// for itself (protocol-1.1.md, "Which entities a client is sent"). The
    /// body model rides the `clientState` roster's `modelindex`.
    pub fn to_entity(&self, p: &Cod1Wire, slot: usize, command_time: i32) -> msg::EntityState {
        let mut e = msg::EntityState::null(p);
        e.number = slot as u32;
        let mut set = |f: EsField, v: i32| e.set(p, f, v);
        set(EsField::EType, ET_PLAYER);
        set(EsField::ClientNum, slot as i32);
        set(EsField::EFlags, self.entity_eflags());
        // Packed at link time: docs/research/cod11-player-clip.md.
        set(EsField::Solid, self.linked_solid);
        set(EsField::LegsAnim, self.anim.legs());
        // The torso travels too: the shoot, reload and putaway poses are the
        // weapon's.
        set(EsField::TorsoAnim, self.anim.torso());
        set(EsField::Weapon, i32::from(self.ps.weapon));
        set(EsField::IHeadIcon, self.head_icon);
        set(EsField::IHeadIconTeam, self.head_icon_team);
        // The gun a gunner mans (turrets doc, 4.4); 0 off one, as release
        // writes it.
        set(
            EsField::OtherEntityNum,
            self.mounted_on.map_or(0, |(gun, _)| gun as i32),
        );
        // A rider: the vehicle, and the seat, kind and motion packed
        // (`BG_PlayerStateToEntityState`, coduo-vehicles.md 11).
        if let Some(seat) = self.seat {
            set(EsField::OtherEntityNum, seat.vehicle as i32);
            set(
                EsField::SurfType,
                seat.pos | seat.kind << 3 | seat.motion << 6,
            );
        }
        set(EsField::EventParm, self.body_parm);
        set(EsField::GroundEntityNum, self.ps.ground_entity_num() as i32);
        // `ClientThink_real` past `Pmove` (1.1d 0x40477, 1.5b 0x3994b, UO 0x41aa5): `pm_flags` 2.
        set(EsField::AnimMovetype, i32::from(self.ps.ducked));
        // The same -1..1 the playerstate carries.
        set(EsField::Leanf, self.ps.lean.to_bits() as i32);
        // How the prone body bends over the ground (mantle doc, "The ground
        // samples").
        let body = self.entity_prone_body(command_time);
        set(EsField::FTorsoHeight, body.torso_height.to_bits() as i32);
        set(EsField::FTorsoPitch, body.torso_pitch.to_bits() as i32);
        set(EsField::FWaistPitch, body.waist_pitch.to_bits() as i32);
        set(EsField::PosTrType, trajectory::TR_LINEAR_STOP);
        // The last usercmd's clock, not the frame's: a base in its own future
        // makes the receiving client shiver a player who stands on a slope.
        set(EsField::PosTrTime, command_time);
        set(EsField::PosTrDuration, PLAYER_TR_DURATION);
        set(EsField::AposTrType, trajectory::TR_INTERPOLATE);
        // Whole units: both writers snap `trBase` under a 0xc00 control word
        // (coduo-vehicles.md 15.2, "The player's trBase").
        for axis in 0..3 {
            set(
                EsField::POS_TR_BASE[axis],
                (self.ps.origin[axis] as i32 as f32).to_bits() as i32,
            );
            set(
                EsField::POS_TR_DELTA[axis],
                self.ps.velocity[axis].to_bits() as i32,
            );
        }
        // A rider's and a gunner's placement end on the plain `BG_PlayerStateToEntityState` (UO
        // 0x20a35): `pos.trType` 1 (coduo-vehicles.md 11.4, cod11-turrets.md 7.4).
        if self.seat.is_some() || self.mounted_on.is_some() {
            set(EsField::PosTrType, trajectory::TR_INTERPOLATE);
        }
        // `ps.viewangles` whole, truncated to degrees (`BG_PlayerStateToEntityState`
        // 0x2ccb4..0x2cd41): the drawing client eases the spine after the pitch (combat doc 16.3).
        for (axis, a) in self.view_angles.iter().enumerate() {
            set(
                EsField::APOS_TR_BASE[axis],
                (*a as i32 as f32).to_bits() as i32,
            );
        }
        // `ps.movementDir`, the legs' heading off the view
        // (`BG_PlayerStateToEntityStateExtrapolate` 0x2d06d).
        set(
            EsField::Angles2_1,
            (self.ps.movement_dir as f32).to_bits() as i32,
        );
        self.body_ring.write_entity(p, &mut e);
        e
    }

    /// The end frame's `serverCursorHint` and its value. The shared
    /// pmove reads hint 7 off the playerstate as the client's does
    /// (`PM_UpdateAimDownSightFlag`, coduo-movement.md 11).
    pub fn set_cursor_hint(&mut self, hint: i32, val: i32) {
        self.cursor_hint = hint;
        self.cursor_hint_val = val;
        self.ps.mount_hint = (self.ps.rules == pmove::MoveRules::Uo
            && hint == crate::game::script::HINT_LMG)
            .then_some(if val != 0 {
                pmove::Stance::Crouch
            } else {
                pmove::Stance::Stand
            });
    }

    /// The wire playerstate; `command_time` is the last processed cmd's server time. The
    /// spectator's fields are measured on `crates/common/tests/fixtures/net/snapshots.bin`,
    /// the player's on what `playerstate_ab` compares.
    pub fn to_wire(&self, p: &Cod1Wire, client_num: i32, command_time: i32) -> msg::PlayerState {
        let player = self.pm_type == PmType::Normal;
        let mut w = msg::PlayerState::null(p);
        // A field the protocol lacks (UO dropped `gunfx`, 1.1 has no sprint
        // fields) is left out.
        let mut set = |f: PsField, v: i32| w.set(p, f, v);
        set(PsField::ClientNum, client_num);
        set(PsField::ICompassFriendInfo, self.compass_friend);
        let command_time = self.frozen_command_time.unwrap_or(command_time);
        set(PsField::CommandTime, command_time);
        let (legs_timer, torso_timer) = self.anim.timers(command_time);
        set(PsField::LegsTimer, legs_timer);
        set(PsField::TorsoTimer, torso_timer);
        // Mode-dependent.
        set(PsField::PmType, self.wire_pm_type());
        set(PsField::EFlags, self.ps_eflags());
        set(PsField::Speed, self.ps.speed as i32);
        set(
            PsField::Gravity,
            if player { self.ps.gravity as i32 } else { 0 },
        );
        // A spectator's step pushes it on too. The predictor rebuilds from it on every round-trip
        // (`predict::from_wire`): a stale 0 would move its footstep events onto other cmds.
        set(PsField::BobCycle, i32::from(self.ps.bob_cycle));
        if player {
            // Retail leaves all three at zero for a spectator.
            set(
                PsField::ViewHeightCurrent,
                self.ps.view_height().to_bits() as i32,
            );
            // `PM_CheckDuck` (cgame 0x30009de0) targets `deadViewHeight` for
            // `pm_type >= 6`; the client derives it again.
            let target = if self.dead_eye {
                pmove::VIEW_DEAD
            } else {
                self.ps.stance.view_height()
            };
            // 1.5 steps the target a stance at a time (cod15-movement.md 3).
            let target = match self.ps.rules {
                pmove::MoveRules::V1_5 | pmove::MoveRules::Uo if !self.dead_eye => {
                    self.ps.view_target
                }
                _ => target,
            };
            set(PsField::ViewHeightTarget, target as i32);
            set(PsField::GroundEntityNum, self.ps.ground_entity_num() as i32);
            // One `ClientEndFrame` block writes all three. Not measured:
            // whether a death or a follow drops any of them here.
            let stance_pmflags = if self.ps.ducked { PMF_DUCKED } else { 0 }
                | if self.ps.stance == pmove::Stance::Prone {
                    PMF_PRONE
                } else {
                    0
                }
                | if self.ps.prone_dive {
                    PMF_PRONE_DIVE
                } else {
                    0
                }
                | if self.ps.prone_blocked {
                    PMF_PRONE_BLOCKED
                } else {
                    0
                }
                | if self.ps.prone_still {
                    PMF_PRONE_STILL
                } else {
                    0
                };
            let jump_held = if self.ps.jump_latched {
                PMF_JUMP_HELD
            } else {
                0
            };
            let melee_held = if self.ps.melee_latched {
                PMF_MELEE_HELD
            } else {
                0
            };
            let ladder = if self.ps.on_ladder { PMF_LADDER } else { 0 };
            let backwards = if self.ps.backwards_run {
                PMF_BACKWARDS_RUN
            } else {
                0
            };
            let respawned = if self.respawned { PMF_RESPAWNED } else { 0 };
            let penalty = if self.ps.jump_penalty {
                vcod_common::net::flags::PMF_JUMP_PENALTY
            } else {
                0
            };
            let knockback = self.ps.knockback_flags;
            let disabled = if self.ps.weapon_disabled {
                vcod_common::net::flags::PMF_WEAPON_DISABLED
            } else {
                0
            };
            // UO's sprint and winded bits, which vcod keeps above 1.1's
            // (`flags::PMF_SPRINT_V22`); a 1.1 or 1.5 wire masks them off.
            let sprint = if self.ps.sprinting {
                vcod_common::net::flags::PMF_SPRINT_V22
            } else {
                0
            } | if self.ps.winded {
                vcod_common::net::flags::PMF_WINDED_V22
            } else {
                0
            };
            let overheated = if self.seat.is_some_and(|s| s.overheated) {
                vcod_common::net::flags::PMF_OVERHEATED_V22
            } else {
                0
            };
            set(
                PsField::PmFlags,
                PMF_OWN_VIEW
                    | overheated
                    | sprint
                    | respawned
                    | stance_pmflags
                    | jump_held
                    | melee_held
                    | ladder
                    | backwards
                    | knockback
                    | penalty
                    | disabled
                    | if self.seat.is_some() {
                        // In a seat the sight flag is the button alone
                        // (`PM_UpdateAimDownSightFlag`), never walking.
                        if self.ps.ads_active {
                            pmove::weapon::PMF_ADS
                        } else {
                            0
                        }
                    } else {
                        pmove::weapon::ads_pm_flags(&self.ps)
                    },
            );
            set(PsField::PmTime, self.ps.knockback_ms as i32);
            set(PsField::JumpTime, self.jump_time);
            set(PsField::FJumpPeak, self.ps.jump_origin_z.to_bits() as i32);
            // The client predicts its own eye lerp: without these it restarts
            // from our value every snapshot.
            set(
                PsField::ViewHeightLerpTarget,
                self.ps.view_lerp_target as i32,
            );
            // The stance lerp's stamp; the dead eye's drop is not one.
            set(
                PsField::ViewHeightLerpTime,
                if self.dead_eye {
                    0
                } else {
                    self.view_lerp_start.unwrap_or(0)
                },
            );
            // The four feedback fields hold their last values (section 6).
            set(PsField::DamageEvent, self.feedback.event & 0xff);
            set(PsField::DamageCount, self.feedback.count);
            set(PsField::DamageYaw, self.feedback.yaw & 0xff);
            set(PsField::DamagePitch, self.feedback.pitch & 0xff);
            // The body's own yaw while prone; the client centres its view cone
            // on it, so a zero here aims the cone at world north.
            set(
                PsField::ProneDirection,
                self.ps.prone_direction.to_bits() as i32,
            );
            // The ground's pitch under the body and under the view; the
            // client centres its prone pitch cap on the second.
            set(
                PsField::ProneDirectionPitch,
                self.ps.prone_direction_pitch.to_bits() as i32,
            );
            set(
                PsField::ProneTorsoPitch,
                self.ps.prone_torso_pitch.to_bits() as i32,
            );
            // The last ladder's normal, kept off the rungs as retail keeps
            // it: the client's ladder probe and yaw cap read it.
            for (i, n) in self.ps.ladder_normal.to_array().into_iter().enumerate() {
                set(PsField::V_LADDER_VEC[i], n.to_bits() as i32);
            }
            let body = self.ps.prone_body;
            set(PsField::FTorsoHeight, body.torso_height.to_bits() as i32);
            set(PsField::FTorsoPitch, body.torso_pitch.to_bits() as i32);
            set(PsField::FWaistPitch, body.waist_pitch.to_bits() as i32);
            // 8 bits: a leftward angle travels as its unsigned byte.
            // `angles2[1]` on the entity is signed.
            set(PsField::MovementDir, self.ps.movement_dir & 0xff);
            set(
                PsField::ViewHeightLerpDown,
                i32::from(self.ps.view_lerp_down),
            );
            // -1..1, left negative, the same convention retail sends.
            set(PsField::Leanf, self.ps.lean.to_bits() as i32);
            set(PsField::ServerCursorHint, self.cursor_hint & 0xff);
            set(PsField::ServerCursorHintVal, self.cursor_hint_val & 0xff);
            set(
                PsField::ServerCursorHintString,
                if self.cursor_hint_string < 0 {
                    NO_CURSOR_HINT_STRING
                } else {
                    self.cursor_hint_string
                },
            );
            set(PsField::ViewmodelIndex, self.viewmodel_index);
            set(PsField::LegsAnim, self.anim.legs());
            set(PsField::TorsoAnim, self.anim.torso());
            // The client predicts from both, out of the same pmove code (combat
            // doc 1.13, 2.1).
            set(
                PsField::FWeaponPosFrac,
                self.ps.weapon_pos_frac.to_bits() as i32,
            );
            set(
                PsField::AimSpreadScale,
                self.ps.aim_spread_scale.to_bits() as i32,
            );
        }
        if !player && self.respawned {
            set(PsField::PmFlags, PMF_RESPAWNED);
        }
        // The spawn's standing eye, which the intermission's think never moves
        // (cod11-player-clip.md 1.1).
        if self.pm_type == PmType::Intermission {
            set(
                PsField::ViewHeightCurrent,
                self.ps.view_height().to_bits() as i32,
            );
            set(
                PsField::ViewHeightTarget,
                self.ps.stance.view_height() as i32,
            );
        }
        set(PsField::Viewlocked, i32::from(self.viewlocked));
        set(PsField::ShellshockIndex, self.shellshock[0]);
        set(PsField::ShellshockTime, self.shellshock[1]);
        set(PsField::ShellshockDuration, self.shellshock[2]);
        set(PsField::ViewlockedEntNum, self.viewlocked_ent as i32);
        // An exit clears `vehPos` and leaves `vehType` and `vehMotion`.
        set(PsField::VehType, self.veh_type);
        set(PsField::VehMotion, self.veh_motion);
        if let Some(seat) = self.seat {
            set(PsField::VehPos, seat.pos);
        }
        set(PsField::Gunfx, i32::from(self.gunfx));
        // What the client holds (object-model doc 20). The script host's copy is mirrored into
        // `ps` every frame, and the weapon machine writes `ps.weapon` itself through a switch.
        for i in 0..4 {
            let word = |bits: u128| (bits >> (32 * i)) as u32 as i32;
            set(PsField::WEAPONS[i], word(self.ps.weapons_held));
            set(PsField::WEAPON_RECHAMBER[i], word(self.ps.weapon_rechamber));
        }
        let [lo, hi] = pmove::weapon::slot_words(&self.ps);
        set(PsField::Weaponslots0, lo);
        set(PsField::Weaponslots4, hi);
        set(PsField::Weapon, i32::from(self.ps.weapon));
        // The weapon machine's own state (combat doc, section 1).
        set(PsField::Weaponstate, i32::from(self.ps.weaponstate));
        set(PsField::WeapAnim, self.ps.weap_anim);
        set(PsField::WeaponTime, self.ps.weapon_time_ms);
        set(PsField::WeaponDelay, self.ps.weapon_delay_ms);
        set(PsField::GrenadeTimeLeft, self.ps.grenade_time_left_ms);
        // The standing box whatever the stance: retail sends `maxs[2]` 70 while crouched
        // and prone too, and the mover derives its own box from the stance.
        let (mins, maxs) = (
            self.ps.mins(),
            Vec3::new(
                self.ps.maxs().x,
                self.ps.maxs().y,
                pmove::Stance::Stand.height(),
            ),
        );
        for i in 0..3 {
            set(PsField::MINS[i], mins[i].to_bits() as i32);
            set(PsField::MAXS[i], maxs[i].to_bits() as i32);
        }
        set(PsField::ProneViewHeight, pmove::VIEW_PRONE as i32);
        set(PsField::CrouchViewHeight, pmove::VIEW_CROUCH as i32);
        set(PsField::StandViewHeight, pmove::VIEW_STAND as i32);
        set(PsField::DeadViewHeight, pmove::VIEW_DEAD as i32);
        set(PsField::WalkSpeedScale, pmove::SCALE_WALK.to_bits() as i32);
        set(PsField::RunSpeedScale, 1f32.to_bits() as i32);
        set(
            PsField::ProneSpeedScale,
            pmove::SCALE_PRONE.to_bits() as i32,
        );
        set(
            PsField::CrouchSpeedScale,
            pmove::SCALE_CROUCH.to_bits() as i32,
        );
        // The three axis scales the mover does not read; captured values.
        set(PsField::StrafeSpeedScale, 0.8f32.to_bits() as i32);
        set(PsField::BackSpeedScale, 0.7f32.to_bits() as i32);
        set(PsField::LeanSpeedScale, 0.4f32.to_bits() as i32);
        set(PsField::Friction, 1f32.to_bits() as i32);
        // United Offensive's: the sprint scale is constant, the fatigue
        // clock the sim's (docs/research/coduo-movement.md 3, 4).
        set(
            PsField::SprintSpeedScale,
            pmove::SCALE_SPRINT.to_bits() as i32,
        );
        set(PsField::FatigueScale, self.ps.fatigue.to_bits() as i32);
        set(PsField::LastSprintTime, self.ps.last_sprint_time);
        // The last winded breath: a predictor rebuilt without it breathes on
        // every snapshot (coduo-movement.md 4).
        set(PsField::IFatigueSoundTime, self.ps.fatigue_sound_time);
        for i in 0..3 {
            set(PsField::ORIGIN[i], self.ps.origin[i].to_bits() as i32);
            set(PsField::VELOCITY[i], self.ps.velocity[i].to_bits() as i32);
        }
        // Every mode's: `PM_UpdateViewAngles` below `pm_type` 5, else the
        // spawn's `SetClientViewAngle` (protocol-1.1.md, "View angles").
        for i in 0..3 {
            set(PsField::VIEWANGLES[i], self.view_angles[i].to_bits() as i32);
            set(PsField::DELTA_ANGLES[i], self.delta_angles[i]);
        }
        // The event ring both this and the entity carry.
        self.ring.write_player(p, &mut w);
        // The ammo arrays are no netfields: they travel in the array blocks
        // (protocol-1.1.md, "How `ammo[]` and `ammoclip[]` are indexed").
        w.arrays.ammo.copy_from_slice(&self.ps.ammo[..64]);
        w.arrays.ammoclip.copy_from_slice(&self.ps.ammoclip[..64]);
        // `stats[0]`, `stats[2]` and the dead yaw in `stats[1]`
        // (docs/protocol-1.1.md, "Block 1").
        w.set_health(self.health);
        w.set_max_health(self.max_health);
        w.arrays.stats[1] = self.dead_yaw;
        let (mate, health) = self
            .identify
            .map_or((NO_TEAMMATE, 0), |(n, h)| (n.into(), h));
        w.arrays.stats[3] = mate;
        w.arrays.stats[4] = health;
        w.arrays.stats[5] = i32::from(self.spawn_count);
        match &self.residue {
            Some(r) => r.under(w, p),
            None => w,
        }
    }
}

impl Residue {
    /// The copy with `own`'s [`SPECTATOR_OWNED`] fields over it, its `pm_type` and `speed`
    /// once a cmd has flown, its `pm_flags` less the follow and ADS bits (0x46bb1), its
    /// `eFlags` less the mount bits (0x46b8c) and with the teleport bit the sim flips.
    fn under(&self, own: msg::PlayerState, p: &Cod1Wire) -> msg::PlayerState {
        let mut w = self.wire.clone();
        let pm_flags = w.get(p, PsField::PmFlags);
        w.set(
            p,
            PsField::PmFlags,
            pm_flags & !(crate::follow::PMF_FOLLOW | pmove::weapon::PMF_ADS),
        );
        let flown: &[PsField] = if self.moved {
            &[PsField::PmType, PsField::Speed]
        } else {
            &[]
        };
        // UO has no `gunfx` (coduo-diff.md 7), so it is skipped there.
        for &f in SPECTATOR_OWNED.iter().chain(flown) {
            w.set(p, f, own.get(p, f));
        }
        w.arrays.stats[3..=4].copy_from_slice(&own.arrays.stats[3..=4]);
        let eflags = (w.get(p, PsField::EFlags) & !(EF_MOUNTED_STAND | EF_TELEPORT_BIT))
            | (own.get(p, PsField::EFlags) & EF_TELEPORT_BIT);
        w.set(p, PsField::EFlags, eflags);
        w
    }
}

/// `PmoveSingle`'s `eFlags` 0x400 (0x33fa0..0x33fdf): the attack bit without the talk bit,
/// `weaponstate` ready or firing, and a loaded clip (`PM_WeaponAmmoAvailable`, 0x3abe8).
/// The caller adds the `pm_type` and `PMF_RESPAWNED` gates.
pub fn attack_flag(ps: &pmove::PlayerState, buttons: u8, weapons: &[Option<WeaponDef>]) -> bool {
    use vcod_common::pmove::weapon::{WEAPON_FIRING, WEAPON_READY};
    buttons & msg::BUTTON_ATTACK != 0
        && buttons & msg::BUTTON_TALK == 0
        && matches!(ps.weaponstate, WEAPON_READY | WEAPON_FIRING)
        && weapons
            .get(ps.weapon as usize)
            .and_then(Option::as_ref)
            .and_then(|d| ps.ammoclip.get(d.clip_index))
            .is_some_and(|&c| c != 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::core::LibcRand;

    /// A fixed `rand()` stream.
    fn draws() -> LibcRand {
        LibcRand::xorshift(1)
    }
    use crate::game::turret::TurretStance;
    use vcod_common::net::msg::NULL_USERCMD;
    use vcod_common::net::protocol::{ENTITYNUM_NONE, PROTOCOL_V1};

    /// UO's playerstate has no `gunfx`.
    #[test]
    fn a_stopped_follow_rebuilds_on_every_protocol() {
        for p in Cod1Wire::ALL {
            let mut own = msg::PlayerState::null(p);
            let at = |name| msg::PlayerState::field_index(p, name).unwrap();
            own.fields[at("clientNum")] = 3;
            let r = Residue {
                wire: msg::PlayerState::null(p),
                moved: true,
            };
            let w = r.under(own, p);
            assert_eq!(
                w.fields[at("clientNum")],
                3,
                "protocol {}",
                p.transport.version
            );
        }
    }

    /// 180 as given, where the cmd's view reads -180 (combat doc 15.3.1).
    #[test]
    fn the_spawn_think_aims_along_the_spawns_yaw() {
        let mut sim = ClientSim::spectator([0.0, 0.0, 8.0], 0.0, NULL_USERCMD.angles);
        sim.become_player([0.0, 0.0, 8.0], 180.0, NULL_USERCMD.angles);
        assert_eq!(sim.view_angles()[1], -180.0);
        sim.spawn_think_on(&NULL_USERCMD, 1000, None);
        assert_eq!(sim.aim, [0.0, 180.0]);
    }

    /// `jumpTime` and `fJumpPeak`, off which the predictor reads the 500 ms
    /// cooldown (cod11-mantle.md, "Jumps").
    #[test]
    fn a_jump_puts_its_clock_and_origin_on_the_wire() {
        let p = &PROTOCOL_V1;
        let world = vcod_common::collision::test_world(&[]);
        let mut sim = standing_sim();
        let mut t = 1000;
        for _ in 0..20 {
            t += 50;
            let idle = UserCmd {
                server_time: t,
                ..NULL_USERCMD
            };
            sim.step(&idle, 0.05, Some(MoveWorld::bare(&world)), &[]);
        }
        assert!(sim.ps.on_ground);
        let takeoff_z = sim.ps.origin.z;
        let jump = UserCmd {
            server_time: t + 16,
            up: 127,
            ..NULL_USERCMD
        };
        sim.step(&jump, 0.016, Some(MoveWorld::bare(&world)), &[]);
        let w = sim.to_wire(p, 0, t + 16);
        assert_eq!(w.field_i32(p, "jumpTime"), t + 16);
        assert_eq!(w.field_f32(p, "fJumpPeak"), takeoff_z + pmove::JUMP_HEIGHT);
        let back = vcod_common::pmove::predict::from_wire(p, &w, Some(&jump));
        assert_eq!(back.ps.since_jump_ms, 0.0);
        assert_eq!(back.ps.jump_origin_z, takeoff_z + pmove::JUMP_HEIGHT);
        assert!(back.ps.jump_latched);
    }

    /// The key down for 1.5 s, past the swing's end (combat doc 1.10).
    #[test]
    fn the_melee_latch_is_on_the_wire_until_the_key_is_up() {
        let weapons = [
            None,
            Some(WeaponDef {
                melee_damage: 50,
                melee_delay: 0.1,
                melee_time: 0.66,
                ..WeaponDef::default()
            }),
        ];
        let world = vcod_common::collision::test_world(&[]);
        for p in Cod1Wire::ALL {
            let mut sim = standing_sim();
            sim.ps.rules = pmove::MoveRules::for_protocol(p);
            sim.ps.weapon = 1;
            sim.ps.weapons_held = 1 << 1;
            for t in (50..2500).step_by(50) {
                let held = (500..2000).contains(&t);
                let cmd = UserCmd {
                    server_time: t,
                    buttons: if held { msg::BUTTON_MELEE } else { 0 },
                    weapon: 1,
                    ..NULL_USERCMD
                };
                sim.step(&cmd, 0.05, Some(MoveWorld::bare(&world)), &weapons);
                let w = sim.to_wire(p, 0, t);
                let at = format!("protocol {} at {t}", p.transport.version);
                assert_eq!(w.field_i32(p, "pm_flags") & 0x1000 != 0, held, "{at}");
                let back = vcod_common::pmove::predict::from_wire(p, &w, None);
                assert_eq!(back.ps.melee_latched, held, "{at}");
            }
        }
    }

    /// A change of guns sets the flag and the next cmd clears it, so it stops nobody (combat doc 10.1).
    #[test]
    fn a_prone_player_with_forward_held_lies_still_while_his_gun_works() {
        use vcod_common::pmove::weapon::*;
        let gun = WeaponDef {
            clip_size: 30,
            fire_time: 0.3,
            drop_time: 0.3,
            raise_time: 0.3,
            melee_damage: 50,
            melee_delay: 0.1,
            melee_time: 0.66,
            ..WeaponDef::default()
        };
        let frag = WeaponDef {
            weapon_type: "grenade".into(),
            fuse_time: 4.0,
            hold_fire_time: 0.6,
            ..gun.clone()
        };
        let at_once = WeaponDef {
            melee_delay: 0.0,
            ..gun.clone()
        };
        let weapons = [
            None,
            Some(gun.clone()),
            Some(frag),
            Some(gun),
            Some(at_once),
        ];
        let world = vcod_common::collision::test_world(&[]);
        let swing = [WEAPON_MELEE_WINDUP, WEAPON_MELEE_RELAX];
        for (what, weapon, buttons, then, held) in [
            ("fires", 1, msg::BUTTON_ATTACK, 1, &[WEAPON_FIRING][..]),
            ("throws", 2, msg::BUTTON_ATTACK, 2, &[WEAPON_FIRING]),
            ("swings", 1, msg::BUTTON_MELEE, 1, &swing),
            ("swings at once", 4, msg::BUTTON_MELEE, 4, &swing[1..]),
            ("changes guns", 1, 0, 3, &[]),
        ] {
            for p in Cod1Wire::ALL {
                let mut sim = standing_sim();
                sim.ps.rules = pmove::MoveRules::for_protocol(p);
                sim.ps.weapon = weapon;
                sim.ps.weapons_held = 0b11110;
                sim.ps.ammoclip.fill(30);
                let (mut seen, mut flagged) = (0, 0);
                for i in 0..100 {
                    let t = 50 * (i + 1);
                    let act = (40..60).contains(&i);
                    let cmd = UserCmd {
                        server_time: t,
                        buttons: if act { buttons } else { 0 },
                        wbuttons: msg::WBUTTON_PRONE,
                        up: -127,
                        forward: if i < 20 { 0 } else { 127 },
                        weapon: if i < 40 { weapon } else { then },
                        ..NULL_USERCMD
                    };
                    let (from, state) = (sim.ps.origin, sim.ps.weaponstate);
                    sim.step(&cmd, 0.05, Some(MoveWorld::bare(&world)), &weapons);
                    let at = format!("{what}, protocol {}, cmd {i}", p.transport.version);
                    let speed = (sim.ps.origin - from).length() / 0.05;
                    if held.contains(&state) {
                        // Friction takes the rest of his crawl in the first cmd.
                        assert!(speed < 2.0, "{at}, state {state}: {speed}");
                        seen += 1;
                    } else if i > 25 {
                        assert!(speed > 20.0, "{at}, state {state}: {speed}");
                    }
                    let w = sim.to_wire(p, 0, t);
                    let flag = w.field_i32(p, "pm_flags") & 0x400 != 0;
                    let back = vcod_common::pmove::predict::from_wire(p, &w, None);
                    assert_eq!(
                        (flag, back.ps.prone_still),
                        (sim.ps.prone_still, flag),
                        "{at}"
                    );
                    flagged += usize::from(flag);
                }
                let want = if held.is_empty() {
                    flagged == 2
                } else {
                    seen > 5
                };
                assert!(want, "{what}: held {seen} cmds, {flagged} with the flag");
            }
        }
    }

    /// Map-cycle doc 6.2: a spectator's `eFlags`, health 0, and no entity for
    /// anyone else.
    #[test]
    fn an_intermission_client_is_frozen_unlinked_and_at_pm_type_five() {
        let p = &PROTOCOL_V1;
        let world = vcod_common::collision::test_world(&[]);
        let mut sim = ClientSim::spectator([0.0, 0.0, 8.0], 0.0, NULL_USERCMD.angles);
        // The connect's own `spawnSpectator` is the first `EF_TELEPORT_BIT`
        // flip.
        sim.become_spectator([0.0, 0.0, 8.0], 0.0, NULL_USERCMD.angles, 0);
        sim.become_player([0.0, 0.0, 8.0], 0.0, NULL_USERCMD.angles);
        sim.health = 100;
        sim.max_health = 100;
        assert!(sim.linked(), "a live player is linked");

        sim.become_intermission([384.0, -624.0, 184.0], 90.0, NULL_USERCMD.angles, 60050);
        let at = sim.ps.origin;
        let forward = UserCmd {
            forward: 127,
            angles: [1000, 2000, 0],
            ..NULL_USERCMD
        };
        for _ in 0..20 {
            assert!(
                sim.step(&forward, 0.05, Some(MoveWorld::bare(&world)), &[])
                    .is_empty(),
                "the intermission camera raised an event"
            );
        }
        assert_eq!(sim.ps.origin, at, "the intermission camera moved");
        assert!(!sim.linked(), "the intermission camera is linked");

        let w = sim.to_wire(p, 0, 60150);
        assert_eq!(w.field_i32(p, "pm_type"), PM_INTERMISSION);
        // Where the spawn put it, 100 ms behind its frame, whatever the cmds
        // since: the retail intermission run reads 59950 at 60050 to 60150.
        assert_eq!(w.field_i32(p, "commandTime"), 59950);
        // The spawn's view, whatever the cmds turned: `PM_UpdateViewAngles`
        // returns at `pm_type` 5.
        let view: Vec<f32> = (0..3)
            .map(|i| f32::from_bits(w.field_i32(p, &format!("viewangles[{i}]")) as u32))
            .collect();
        assert_eq!(view, [0.0, 90.0, 0.0]);
        assert_eq!(w.field_i32(p, "eFlags"), 24);
        assert_eq!(w.health(), 0, "the spawn's memset is never written back");
        assert_eq!(w.max_health(), 100, "the spawn writes `sess.maxHealth`");
        assert_eq!(w.field_i32(p, "eventSequence"), 0);
    }

    /// The cmds after the exit run under `pm_type` 1, and the rise starts on
    /// the next frame's first cmd, past `G_RunClient` (coduo-vehicles.md 11.2).
    #[test]
    fn the_cmds_left_in_an_exits_frame_move_nothing() {
        let world = vcod_common::collision::test_world(&[]);
        let mut sim = standing_sim();
        let seat = Seat {
            vehicle: 70,
            pos: 1,
            kind: 1,
            motion: 1,
            angles: [0.0; 3],
            hull_view: true,
            overheated: false,
            link_offset: [0.0; 3],
        };
        sim.enter_seat(seat, [0.0, 0.0, 64.0], [0.0; 3]);
        sim.leave_seat(Some([0.0, 0.0, 100.0]), Some([0.0, 0.0, 200.0]));
        let spot = sim.ps.origin;
        let mut t = 1000;
        let mut cmd = |sim: &mut ClientSim, ms: i32| {
            t += ms;
            let c = UserCmd {
                server_time: t,
                ..NULL_USERCMD
            };
            sim.step(&c, ms as f32 / 1000.0, Some(MoveWorld::bare(&world)), &[]);
        };
        for _ in 0..3 {
            cmd(&mut sim, 8);
        }
        assert_eq!(sim.wire_pm_type(), PM_NORMAL_LINKED);
        assert_eq!(sim.ps.origin, spot);
        assert_eq!(sim.ps.velocity.z, 200.0);
        sim.run_client();
        assert_eq!(sim.wire_pm_type(), 0);
        cmd(&mut sim, 16);
        assert!(sim.ps.origin.z > spot.z, "{:?}", sim.ps.origin);
        assert_eq!(sim.ps.velocity.z, 187.0);
    }

    /// Retail's 0x40010 on the rungs (cod11-combat.md 9.7).
    #[test]
    fn a_climber_is_sent_pmf_ladder() {
        let p = &PROTOCOL_V1;
        let mut sim = standing_sim();
        sim.ps.on_ladder = true;
        let pm_flags = sim.to_wire(p, 0, 0).field_i32(p, "pm_flags");
        assert_eq!(pm_flags, PMF_OWN_VIEW | PMF_LADDER);
    }

    /// `pm_flags` 0x800: every spawn sets it, and the spawn's own null cmd
    /// clears it wherever `PmoveSingle` runs with `pm_type` 5 or below.
    #[test]
    fn only_a_dead_spawn_and_the_intermission_camera_keep_pmf_respawned() {
        let p = &PROTOCOL_V1;
        let world = vcod_common::collision::test_world(&[]);
        let pm_flags = |sim: &ClientSim| sim.to_wire(p, 0, 0).field_i32(p, "pm_flags");
        let mut sim = ClientSim::spectator([0.0, 0.0, 8.0], 0.0, NULL_USERCMD.angles);
        sim.become_spectator([0.0, 0.0, 8.0], 0.0, NULL_USERCMD.angles, 0);
        assert_eq!(pm_flags(&sim) & PMF_RESPAWNED, 0);
        sim.become_player([0.0, 0.0, 8.0], 0.0, NULL_USERCMD.angles);
        assert_eq!(pm_flags(&sim), PMF_OWN_VIEW);

        let copied = crate::follow::Copied {
            eye: [0.0, 0.0, 68.0],
            angles: [0.0, 90.0, 0.0],
            origin: [0.0, 0.0, 8.0],
            velocity: [0.0; 3],
            teleport_bit: false,
            frame: None,
        };
        sim.spawn_from_copy(
            &copied,
            false,
            NULL_USERCMD.angles,
            Some(MoveWorld::bare(&world)),
        );
        // The think's 100 ms of dead pmove: 60 less 18.
        assert_eq!(sim.ps.view_height(), 42.0);
        assert_eq!(pm_flags(&sim), PMF_OWN_VIEW | PMF_RESPAWNED);
        let idle = UserCmd {
            server_time: 50,
            ..NULL_USERCMD
        };
        sim.step(&idle, 0.05, Some(MoveWorld::bare(&world)), &[]);
        assert_eq!(pm_flags(&sim), PMF_OWN_VIEW | PMF_RESPAWNED);
        sim.become_player([0.0, 0.0, 8.0], 0.0, NULL_USERCMD.angles);
        assert_eq!(pm_flags(&sim), PMF_OWN_VIEW);

        sim.become_intermission([384.0, -624.0, 184.0], 90.0, NULL_USERCMD.angles, 0);
        assert_eq!(pm_flags(&sim), PMF_RESPAWNED);
    }

    /// A hand-built state's velocity, and the horizontal speed the
    /// movetype selects by (`footsteps_xyspeed`), which only a pmove writes.
    fn moving(sim: &mut ClientSim, velocity: Vec3) {
        sim.ps.velocity = velocity;
        sim.ps.footsteps_xyspeed = velocity.truncate().length();
    }

    fn rifle_anims() -> Option<vcod_common::animtree::PlayerAnims> {
        let fs = vcod_common::testing::game_fs()?;
        Some(vcod_common::animtree::PlayerAnims::load(&fs).expect("the player anims"))
    }

    /// A player spawned at yaw 0, 8 up.
    fn standing_sim() -> ClientSim {
        let mut sim = ClientSim::spectator([0.0, 0.0, 8.0], 0.0, NULL_USERCMD.angles);
        sim.become_player([0.0, 0.0, 8.0], 0.0, NULL_USERCMD.angles);
        sim
    }

    fn cmd(forward: i8, pitch_short: i32, yaw_short: i32) -> UserCmd {
        UserCmd {
            forward,
            angles: [pitch_short, yaw_short, 0],
            ..Default::default()
        }
    }

    /// For the clauses the retail capture cannot reach: one rifle, no
    /// diagonals, no crouched strafe. `animtree.rs` pins the index order.
    #[test]
    fn the_conditions_pick_the_clause_the_script_names() {
        let Some(anims) = rifle_anims() else {
            return;
        };
        use pmove::Stance::{Crouch, Prone, Stand};
        // label, weapon, class, stance, backpedalling, forward, right, anim
        type Case = (
            &'static str,
            &'static str,
            &'static str,
            pmove::Stance,
            bool,
            i8,
            i8,
            &'static str,
        );
        let cases: &[Case] = &[
            (
                "a pistol runs its own loop",
                "colt_mp",
                "pistol",
                Stand,
                false,
                127,
                0,
                "pb_sprint",
            ),
            (
                "a diagonal is a forward run, not a strafe",
                "m1carbine_mp",
                "rifle",
                Stand,
                false,
                127,
                127,
                "pb_combatrun_forward_loop",
            ),
            (
                "a crouched strafe has its own clause",
                "m1carbine_mp",
                "rifle",
                Crouch,
                false,
                0,
                -127,
                "pb_crouch_run_left",
            ),
            (
                "and the weapon still picks inside it",
                "colt_mp",
                "pistol",
                Stand,
                false,
                0,
                -127,
                "pb_combatrun_left_loop_pistol",
            ),
            (
                "a crouched backpedal is its own movetype",
                "m1carbine_mp",
                "rifle",
                Crouch,
                true,
                -127,
                0,
                "pb_crouch_run_back",
            ),
            (
                "so is a backwards crawl",
                "m1carbine_mp",
                "rifle",
                Prone,
                true,
                -127,
                0,
                "pb_prone_crawl_back",
            ),
        ];
        for (label, weapon, class, stance, back, forward, right, want) in cases {
            let mut sim = standing_sim();
            sim.ps.settle_stance(*stance);
            sim.ps.on_ground = true;
            sim.ps.backwards_run = *back;
            moving(&mut sim, Vec3::new(120.0, 0.0, 0.0));
            let cmd = UserCmd {
                forward: *forward,
                right: *right,
                ..NULL_USERCMD
            };
            let inputs = AnimInputs {
                anims: &anims,
                weapon,
                weapon_class: class,
                selects_by: None,
            };
            sim.update_anims(&inputs, &cmd, (1000, 1000), &[], &mut draws());
            assert_eq!(anims.name(sim.anim.legs()), Some(*want), "{label}");
        }
    }

    /// `BG_AnimScriptEvent` draws for a one-line clause too (map-cycle doc
    /// 4.8.1).
    #[test]
    fn every_anim_event_draws_one_rand_and_the_idle_none() {
        let Some(anims) = rifle_anims() else {
            return;
        };
        let inputs = AnimInputs {
            anims: &anims,
            weapon: "m1carbine_mp",
            weapon_class: "rifle",
            selects_by: None,
        };
        let mut sim = standing_sim();
        sim.ps.on_ground = true;
        let fresh = LibcRand::glibc(1);
        let mut rng = fresh.fork();
        sim.update_anims(&inputs, &NULL_USERCMD, (1000, 1000), &[], &mut rng);
        assert!(rng == fresh, "the idle drew");
        let fire = (
            pmove::PmEvent {
                event: vcod_common::pmove::weapon::EV_FIRE_WEAPON,
                parm: 0,
            },
            1050,
            vcod_common::animscript::Movetype::Idle,
        );
        sim.update_anims(&inputs, &NULL_USERCMD, (1050, 1050), &[fire], &mut rng);
        let mut want = fresh.fork();
        want.rand();
        assert!(rng == want, "the fire's one line drew nothing");
    }

    /// Retail selects nothing off the ground (0x323a2), though the jump event's
    /// hold runs out.
    #[test]
    fn a_jump_owns_the_legs_until_the_landing() {
        let Some(anims) = rifle_anims() else {
            return;
        };
        let inputs = AnimInputs {
            anims: &anims,
            weapon: "m1carbine_mp",
            weapon_class: "rifle",
            selects_by: None,
        };
        let mut sim = standing_sim();
        sim.ps.on_ground = true;
        sim.update_anims(&inputs, &NULL_USERCMD, (1000, 1000), &[], &mut draws());
        assert_eq!(anims.name(sim.anim.legs()), Some("pb_stand_alert"));

        // The impulse pmove reports, not merely leaving the ground.
        sim.ps.on_ground = false;
        sim.jumped = Some((
            pmove::Takeoff {
                forced: true,
                back: false,
                before_timers: false,
            },
            1050,
            vcod_common::animscript::Movetype::Idle,
        ));
        sim.update_anims(&inputs, &NULL_USERCMD, (1050, 1050), &[], &mut draws());
        assert_eq!(anims.name(sim.anim.legs()), Some("pb_standjump_takeoff"));
        // Well past the takeoff clause's `duration 5`.
        for t in [1100, 1150, 1200, 1250] {
            sim.update_anims(&inputs, &NULL_USERCMD, (t, t), &[], &mut draws());
            assert_eq!(
                anims.name(sim.anim.legs()),
                Some("pb_standjump_takeoff"),
                "the flight kept selecting at {t}"
            );
        }
        // The landing pmove reports, fast enough for the land anim.
        sim.ps.on_ground = true;
        sim.land_anim = Some(1300);
        sim.update_anims(&inputs, &NULL_USERCMD, (1300, 1300), &[], &mut draws());
        assert_eq!(anims.name(sim.anim.legs()), Some("pb_standjump_land"));
    }

    /// Below `LAND_ANIM_SPEED`: the one-unit drop a turret release ends in.
    #[test]
    fn a_slow_landing_plays_no_land_anim() {
        let Some(anims) = rifle_anims() else {
            return;
        };
        let inputs = AnimInputs {
            anims: &anims,
            weapon: "m1carbine_mp",
            weapon_class: "rifle",
            selects_by: None,
        };
        let mut sim = standing_sim();
        sim.ps.on_ground = true;
        sim.update_anims(&inputs, &NULL_USERCMD, (1000, 1000), &[], &mut draws());
        let before = sim.anim.legs();
        sim.ps.on_ground = false;
        sim.update_anims(&inputs, &NULL_USERCMD, (1050, 1050), &[], &mut draws());
        sim.ps.on_ground = true;
        sim.update_anims(&inputs, &NULL_USERCMD, (1100, 1100), &[], &mut draws());
        assert_eq!(sim.anim.legs(), before, "no land anim, no toggle flip");
    }

    /// `legsTimer` still runs.
    #[test]
    fn a_landing_inside_the_last_land_anim_plays_none() {
        let Some(anims) = rifle_anims() else {
            return;
        };
        let inputs = AnimInputs {
            anims: &anims,
            weapon: "m1carbine_mp",
            weapon_class: "rifle",
            selects_by: None,
        };
        let mut sim = standing_sim();
        sim.ps.on_ground = true;
        sim.update_anims(&inputs, &NULL_USERCMD, (1000, 1000), &[], &mut draws());
        sim.ps.on_ground = false;
        sim.update_anims(&inputs, &NULL_USERCMD, (1050, 1050), &[], &mut draws());
        sim.ps.on_ground = true;
        sim.land_anim = Some(1100);
        sim.update_anims(&inputs, &NULL_USERCMD, (1100, 1100), &[], &mut draws());
        assert_eq!(anims.name(sim.anim.legs()), Some("pb_standjump_land"));
        let first = sim.anim.legs();
        // Airborne and down again inside the clause's `duration 100`.
        sim.ps.on_ground = false;
        sim.update_anims(&inputs, &NULL_USERCMD, (1120, 1120), &[], &mut draws());
        sim.ps.on_ground = true;
        sim.land_anim = Some(1150);
        sim.update_anims(&inputs, &NULL_USERCMD, (1150, 1150), &[], &mut draws());
        assert_eq!(
            sim.anim.legs(),
            first,
            "the held land anim is not restarted"
        );
    }

    /// Leaving the ground is not jumping: retail reads the run loop while
    /// airborne.
    #[test]
    fn running_off_a_ledge_keeps_the_run_loop() {
        let Some(anims) = rifle_anims() else {
            return;
        };
        let inputs = AnimInputs {
            anims: &anims,
            weapon: "m1carbine_mp",
            weapon_class: "rifle",
            selects_by: None,
        };
        let running = UserCmd {
            forward: 127,
            ..NULL_USERCMD
        };
        let mut sim = standing_sim();
        sim.ps.on_ground = true;
        moving(&mut sim, Vec3::new(190.0, 0.0, 0.0));
        sim.update_anims(&inputs, &running, (1000, 1000), &[], &mut draws());
        assert_eq!(
            anims.name(sim.anim.legs()),
            Some("pb_combatrun_forward_loop")
        );

        // Off the edge: airborne, no impulse.
        sim.ps.on_ground = false;
        for t in [1050, 1100, 1150, 1200] {
            sim.ps.velocity.z -= 40.0;
            sim.update_anims(&inputs, &running, (t, t), &[], &mut draws());
            assert_eq!(
                anims.name(sim.anim.legs()),
                Some("pb_combatrun_forward_loop"),
                "the fall changed the anim at {t}"
            );
        }
    }

    /// The ladder flag passes the airborne early return. Mounting is not a
    /// jump.
    #[test]
    fn a_ladder_climbs_rather_than_freezing() {
        let Some(anims) = rifle_anims() else {
            return;
        };
        let inputs = AnimInputs {
            anims: &anims,
            weapon: "m1carbine_mp",
            weapon_class: "rifle",
            selects_by: None,
        };
        let mut sim = standing_sim();
        sim.ps.on_ground = true;
        sim.update_anims(&inputs, &NULL_USERCMD, (1000, 1000), &[], &mut draws());

        // Mounted: off the ground without an impulse, climbing.
        sim.ps.on_ground = false;
        sim.ps.on_ladder = true;
        moving(&mut sim, Vec3::new(0.0, 0.0, 60.0));
        sim.update_anims(&inputs, &NULL_USERCMD, (1050, 1050), &[], &mut draws());
        assert_eq!(anims.name(sim.anim.legs()), Some("pb_climbup"));

        sim.ps.velocity.z = -60.0;
        sim.update_anims(&inputs, &NULL_USERCMD, (1100, 1100), &[], &mut draws());
        assert_eq!(anims.name(sim.anim.legs()), Some("pb_climbdown"));
    }

    /// `PM_Footsteps` idles off `viewHeightLerpTarget` (0x324c8) and moves off
    /// the effective stance (0x32340).
    #[test]
    fn a_11_lie_down_idles_crouched_through_the_first_leg() {
        let Some(anims) = rifle_anims() else {
            return;
        };
        let inputs = AnimInputs {
            anims: &anims,
            weapon: "m1carbine_mp",
            weapon_class: "rifle",
            selects_by: None,
        };
        let mut sim = standing_sim();
        sim.ps.settle_stance(pmove::Stance::Stand);
        sim.ps.stance = pmove::Stance::Prone;
        sim.ps.view_lerp_target = pmove::VIEW_CROUCH;
        sim.ps.view_lerp_down = true;
        sim.ps.on_ground = true;
        sim.update_anims(&inputs, &NULL_USERCMD, (1000, 1000), &[], &mut draws());
        assert_eq!(sim.movetype, vcod_common::animscript::Movetype::IdleCr);
        moving(&mut sim, Vec3::new(60.0, 0.0, 0.0));
        let fwd = UserCmd {
            forward: 127,
            ..NULL_USERCMD
        };
        sim.update_anims(&inputs, &fwd, (1050, 1050), &[], &mut draws());
        assert_eq!(sim.movetype, vcod_common::animscript::Movetype::WalkProne);
        moving(&mut sim, Vec3::ZERO);
        sim.ps.view_lerp_target = pmove::VIEW_PRONE;
        sim.update_anims(&inputs, &NULL_USERCMD, (1100, 1100), &[], &mut draws());
        assert_eq!(sim.movetype, vcod_common::animscript::Movetype::IdleProne);
    }

    /// `jumpbk`'s first clause is gated on the crouched and prone movetypes.
    #[test]
    fn a_backwards_crouched_jump_raises_jumpbk() {
        let Some(anims) = rifle_anims() else {
            return;
        };
        let inputs = AnimInputs {
            anims: &anims,
            weapon: "m1carbine_mp",
            weapon_class: "rifle",
            selects_by: None,
        };
        let back = UserCmd {
            forward: -127,
            ..NULL_USERCMD
        };
        let mut sim = standing_sim();
        sim.ps.settle_stance(pmove::Stance::Crouch);
        sim.ps.backwards_run = true;
        sim.ps.on_ground = true;
        moving(&mut sim, Vec3::new(120.0, 0.0, 0.0));
        sim.update_anims(&inputs, &back, (1000, 1000), &[], &mut draws());
        assert_eq!(anims.name(sim.anim.legs()), Some("pb_crouch_run_back"));

        sim.ps.on_ground = false;
        sim.jumped = Some((
            pmove::Takeoff {
                forced: true,
                back: true,
                before_timers: false,
            },
            1050,
            vcod_common::animscript::Movetype::RunCrBk,
        ));
        sim.update_anims(&inputs, &back, (1050, 1050), &[], &mut draws());
        assert_eq!(
            anims.name(sim.anim.legs()),
            Some("pb_chicken_dance_crouch"),
            "`jump` would have given the standing takeoff"
        );
    }

    /// 0x32504: a player who coasts out of a strafe keeps strafing.
    #[test]
    fn a_cmd_asking_for_nothing_leaves_the_strafe_condition_alone() {
        let Some(anims) = rifle_anims() else {
            return;
        };
        let inputs = AnimInputs {
            anims: &anims,
            weapon: "m1carbine_mp",
            weapon_class: "rifle",
            selects_by: None,
        };
        let mut sim = standing_sim();
        sim.ps.on_ground = true;
        moving(&mut sim, Vec3::new(120.0, 0.0, 0.0));
        let strafe = UserCmd {
            right: 127,
            ..NULL_USERCMD
        };
        sim.update_anims(&inputs, &strafe, (1000, 1000), &[], &mut draws());
        assert_eq!(anims.name(sim.anim.legs()), Some("pb_combatrun_right_loop"));
        // Still sliding, no longer asking: retail does not touch the condition.
        sim.update_anims(&inputs, &NULL_USERCMD, (1050, 1050), &[], &mut draws());
        assert_eq!(anims.name(sim.anim.legs()), Some("pb_combatrun_right_loop"));
        // A forward cmd clears it, even though nothing about the velocity
        // changed.
        let forward = UserCmd {
            forward: 127,
            ..NULL_USERCMD
        };
        sim.update_anims(&inputs, &forward, (1100, 1100), &[], &mut draws());
        assert_eq!(
            anims.name(sim.anim.legs()),
            Some("pb_combatrun_forward_loop")
        );
    }

    /// Past 85 degrees (`PM_UpdateViewAngles` 0x331c8); the body's yaw goes out
    /// in `proneDirection`.
    #[test]
    fn a_prone_view_past_the_cap_pushes_delta_angles() {
        let p = &PROTOCOL_V1;
        let w = vcod_common::collision::test_world(&[]);
        let mut sim = standing_sim();
        let prone = |t: i32, yaw_deg: f32| UserCmd {
            server_time: t,
            wbuttons: msg::WBUTTON_PRONE,
            up: -127,
            angles: [0, (yaw_deg * ANGLE2SHORT) as i32 & 0xffff, 0],
            ..NULL_USERCMD
        };

        let mut t = 1000;
        for _ in 0..20 {
            t += 50;
            sim.step(&prone(t, 0.0), 0.05, Some(MoveWorld::bare(&w)), &[]);
        }
        assert_eq!(sim.ps.stance, pmove::Stance::Prone);
        let before = sim.delta_angles[1];
        assert_eq!(
            sim.to_wire(p, 0, 0).field_i32(p, "proneDirection"),
            sim.ps.prone_direction.to_bits() as i32
        );

        // Well past the cone: the body cannot swing the whole way in one
        // frame, so the rest comes off the view.
        sim.step(&prone(t + 50, 150.0), 0.05, Some(MoveWorld::bare(&w)), &[]);
        assert_ne!(
            sim.delta_angles[1], before,
            "a view past the cap must be pushed back"
        );
    }

    /// Cleared when it settles, so only a trace through the transition shows it
    /// (protocol-1.1.md, "The view-height lerp").
    #[test]
    fn the_view_height_lerp_carries_the_time_it_started() {
        let p = &PROTOCOL_V1;
        let w = vcod_common::collision::test_world(&[]);
        let mut sim = standing_sim();
        let lerp_time = |sim: &ClientSim| sim.to_wire(p, 0, 0).field_i32(p, "viewHeightLerpTime");
        let crouch = |t: i32| UserCmd {
            server_time: t,
            wbuttons: msg::WBUTTON_CROUCH,
            up: -127,
            ..NULL_USERCMD
        };

        let mut t = 1000;
        // Settle on the floor first, so the only thing moving is the eye.
        for _ in 0..20 {
            t += 50;
            sim.step(&NULL_USERCMD, 0.05, Some(MoveWorld::bare(&w)), &[]);
        }
        assert_eq!(lerp_time(&sim), 0, "a settled eye carries no stamp");

        t += 50;
        sim.step(&crouch(t), 0.05, Some(MoveWorld::bare(&w)), &[]);
        assert_eq!(lerp_time(&sim), t, "the stamp is the cmd that started it");
        let started = t;
        t += 50;
        sim.step(&crouch(t), 0.05, Some(MoveWorld::bare(&w)), &[]);
        assert_eq!(
            lerp_time(&sim),
            started,
            "and it does not move while lerping"
        );

        for _ in 0..20 {
            t += 50;
            sim.step(&crouch(t), 0.05, Some(MoveWorld::bare(&w)), &[]);
        }
        assert!(sim.ps.view_height_settled());
        assert_eq!(lerp_time(&sim), 0, "the stamp clears when the eye settles");
    }

    #[test]
    fn wire_carries_the_pinned_constants_and_dynamic_fields() {
        let p = &PROTOCOL_V1;
        let mut sim = ClientSim::spectator([10.0, 20.0, 30.0], 90.0, NULL_USERCMD.angles);
        sim.become_spectator([10.0, 20.0, 30.0], 90.0, NULL_USERCMD.angles, 0);
        let w = sim.to_wire(p, 3, 114_800);
        assert_eq!(w.field_i32(p, "pm_type"), 4);
        assert_eq!(w.field_i32(p, "speed"), 400);
        assert_eq!(w.field_i32(p, "clientNum"), 3);
        assert_eq!(w.field_i32(p, "commandTime"), 114_800);
        assert_eq!(w.field_i32(p, "eFlags"), 24);
        assert_eq!(w.field_f32(p, "origin[0]"), 10.0);
        assert_eq!(w.field_f32(p, "origin[2]"), 30.0);
        // View heights are -8-bit int fields on the wire, not float bits.
        assert_eq!(w.field_i32(p, "standViewHeight"), 60);
        assert_eq!(w.field_i32(p, "crouchViewHeight"), 40);
        assert_eq!(w.field_i32(p, "proneViewHeight"), 11);
        assert_eq!(w.field_i32(p, "deadViewHeight"), 8);
        assert_eq!(w.field_f32(p, "walkSpeedScale"), 0.4);
        assert_eq!(w.field_i32(p, "mins[0]"), (-15f32).to_bits() as i32);
        assert_eq!(w.field_f32(p, "maxs[2]"), 70.0);
        assert_eq!(w.field_i32(p, "gravity"), 0);
        // Only a step ticks a spectator's footstep phase.
        assert_eq!(w.field_i32(p, "bobCycle"), 0);
    }

    /// Cmd angles are positive down, the sim's positive up. A spawn yaw of 0
    /// keeps `delta_angles` zero.
    #[test]
    fn step_applies_the_camera_pitch_convention() {
        let mut sim = ClientSim::spectator([0.0; 3], 0.0, NULL_USERCMD.angles);
        // 45 deg down on the wire, 90 deg yaw.
        let c = cmd(0, (45.0 * ANGLE2SHORT) as i32, (90.0 * ANGLE2SHORT) as i32);
        sim.step(&c, 0.05, None, &[]);
        assert_eq!(sim.ps.yaw.to_degrees(), 90.0);
        assert_eq!(sim.ps.pitch.to_degrees(), -45.0);
    }

    /// `ANGLE2SHORT(90)` is 16384. protocol-1.1.md, "View angles".
    #[test]
    fn delta_angles_carry_the_spawn_yaw_into_a_spectators_viewangles() {
        let p = &PROTOCOL_V1;
        let yaw = |sim: &ClientSim| {
            f32::from_bits(sim.to_wire(p, 0, 0).field_i32(p, "viewangles[1]") as u32)
        };
        let mut sim = ClientSim::spectator([0.0, 0.0, 64.0], 90.0, NULL_USERCMD.angles);
        let ps = sim.to_wire(p, 0, 0);
        assert_eq!(ps.field_i32(p, "delta_angles[0]"), 0);
        assert_eq!(ps.field_i32(p, "delta_angles[1]"), 16_384);
        assert_eq!(yaw(&sim), 90.0);

        // A cmd of raw zeros faces the spawn's 90: step must add
        // delta_angles back.
        sim.step(&cmd(0, 0, 0), 0.05, None, &[]);
        assert_eq!(sim.ps.yaw.to_degrees(), 90.0);
        assert_eq!(yaw(&sim), 90.0);
        // A client that subtracts the delta, as every vcod probe does, reads 0
        // back.
        sim.step(&cmd(0, 0, -16_384 & 0xffff), 0.05, None, &[]);
        assert_eq!(yaw(&sim), 0.0);
    }

    /// `SHORT2ANGLE(cmd.angles + delta_angles)` per axis (protocol-1.1.md, "View angles").
    /// At 225 degrees the delta (40960) and the sum (-135) are not the same word.
    #[test]
    fn a_players_viewangles_carry_the_summed_view() {
        let p = &PROTOCOL_V1;
        let mut sim = ClientSim::spectator([0.0, 0.0, 64.0], 0.0, NULL_USERCMD.angles);
        sim.become_player([0.0, 0.0, 64.0], 225.0, NULL_USERCMD.angles);
        let view = |ps: &msg::PlayerState, i: usize| {
            f32::from_bits(ps.field_i32(p, &format!("viewangles[{i}]")) as u32)
        };
        let ps = sim.to_wire(p, 0, 0);
        assert_eq!(ps.field_i32(p, "delta_angles[1]"), 40_960);
        assert_eq!(view(&ps, 1), -135.0);
        assert_eq!(view(&ps, 0), 0.0);
        assert_eq!(view(&ps, 2), 0.0);

        // -135 + 45, on a short that lands on a whole degree: `ANGLE2SHORT`
        // truncates.
        sim.step(&cmd(0, 0, 8192), 0.05, None, &[]);
        assert_eq!(view(&sim.to_wire(p, 0, 0), 1), -90.0);
        // Pitch travels on its own axis, positive down the way the wire reads
        // it, and the camera's own sign is the negative of it.
        sim.step(&cmd(0, 4096, 8192), 0.05, None, &[]);
        let ps = sim.to_wire(p, 0, 0);
        assert_eq!(view(&ps, 0), 22.5);
        assert_eq!(sim.ps.pitch.to_degrees(), -22.5);
    }

    /// The retail hit (combat doc, 8.4): the shooter at (1810, 2109.5), the
    /// target at (1800, 2696), a level carbine round to the head.
    fn hit_op(damage: i32, fatal: bool) -> SimOp {
        // A hair upward, as the capture's: a level shot's `damagePitch` would
        // read 0, not 255.
        let dir = Vec3::new(-10.0, 586.5, 0.5).normalize();
        SimOp::Damaged {
            damage,
            point: [1800.0, 2681.0, 36.1],
            dir: dir.into(),
            knockback: true,
            attacker: Some(1),
            // The shooter at (1810, 2109.5) from the target at (1800, 2696).
            dead_yaw: 270,
            fatal,
        }
    }

    /// Object-model doc 23.2 and 23.5: the frame the link lands on still reads
    /// the ground its free cmds left.
    #[test]
    fn a_linked_client_runs_the_linked_arm_at_pm_type_1() {
        let p = &PROTOCOL_V1;
        let w = vcod_common::collision::test_world(&[]);
        let mut sim = standing_sim();
        let run = UserCmd {
            forward: 127,
            ..NULL_USERCMD
        };
        for _ in 0..10 {
            sim.step(&run, 0.05, Some(MoveWorld::bare(&w)), &[]);
        }
        assert!(sim.on_ground());
        assert_eq!(sim.wire_pm_type(), 0);
        sim.link_to = Some(Link {
            to: crate::game::link::ClientLink {
                parent: vcod_gsc::EntId(200, 0),
                tag: None,
                offset: [0.0; 3],
            },
            velocity: [0.0; 3],
        });
        assert!(sim.on_ground(), "the link frame's cmds ran free");
        assert_eq!(sim.wire_pm_type(), PM_NORMAL_LINKED);
        let (origin, velocity) = (sim.ps.origin, sim.ps.velocity);
        assert!(velocity.length() > 100.0);
        for _ in 0..40 {
            let events = sim.step(&run, 0.05, Some(MoveWorld::bare(&w)), &[]);
            assert!(events.is_empty(), "a linked walk raised {events:?}");
        }
        assert_eq!((sim.ps.origin, sim.ps.velocity), (origin, velocity));
        assert!(!sim.on_ground());
        let ps = sim.to_wire(p, 0, 0);
        assert_eq!(
            ps.fields[msg::PlayerState::field_index(p, "groundEntityNum").unwrap()],
            ENTITYNUM_NONE as i32
        );
        sim.dead = true;
        sim.end_frame(0);
        assert_eq!(sim.wire_pm_type(), PM_DEAD_LINKED);
        // A linked corpse takes the linked arm: no fall, no slide, no snap.
        for _ in 0..10 {
            sim.step(&run, 0.05, Some(MoveWorld::bare(&w)), &[]);
        }
        assert_eq!((sim.ps.origin, sim.ps.velocity), (origin, velocity));
        assert!(!sim.on_ground());
        assert!(sim.ps.view_height() < 60.0, "the dead eye sinks");
        // A spawn unlinks: `ClientSpawn` calls `G_EntUnlink`.
        sim.become_player([0.0; 3], 0.0, NULL_USERCMD.angles);
        assert_eq!(sim.link_to, None);
    }

    /// Without `iFatigueSoundTime` a winded body breathes on every rebuild
    /// (coduo-movement.md 15).
    #[test]
    fn to_wire_carries_the_uo_fatigue_clock() {
        let p = &vcod_common::net::protocol::PROTOCOL_V22;
        let mut sim = standing_sim();
        sim.ps.fatigue = 0.4;
        sim.ps.last_sprint_time = 21_300;
        sim.ps.fatigue_sound_time = 21_460;
        let pred = pmove::predict::from_wire(p, &sim.to_wire(p, 0, 21_500), None);
        assert_eq!(pred.ps.fatigue, 0.4);
        assert_eq!(pred.ps.last_sprint_time, 21_300);
        assert_eq!(pred.ps.fatigue_sound_time, 21_460);
    }

    /// `pm_time` plus `pm_flags` 0x100, both cleared once the timer is free.
    #[test]
    fn to_wire_carries_the_knockback_timer() {
        let p = &PROTOCOL_V1;
        let mut sim = standing_sim();
        sim.ps.knockback_ms = 300.0;
        sim.ps.knockback_flags = pmove::PMF_TIME_KNOCKBACK;
        let ws = sim.to_wire(p, 0, 0);
        assert_eq!(
            ws.fields[msg::PlayerState::field_index(p, "pm_time").unwrap()],
            300
        );
        assert_ne!(
            ws.fields[msg::PlayerState::field_index(p, "pm_flags").unwrap()]
                & pmove::PMF_TIME_KNOCKBACK,
            0
        );

        sim.ps.knockback_ms = 0.0;
        sim.ps.knockback_flags = 0;
        let ws = sim.to_wire(p, 0, 0);
        assert_eq!(
            ws.fields[msg::PlayerState::field_index(p, "pm_time").unwrap()],
            0
        );
        assert_eq!(
            ws.fields[msg::PlayerState::field_index(p, "pm_flags").unwrap()]
                & pmove::PMF_TIME_KNOCKBACK,
            0
        );
    }

    fn target() -> ClientSim {
        let mut sim = ClientSim::spectator([1800.0, 2696.0, -23.9], 0.0, NULL_USERCMD.angles);
        sim.become_player([1800.0, 2696.0, -23.9], 0.0, NULL_USERCMD.angles);
        sim.ps.on_ground = true;
        sim.health = 100;
        sim.max_health = 100;
        sim
    }

    /// `vectoangles`' pitch, down positive and wrapped (cod11-combat.md 6): 249
    /// for about 9 degrees up.
    #[test]
    fn a_blast_from_below_writes_the_capture_s_pitch_byte() {
        let p = &PROTOCOL_V1;
        let mut sim = target();
        let op = SimOp::Damaged {
            damage: 74,
            point: [1192.0, 3296.0, -23.9],
            dir: Vec3::new(-86.9, -0.6, 14.0).normalize().into(),
            knockback: true,
            attacker: Some(1),
            dead_yaw: 0,
            fatal: false,
        };
        sim.take_damage(&op, None, &mut draws(), (1000, 1000));
        sim.health = 26;
        sim.end_frame(1000);
        let w = sim.to_wire(p, 0, 0);
        assert_eq!(w.field_i32(p, "damageYaw"), 128);
        assert_eq!(w.field_i32(p, "damagePitch"), 249);
    }

    /// 0 leaves the velocity alone, the stock 1000 is the measured push, 2000
    /// doubles it.
    #[test]
    fn g_knockback_scales_the_push() {
        let push = |g: f32| {
            let mut sim = target();
            sim.knockback = g;
            sim.take_damage(&hit_op(40, false), None, &mut draws(), (1000, 1000));
            sim.ps.velocity
        };
        assert_eq!(push(0.0), Vec3::ZERO);
        let stock = push(1000.0);
        assert_ne!(stock, Vec3::ZERO);
        assert!((push(2000.0) - stock * 2.0).length() < 1e-3);
    }

    /// A second hit within 700 ms counts but raises no second `EV_PAIN`; one
    /// after does.
    #[test]
    fn a_hit_writes_the_feedback_the_capture_measured() {
        let p = &PROTOCOL_V1;
        let mut sim = target();
        sim.take_damage(&hit_op(67, false), None, &mut draws(), (1000, 1000));
        sim.health = 33; // the host's mirror
        sim.end_frame(1000);
        let w = sim.to_wire(p, 0, 0);
        assert_eq!(w.field_i32(p, "damageEvent"), 1);
        assert_eq!(w.field_i32(p, "damageCount"), 67);
        assert_eq!(w.field_i32(p, "damageYaw"), 64);
        assert_eq!(w.field_i32(p, "damagePitch"), 255);
        assert_eq!(w.field_i32(p, "eventSequence"), 1);
        assert_eq!(w.field_i32(p, "events[0]"), EV_PAIN);
        assert_eq!(w.field_i32(p, "eventParms[0]"), 33);
        assert_eq!(w.field_i32(p, "pm_type"), 0);
        assert_eq!(w.health(), 33);
        assert!(
            (sim.ps.velocity.y - 80.0).abs() < 0.5 && sim.ps.velocity.x.abs() < 2.0,
            "80 u/s along the bearing, got {:?}",
            sim.ps.velocity
        );

        sim.take_damage(&hit_op(10, false), None, &mut draws(), (1300, 1300));
        sim.health = 23;
        sim.end_frame(1300);
        let w = sim.to_wire(p, 0, 0);
        assert_eq!(w.field_i32(p, "damageEvent"), 2);
        assert_eq!(w.field_i32(p, "damageCount"), 10);
        assert_eq!(
            w.field_i32(p, "eventSequence"),
            1,
            "no second EV_PAIN inside 700 ms"
        );

        sim.take_damage(&hit_op(10, false), None, &mut draws(), (1800, 1800));
        sim.health = 13;
        sim.end_frame(1800);
        let w = sim.to_wire(p, 0, 0);
        assert_eq!(w.field_i32(p, "eventSequence"), 2);
        assert_eq!(w.field_i32(p, "events[1]"), EV_PAIN);
        assert_eq!(w.field_i32(p, "eventParms[1]"), 13);

        // A frame with no damage changes none of the four.
        sim.end_frame(1850);
        let w = sim.to_wire(p, 0, 0);
        assert_eq!(w.field_i32(p, "damageEvent"), 3);
        assert_eq!(w.field_i32(p, "damageYaw"), 64);
    }

    /// At once, before the end frame zeroes it: a turret's kill lands after
    /// that frame's end-frame pass.
    #[test]
    fn a_killing_hit_leaves_a_corpse_no_mover_clips() {
        use vcod_common::collision::MASK_PLAYERSOLID;
        use vcod_common::movetrace::MASK_DEADSOLID;
        let mut sim = ClientSim::spectator([0.0; 3], 0.0, NULL_USERCMD.angles);
        sim.become_player([0.0; 3], 0.0, NULL_USERCMD.angles);
        assert_eq!(sim.body(3).map(|b| b.contents), Some(CONTENTS_BODY));
        sim.take_damage(&hit_op(100, true), None, &mut draws(), (1000, 1000));
        assert_eq!(sim.contents, CONTENTS_CORPSE);
        let b = sim.body(3).expect("a corpse stays linked");
        assert_eq!(b.contents & (MASK_PLAYERSOLID | MASK_DEADSOLID), 0);
        sim.update_contents();
        assert_eq!(sim.body(3), None);
    }

    /// Combat doc 8.4. The feedback stays as the last surviving hit wrote it,
    /// and the eye drops 9 units a frame to `deadViewHeight`.
    #[test]
    fn a_fatal_hit_kills_freezes_the_feedback_and_drops_the_eye() {
        let p = &PROTOCOL_V1;
        let w_test = vcod_common::collision::test_world(&[]);
        // On the test floor, with the attacker at the capture's bearing.
        let mut sim = standing_sim();
        sim.health = 100;
        sim.max_health = 100;
        let op = |fatal: bool| hit_op(67, fatal);
        for _ in 0..20 {
            sim.step(&NULL_USERCMD, 0.05, Some(MoveWorld::bare(&w_test)), &[]);
        }
        sim.take_damage(&op(false), None, &mut draws(), (1000, 1000));
        sim.health = 33;
        sim.end_frame(1000);
        for _ in 0..10 {
            sim.step(&NULL_USERCMD, 0.05, Some(MoveWorld::bare(&w_test)), &[]);
        }
        assert_eq!(sim.ps.velocity.length(), 0.0, "the knockback has decayed");

        sim.take_damage(&op(true), None, &mut draws(), (2000, 2000));
        sim.health = 0;
        sim.end_frame(2000);
        assert!(sim.dead);
        let w = sim.to_wire(p, 0, 0);
        assert_eq!(w.field_i32(p, "pm_type"), PM_DEAD);
        assert_eq!(w.health(), 0);
        assert_eq!(
            w.arrays.stats[1], 270,
            "the attacker sits at bearing 270.98"
        );
        assert_eq!(w.field_i32(p, "eventSequence"), 2);
        assert_eq!(w.field_i32(p, "events[1]"), EV_DEATH);
        assert_eq!(w.field_i32(p, "eventParms[1]"), 0);
        assert_eq!(
            w.field_i32(p, "damageEvent"),
            1,
            "the killing hit runs no feedback"
        );
        assert_eq!(w.field_i32(p, "damageCount"), 67);
        assert_eq!(w.field_i32(p, "deadViewHeight"), 8);
        assert_eq!(w.field_f32(p, "viewHeightCurrent"), 60.0);
        assert_eq!(
            w.field_i32(p, "torsoAnim"),
            512,
            "the torso restarts on nothing"
        );

        let run = UserCmd {
            forward: 127,
            buttons: msg::BUTTON_ATTACK,
            ..NULL_USERCMD
        };
        for expect in [51.0, 42.0, 33.0, 24.0, 15.0, 8.0, 8.0] {
            let events = sim.step(&run, 0.05, Some(MoveWorld::bare(&w_test)), &[]);
            assert!(events.is_empty(), "a dead player fires nothing");
            assert_eq!(
                sim.to_wire(p, 0, 0).field_f32(p, "viewHeightCurrent"),
                expect
            );
        }
        // The body slid on the killing hit's knockback and friction has
        // stopped it; from here only input could move it, and none does.
        assert_eq!(sim.ps.velocity.truncate(), glam::Vec2::ZERO);
        let before = sim.ps.origin;
        for _ in 0..5 {
            sim.step(&run, 0.05, Some(MoveWorld::bare(&w_test)), &[]);
        }
        // Only in the last bits of z: a still trace's end point carries the
        // rounding of the box-centre shift, as retail's does.
        assert_eq!(
            sim.ps.origin.truncate(),
            before.truncate(),
            "input does not move a body"
        );
        assert!((sim.ps.origin.z - before.z).abs() < 1e-5);

        // A respawn clears all of it.
        sim.become_player([0.0, 0.0, 8.0], 0.0, NULL_USERCMD.angles);
        let w = sim.to_wire(p, 0, 0);
        assert!(!sim.dead);
        assert_eq!(w.field_i32(p, "pm_type"), 0);
        assert_eq!(w.field_i32(p, "damageEvent"), 0);
        assert_eq!(w.arrays.stats[1], 0);
        // Retail's first frame of a new life reads an empty ring at sequence
        // 0 (combat doc, 9.2).
        assert_eq!(
            w.field_i32(p, "eventSequence"),
            0,
            "the respawn did not clear the ring"
        );
        assert_eq!(w.field_i32(p, "events[0]"), 0);
    }

    /// The death clause goes by the last pmove's `movetype`, not by the speed,
    /// and `walk` has no clause.
    #[test]
    fn a_walk_under_ads_dies_a_standing_death_and_a_run_a_running_one() {
        let Some(anims) = rifle_anims() else {
            return;
        };
        let inputs = AnimInputs {
            anims: &anims,
            weapon: "m1carbine_mp",
            weapon_class: "rifle",
            selects_by: None,
        };
        for (walking, want) in [(true, "pb_stand_death_"), (false, "pb_death_run_")] {
            let mut sim = target();
            moving(&mut sim, Vec3::new(90.0, 0.0, 0.0));
            sim.ps.walking = walking;
            sim.note_footsteps(&UserCmd {
                forward: 127,
                ..NULL_USERCMD
            });
            sim.take_damage(
                &hit_op(100, true),
                Some(&inputs),
                &mut draws(),
                (1000, 1000),
            );
            let clip = anims.name(sim.anim.legs()).unwrap_or("none");
            assert!(clip.starts_with(want), "walking {walking}: {clip}");
        }
    }

    /// No direction is the 255/255 sentinel, and no knockback moves nothing.
    #[test]
    fn a_hit_with_no_direction_marks_both_angles_255() {
        let p = &PROTOCOL_V1;
        let mut sim = target();
        let op = SimOp::Damaged {
            damage: 20,
            point: [0.0; 3],
            dir: [0.0; 3],
            knockback: false,
            attacker: None,
            dead_yaw: 0,
            fatal: false,
        };
        sim.take_damage(&op, None, &mut draws(), (500, 500));
        sim.end_frame(500);
        let w = sim.to_wire(p, 0, 0);
        assert_eq!(w.field_i32(p, "damageYaw"), 255);
        assert_eq!(w.field_i32(p, "damagePitch"), 255);
        assert_eq!(w.field_i32(p, "damageCount"), 20);
        assert_eq!(sim.ps.velocity, Vec3::ZERO);
    }

    /// `SetClientViewAngle`'s prone arm (0x41e30): within 45 degrees of his
    /// body, on the shorts grid.
    #[test]
    fn set_view_angle_holds_a_prone_player_inside_the_cone() {
        let mut sim = ClientSim::spectator([0.0; 3], 0.0, [0; 3]);
        sim.become_player([0.0; 3], 0.0, [0; 3]);
        sim.ps.stance = vcod_common::pmove::Stance::Prone;
        sim.ps.prone_direction = 10.0;
        sim.set_view_angle([0.0, 100.0, 0.0]);
        // AngleNormalize360(10 + 45): 55 degrees is 10012.44 shorts.
        assert_eq!(sim.delta_angles()[1], 10012);
        assert_eq!(sim.view_angles()[1], 10012.0 * (360.0 / 65536.0));
    }

    #[test]
    fn a_forced_view_survives_the_next_cmd() {
        let mut sim = ClientSim::spectator([0.0; 3], 0.0, [0; 3]);
        let c = cmd(0, 1234, -5678);
        sim.step(&c, 0.05, None, &[]);
        sim.set_view_angle([-20.0, 135.0, 0.0]);
        sim.step(&c, 0.05, None, &[]);
        let v = sim.view_angles();
        assert!((v[0] + 20.0).abs() < 0.01, "{v:?}");
        assert!((v[1] - 135.0).abs() < 0.01, "{v:?}");
    }

    #[test]
    fn a_mounted_client_writes_the_view_lock_and_stance_eflags() {
        let p = &PROTOCOL_V1;
        let mut sim = ClientSim::spectator([0.0; 3], 0.0, [0; 3]);
        sim.become_player([0.0; 3], 0.0, [0; 3]);
        sim.mounted_on = Some((298, TurretStance::Stand));
        sim.viewlocked = 1;
        sim.viewlocked_ent = 298;
        let ps = sim.to_wire(p, 0, 0);
        assert_eq!(ps.field_i32(p, "viewlocked"), 1);
        assert_eq!(ps.field_i32(p, "viewlocked_entNum"), 298);
        assert_eq!(ps.field_i32(p, "eFlags") & 0xC000, 0xC000);
        let e = sim.to_entity(p, 3, 0);
        assert_eq!(e.field_i32(p, "eFlags") & 0xC000, 0xC000);
        assert_eq!(e.field_i32(p, "otherEntityNum"), 298);

        sim.mounted_on = Some((298, TurretStance::Duck));
        assert_eq!(sim.to_wire(p, 0, 0).field_i32(p, "eFlags") & 0xC000, 0x8000);
        sim.mounted_on = Some((298, TurretStance::Prone));
        assert_eq!(sim.to_wire(p, 0, 0).field_i32(p, "eFlags") & 0xC000, 0x4000);
    }

    /// `pos.trType` 1 at the truncated origin, `apos.trType` 1
    /// (coduo-vehicles.md 11.4).
    #[test]
    fn a_rider_travels_as_an_interpolated_point() {
        let p = &PROTOCOL_V1;
        let mut sim = ClientSim::spectator([0.0; 3], 0.0, [0; 3]);
        sim.become_player([-4156.97, 118.48, -80.32], 0.0, [0; 3]);
        sim.seat = Some(Seat {
            vehicle: 110,
            pos: 2,
            kind: 1,
            motion: 1,
            angles: [0.0; 3],
            hull_view: false,
            overheated: false,
            link_offset: [0.0; 3],
        });
        let e = sim.to_entity(p, 3, 0);
        assert_eq!(e.field_i32(p, "pos.trType"), trajectory::TR_INTERPOLATE);
        assert_eq!(e.field_i32(p, "apos.trType"), trajectory::TR_INTERPOLATE);
        let base = [0, 1, 2].map(|i| e.field_f32(p, &format!("pos.trBase[{i}]")));
        assert_eq!(base, [-4156.0, 118.0, -80.0]);
        sim.seat = None;
        let e = sim.to_entity(p, 3, 0);
        assert_eq!(e.field_i32(p, "pos.trType"), trajectory::TR_LINEAR_STOP);
        // protocol-1.1.md, "A player's `pos.trBase` is whole units".
        let base = [0, 1, 2].map(|i| e.field_f32(p, &format!("pos.trBase[{i}]")));
        assert_eq!(base, [-4156.0, 118.0, -80.0], "on foot");
    }

    /// The body's own ring runs on across a spawn, where the playerstate's
    /// starts over (cod11-events-and-fx.md 2.1).
    #[test]
    fn a_body_never_carries_the_playerstate_only_events() {
        use vcod_common::net::event_ids::*;
        let p = &PROTOCOL_V1;
        let mut sim = ClientSim::spectator([0.0; 3], 0.0, [0; 3]);
        sim.become_player([0.0; 3], 0.0, [0; 3]);
        sim.write_entity();
        let ring = |sim: &ClientSim| {
            let e = sim.to_entity(p, 3, 0);
            let f = |name: &str| e.field_i32(p, name);
            let slots: Vec<(i32, i32)> = (0..4)
                .map(|i| (f(&format!("events[{i}]")), f(&format!("eventParms[{i}]"))))
                .collect();
            (f("eventSequence"), slots)
        };
        let (seq, _) = ring(&sim);
        for (event, parm) in [
            (EV_STEP_VIEW, 136),
            (EV_FOOTSTEP_RUN_BASE, 0),
            (EV_STANCE_FORCE_CROUCH, 0),
            (EV_BULLET_HIT_CLIENT_SMALL, 3),
            (EV_STANCE_FORCE_STAND, 0),
            (EV_STANCE_FORCE_PRONE, 0),
            (EV_BULLET_HIT_CLIENT_LARGE, 5),
            (EV_FIRE_WEAPON, 0),
        ] {
            sim.ring.add(event, parm);
            // `ClientThink_real` copies after each cmd, so no slot is lost.
            sim.write_entity();
        }
        sim.write_entity();
        let (after, slots) = ring(&sim);
        assert_eq!(after, seq + 2, "only the footstep and the shot");
        let slot = |k: i32| slots[(k & 3) as usize];
        assert_eq!(slot(seq), (EV_FOOTSTEP_RUN_BASE, 0));
        assert_eq!(slot(seq + 1), (EV_FIRE_WEAPON, 0));
        assert_eq!(
            sim.to_wire(p, 3, 0).field_i32(p, "eventSequence"),
            sim.ring.seq
        );

        sim.become_player([0.0; 3], 0.0, [0; 3]);
        sim.ring.add(EV_FOOTSTEP_WALK_BASE, 0);
        sim.write_entity();
        let (respawned, slots) = ring(&sim);
        assert_eq!(respawned, after + 1, "the body's count runs on");
        assert_eq!(slots[(after & 3) as usize], (EV_FOOTSTEP_WALK_BASE, 0));
    }

    /// From a mark of its own held at most 4 behind, and 0 once caught up
    /// (cod11-events-and-fx.md 2.1.1).
    #[test]
    fn a_body_carries_one_event_parm_per_copy() {
        use vcod_common::net::event_ids::*;
        let p = &PROTOCOL_V1;
        let mut sim = ClientSim::spectator([0.0; 3], 0.0, [0; 3]);
        sim.become_player([0.0; 3], 0.0, [0; 3]);
        let copy = |sim: &mut ClientSim| {
            sim.write_entity();
            sim.to_entity(p, 3, 0).field_i32(p, "eventParm")
        };
        sim.ring.add(EV_FOOTSTEP_RUN_BASE, 0);
        assert_eq!(copy(&mut sim), 0);
        sim.ring.add(EV_PAIN, 40);
        assert_eq!(copy(&mut sim), 40, "the end frame's pain");
        assert_eq!(copy(&mut sim), 0, "caught up");
        sim.ring.add(EV_BULLET_HIT_CLIENT_SMALL, 3);
        assert_eq!(copy(&mut sim), 3, "not filtered");
        for parm in 1..=6 {
            sim.ring.add(EV_SOUND_ALIAS, parm);
        }
        let parms: Vec<i32> = (0..5).map(|_| copy(&mut sim)).collect();
        assert_eq!(parms, [3, 4, 5, 6, 0], "4 behind at most");
    }

    /// 256 events between two copies wrap the wire's eight bits, but both
    /// copies count as retail's ints: 256 slot reads.
    #[test]
    fn a_body_copies_past_256_events_between_copies() {
        use vcod_common::net::event_ids::*;
        let p = &PROTOCOL_V1;
        let mut sim = ClientSim::spectator([0.0; 3], 0.0, [0; 3]);
        sim.become_player([0.0; 3], 0.0, [0; 3]);
        sim.write_entity();
        for _ in 0..255 {
            sim.ring.add(EV_SOUND_ALIAS, 1);
        }
        sim.ring.add(EV_BULLET_HIT_CLIENT_SMALL, 3);
        sim.write_entity();
        let e = sim.to_entity(p, 3, 0);
        assert_eq!(e.field_i32(p, "eventSequence"), 192);
        assert_eq!(e.field_i32(p, "eventParm"), 1);
    }

    /// The client's "Prone Blocked" notice reads it.
    #[test]
    fn a_refused_prone_writes_pm_flags_0x8000() {
        let p = &PROTOCOL_V1;
        let mut sim = ClientSim::spectator([0.0; 3], 0.0, [0; 3]);
        sim.become_player([0.0; 3], 0.0, [0; 3]);
        let pm_flags = |sim: &ClientSim| sim.to_wire(p, 0, 0).field_i32(p, "pm_flags");
        assert_eq!(pm_flags(&sim) & PMF_PRONE_BLOCKED, 0);
        sim.ps.prone_blocked = true;
        assert_eq!(pm_flags(&sim) & PMF_PRONE_BLOCKED, PMF_PRONE_BLOCKED);
    }

    /// `BG_PlayerStateToEntityState` (combat doc 16.4): the drawing client's
    /// torso yaw reads both.
    #[test]
    fn the_entity_carries_the_stance_bits_and_the_sight_flag() {
        let p = &PROTOCOL_V1;
        let w = vcod_common::collision::test_world(&[]);
        let mut sim = standing_sim();
        let stands = sim.to_entity(p, 3, 0);
        assert_eq!(stands.field_i32(p, "animMovetype"), 0);
        let crouch = UserCmd {
            server_time: 50,
            wbuttons: msg::WBUTTON_CROUCH,
            up: -127,
            ..NULL_USERCMD
        };
        sim.step(&crouch, 0.05, Some(MoveWorld::bare(&w)), &[]);
        sim.ps.ads_active = true;
        let e = sim.to_entity(p, 3, 0);
        assert_eq!(e.field_i32(p, "animMovetype"), 1, "the crouch's own field");
        let flags = e.field_i32(p, "eFlags");
        assert_eq!(flags & (EF_CROUCH | vcod_common::playerpose::EF_ADS), 0x220);
        assert_eq!(sim.to_wire(p, 0, 0).field_i32(p, "eFlags") & 0x200, 0);
    }

    /// UO's bipod deploy is the sight flag on an LMG: its 0x100 on the entity
    /// (UO 0x2cd8b).
    #[test]
    fn a_uo_deploy_frame_carries_the_sight_bit_on_the_entity() {
        let p = &vcod_common::net::protocol::PROTOCOL_V22;
        let mut sim = ClientSim::spectator([0.0; 3], 0.0, [0; 3]);
        sim.become_player([0.0; 3], 0.0, [0; 3]);
        sim.ps.rules = pmove::MoveRules::Uo;
        sim.ps.lmg = true;
        sim.ps.ads_active = true;
        sim.ps.weaponstate = vcod_common::pmove::weapon::WEAPON_DEPLOY;
        assert!(sim.ps.deployed());
        let e = sim.to_entity(p, 3, 0).field_i32(p, "eFlags");
        assert_eq!(
            e & vcod_common::playerpose::EF_ADS,
            vcod_common::playerpose::EF_ADS
        );
        assert_eq!(vcod_common::net::flags::eflags_v1_to_v22(e) & 0x100, 0x100);
    }

    /// `PmoveSingle`'s 0x400 (combat doc 16.5), never with the talk bit.
    #[test]
    fn the_fire_bit_needs_the_trigger_a_ready_weapon_and_a_clip() {
        use vcod_common::pmove::weapon::{WEAPON_FIRING, WEAPON_READY, WEAPON_RELOADING};
        let weapons = vec![
            None,
            Some(WeaponDef {
                clip_index: 3,
                ..WeaponDef::default()
            }),
        ];
        let mut ps = pmove::PlayerState::spawn(glam::Vec3::ZERO, 0.0);
        ps.weapon = 1;
        ps.ammoclip[3] = 5;
        let attack = msg::BUTTON_ATTACK;
        for (state, want) in [
            (WEAPON_READY, true),
            (WEAPON_FIRING, true),
            (WEAPON_RELOADING, false),
        ] {
            ps.weaponstate = state;
            assert_eq!(attack_flag(&ps, attack, &weapons), want, "state {state}");
        }
        ps.weaponstate = WEAPON_READY;
        assert!(!attack_flag(&ps, 0, &weapons));
        assert!(!attack_flag(&ps, attack | msg::BUTTON_TALK, &weapons));
        ps.ammoclip[3] = 0;
        assert!(!attack_flag(&ps, attack, &weapons));
    }

    /// The only `pm_type` test is against 5. The dead arm takes the weapon
    /// away, and the next cmd clears the bit.
    #[test]
    fn a_dead_body_s_first_cmd_keeps_the_fire_bit() {
        use vcod_common::pmove::weapon::WEAPON_READY;
        let weapons = vec![
            None,
            Some(WeaponDef {
                clip_index: 3,
                ..WeaponDef::default()
            }),
        ];
        let mut sim = ClientSim::spectator([0.0; 3], 0.0, [0; 3]);
        sim.become_player([0.0; 3], 0.0, [0; 3]);
        sim.step(&NULL_USERCMD, 0.008, None, &weapons);
        sim.ps.weapon = 1;
        sim.ps.ammoclip[3] = 5;
        sim.ps.weaponstate = WEAPON_READY;
        sim.die();
        sim.pm_dead = true;
        let fire = UserCmd {
            buttons: msg::BUTTON_ATTACK,
            ..NULL_USERCMD
        };
        sim.step(&fire, 0.008, None, &weapons);
        assert!(sim.attacking);
        sim.step(&fire, 0.008, None, &weapons);
        assert!(!sim.attacking);
    }

    /// Killed on the cmd that flipped its prone.
    #[test]
    fn a_dead_body_queues_no_torso_cmd() {
        let mut sim = ClientSim::spectator([0.0; 3], 0.0, [0; 3]);
        sim.become_player([0.0; 3], 0.0, [0; 3]);
        sim.ps.prone_flip_clears_torso = true;
        sim.ps.breakdown_continue = true;
        sim.die();
        sim.pm_dead = true;
        for _ in 0..3 {
            sim.step(&NULL_USERCMD, 0.008, None, &[]);
            sim.note_footsteps(&NULL_USERCMD);
        }
        assert!(sim.torso_cmds.is_empty());
    }

    /// On the entity and the playerstate, off the last cmd of the frame.
    #[test]
    fn a_held_trigger_sets_the_fire_bit_on_the_wire() {
        let p = &PROTOCOL_V1;
        let mut sim = ClientSim::spectator([0.0; 3], 0.0, [0; 3]);
        sim.become_player([0.0; 3], 0.0, [0; 3]);
        sim.attacking = true;
        assert_eq!(
            sim.to_entity(p, 3, 0).field_i32(p, "eFlags") & EF_FIRING,
            EF_FIRING
        );
        assert_eq!(
            sim.to_wire(p, 0, 0).field_i32(p, "eFlags") & EF_FIRING,
            EF_FIRING
        );
        sim.become_player([0.0; 3], 0.0, [0; 3]);
        assert_eq!(sim.to_wire(p, 0, 0).field_i32(p, "eFlags") & EF_FIRING, 0);
    }

    /// `eFlags` 0x40000 (cod15-movement.md 5).
    #[test]
    fn a_talking_cmd_sets_the_talk_bit_and_moves_nothing() {
        let p = &PROTOCOL_V1;
        let mut sim = ClientSim::spectator([0.0; 3], 0.0, [0; 3]);
        sim.become_player([0.0; 3], 0.0, [0; 3]);
        let talk = UserCmd {
            buttons: msg::BUTTON_TALK,
            forward: 127,
            ..NULL_USERCMD
        };
        sim.step(&talk, 0.05, None, &[]);
        assert_eq!(
            sim.to_wire(p, 0, 0).field_i32(p, "eFlags") & EF_TALK,
            EF_TALK
        );
        assert_eq!(sim.ps.origin, glam::Vec3::ZERO);
        sim.step(&NULL_USERCMD, 0.05, None, &[]);
        assert_eq!(sim.to_wire(p, 0, 0).field_i32(p, "eFlags") & EF_TALK, 0);
    }

    /// `ClientSpawn`'s memset: `viewlocked_entNum` 0 (turrets doc 12.7).
    #[test]
    fn a_respawn_clears_the_mount() {
        let p = &PROTOCOL_V1;
        let mut sim = ClientSim::spectator([0.0; 3], 0.0, [0; 3]);
        sim.become_player([0.0; 3], 0.0, [0; 3]);
        sim.mounted_on = Some((298, TurretStance::Stand));
        sim.viewlocked = 2;
        sim.viewlocked_ent = 298;
        sim.gunfx = 1;
        sim.ps.mounted = Some(pmove::Stance::Stand);
        sim.become_player([0.0; 3], 0.0, [0; 3]);
        assert_eq!(sim.mounted_on, None);
        assert_eq!(sim.ps.mounted, None);
        let w = sim.to_wire(p, 0, 0);
        assert_eq!(w.field_i32(p, "viewlocked"), 0);
        assert_eq!(w.field_i32(p, "viewlocked_entNum"), 0);
        assert_eq!(w.field_i32(p, "gunfx"), 0);
        assert_eq!(w.field_i32(p, "eFlags") & 0xC000, 0);
        assert_eq!(sim.to_entity(p, 3, 0).field_i32(p, "otherEntityNum"), 0);
    }

    /// Combat doc 14.3.
    #[test]
    fn a_set_origin_links_unsnapped_until_the_next_cmd() {
        let mut sim = ClientSim::spectator([0.0; 3], 0.0, [0; 3]);
        sim.become_player([5.7, -3.2, 8.9], 0.0, [0; 3]);
        assert_eq!(sim.link_origin(), Vec3::new(5.0, -3.0, 8.0));
        sim.teleport([10.5, 0.25, -22.9]);
        assert_eq!(sim.link_origin(), Vec3::new(10.5, 0.25, -22.9));
        sim.step(&NULL_USERCMD, 0.05, None, &[]);
        assert_eq!(sim.link_origin(), sim.ps.origin.trunc());
    }

    /// Turrets doc 8 and 12.7: 200 at the old origin, 199 at the new one, a
    /// unit above the destination.
    #[test]
    fn teleport_player_raises_out_and_in_and_flips_the_bit() {
        use crate::game::temp_entity::Scope;
        let mut sim = ClientSim::spectator([0.0; 3], 0.0, [0; 3]);
        sim.become_player([5.7, -3.2, 8.9], 0.0, [0; 3]);
        let bit = sim.eflags() & EF_TELEPORT_BIT;
        let temps = sim.teleport_player(4, [10.5, 0.0, -23.9], [0.0, 45.0, 0.0]);
        assert_eq!(sim.ps.origin, Vec3::new(10.5, 0.0, -22.9));
        assert_ne!(sim.eflags() & EF_TELEPORT_BIT, bit);
        assert_eq!(sim.view_angles()[1], 45.0);
        let got: Vec<_> = temps
            .iter()
            .map(|t| (t.event, t.origin, t.client_num, t.scope))
            .collect();
        assert_eq!(
            got,
            vec![
                (200, [5.7, -3.2, 8.9], 4, Scope::Pvs),
                (199, [10.5, 0.0, -23.9], 4, Scope::Pvs),
            ]
        );

        // A client not playing moves and flips without either event.
        sim.dead = true;
        assert!(sim.teleport_player(4, [0.0; 3], [0.0; 3]).is_empty());
        assert_eq!(sim.ps.origin.z, 1.0);
    }

    /// A server whose map failed to load still flies its spectators.
    #[test]
    fn step_flies_without_a_collision_world() {
        let mut sim = ClientSim::spectator([1.0, 2.0, 3.0], 0.0, NULL_USERCMD.angles);
        let c = cmd(127, 0, 0);
        for _ in 0..125 {
            sim.step(&c, 1.0 / 125.0, None, &[]);
        }
        assert!(
            sim.ps.origin.x > 1.0,
            "yaw 0 faces +X, origin {:?}",
            sim.ps.origin
        );
        assert!(
            sim.ps.velocity.truncate().length() > 250.0,
            "and accelerates to spectator speed, v {:?}",
            sim.ps.velocity
        );
    }

    /// `EV_STEP_VIEW` 136 on the sill, then the caulk behind the shutters stops
    /// it at 1019.875 (protocol-1.1.md, "Spectator").
    #[test]
    fn a_spectator_steps_onto_the_sill_retail_s_did() {
        let Some(fs) = vcod_common::testing::game_fs_11() else {
            return;
        };
        let path = fs.resolve_map("mp_carentan").expect("map in the paks");
        let bsp = vcod_common::bsp::parse(&fs.read(&path).unwrap()).unwrap();
        let world = crate::world::World::from_bsp(&bsp, Some(&fs));
        let mut sim = ClientSim::spectator([384.0, -624.0, 184.0], 90.0, NULL_USERCMD.angles);
        // The probe's view is yaw 0 against the spawn's delta of 90.
        let forward = UserCmd {
            forward: 127,
            angles: [0, -16384 & 0xffff, 0],
            ..NULL_USERCMD
        };
        for _ in 0..200 {
            sim.step(
                &forward,
                0.016,
                Some(MoveWorld::bare(&world.collision)),
                &[],
            );
        }
        assert_eq!(sim.ps.origin, Vec3::new(1019.875, -624.0, 192.125));
        assert_eq!(sim.ps.bob_cycle, 12);
        // Pressed into the caulk the velocity is the crease of two opposed
        // planes, which retail's snapshots carry as (0, 0, -0).
        let bits = sim.ps.velocity.to_array().map(f32::to_bits);
        assert_eq!(bits, [0, 0, 0x8000_0000]);
        let r = sim.ring;
        let step = vcod_common::net::event_ids::EV_STEP_VIEW;
        assert_eq!((r.seq, r.events[0], r.parms[0]), (1, step, 136));
    }

    /// A sim with every field off both its default and its connect value, so
    /// a spawn's reset and a field it keeps read apart. The literal names
    /// every field: a new one fails to compile here until it has a marker.
    fn marked() -> ClientSim {
        use crate::game::hitrig::{Assembly, PlayerDObj};
        use vcod_common::animscript::{AnimRef, Movetype, Selection, Side};
        let assembly = Assembly {
            body: "body".into(),
            ..Default::default()
        };
        let mut dobj = PlayerDObj::default();
        dobj.update(&assembly, 3, 4);
        let mut ps = pmove::PlayerState::spawn(Vec3::new(1.0, 2.0, 3.0), 45.0);
        ps.rules = pmove::MoveRules::V1_5;
        ps.bg.ladder_yawcap = 7;
        ps.velocity = Vec3::splat(9.0);
        let mut ring = EventRing::default();
        ring.add(5, 6);
        let mut anim = vcod_common::animscript::AnimState::default();
        let legs = AnimRef {
            name: "legs".into(),
            duration_ms: None,
            blend_ms: None,
            turret: false,
            both: false,
        };
        let sel = Selection {
            legs: Some(legs),
            torso: None,
        };
        anim.set(&sel, 0, 0, |_| Some(5));
        let mut gunner_tree = vcod_common::turretpose::GunnerTree::default();
        gunner_tree.place(
            &vcod_common::turretpose::GunnerPlacement {
                origin: Vec3::ZERO,
                rot: glam::Quat::IDENTITY,
                rows: Vec::new(),
                passed: Vec::new(),
                walked: Vec::new(),
                layout: Vec::new(),
                node: 7,
                frequency: 0.0,
                looping: false,
            },
            50,
        );
        let mut aim_state = pmove::aim::AimState::default();
        pmove::aim::aim_angles(
            &ps,
            &mut aim_state,
            &pmove::aim::AimInput {
                def: None,
                view: [10.0, 20.0, 0.0],
                msec: 50,
                now_ms: 1000,
                kick: Default::default(),
                gun_kick: [0.0; 2],
                sway_scale: 1.0,
            },
        );
        let p = &PROTOCOL_V1;
        ClientSim {
            ps,
            pm_type: PmType::Intermission,
            ring,
            body_ring: EventRing { seq: 53, ..ring },
            body_mark: 54,
            body_parm: 55,
            parm_mark: 56,
            viewmodel_index: 11,
            shellshock: [1, 2, 3],
            assembly: assembly.clone(),
            dobj,
            pose: crate::game::combat::BodyPose {
                legs: 12,
                ..Default::default()
            },
            delta_angles: [1, 2, 3],
            view_angles: [4.0, 5.0, 6.0],
            view_lerp_start: Some(13),
            anim,
            was_airborne: true,
            strafing: Some(Side::Left),
            movetype: Movetype::Walk,
            footsteps_movetype: Movetype::IdleCr,
            gunner_leaves: Some((14, vec![(0.5, vec![(1, 0.5)])])),
            gunner_left: Some((15, Vec::new())),
            gunner_tree,
            jumped: Some((
                pmove::Takeoff {
                    forced: true,
                    back: true,
                    before_timers: true,
                },
                16,
                Movetype::Walk,
            )),
            torso_cmds: vec![(17, TorsoCmd::ProneFlipClear)],
            jump_time: 18,
            land_anim: Some(19),
            health: 20,
            max_health: 21,
            dead: true,
            pm_dead: true,
            died_box: true,
            session: Some(crate::follow::SessionState::Dead),
            dead_eye: true,
            link_to: Some(Link {
                to: crate::game::link::ClientLink {
                    parent: vcod_gsc::EntId(1, 2),
                    tag: None,
                    offset: [1.0; 3],
                },
                velocity: [2.0; 3],
            }),
            seat: Some(Seat {
                vehicle: 22,
                pos: 1,
                kind: 2,
                motion: 3,
                angles: [1.0; 3],
                hull_view: true,
                overheated: true,
                link_offset: [2.0; 3],
            }),
            seat_angles: Some([3.0; 3]),
            seat_steer: 0.5,
            hook_es: crate::game::combat::HookEs {
                weapon: 23,
                ..Default::default()
            },
            ci_seat_angles: [4.0; 3],
            veh_type: 24,
            veh_motion: 25,
            pers_cmd: UserCmd {
                server_time: 26,
                ..NULL_USERCMD
            },
            linked_unsnapped: true,
            unseated: true,
            cursor_hint: 27,
            cursor_hint_val: 28,
            cursor_hint_string: 29,
            head_icon: 30,
            head_icon_team: 31,
            damage: DamageAccum {
                taken: 32,
                from: Some(Vec3::ONE),
            },
            feedback: DamageFeedback {
                event: 1,
                count: 2,
                yaw: 3,
                pitch: 4,
            },
            flame: Some((1, 32)),
            last_hit: Some((1, 33, [1.0; 3])),
            dead_yaw: 34,
            pain_after_ms: 35,
            aim_state,
            spawn_view: Some([7.0; 3]),
            kick: pmove::aim::DamageKick {
                time_ms: 36,
                pitch: 1.0,
                side: 2.0,
            },
            gun_kick: pmove::aim::GunKick {
                angles: [1.0, 2.0],
                speed: [3.0, 4.0],
            },
            aim: [8.0, 9.0],
            gun_offset: [1.0, 2.0],
            teleport_bit: true,
            spawn_count: 255,
            viewlocked: 2,
            viewlocked_ent: 37,
            gunfx: 1,
            mounted_on: Some((38, TurretStance::Duck)),
            firing: true,
            attacking: true,
            talking: true,
            ping: true,
            voted: true,
            compass_friend: 39,
            identify: Some((1, 2)),
            last_friend: 40,
            friend_ping: true,
            compass_candidate: true,
            last_cmd_angles: [41, 42, 43],
            contents: CONTENTS_CORPSE,
            linked_solid: 44,
            follow: crate::follow::Follow {
                target: Some(2),
                on: true,
                forced: true,
                copied: None,
            },
            own_view: true,
            spectate_flags: 45,
            last_buttons: 46,
            hud_cleared: true,
            respawned: false,
            dobj_ahead: true,
            spread_frac: 0.5,
            stance_window_ms: 47,
            max_speed: 48,
            gravity: 49,
            knockback: 50.0,
            follow_wire: Some(msg::PlayerState::null(p)),
            residue: Some(Residue {
                wire: msg::PlayerState::null(p),
                moved: true,
            }),
            end_frame_wire: Some(msg::PlayerState::null(p)),
            ring_before_pain: Some(EventRing::default()),
            end_frame_entity: Some((51, msg::EntityState::null(p))),
            frozen_command_time: Some(52),
        }
    }

    /// `ClientSpawn`'s memset, field by field. The destructure names every
    /// field, so a new one fails to compile until it is sorted.
    #[test]
    fn a_spawn_clears_what_the_memset_clears_and_keeps_the_rest() {
        let (origin, yaw, cmd_angles) = ([10.0, 20.0, 30.0], 90.0, [100, 200, 0]);
        for mode in [PmType::Normal, PmType::Spectator] {
            let (marked, mut after) = (marked(), marked());
            let fresh = ClientSim::spectator(origin, yaw, cmd_angles);
            after.respawn(mode, origin, yaw, cmd_angles);
            let ClientSim {
                ps,
                pm_type,
                ring,
                body_ring,
                body_mark,
                body_parm,
                parm_mark,
                viewmodel_index,
                shellshock,
                assembly,
                dobj,
                pose,
                delta_angles,
                view_angles,
                view_lerp_start,
                anim,
                was_airborne,
                strafing,
                movetype,
                footsteps_movetype,
                gunner_leaves,
                gunner_left,
                gunner_tree,
                jumped,
                torso_cmds,
                jump_time,
                land_anim,
                health,
                max_health,
                dead,
                pm_dead,
                died_box,
                session,
                dead_eye,
                link_to,
                seat,
                seat_angles,
                seat_steer,
                hook_es,
                ci_seat_angles,
                veh_type,
                veh_motion,
                pers_cmd,
                linked_unsnapped,
                unseated,
                cursor_hint,
                cursor_hint_val,
                cursor_hint_string,
                head_icon,
                head_icon_team,
                damage,
                feedback,
                flame,
                last_hit,
                dead_yaw,
                pain_after_ms,
                aim_state,
                spawn_view,
                kick,
                gun_kick,
                aim,
                gun_offset,
                teleport_bit,
                spawn_count,
                viewlocked,
                viewlocked_ent,
                gunfx,
                mounted_on,
                firing,
                attacking,
                talking,
                ping,
                voted,
                compass_friend,
                identify,
                last_friend,
                friend_ping,
                compass_candidate,
                last_cmd_angles,
                contents,
                linked_solid,
                follow,
                own_view,
                spectate_flags,
                last_buttons,
                hud_cleared,
                respawned,
                dobj_ahead,
                spread_frac,
                stance_window_ms,
                max_speed,
                gravity,
                knockback,
                follow_wire,
                residue,
                end_frame_wire,
                ring_before_pain,
                end_frame_entity,
                frozen_command_time,
            } = after;
            // `$view` reads a field into something comparable; the marker
            // must differ from the connect's value for the check to bite.
            macro_rules! check {
                ($kept:literal, $f:ident) => {
                    check!($kept, $f, |v| format!("{v:?}"))
                };
                ($kept:literal, $f:ident, $view:expr) => {{
                    let view = $view;
                    let (m, f, a) = (view(&marked.$f), view(&fresh.$f), view(&$f));
                    let name = stringify!($f);
                    assert_ne!(m, f, "{name}: the marker reads as the connect's value");
                    if $kept {
                        assert_eq!(a, m, "{name} survives a spawn ({mode:?})");
                    } else {
                        assert_eq!(a, f, "{name} is cleared by a spawn ({mode:?})");
                    }
                }};
            }
            macro_rules! kept {
                ($($f:ident),* $(,)?) => { $(check!(true, $f);)* };
            }
            macro_rules! cleared {
                ($($f:ident),* $(,)?) => { $(check!(false, $f);)* };
            }
            kept!(
                body_ring,
                viewmodel_index,
                shellshock,
                assembly,
                dobj,
                view_lerp_start,
                movetype,
                footsteps_movetype,
                gunner_leaves,
                gunner_left,
                health,
                max_health,
                session,
                seat,
                seat_angles,
                seat_steer,
                hook_es,
                ci_seat_angles,
                pers_cmd,
                head_icon,
                head_icon_team,
                ping,
                voted,
                compass_candidate,
                own_view,
                spectate_flags,
                hud_cleared,
                dobj_ahead,
                stance_window_ms,
                max_speed,
                gravity,
                knockback,
                ring_before_pain,
                end_frame_entity,
            );
            check!(true, pose, |p: &crate::game::combat::BodyPose| p.legs);
            cleared!(
                ring,
                body_mark,
                body_parm,
                parm_mark,
                delta_angles,
                view_angles,
                was_airborne,
                strafing,
                gunner_tree,
                jumped,
                torso_cmds,
                jump_time,
                land_anim,
                dead,
                pm_dead,
                died_box,
                dead_eye,
                link_to,
                veh_type,
                veh_motion,
                unseated,
                cursor_hint,
                cursor_hint_val,
                cursor_hint_string,
                flame,
                last_hit,
                dead_yaw,
                pain_after_ms,
                aim_state,
                kick,
                gun_kick,
                aim,
                gun_offset,
                viewlocked,
                viewlocked_ent,
                gunfx,
                mounted_on,
                firing,
                attacking,
                talking,
                compass_friend,
                identify,
                last_friend,
                friend_ping,
                last_cmd_angles,
                follow,
                last_buttons,
                spread_frac,
                follow_wire,
                end_frame_wire,
                frozen_command_time,
            );
            check!(false, anim, |a: &vcod_common::animscript::AnimState| {
                (a.legs(), a.torso(), a.timers(0))
            });
            check!(false, damage, |d: &DamageAccum| (d.taken, d.from));
            check!(false, feedback, |d: &DamageFeedback| {
                (d.event, d.count, d.yaw, d.pitch)
            });
            check!(false, residue, |r: &Option<Residue>| r.is_some());
            // What the spawn writes rather than clears.
            let mut want = pmove::PlayerState::spawn(Vec3::from(origin), yaw);
            want.rules = marked.ps.rules;
            want.bg = marked.ps.bg;
            want.speed = match mode {
                PmType::Spectator => pmove::SPEED_SPECTATOR,
                _ => marked.max_speed as f32,
            };
            want.gravity = marked.gravity as f32;
            want.on_ground = marked.ps.rules.v15();
            assert_eq!(ps, want, "ps ({mode:?})");
            assert_eq!(pm_type, mode);
            assert_eq!(spawn_view, Some([0.0, yaw, 0.0]));
            assert_eq!(spawn_count, marked.spawn_count.wrapping_add(1));
            assert_eq!(teleport_bit, !marked.teleport_bit);
            assert!(respawned);
            let body = mode == PmType::Normal;
            assert_eq!(contents, if body { CONTENTS_BODY } else { 0 });
            let solid = if body {
                Body::pack_solid(ps.mins(), ps.maxs())
            } else {
                0
            };
            assert_eq!(linked_solid, solid);
            assert!(!linked_unsnapped);
        }
    }
}
