//! Contains routines ported from the Quake III Arena GPL source, Copyright (C) 1999-2005 Id Software, Inc..
//! See NOTICE.
//!
//! CoD1's trace masks past a shot's and a blast's, and what enters the clip.

use crate::contents::cod1::{MASK_BLAST, MASK_SHOT};
pub use crate::contents::{
    CONTENTS_GLASS, CONTENTS_NODROP, CONTENTS_SOLID, CONTENTS_VEHICLE_CLIP, CONTENTS_WATER,
    MASK_PLAYERSOLID, SURF_LADDER, SURF_SLICK,
};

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

/// [`CollisionWorld`]'s `model_contents` for a model no entity linked.
pub(super) const NO_ENTITY_CONTENTS: u64 = u64::MAX;
