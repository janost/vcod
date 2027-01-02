//! The bots' navigation graph: a grid flood-filled out of the map's spawn
//! points, each edge proven by running pmove along it, and A* over it.

use crate::game::hulls::{BrushHull, box_contacts_hulls};
use crate::server::FRAME_MS;
use glam::Vec3;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BinaryHeap, HashMap, HashSet, VecDeque};
use std::sync::Arc;
use vcod_common::collision::{CollisionWorld, MASK_PLAYERSOLID, Prim};
use vcod_common::movetrace::MoveWorld;
use vcod_common::net::msg::{self, NULL_USERCMD, UserCmd};
use vcod_common::pmove::cmd::{ANGLE2SHORT, EventRing, chop, player_step};
use vcod_common::pmove::{FallHeights, MoveRules, PlayerState};

mod disk;
pub use disk::{
    Sources, TOOLS_BYTES, set_dir as set_disk_cache,
    set_dir_by_sources as set_disk_cache_by_sources,
};
/// The kept graphs of a test process.
#[cfg(any(test, feature = "testing"))]
pub mod testing {
    pub use super::disk::keep_for_tests as keep_graphs;
}

mod build;
mod cache;
pub mod cod2;
pub mod cod4;
mod consts;
mod follower;
mod graph;
mod memo;
mod probe;
mod search;
mod spawns;
mod walk;
#[cfg(test)]
use build::ladders;
use build::{
    ARRIVE, ASIDE_DROP, COAST_TICKS, LADDER_TICKS, LEVEL, MISS_EYE, SPACING_MAX, SPACING_MIN,
    Z_MERGE, max_drop, paced_drop, stands,
};
pub use build::{LADDER_PITCH, SIDESTEP_MAX, SIDESTEP_MIN};
use cache::{CacheKey, Cancelled};
pub use cache::{MantleProbe, NavJob, clear_cache, graph_for, keep_running_maps_memo_only};
use consts::{
    JUMP_PASS, OFF_PATH_STEPS, PULL_PROBE, REACH, RISK_ASIDE, WALKABLE_TRIES, deadly_fall,
};
#[cfg(any(test, feature = "testing"))]
pub use follower::FollowerState;
#[cfg(test)]
pub(crate) use follower::PLAN_SLICE;
pub(crate) use follower::seg_dist_flat;
use follower::{CLEAR_STEPS, CLEAR_STEPS_FAR, DEATH_COST, RETARGET, RISK_COST, ROAM_MIN};
pub use follower::{
    CROWD_COST, DANGER_COST, FLANK_COST, Follower, Footing, LEAP_FOOT, fall_that_kills,
};
use graph::{Columns, in_zone, seed_bounds};
pub use graph::{Edge, Landing, NavGraph};
use memo::WalkMemo;
pub(crate) use probe::under_ground;
pub(crate) use probe::{
    CreaseCache, CreaseRead, NARROW_AHEAD, drop_ahead, floor_of_hop, hazard, narrow_footing,
    wall_ahead, wall_slide, wall_within,
};
pub use probe::{
    Creases, Pin, UNPIN_SPEED, UNPIN_TICKS, capped_under, lip_ahead, push_off, unpin_yaw,
};
use probe::{floor_under, jump_clear, pocket_beside, straight_floor, straight_sweep};
pub use search::{Crowd, NOISE_CELL, PULL_RANGE, Plan, Pull, ROUTE_NOISE, Search};
pub use spawns::{
    SideMeans, Spawn, SpawnGame, SpawnSide, gametype_prefixes, spawn_of, spawn_points, spawn_side,
    spawns,
};
pub(crate) use walk::WalkRules;
use walk::{
    BODY, CANCEL, CREEP_TOP_PACE, Gait, HEAD_NEAR, LADDER_NEAR, RULES, SIDESTEP, SPARE_CORE, Sim,
    Trail, Walked, a_miss_hurts, as_a_bot, beside_a_fall_that_hurts, body, box_flat, coasts_off,
    creep_takes_a_turn, drains, ladder_near, own_step, paced_key_for, par_map, settle, walk,
    walk_as, walk_sliding, walk_to, walk_with,
};
pub use walk::{
    CREEP, Creep, GameBody, PINNED, PinJump, PinTick, WalkCarry, WalkStep, back_move, climb_yaw,
    drop_move, falls, jump_key, jump_ready, jump_under, leap_cue, on_jump_top, paced_key,
    ready_to_leap, sent_key, tick_times, with_body, with_rules, with_step,
};
