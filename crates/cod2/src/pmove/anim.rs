//! The anims pmove writes into the playerstate (docs/research/cod2-player-anims.md 9):
//! `PM_Footsteps`' `BG_AnimScriptAnimation` calls, the jump and land `BG_AnimScriptEvent`s, and
//! `BG_ExecuteCommand`'s channel rule. Without an [`AnimInput`] only the timers run down, as
//! `PM_DropTimers` does on every arm.

use anyhow::Result;
use vcod_common::animscript::{AnimRef, Clause, CondKind, Condition};
use vcod_common::animtree::PlayerAnims;
use vcod_common::asset_source::AssetSource;

use super::{ENTITYNUM_NONE, PlayerState, Pmove, ef, pm_type, pmf};

/// `legsAnim`/`torsoAnim`'s restart toggle (`^ 0x200`, `BG_ExecuteCommand`).
pub const ANIM_TOGGLEBIT: i32 = 0x200;

/// `animMoveTypesStr` (0x81848c0), lowercased as the script spells its
/// blocks; the index is the `MOVETYPE` condition's value.
pub const MOVETYPES: [&str; 41] = [
    "** unused **",
    "idle",
    "idlecr",
    "idleprone",
    "walk",
    "walkbk",
    "walkcr",
    "walkcrbk",
    "walkprone",
    "walkpronebk",
    "run",
    "runbk",
    "runcr",
    "runcrbk",
    "turnright",
    "turnleft",
    "turnrightcr",
    "turnleftcr",
    "climbup",
    "climbdown",
    "mantle_root",
    "mantle_up_57",
    "mantle_up_51",
    "mantle_up_45",
    "mantle_up_39",
    "mantle_up_33",
    "mantle_up_27",
    "mantle_up_21",
    "mantle_over_high",
    "mantle_over_mid",
    "mantle_over_low",
    "flinch_forward",
    "flinch_backward",
    "flinch_left",
    "flinch_right",
    "stumble_forward",
    "stumble_backward",
    "stumble_walk_forward",
    "stumble_walk_backward",
    "stumble_crouch_forward",
    "stumble_crouch_backward",
];

/// The movetypes `PM_Footsteps` asks for, indices into [`MOVETYPES`].
pub mod movetype {
    pub const IDLE: u8 = 1;
    pub const IDLECR: u8 = 2;
    pub const IDLEPRONE: u8 = 3;
    pub const WALK: u8 = 4;
    pub const WALKBK: u8 = 5;
    pub const WALKCR: u8 = 6;
    pub const WALKCRBK: u8 = 7;
    pub const WALKPRONE: u8 = 8;
    pub const WALKPRONEBK: u8 = 9;
    pub const RUN: u8 = 10;
    pub const RUNBK: u8 = 11;
    pub const RUNCR: u8 = 12;
    pub const RUNCRBK: u8 = 13;
    pub const CLIMBUP: u8 = 18;
    pub const CLIMBDOWN: u8 = 19;
    pub const FLINCH_FORWARD: u8 = 31;
    pub const FLINCH_BACKWARD: u8 = 32;
    pub const FLINCH_LEFT: u8 = 33;
    pub const FLINCH_RIGHT: u8 = 34;
    pub const STUMBLE_FORWARD: u8 = 35;
    pub const STUMBLE_BACKWARD: u8 = 36;
    pub const STUMBLE_WALK_FORWARD: u8 = 37;
    pub const STUMBLE_WALK_BACKWARD: u8 = 38;
    pub const STUMBLE_CROUCH_FORWARD: u8 = 39;
    pub const STUMBLE_CROUCH_BACKWARD: u8 = 40;
}

/// The flinch a hit `flinch_yaw` degrees off the view plays (Linux
/// 0x80e5672, the bounds rodata 0x8155088..0x8155098): ahead within 45,
/// then left, behind and right by quadrant.
fn flinch(flinch_yaw: i32) -> u8 {
    use movetype::*;
    let mut yaw = flinch_yaw as f32;
    if yaw < 0.0 {
        yaw += 360.0;
    }
    if !(45.0..315.0).contains(&yaw) {
        FLINCH_FORWARD
    } else if yaw < 135.0 {
        FLINCH_LEFT
    } else if yaw < 225.0 {
        FLINCH_BACKWARD
    } else {
        FLINCH_RIGHT
    }
}

