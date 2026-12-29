//! Playerstate `pm_type` values, entity `eType` values, `eFlags` /
//! `pm_flags` bits and the brush-model `solid`, shared by the server that
//! writes them and the client that reads them so both directions read one
//! definition.

/// `pm_type`. The `_LINKED` names are CoDExtended's
/// (docs/research/cod11-gsc-object-model.md, 23.2).
pub const PM_NORMAL: i32 = 0;
pub const PM_NORMAL_LINKED: i32 = 1;
pub const PM_NOCLIP: i32 = 2;
/// What `SpectatorThink` writes.
pub const PM_SPECTATOR: i32 = 4;
/// What `ClientEndFrame`'s third arm writes (map-cycle doc, 6.2); the dm
/// map-change capture's post-end traces read it.
pub const PM_INTERMISSION: i32 = 5;
/// Read off both retail deaths (combat doc, section 8).
pub const PM_DEAD: i32 = 6;
pub const PM_DEAD_LINKED: i32 = 7;

/// A player entity whose `pm_type` reads above 5, dead or dead and linked:
/// `BG_PlayerStateToEntityState` sets and clears it (0x2cda6..0x2cdb2).
pub const EF_DEAD: i32 = 0x1;
/// Stance bits; the two `eFlags` ones are exclusive. `pm_flags` 0x2 is a crouch latch
/// (`PlayerState::ducked`): prone from a crouch reads 3, from standing 1.
pub const EF_CROUCH: i32 = 0x20;
pub const EF_PRONE: i32 = 0x40;
/// The capsule bit: client prediction clips only entities that carry it.
pub const EF_CAPSULE: i32 = 0x10;
/// Flipped by every spawn, a spectator's and the intermission camera's too, and cleared at a level
/// boundary; a client stops interpolating when it changes (docs/research/cod11-map-cycle.md, 8.2).
/// The body queue flips it for each corpse it puts in a slot.
pub const EF_TELEPORT_BIT: i32 = 0x8;
/// In a snapshot's `snapFlags`, toggled by every map load and restart (cod11-map-cycle.md, 3
/// step 13 and 4 step 4).
pub const SNAPFLAG_SERVERCOUNT: u32 = 4;
/// A corpse cloned off a live player in the last 250 ms (UO: 0x400). Its death anim plays from the
/// top, and entering it replays its event ring.
pub const EF_CORPSE_FRESH: i32 = 0x800;
/// The mounted-gun bits by the gun's stance (turrets doc, 4.4 and 12.1);
/// `EF_MOUNTED` masks the pair.
pub const EF_MOUNTED: i32 = 0xC000;
pub const EF_MOUNTED_STAND: i32 = 0xC000;
pub const EF_MOUNTED_DUCK: i32 = 0x8000;
pub const EF_MOUNTED_PRONE: i32 = 0x4000;
/// Hides the model. Mirrors `hide()`'s `flags & 0x1000` every frame (game.mp 0x602bc).
pub const EF_NODRAW: i32 = 0x100;
/// On a turret entity: the server fired it this frame (turrets doc 6.3).
pub const EF_FIRING: i32 = 0x400;
/// `PmoveSingle` sets it on every cmd with the talk bit and clears it on
/// every other (cod15-movement.md 5, "The talk button"); UO's 0x20000.
pub const EF_TALK: i32 = 0x40000;
/// An `ET_PLAYER`'s `pingPlayer` bit (docs/research/cod11-hud-protocol.md,
/// "Compass friendlies").
pub const EF_PING: i32 = 0x80000;
/// The playerstate's copy of it for the `iCompassFriendInfo` teammate.
pub const EF_FRIEND_PING: i32 = 0x100000;
/// `ClientEndFrame` sets it on a client whose last cmd is over 1000 ms old
/// (game.mp 0x50e98).
pub const EF_DISCONNECTED: i32 = 0x1000;
/// `ps.eFlags`: this client has voted.
pub const EF_VOTED: i32 = 0x20000;

