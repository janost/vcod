//! What CoD2's graph is built by: the level's collision world, the rules
//! its walks move by and the mantles CoD2's own pmove climbs. Kept graphs
//! are keyed on this file (`nav_sources.rs`).

use std::sync::Arc;

use glam::Vec3;
use vcod_cod2::collision::ClipMap;
use vcod_cod2::net::UserCmd2;
use vcod_cod2::pmove::{PlayerState, Rules, button};
use vcod_common::collision::CollisionWorld;
use vcod_common::mapworld::MapWorld;
use vcod_common::pmove::MoveRules;

use super::{MantleProbe, Sources};
use crate::bots::bridge;

/// The movement rules the graph's walks run under: CoD2's movement is
/// 1.5's plus the mantle, the inertia clamp and the jump cap
/// (cod2-movement.md, opening). Walked under CoD2's own pmove instead
/// (`bots::cod2::Cod2Walk`), the graph changed by under 1% and its bots stalled more, so the walks stay on these.
pub const GRAPH_RULES: MoveRules = MoveRules::V1_5;

/// Whether the graph is built for bots that read a leap's lip: CoD2's
/// route has no pmove probes (`BotWorld::PMOVE_PROBES`), so a bot on a
/// leap never jumped and paced mp_decoy's pit at (8650, -12570, -530);
/// its leaps are kept only as plain jumps (`NavGraph::build_opts`), as CoD4's are.
pub const LIP: bool = false;

/// The collision a CoD2 level plays and its graph is walked over: the
/// engine's through `vcod_cod2::collision::collision_world`.
pub fn collision(map: &MapWorld, clip: Arc<ClipMap>) -> CollisionWorld {
    let c = vcod_cod2::collision::collision_world(map, clip, &[]);
    c.set_arith(vcod_common::patch::Arith::Stored);
    c
}

/// The rules the graph's mantles are walked by, whatever the server's
/// movement dvars say: the stock ones over the paks' climbs.
pub fn mantle_rules(level: &Rules) -> Rules {
    Rules {
        mantle_anims: level.mantle_anims,
        ..Default::default()
    }
}

/// The graph's mantle probe ([`MantleProbe`]) under CoD2's movement
/// `rules`: [`mantle_walk`].
pub fn mantle_probe(rules: Rules) -> MantleProbe {
    MantleProbe::new(Sources::Cod2, &rules, move |world, from, yaw| {
        mantle_walk(world, rules, from, yaw)
    })
}

/// Where a CoD2 body standing at `from` and run at the wall along `yaw`
/// stands once it mantles over `world` ([`bridge::mantle_walk`],
/// cod2-movement.md 9).
pub fn mantle_walk(world: &CollisionWorld, rules: Rules, from: Vec3, yaw: f32) -> Option<Vec3> {
    use vcod_common::movetrace::MoveWorld;
    if !rules.mantle_enable || rules.mantle_anims.is_none() {
        return None;
    }
    // 1.3 truncates a yaw to a short (cmd base `cod2_lnxded` 0x8068a04..
    // 0x8068a42); 1.7 rounds ([`super::cod4::cmd_short`]).
    let angle = vcod_common::x87::angle_shorts(yaw);
    let mut old = UserCmd2::default();
    bridge::mantle_walk(
        from,
        yaw,
        rules.mantle_check_radius,
        |a, b, mins, maxs, mask| {
            MoveWorld::bare(world)
                .box_trace(a, b, mins, maxs, mask)
                .into()
        },
        |ps: &mut PlayerState, server_time, jump, forward| {
            let cmd = UserCmd2 {
                server_time,
                buttons: if jump { button::JUMP } else { 0 },
                angles: [0, angle, 0],
                forward_move: if forward { 127 } else { 0 },
                ..Default::default()
            };
            vcod_cod2::pmove::player_step(ps, &cmd, &mut old, MoveWorld::bare(world), rules, 1.0);
        },
    )
}