/// The script events pmove raises, by their name in `animEventTypesStr` (0x8184a20).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    FireWeapon,
    DropWeapon,
    RaiseWeapon,
    Reload,
    MeleeAttack,
    Jump,
    JumpBk,
    Land,
    ProneToCrouch,
    StandToCrouch,
    CrouchToStand,
    ProneToStand,
}

impl Event {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Event::FireWeapon => "fireweapon",
            Event::DropWeapon => "dropweapon",
            Event::RaiseWeapon => "raiseweapon",
            Event::Reload => "reload",
            Event::MeleeAttack => "meleeattack",
            Event::Jump => "jump",
            Event::JumpBk => "jumpbk",
            Event::Land => "land",
            Event::ProneToCrouch => "prone_to_crouch",
            Event::StandToCrouch => "stand_to_crouch",
            Event::CrouchToStand => "crouch_to_stand",
            Event::ProneToStand => "prone_to_stand",
        }
    }

    /// The takeoff a cmd's forward key picks (`(char)cmd.forwardmove < 0`).
    pub(crate) fn takeoff(forward_move: i8) -> Event {
        if forward_move < 0 {
            Event::JumpBk
        } else {
            Event::Jump
        }
    }
}

/// `STRAFING`'s values (0x8184be0).
const STRAFING: [&str; 3] = ["not", "left", "right"];

/// What the anim calls read off the paks: the animtree's wire index with the
/// script (`BG_LoadAnim`, through vcod-common's `PlayerAnims`), and the
/// `playerAnimType` names (`mp/playeranimtypes.txt`).
pub struct AnimTable {
    pub anims: PlayerAnims,
    pub anim_types: Vec<String>,
}

impl AnimTable {
    pub fn load(fs: &dyn AssetSource) -> Result<AnimTable> {
        let anim_types = fs
            .read("mp/playeranimtypes.txt")
            .map(|t| crate::weapon::player_anim_types(&vcod_common::text::latin1(&t)))
            .unwrap_or_default();
        Ok(AnimTable {
            anims: PlayerAnims::load(fs)?,
            anim_types: anim_types.iter().map(|s| s.to_ascii_lowercase()).collect(),
        })
    }

    pub fn index(&self, name: &str) -> Option<i32> {
        self.anims.wire_of(name)
    }
}

/// What one cmd's anim calls read beside the playerstate: the held weapon's `playerAnimType` and
/// `weaponClass` (`WeaponDef` +0x74 and +0x7c, conditions 0 and 1, Mac 0x182666), and the game's
/// `rand() % n` the clause picks draw, `None` picking the first (a client's prediction).
#[derive(Clone, Copy)]
pub struct AnimInput<'a> {
    pub table: &'a AnimTable,
    pub player_anim_type: i32,
    pub weapon_class: i32,
    pub pick: Option<&'a dyn Fn(usize) -> usize>,
}

/// A body's values of the conditions (`animConditionsTable` 0x8184c60).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Conditions {
    player_anim_type: i32,
    weapon_class: i32,
    movetype: u8,
    strafing: u8,
    mounted: bool,
    firing: bool,
    sighted: bool,
}

impl Conditions {
    pub fn of(ps: &PlayerState, buttons: i32, input: &AnimInput) -> Conditions {
        Conditions {
            player_anim_type: input.player_anim_type,
            weapon_class: input.weapon_class,
            movetype: ps.anim_movetype,
            strafing: ps.anim_strafing,
            mounted: ps.e_flags & ef::TURRET != 0,
            firing: buttons & super::button::ATTACK != 0,
            // The code reads `eFlags` 0x40000 (Linux 0x80d9a1c), which no store puts on a
            // playerstate; retail's clauses go `ads` exactly while `pm_flags` 0x40 is up.
            sighted: ps.pm_flags & pmf::SIGHT != 0,
        }
    }
}