pub const PMF_PRONE: i32 = 0x1;
pub const PMF_DUCKED: i32 = 0x2;
/// The prone dive (`pmove::PlayerState::prone_dive`).
pub const PMF_PRONE_DIVE: i32 = 0x4;
/// A refused prone press or swing (`pmove::PlayerState::prone_blocked`).
pub const PMF_PRONE_BLOCKED: i32 = 0x8000;
/// Held jump, retail's 0x8 (set @0x2ec34, cleared @0x34135); the capture reads
/// `pm_flags` 0x40008 on the first airborne frame.
pub const PMF_JUMP_HELD: i32 = 0x8;
/// On a ladder: the ladder probe sets and clears it (game.mp.i386.so 0x336e8,
/// docs/research/cod11-combat.md 9.7).
pub const PMF_LADDER: i32 = 0x10;
/// Backpedalling, retail's 0x40. The anim selection reads this bit rather than
/// the usercmd, and both captures carry it at `run_back` and nowhere else.
pub const PMF_BACKWARDS_RUN: i32 = 0x40;
/// `PMF_RESPAWNED`: set by every spawn, cleared by the first live move without attack held
/// (docs/research/cod11-spectator-follow.md, 13).
pub const PMF_RESPAWNED: i32 = 0x800;
/// Set on a client that looks out of its own body, in neither spectator view
/// (docs/research/cod11-gsc-object-model.md, section 20).
pub const PMF_OWN_VIEW: i32 = 0x40000;
/// `pm_flags` on a frame copied from the followed client
/// (docs/research/cod11-spectator-follow.md).
pub const PMF_FOLLOW: i32 = 0x10000;
/// `pm_flags` on a follow the script asked for (`spectatorclient >= 0`).
pub const PMF_FORCED_FOLLOW: i32 = 0x20000;
/// Own view or a follow: the view rides that body (cgame 0x30038bbf,
/// docs/research/cod11-events-and-fx.md 7).
pub const PMF_VIEW_BODY: i32 = PMF_OWN_VIEW | PMF_FOLLOW;

/// 1.5's jump penalty (docs/research/cod15-movement.md), at its 1.5 place: 1.1 never sets 0x2000.
pub const PMF_JUMP_PENALTY: i32 = 0x2000;

/// 1.5-only state, held above 1.1's 19 bits so that a protocol 1 wire never carries it
/// (docs/research/cod15-protocol-diff.md, "pm_flags"). A spectator that may cycle whom it follows:
/// 1.5's 0x40000.
pub const PMF_MAY_CYCLE: i32 = 0x80000;
/// A following spectator that may leave to free flight: 1.5's 0x80000.
pub const PMF_MAY_FREE: i32 = 0x100000;
/// `disableWeapon`: 1.5's 0x100000.
pub const PMF_WEAPON_DISABLED: i32 = 0x200000;
/// 1.1's `pm_flags` field width.
const V1_PM_FLAGS_MASK: i32 = (1 << 19) - 1;

/// What a protocol 1 wire carries of vcod's `pm_flags`: everything but the
/// 1.5-only bits.
pub fn pm_flags_v1_wire(f: i32) -> i32 {
    f & V1_PM_FLAGS_MASK
}

/// The inverse of [`pm_flags_v6_to_v1`] plus the 1.5-only bits. An unforced follow may cycle, as
/// 1.5's `SpectatorClientEndFrame` (game.mp 0x39edd) sets it.
pub fn pm_flags_v1_to_v6(f: i32) -> i32 {
    const V6_OWN_VIEW: i32 = 0x20000;
    const V6_MAY_CYCLE: i32 = 0x40000;
    const V6_MAY_FREE: i32 = 0x80000;
    const V6_WEAPON_DISABLED: i32 = 0x100000;
    let mut out = f & 0xffff;
    if f & PMF_FOLLOW != 0 {
        out |= PMF_FOLLOW;
        if f & PMF_FORCED_FOLLOW == 0 {
            out |= V6_MAY_CYCLE;
        }
    }
    for (bit, v6) in [
        (PMF_OWN_VIEW, V6_OWN_VIEW),
        (PMF_MAY_CYCLE, V6_MAY_CYCLE),
        (PMF_MAY_FREE, V6_MAY_FREE),
        (PMF_WEAPON_DISABLED, V6_WEAPON_DISABLED),
    ] {
        if f & bit != 0 {
            out |= v6;
        }
    }
    out
}

