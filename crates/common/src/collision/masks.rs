//! Contains routines ported from the Quake III Arena GPL source, Copyright (C) 1999-2005 Id Software, Inc..
//! See NOTICE.
//!
//! The contents, surface and trace mask bits.

/// Shared with the xmodel collision surfaces, which use the same bits.
pub const CONTENTS_SOLID: u32 = 0x1;
/// Window panes and lamp glass on xmodels. In retail's player mask, so a player stops at a window
/// and a bullet does not (docs/research/bsp-ibsp59-format.md, "Content flags").
pub const CONTENTS_GLASS: u32 = 0x10;
pub(super) const CONTENTS_PLAYERCLIP: u32 = 0x10000;
/// Census-proven water bit: docs/research/bsp-ibsp59-format.md, "Content flags".
pub const CONTENTS_WATER: u32 = 0x20;
/// The mask `G_RunItem` (game.mp 0x4ec47) hands `trap_PointContents` before
/// it frees a landing item (docs/research/cod11-items.md, section 8). No
/// stock material carries the bit.
pub const CONTENTS_NODROP: u32 = 0x8000_0000;
/// Ladder-climb flag on brush materials; pmove grabs ladders from trace hits carrying it.
pub const SURF_LADDER: u32 = 0x8;
/// `surfaceparm slick` (CoDMP.exe surfaceparm table, 0x571a40); no stock map
/// carries it (docs/research/cod11-mantle.md, "Slick ground").
pub const SURF_SLICK: u32 = 0x2;
/// Brushless terrain is the one collidable material word without SOLID or
/// PLAYERCLIP (bsp-ibsp59-format.md, "Content flags").
pub(super) const CONTENTS_TERRAIN: u32 = 0x4;

/// `pm->tracemask` of a live player (docs/research/cod11-mantle.md, "The player is a capsule"):
/// SOLID, GLASS, PLAYERCLIP and two bits (0x800000, 0x2000000) no stock material carries.
pub const MASK_PLAYERSOLID: u32 = 0x2810011;
/// `Bullet_Fire_Extended`'s (game.mp 0x78890): SOLID, GLASS, WATER, 0x2000 (the kerb and floor
/// brushes' 0x2080 word) and the same two high bits. No PLAYERCLIP: a masked wire fence stops a
/// player and not a bullet.
pub const MASK_SHOT: u32 = 0x2802031;
/// `CanDamage`'s (0x5a098) mask for a blast's five probes: the shot mask
/// with 0x80 for 0x20.
pub const MASK_BLAST: u32 = 0x2802091;
/// SOLID and GLASS: the `trap_Trace` mask of a missile's explode trace
/// down, its ground snap and `grenadeExplosionEffect` (combat doc 12.6,
/// 13.2). Not the move trace's: that is [`MASK_MISSILE_MOVE`].
pub const MASK_MISSILE: u32 = CONTENTS_SOLID | CONTENTS_GLASS;
/// The clipmask of `fire_grenade` and `fire_rocket`, read by `G_RunMissile` (1.1d 0x544a0, 0x546ef,
/// 0x5409a; 1.5b 0x5539d, 0x556bd; UO 0x5f7ad): it meets the 0x2080 kerb brushes too (combat doc
/// 11.1, 12.1).
pub const MASK_MISSILE_MOVE: u32 = MASK_BLAST;
/// Brush contents that enter the clip: every bit a trace mask meets, but water, which stays a
/// volume (cod11-items.md, section 14.2). UO's LMG mounts (0x404000, for `pmove::CONTENTS_HMG`'s
/// point probe) and its vehicle clip (0x200) too (docs/research/coduo-vehicles.md 12).
pub(super) const CLIP_BRUSH: u32 =
    (MASK_PLAYERSOLID | MASK_SHOT | MASK_BLAST | 0x491 | 0x40_4000 | CONTENTS_VEHICLE_CLIP)
        & !CONTENTS_WATER;
/// United Offensive's vehicle clip brush contents.
pub const CONTENTS_VEHICLE_CLIP: u32 = 0x200;
pub(super) const TRACE_MASK_MOVE: u32 = MASK_PLAYERSOLID;
pub(super) const TRACE_MASK_SHOT: u32 = MASK_SHOT;

/// [`CollisionWorld`]'s `model_contents` for a model no entity linked.
pub(super) const NO_ENTITY_CONTENTS: u64 = u64::MAX;
