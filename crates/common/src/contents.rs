//! The contents and surface bits and the trace masks of all four games, once: `surfaceparm`s off
//! CoD2's material compiler (Mac `.data` 0x348820; cod2-d3dbsp-format.md, "Contents and surface
//! flags") and CoD1's census (bsp-ibsp59-format.md, "Content flags"). The xmodel collision surfaces
//! carry the same bits.
//!
//! A mask that differs between the games lives in its game's module.

pub const CONTENTS_SOLID: u32 = 0x1;
pub const CONTENTS_FOLIAGE: u32 = 0x2;
/// CoD1's brushless terrain, the one collidable material word without SOLID or PLAYERCLIP.
pub const CONTENTS_TERRAIN: u32 = 0x4;
/// Window panes and lamp glass on xmodels. In the player mask, so a player stops at a window; CoD1's
/// bullet does not.
pub const CONTENTS_GLASS: u32 = 0x10;
pub const CONTENTS_WATER: u32 = 0x20;
/// United Offensive's vehicle clip brushes.
pub const CONTENTS_VEHICLE_CLIP: u32 = 0x200;
pub const CONTENTS_SKY: u32 = 0x800;
pub const CONTENTS_PLAYERCLIP: u32 = 0x1_0000;
/// `mantleOn` and `mantleOver`.
pub const CONTENTS_MANTLE: u32 = 0x100_0000;
/// A player's own contents; no material carries it.
pub const CONTENTS_BODY: u32 = 0x200_0000;
/// What `player_die` leaves of it.
pub const CONTENTS_CORPSE: u32 = 0x400_0000;
/// The mask `G_RunItem` (game.mp 0x4ec47) hands `trap_PointContents` before it frees a landing item
/// (cod11-items.md 8). No stock CoD1 material carries it.
pub const CONTENTS_NODROP: u32 = 0x8000_0000;

pub const SURF_NODAMAGE: u32 = 0x1;
/// No stock CoD1 map carries it (cod11-mantle.md, "Slick ground").
pub const SURF_SLICK: u32 = 0x2;
pub const SURF_SKY: u32 = 0x4;
/// pmove grabs ladders from trace hits that carry it.
pub const SURF_LADDER: u32 = 0x8;
pub const SURF_NOIMPACT: u32 = 0x10;
pub const SURF_NOMARKS: u32 = 0x20;
/// Such a surface stops a CoD4 round.
pub const SURF_NOPENETRATE: u32 = 0x100;
/// Silences footsteps and landings.
pub const SURF_NOSTEPS: u32 = 0x2000;
pub const SURF_MANTLE_ON: u32 = 0x200_0000;
pub const SURF_MANTLE_OVER: u32 = 0x400_0000;
/// The sound material's bits, 20-24.
pub const SURF_MATERIAL_MASK: u32 = 0x1f0_0000;
/// The sound material a body reads.
pub const SURF_FLESH: u32 = 7 << 20;
pub const SURF_GLASS: u32 = 9 << 20;

/// A live player's `pm->tracemask` in every game (cod11-mantle.md, "The player is a capsule"):
/// SOLID, GLASS, PLAYERCLIP, BODY and 0x800000, which no material carries.
pub const MASK_PLAYERSOLID: u32 = 0x281_0011;
/// A dead player's, and `BG_CheckProneValid`'s: the live mask without BODY.
pub const MASK_DEADSOLID: u32 = 0x81_0011;
/// `sightTracePassed`'s in CoD2 (0x8113b0c) and CoD4 (0x80c01de).
pub const MASK_SIGHT: u32 = 0x280_1803;

pub mod cod1 {
    /// `Bullet_Fire_Extended`'s (game.mp 0x78890): SOLID, GLASS, WATER, 0x2000 (the kerb and floor
    /// brushes' 0x2080 word), BODY and 0x800000. No PLAYERCLIP: a masked wire fence stops a player
    /// and not a bullet.
    pub const MASK_SHOT: u32 = 0x280_2031;
    /// `CanDamage`'s (0x5a098) for a blast's five probes: the shot mask with 0x80 for 0x20.
    pub const MASK_BLAST: u32 = 0x280_2091;
}

pub mod cod2 {
    /// `Bullet_Fire_Extended`'s and `Melee_Trace`'s `G_LocationalTrace` mask: SOLID, GLASS, WATER,
    /// SKY, 0x2000, BODY and 0x800000.
    pub const MASK_SHOT: u32 = 0x280_2831;
    /// `CanDamage`'s blast probes: the shot mask with 0x80 for WATER and no BODY.
    pub const MASK_BLAST: u32 = 0x80_2891;
}

pub mod cod4 {
    /// `Bullet_Trace`'s: CoD2's with 0x4000 (cod4-combat.md 5.3).
    pub const MASK_SHOT: u32 = 0x280_6831;
    /// A grenade's clip mask (`G_InitGrenadeEntity`, MP), and the melee's (0x80a2417, 0x80a25a0).
    pub const MASK_GRENADE: u32 = 0x280_6891;
    /// `CG_ScanForCrosshairEntity`'s (`iw3mp.exe` 0x42dbf0) and the names' over heads.
    pub const MASK_CROSSHAIR: u32 = 0x280_3001;
}