/// Protocol 6 `pm_flags` in 1.1's layout (docs/research/cod15-protocol-diff.md, "pm_flags"):
/// 0x1..0x8000 keep their place, the view bits above were renumbered. On a follow, the cycle
/// permission is the absence of [`PMF_FORCED_FOLLOW`].
pub fn pm_flags_v6_to_v1(f: i32) -> i32 {
    const V6_OWN_VIEW: i32 = 0x20000;
    const V6_MAY_CYCLE: i32 = 0x40000;
    const V6_MAY_FREE: i32 = 0x80000;
    const V6_WEAPON_DISABLED: i32 = 0x100000;
    let mut out = f & 0xffff;
    let following = f & PMF_FOLLOW != 0;
    for (v6, bit) in [
        (V6_WEAPON_DISABLED, PMF_WEAPON_DISABLED),
        (V6_MAY_CYCLE, if following { 0 } else { PMF_MAY_CYCLE }),
        (V6_MAY_FREE, PMF_MAY_FREE),
    ] {
        if f & v6 != 0 {
            out |= bit;
        }
    }
    if f & PMF_FOLLOW != 0 {
        out |= PMF_FOLLOW;
        if f & V6_MAY_CYCLE == 0 {
            out |= PMF_FORCED_FOLLOW;
        }
    }
    if f & V6_OWN_VIEW != 0 {
        out |= PMF_OWN_VIEW;
    }
    out
}

/// Protocol 22's view and permission bits (docs/research/coduo-diff.md, section 11): 1.5's, two
/// places up, past sprinting and winded.
const V22_FOLLOW: i32 = 0x40000;
const V22_OWN_VIEW: i32 = 0x80000;
const V22_MAY_CYCLE: i32 = 0x100000;
const V22_MAY_FREE: i32 = 0x200000;
const V22_WEAPON_DISABLED: i32 = 0x400000;
const V22_SPRINT: i32 = 0x10000;
const V22_WINDED: i32 = 0x20000;
const V22_OVERHEATED: i32 = 0x800000;

/// UO's sprinting, winded and gunner-overheated bits (coduo-diff.md section 11), held above
/// protocol 22's 24 bits.
pub const PMF_SPRINT_V22: i32 = 0x0100_0000;
pub const PMF_WINDED_V22: i32 = 0x0200_0000;
pub const PMF_OVERHEATED_V22: i32 = 0x0400_0000;

/// Protocol 22 `pm_flags` in vcod's layout: 0x1..0x8000 as on 1.5, the
/// view bits as [`pm_flags_v6_to_v1`] reads 1.5's.
pub fn pm_flags_v22_to_v1(f: i32) -> i32 {
    const FOLLOW: i32 = V22_FOLLOW;
    const OWN_VIEW: i32 = V22_OWN_VIEW;
    const MAY_CYCLE: i32 = V22_MAY_CYCLE;
    let mut out = f & 0xffff;
    if f & V22_WEAPON_DISABLED != 0 {
        out |= PMF_WEAPON_DISABLED;
    }
    if f & (FOLLOW | MAY_CYCLE) == MAY_CYCLE {
        out |= PMF_MAY_CYCLE;
    }
    if f & V22_MAY_FREE != 0 {
        out |= PMF_MAY_FREE;
    }
    if f & FOLLOW != 0 {
        out |= PMF_FOLLOW;
        if f & MAY_CYCLE == 0 {
            out |= PMF_FORCED_FOLLOW;
        }
    }
    if f & OWN_VIEW != 0 {
        out |= PMF_OWN_VIEW;
    }
    for (v22, bit) in [
        (V22_SPRINT, PMF_SPRINT_V22),
        (V22_WINDED, PMF_WINDED_V22),
        (V22_OVERHEATED, PMF_OVERHEATED_V22),
    ] {
        if f & v22 != 0 {
            out |= bit;
        }
    }
    out
}