/// `PLAYERANIMTYPE`, `WEAPONCLASS` and `MOVETYPE` are bit sets over their names, `MOUNTED`,
/// `FIRING`, `WEAPON_POSITION` and `STRAFING` one value each; both read as "the current name is
/// listed".
fn holds(has: &Conditions, table: &AnimTable, c: &Condition) -> bool {
    let listed = |name: &str| c.values.iter().any(|v| v == name);
    let named = |names: &[&str], i: i32| names.get(i as usize).is_some_and(|n| listed(n));
    match &c.kind {
        CondKind::WeaponClass => named(&crate::weapon::WEAPON_CLASSES, has.weapon_class),
        CondKind::Movetype => named(&MOVETYPES, i32::from(has.movetype)),
        // 1 under a turret's stance bits, the only value past `** UNUSED **`.
        CondKind::Mounted => has.mounted && listed("mg42"),
        CondKind::Firing => has.firing,
        CondKind::WeaponPosition => listed(if has.sighted { "ads" } else { "hip" }),
        CondKind::Strafing => named(&STRAFING, i32::from(has.strafing)),
        CondKind::Unknown(k) if k == "playeranimtype" => table
            .anim_types
            .get(has.player_anim_type as usize)
            .is_some_and(|n| listed(n)),
        _ => false,
    }
}

/// The first clause whose conditions all hold: the file's own rule.
fn matching<'b>(has: &Conditions, table: &AnimTable, clauses: &'b [Clause]) -> Option<&'b Clause> {
    clauses
        .iter()
        .find(|cl| cl.conditions.iter().all(|c| holds(has, table, c)))
}

/// A clause's commands (`animScriptCommand_t`): line `i` is its `i`-th legs
/// and `i`-th torso anim, a `both` line one command on both channels.
fn commands(clause: &Clause) -> usize {
    clause.legs.len().max(clause.torso.len())
}

/// One channel of `BG_ExecuteCommand` (Mac 0x186baa): a channel whose timer
/// reads 50 or more keeps its anim unless forced; a continuing call leaves
/// the anim playing alone; anything else flips the toggle.
fn set_channel(
    anim: &mut i32,
    timer: &mut i32,
    index: i32,
    duration: i32,
    (set_timer, is_continue, force): (bool, bool, bool),
) {
    if *timer >= 50 && !force {
        return;
    }
    if is_continue && index == *anim & !ANIM_TOGGLEBIT {
        // A looping anim's timer is renewed here; no caller both sets the
        // timer and continues.
        return;
    }
    *anim = index | ((*anim & ANIM_TOGGLEBIT) ^ ANIM_TOGGLEBIT);
    if set_timer {
        *timer = duration;
    }
}

/// Command `n`'s duration: the line's, else the anim's own (`BG_ParseCommands`), the clip's ms
/// floored at 500 (not measured), plus 50.
fn duration(table: &AnimTable, clause: &Clause, n: usize) -> i32 {
    let first = clause.legs.get(n).or(clause.torso.get(n));
    first.map_or(0, |a: &AnimRef| {
        a.duration_ms.map_or_else(
            || table.anims.length_ms(&a.name).unwrap_or(0).max(500) as i32,
            |d| d as i32,
        )
    }) + 50
}

/// `BG_ExecuteCommand`: a `both` line puts its anim on the legs and no anim (0) on the torso.
fn execute(
    ps: &mut PlayerState,
    table: &AnimTable,
    clause: &Clause,
    n: usize,
    flags: (bool, bool, bool),
) {
    let legs = clause.legs.get(n);
    let torso = clause.torso.get(n);
    let duration = duration(table, clause, n);
    if let Some(a) = legs
        && let Some(i) = table.index(&a.name)
    {
        set_channel(&mut ps.legs_anim, &mut ps.legs_timer, i, duration, flags);
        if a.both {
            set_channel(&mut ps.torso_anim, &mut ps.torso_timer, 0, duration, flags);
            return;
        }
    }
    if let Some(a) = torso
        && let Some(i) = table.index(&a.name)
    {
        set_channel(&mut ps.torso_anim, &mut ps.torso_timer, i, duration, flags);
    }
}

