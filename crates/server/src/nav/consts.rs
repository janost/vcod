//! What the graph's build shares with the follower that walks it: a graph
//! kept on disk is keyed on this file, not on `follower.rs`
//! (`nav_sources.rs`).

use super::*;

/// Horizontal distance at which a waypoint counts as reached.
pub(super) const REACH: f32 = 24.0;

/// A waypoint further than this many grid steps away means the bot has left
/// its path (knocked back, fell off a ledge): plan again.
pub(super) const OFF_PATH_STEPS: f32 = 4.0;

/// A jump edge's top counts as reached only within this of its height:
/// under a stair step and under mp_ship's hull beam's bevel, which a body
/// rests on 15.9998 under the top; over the
/// slack a slope leaves.
pub(super) const JUMP_PASS: f32 = 15.0;

/// How far aside of a drop's node [`NavGraph::mark_risky`] walks it again.
pub(super) const RISK_ASIDE: f32 = 4.0;

/// How many of the nearest nodes [`NavGraph::nearest_walkable`] walks to.
pub(super) const WALKABLE_TRIES: usize = 8;

/// How far apart the floor under a straight line is probed ([`straight_floor`]).
pub(super) const PULL_PROBE: f32 = 16.0;

/// Only on a ladder taller than a fall that kills (`bg_fallDamageMaxHeight`,
/// [`falls`]: 480 on CoD1; a hurt bot's is shorter, [`fall_that_kills`]):
/// off a shorter one a whole body slides off a climber's head and lives,
/// and turning back held two bots at mp_ship's hold ladder (3369, -379)
/// for 12 s.
pub(super) fn deadly_fall() -> f32 {
    falls().max
}