/// The inverse of [`pm_flags_v22_to_v1`], as [`pm_flags_v1_to_v6`] is of
/// 1.5's.
pub fn pm_flags_v1_to_v22(f: i32) -> i32 {
    let mut out = f & 0xffff;
    if f & PMF_FOLLOW != 0 {
        out |= V22_FOLLOW;
        if f & PMF_FORCED_FOLLOW == 0 {
            out |= V22_MAY_CYCLE;
        }
    }
    for (bit, v22) in [
        (PMF_OWN_VIEW, V22_OWN_VIEW),
        (PMF_MAY_CYCLE, V22_MAY_CYCLE),
        (PMF_MAY_FREE, V22_MAY_FREE),
        (PMF_WEAPON_DISABLED, V22_WEAPON_DISABLED),
        (PMF_SPRINT_V22, V22_SPRINT),
        (PMF_WINDED_V22, V22_WINDED),
        (PMF_OVERHEATED_V22, V22_OVERHEATED),
    ] {
        if f & bit != 0 {
            out |= v22;
        }
    }
    out
}

/// Protocol 22 `eFlags` in 1.1's layout: UO dropped 0x80 and moved every bit above it down one
/// (coduo-diff.md, section 11).
pub fn eflags_v22_to_v1(f: i32) -> i32 {
    (f & 0x7f) | ((f & !0x7f) << 1)
}

/// The inverse of [`eflags_v22_to_v1`]. 1.1's 0x80, the bit UO dropped,
/// has no place to go and nothing in vcod sets it.
pub fn eflags_v1_to_v22(f: i32) -> i32 {
    (f & 0x7f) | ((f >> 1) & !0x7f)
}

/// A player in a vehicle seat: UO's 0x100000 in 1.1's layout (coduo-diff.md 9). On a projectile's
/// explode it marks a vehicle hit.
pub const EF_IN_VEHICLE_V22: i32 = 0x200000;
/// A seated player turns with the hull: UO's 0x200000 in 1.1's layout. The mount sets it, a tank's
/// think clears it, a four-wheel's sets it unless `upmove` is held (uo cgame 0x30040580;
/// coduo-vehicles.md 5).
pub const EF_HULL_VIEW_V22: i32 = 0x400000;
/// UO's 0x400000, a rider popped out of the hatch (`G_VehiclePopOut`), in
/// 1.1's layout.
pub const EF_POPPED_OUT_V22: i32 = 0x800000;

/// `eType` values (CoDExtended's `entityType_t`; `ET_EVENTS` is in
/// `net::events`).
pub const ET_GENERAL: i32 = 0;
pub const ET_PLAYER: i32 = 1;
/// The client resolves the body model through `clientNum` on the roster
/// (`docs/research/clientstate-wire-format.md`).
pub const ET_CORPSE: i32 = 2;
/// An item, `index` its `bg_itemlist` row (a weapon's is its configstring 7
/// index).
pub const ET_ITEM: i32 = 3;
pub const ET_MISSILE: i32 = 4;
pub const ET_MOVER: i32 = 5;
pub const ET_PORTAL: i32 = 6;
pub const ET_INVISIBLE: i32 = 7;
/// A script model, `index` a model configstring index, or a
/// `script_brushmodel`, `index` its inline model number.
pub const ET_SCRIPTMOVER: i32 = 8;
/// A `playLoopedFx` effect (game.mp 0x5b536): `scale` is the effect id, `origin2` the forward,
/// `angles2` the cull distance and the period in ms (docs/research/cod11-events-and-fx.md 2).
pub const ET_FX: i32 = 10;
/// A mounted MG (`misc_mg42`, `misc_turret`), read off the traces: CoDExtended's `entityType_t`
/// lacks it.
pub const ET_TURRET: i32 = 11;