/// `BG_AnimScriptAnimation(ps, COMBAT, movetype, 1)` (Mac 0x1873d2): the first matching clause's
/// command, picked by `clientNum`; it sets no timer. Returns whether one matched. `RELAXED` and
/// `ALERT`, which retail falls back to, are empty in the stock script.
fn animation(pm: &mut Pmove, input: &AnimInput, movetype: u8) -> bool {
    if pm.ps.pm_type >= pm_type::DEAD {
        return false;
    }
    let table = input.table;
    let Some(block) = table
        .anims
        .script
        .state("combat")
        .and_then(|b| b.iter().find(|b| b.name == MOVETYPES[movetype as usize]))
    else {
        return false;
    };
    let Some(clause) = matching(
        &Conditions::of(pm.ps, pm.cmd.buttons, input),
        table,
        &block.clauses,
    ) else {
        return false;
    };
    let n = commands(clause);
    if n == 0 {
        return false;
    }
    pm.ps.anim_movetype = movetype;
    let pick = pm.ps.client_num as usize % n;
    execute(pm.ps, table, clause, pick, (false, true, false));
    true
}

/// `Mantle_Move`'s `BG_AnimScriptAnimation(ps, COMBAT, slot + 20, 1)`
/// (0x80de260): the mantle anim slot's movetype (`MOVETYPES[20 + slot]`).
pub(crate) fn mantle(pm: &mut Pmove, slot: usize) {
    if let Some(input) = pm.anim {
        animation(pm, &input, (20 + slot) as u8);
    }
}

/// A pmove event: [`script_event`] off the cmd's buttons, its pick off
/// the input's draw (the events pmove raises list one command, but the
/// draw is made: cod2-combat.md 9.6).
pub(crate) fn event(pm: &mut Pmove, event: Event, is_continue: bool, force: bool) {
    if let Some(input) = pm.anim {
        script_event(
            pm.ps,
            pm.cmd.buttons,
            &input,
            event.name(),
            |n| input.pick.map_or(0, |p| p(n)),
            (is_continue, force),
        );
    }
}

/// `BG_AnimScriptEvent` (Mac 0x18729a) for the event block named `event` (lowercase); `pick` is
/// retail's `rand() % n`. Only `death` runs for a body past `pm_type` 5.
pub fn script_event(
    ps: &mut PlayerState,
    buttons: i32,
    input: &AnimInput,
    event: &str,
    pick: impl FnOnce(usize) -> usize,
    (is_continue, force): (bool, bool),
) {
    if event != "death" && ps.pm_type >= pm_type::DEAD {
        return;
    }
    let table = input.table;
    let Some(clause) = event_clause(&Conditions::of(ps, buttons, input), table, event) else {
        return;
    };
    let n = commands(clause);
    if n == 0 {
        return;
    }
    let k = pick(n).min(n - 1);
    execute(ps, table, clause, k, (true, is_continue, force));
}

/// The clause of the event block named `event` that `has` picks.
fn event_clause<'t>(has: &Conditions, table: &'t AnimTable, event: &str) -> Option<&'t Clause> {
    matching(has, table, &table.anims.script.event(event)?.clauses)
}

/// The commands [`script_event`] could pick for `event`, each as its legs anim (0 for none) and
/// duration; no more than eight.
pub fn event_choices(has: &Conditions, table: &AnimTable, event: &str) -> Vec<(i32, i32)> {
    let Some(clause) = event_clause(has, table, event) else {
        return Vec::new();
    };
    (0..commands(clause).min(8))
        .map(|n| {
            let legs = clause.legs.get(n).and_then(|a| table.index(&a.name));
            (legs.unwrap_or(0), duration(table, clause, n))
        })
        .collect()
}

/// `PM_Footsteps`' anim half (0x80e572c, Mac 0x6ed5c), called once `xyspeed` is measured. Inside
/// `stumble_time` of a hit a standing idle flinches by `flinchYaw` and a standing or crouched move
/// stumbles. `player_turnAnims` registers 0, so no turn anim.
pub(crate) fn footsteps(pm: &mut Pmove) {
    use movetype::*;
    let Some(input) = pm.anim else {
        return;
    };
    let ps = &*pm.ps;
    if ps.e_flags & ef::TURRET != 0 {
        let m = if ps.pm_flags & pmf::PRONE != 0 {
            IDLEPRONE
        } else if ps.pm_flags & pmf::DUCKED != 0 {
            IDLECR
        } else {
            IDLE
        };
        animation(pm, &input, m);
        return;
    }
    // `viewHeightTarget` 40 crouches and 11 lies down, the `pm_flags`
    // stance bits' values (2 and 1).
    let stance: u32 = match ps.view_height_target {
        super::VIEW_CROUCH => 2,
        super::VIEW_PRONE => 1,
        _ => 0,
    };
    let idle = match stance {
        1 => IDLEPRONE,
        2 => IDLECR,
        _ => IDLE,
    };
    if ps.ground_entity_num == ENTITYNUM_NONE && ps.pm_type != pm_type::NORMAL_LINKED {
        if ps.pm_flags & pmf::LADDER != 0 {
            if pm.cmd.server_time - ps.jump_time < 300 {
                return;
            }
            let m = if ps.velocity.z < 0.0 {
                CLIMBDOWN
            } else {
                CLIMBUP
            };
            animation(pm, &input, m);
        }
        if stance == pm.ps.pm_flags & (pmf::PRONE | pmf::DUCKED) {
            return;
        }
    }
    let ps = &*pm.ps;
    let stumble = ps.damage_timer > (ps.damage_duration - pm.rules.stumble_time).max(0);
    if pm.xyspeed < pm.rules.move_threshold || ps.pm_type == pm_type::NORMAL_LINKED {
        if stance == 0 && stumble {
            animation(pm, &input, flinch(ps.flinch_yaw));
            return;
        }
        if !animation(pm, &input, idle) {
            let m = match (stance, stumble) {
                (2, _) => IDLECR,
                (_, true) => FLINCH_FORWARD,
                _ => IDLE,
            };
            animation(pm, &input, m);
        }
        return;
    }
    let (fm, rm) = (pm.cmd.forward_move, pm.cmd.right_move);
    if fm != 0 {
        pm.ps.anim_strafing = 0;
    } else if rm != 0 {
        pm.ps.anim_strafing = if rm < 1 { 1 } else { 2 };
    }
    let ps = &*pm.ps;
    let sighted = ps.pm_flags & pmf::SIGHT_WALK != 0 || ps.leanf != 0.0;
    let back = ps.pm_flags & pmf::BACKWARDS_RUN != 0;
    let m = match (stance, back, sighted, stumble) {
        (1, true, _, _) => WALKPRONEBK,
        (1, false, _, _) => WALKPRONE,
        (2, true, _, true) => STUMBLE_CROUCH_BACKWARD,
        (2, false, _, true) => STUMBLE_CROUCH_FORWARD,
        (2, true, true, _) => WALKCRBK,
        (2, true, false, _) => RUNCRBK,
        (2, false, true, _) => WALKCR,
        (2, false, false, _) => RUNCR,
        (_, true, true, true) => STUMBLE_WALK_BACKWARD,
        (_, true, false, true) => STUMBLE_BACKWARD,
        (_, false, true, true) => STUMBLE_WALK_FORWARD,
        (_, false, false, true) => STUMBLE_FORWARD,
        (_, true, true, false) => WALKBK,
        (_, true, false, false) => RUNBK,
        (_, false, true, false) => WALK,
        (_, false, false, false) => RUN,
    };
    let moved = animation(pm, &input, m);
    if fm != 0 || rm != 0 {
        if !moved {
            animation(pm, &input, IDLE);
        }
        return;
    }
    // No key held, under 120 (rodata 0x8155104): a crouched or prone body takes its idle, a
    // standing one keeps the move clip.
    if pm.xyspeed > 120.0 {
        return;
    }
    let held = match stance {
        0 => moved,
        _ => animation(pm, &input, idle),
    };
    if !held {
        animation(pm, &input, if stumble { FLINCH_FORWARD } else { IDLE });
    }
}