/// United Offensive's own entity types (docs/research/coduo-diff.md, section 8), which 1.1 spends
/// on event entities. A vehicle travels in the second entity table.
pub const ET_SOUND_BLEND_V22: i32 = 9;
pub const ET_VEHICLE_V22: i32 = 12;
pub const ET_VEHICLE_CORPSE_V22: i32 = 13;
pub const ET_VEHICLE_COLLMAP_V22: i32 = 14;
pub const ET_VEHICLE_OWNER_ICON_V22: i32 = 15;

/// `solid` of a brush model: `SV_LinkEntity` (cod_lnxded 0x80908da) stores it whatever the
/// contents, so a `notSolid()` one keeps it (docs/research/cod11-movers.md 14).
pub const SOLID_BMODEL: i32 = 0xff_ffff;

/// `sessionTeam` and `clientState.team`, 2 bits (`docs/research/clientstate-wire-format.md`).
pub const TEAM_NONE: i32 = 0;
pub const TEAM_AXIS: i32 = 1;
pub const TEAM_ALLIES: i32 = 2;
pub const TEAM_SPECTATOR: i32 = 3;

/// A script's `sessionteam`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
#[repr(i32)]
pub enum Team {
    #[default]
    None = TEAM_NONE,
    Axis = TEAM_AXIS,
    Allies = TEAM_ALLIES,
    Spectator = TEAM_SPECTATOR,
}

impl Team {
    /// The team a script names, in retail's exact spelling. A caller says what any other text is.
    pub fn from_script(s: &str) -> Option<Team> {
        Some(match s {
            "none" => Team::None,
            "axis" => Team::Axis,
            "allies" => Team::Allies,
            "spectator" => Team::Spectator,
            _ => return None,
        })
    }

    /// `clientState.team`.
    pub const fn wire(self) -> i32 {
        self as i32
    }
}

/// On `legsAnim`, `torsoAnim` and `ps.weapAnim`: every `set_anim` flips it, a repeat of the same
/// clip included. The index is the low 9 bits.
pub const ANIM_TOGGLEBIT: i32 = 512;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v6_pm_flags_land_on_v1_bits() {
        let map = pm_flags_v6_to_v1;
        // A live player, standing and sighted: 1.5's own-view bit is 0x20000.
        assert_eq!(map(0x20000 | 0x20), PMF_OWN_VIEW | 0x20);
        // Crouched after a jump: the jump-penalty bit keeps its place.
        assert_eq!(
            map(0x20000 | 0x2000 | PMF_DUCKED),
            PMF_OWN_VIEW | PMF_JUMP_PENALTY | PMF_DUCKED
        );
        // Following, free to cycle and to fly: a follow that may leave.
        assert_eq!(
            map(PMF_FOLLOW | 0x40000 | 0x80000),
            PMF_FOLLOW | PMF_MAY_FREE
        );
        // Following where the script holds the view.
        assert_eq!(map(PMF_FOLLOW), PMF_FOLLOW | PMF_FORCED_FOLLOW);
        // A free spectator keeps its permission; `disableWeapon` too.
        assert_eq!(map(0x40000), PMF_MAY_CYCLE);
        assert_eq!(map(0x20000 | 0x100000), PMF_OWN_VIEW | PMF_WEAPON_DISABLED);
    }

    #[test]
    fn v1_pm_flags_land_on_v6_bits() {
        let map = pm_flags_v1_to_v6;
        assert_eq!(map(PMF_OWN_VIEW | PMF_DUCKED), 0x20000 | PMF_DUCKED);
        assert_eq!(map(PMF_FOLLOW | PMF_FORCED_FOLLOW), PMF_FOLLOW);
        assert_eq!(
            map(PMF_FOLLOW | PMF_MAY_FREE),
            PMF_FOLLOW | 0x40000 | 0x80000
        );
        assert_eq!(map(PMF_MAY_CYCLE), 0x40000);
        assert_eq!(map(PMF_OWN_VIEW | PMF_WEAPON_DISABLED), 0x20000 | 0x100000);
        // Every 1.1 value survives the round trip.
        for f in [0x40000, 0x40003, 0x10000, 0x30000, 0x40800, 0x4c010, 0x8000] {
            assert_eq!(pm_flags_v6_to_v1(map(f)), f, "{f:#x}");
        }
        // So do the permissions.
        for f in [
            PMF_MAY_CYCLE,
            PMF_MAY_CYCLE | PMF_MAY_FREE,
            PMF_FOLLOW | PMF_MAY_FREE,
        ] {
            assert_eq!(pm_flags_v6_to_v1(map(f)), f, "{f:#x}");
        }
    }

    #[test]
    fn the_v1_wire_drops_the_v6_only_bits() {
        let f = PMF_OWN_VIEW | PMF_MAY_CYCLE | PMF_MAY_FREE | PMF_WEAPON_DISABLED | 0x8;
        assert_eq!(pm_flags_v1_wire(f), PMF_OWN_VIEW | 0x8);
    }

    #[test]
    fn v22_flags_land_on_v1_bits() {
        // The live captures: a free spectator 0x100000, a spawned player's
        // own view 0x80000 (coduo-diff.md 11).
        assert_eq!(pm_flags_v22_to_v1(0x100000), PMF_MAY_CYCLE);
        assert_eq!(
            pm_flags_v22_to_v1(0x80000 | PMF_DUCKED),
            PMF_OWN_VIEW | PMF_DUCKED
        );
        // Sprinting, winded and overheated have no 1.1 bit; vcod keeps
        // them above the wire's 24.
        assert_eq!(
            pm_flags_v22_to_v1(0x80000 | 0x10000 | 0x20000 | 0x800000),
            PMF_OWN_VIEW | PMF_SPRINT_V22 | PMF_WINDED_V22 | PMF_OVERHEATED_V22
        );
        assert_eq!(pm_flags_v22_to_v1(0x40000), PMF_FOLLOW | PMF_FORCED_FOLLOW);
        assert_eq!(pm_flags_v22_to_v1(0x40000 | 0x100000), PMF_FOLLOW);
        assert_eq!(pm_flags_v22_to_v1(0x300000), PMF_MAY_CYCLE | PMF_MAY_FREE);
        for f in [
            PMF_MAY_CYCLE | PMF_MAY_FREE,
            PMF_FOLLOW | PMF_MAY_FREE,
            PMF_FOLLOW,
            PMF_FOLLOW | PMF_FORCED_FOLLOW,
            PMF_OWN_VIEW | PMF_DUCKED,
            PMF_OWN_VIEW | PMF_SPRINT_V22 | PMF_WINDED_V22,
        ] {
            assert_eq!(pm_flags_v22_to_v1(pm_flags_v1_to_v22(f)), f, "{f:#x}");
        }

        let map = eflags_v22_to_v1;
        // A standing player reads 16 on both, crouched and prone keep their place.
        assert_eq!(
            map(0x10 | EF_CROUCH | EF_PRONE | EF_TELEPORT_BIT),
            0x10 | EF_CROUCH | EF_PRONE | EF_TELEPORT_BIT
        );
        assert_eq!(map(0x80), EF_NODRAW);
        assert_eq!(map(0x200), EF_FIRING);
        assert_eq!(map(0x6000), EF_MOUNTED);
        assert_eq!(map(0x20000), EF_TALK);
        assert_eq!(map(0x40000), EF_PING);
        assert_eq!(map(0x80000), EF_FRIEND_PING);
        assert_eq!(map(0x100000), EF_IN_VEHICLE_V22);
    }
}
