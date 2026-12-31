//! What CoD4's graph is built by: the bots' world over the clip map and the brush entities, the
//! rules and fall heights its walks move by and the mantles 1.7's own pmove climbs. Kept graphs are
//! keyed on this file (`nav_sources.rs`).

use std::rc::Rc;
use std::sync::Arc;

use glam::Vec3;
use vcod_cod4::collision::ClipMap;
use vcod_cod4::pmove::{PlayerState, Rules, button};
use vcod_common::pmove::{FallHeights, MoveRules};
use vcod_common::text::float_prefix;

use super::{GameBody, Landing, MantleProbe, Sources};
use crate::bots::bridge;
use crate::game::cod4::clip::{Brush4, Cod4Clip};
use crate::world::World;

/// The movement rules the graph's walks run under: CoD4's movement is
/// CoD2's, which starts from 1.5's (cod4-pmove.md, opening), and CoD2's
/// graph walks under 1.5's ([`super::cod2::GRAPH_RULES`]).
pub const GRAPH_RULES: MoveRules = MoveRules::V1_5;

/// 1.7's `bg_fallDamageMinHeight` and `MaxHeight` (cod4-pmove.md's dvar table), and its wire, which
/// carries a move key's sign alone: the graph's walks and the bots go by them.
pub const BODY: GameBody = GameBody {
    falls: FallHeights {
        min: 128.0,
        max: 300.0,
    },
    whole_keys: true,
};

/// Runs `f` with the graph's walks moving and judging drops as CoD4's:
/// [`GRAPH_RULES`] and [`BODY`].
pub fn moving<R>(f: impl FnOnce() -> R) -> R {
    super::with_rules(GRAPH_RULES, || super::with_body(BODY, f))
}

/// Whether the graph is built for bots that read a leap's lip: CoD4's
/// route has no pmove probes (`BotWorld::PMOVE_PROBES`), so its leaps are
/// kept only as plain jumps (`NavGraph::build_opts`).
pub const LIP: bool = false;

/// The bots' world over the level's clip map and its solid brush entities `brushes`, once the
/// gametype has set them up: every trace goes through it (`CollisionWorld::set_world_clip`), and
/// the graph is flooded from the map's spawn points.
pub fn bot_world(
    clip: Arc<ClipMap>,
    entities: &[Vec<(String, String)>],
    brushes: Vec<Brush4>,
) -> Rc<World> {
    let map = vcod_common::mapworld::MapWorld::default();
    let mut collision = vcod_common::collision::CollisionWorld::build(&map, &[]);
    collision.set_source(clip.checksum);
    let nav_goals = goal_zones(&clip, entities);
    collision.set_world_clip(Arc::new(BrushedClip::new(clip, brushes)));
    Rc::new(World {
        collision,
        vis: map.visibility(),
        spawn: ([0.0; 3], 0.0),
        spawn_points: spawn_points(entities),
        spawns: spawns(entities),
        hazards: Vec::new(),
        rubble: Vec::new(),
        nav_cover: Vec::new(),
        nav_goals,
        level: None,
    })
}

/// Every spawn point's origin among the map's entities, as
/// [`super::spawn_points`] reads a BSP's (`mp_*_spawn*` classes).
pub fn spawn_points(entities: &[Vec<(String, String)>]) -> Vec<[f32; 3]> {
    entities
        .iter()
        .filter(|e| {
            e.iter()
                .any(|(k, v)| k == "classname" && v.starts_with("mp_") && v.contains("_spawn"))
        })
        .filter_map(|e| {
            let (_, o) = e.iter().find(|(k, _)| k == "origin")?;
            vcod_common::bsp::parse_vec3(o)
        })
        .collect()
}

/// Every spawn point among the map's entities with its side and class
/// ([`super::spawns`]).
pub fn spawns(entities: &[Vec<(String, String)>]) -> Vec<super::Spawn> {
    let get = |e: &'_ [(String, String)], k: &str| {
        e.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone())
    };
    entities
        .iter()
        .filter_map(|e| super::spawn_of(&get(e, "classname")?, &get(e, "origin")?))
        .collect()
}

/// The boxes of the stock gametypes' objective triggers: the graph floods on into each that the
/// spawns' flood left without a node (`World::nav_goals`).
pub fn goal_zones(clip: &ClipMap, entities: &[Vec<(String, String)>]) -> Vec<([f32; 3], [f32; 3])> {
    const GOALS: [&str; 6] = [
        "radiotrigger",
        "flag_primary",
        "bombzone",
        "sab_bomb_axis",
        "sab_bomb_allies",
        "sab_bomb_pickup_trig",
    ];
    fn get<'a>(e: &'a [(String, String)], k: &str) -> Option<&'a str> {
        e.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str())
    }
    entities
        .iter()
        .filter(|e| get(e, "targetname").is_some_and(|t| GOALS.contains(&t)))
        .filter_map(|e| {
            let o = Vec3::from(vcod_common::bsp::parse_vec3(get(e, "origin")?)?);
            // A brush trigger's bounds are about its origin; a
            // `trigger_radius` stands a cylinder up from it.
            let (lo, hi) = match get(e, "model").and_then(|m| m.strip_prefix('*')) {
                Some(m) => {
                    let m = clip.submodels.get(m.parse::<usize>().ok()?)?;
                    (o + m.mins, o + m.maxs)
                }
                None => {
                    let r = float_prefix(get(e, "radius")?)?;
                    let h = float_prefix(get(e, "height")?)?;
                    (o - Vec3::new(r, r, 0.0), o + Vec3::new(r, r, h))
                }
            };
            Some((lo.into(), hi.into()))
        })
        .collect()
}

/// The graph cache's mark for a world with brush entities `brushes`:
/// two gametypes on one map can leave different ones standing.
pub(crate) fn brush_key(brushes: &[Brush4]) -> String {
    use std::hash::{Hash, Hasher};
    if brushes.is_empty() {
        return String::new();
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    format!("{brushes:?}").hash(&mut h);
    format!(" (brushes {:016x})", h.finish())
}

/// The clip map and the level's solid brush entities, as a bot's pmove clips them ([`Cod4Clip`]).
/// Over the clip map alone the graph proves jumps a live bot hits its head on. A bot's sight and
/// shots also stop at the static models, as a round does.
struct BrushedClip {
    clip: Arc<ClipMap>,
    /// Each brush entity with its world box (its submodel's bounding
    /// sphere round the origin), which a sweep must meet to be traced.
    brushes: Vec<(Brush4, Vec3, Vec3)>,
}

impl BrushedClip {
    fn new(clip: Arc<ClipMap>, brushes: Vec<Brush4>) -> BrushedClip {
        let brushes = brushes
            .into_iter()
            .filter(|b| b.model != 0 && b.model < clip.submodels.len())
            .map(|b| {
                let s = &clip.submodels[b.model];
                let r = Vec3::splat(s.mins.abs().max(s.maxs.abs()).length() + 1.0);
                (b, b.origin - r, b.origin + r)
            })
            .collect();
        BrushedClip { clip, brushes }
    }

    /// The brushes whose box the sweep's box meets.
    fn near(&self, lo: Vec3, hi: Vec3) -> impl Iterator<Item = &Brush4> {
        self.brushes
            .iter()
            .filter(move |(_, blo, bhi)| lo.cmple(*bhi).all() && hi.cmpge(*blo).all())
            .map(|(b, _, _)| b)
    }
}

impl vcod_common::collision::WorldClip for BrushedClip {
    fn trace(
        &self,
        start: Vec3,
        end: Vec3,
        mins: Vec3,
        maxs: Vec3,
        mask: u32,
    ) -> vcod_common::clipmap::ClipTrace {
        use vcod_cod4::pmove::PmWorld;
        let near: Vec<_> = self
            .near(start.min(end) + mins, start.max(end) + maxs)
            .copied()
            .collect();
        let world = Cod4Clip {
            clip: &self.clip,
            bodies: &[],
            brushes: &near,
        };
        let none = vcod_cod4::pmove::ENTITYNUM_NONE as u32;
        world.trace(start, end, mins, maxs, none, mask).into()
    }

    fn point_contents(&self, p: Vec3) -> u32 {
        self.near(p, p).fold(self.clip.point_contents(p), |c, b| {
            let q = vcod_common::turretpose::angles_quat(b.angles.to_array());
            c | self
                .clip
                .point_contents_model(b.model, q.inverse() * (p - b.origin))
        })
    }

    fn shot_mask(&self) -> u32 {
        vcod_common::contents::cod4::MASK_SHOT
    }

    fn trace_static_models(
        &self,
        start: Vec3,
        end: Vec3,
        mask: u32,
        stop: f32,
        tr: &mut vcod_common::clipmap::ClipTrace,
    ) -> bool {
        (self.clip.static_models_until(start, end, mask, stop, tr)).is_some()
    }

    fn ladder_boxes(&self) -> Vec<(Vec3, Vec3)> {
        self.clip.ladder_boxes()
    }

    fn has_ladder(&self) -> bool {
        vcod_common::collision::WorldClip::has_ladder(&*self.clip)
    }
}

/// How far a bot's climb may land from the compass walk's and still be
/// the same edge: inside the landing's grid cell, within a step up or down.
const MANTLE_AGREE_XY: f32 = 16.0;
const MANTLE_AGREE_Z: f32 = 18.0;

/// The graph's mantle probe: [`mantle_walk`], kept only when a bot facing its landing climbs it too
/// ([`climbs_facing`]), since a climb can be offered only to a body that slid along a wall into it.
/// The probe's world argument is the same clip map.
pub fn mantle_probe(clip: Arc<ClipMap>, rules: Rules) -> MantleProbe {
    MantleProbe::new(Sources::Cod4, &rules, move |_, from, yaw| {
        let q = mantle_walk(&clip, rules, from, yaw)?;
        climbs_facing(&clip, rules, from, q.at).then_some(q)
    })
}

/// Whether a body run at `land` from `from`, as a bot following the edge
/// faces, climbs and lands there too.
fn climbs_facing(clip: &ClipMap, rules: Rules, from: Vec3, land: Vec3) -> bool {
    let d = land - from;
    let facing = d.y.atan2(d.x).to_degrees();
    mantle_walk(clip, rules, from, facing).is_some_and(|r| {
        (r.at - land).truncate().length() <= MANTLE_AGREE_XY
            && (r.at.z - land.z).abs() <= MANTLE_AGREE_Z
    })
}

/// Where a CoD4 body standing at `from` and run at the wall along `yaw`
/// stands once it mantles over `clip` ([`bridge::mantle_walk`],
/// cod4-pmove.md 17).
pub fn mantle_walk(clip: &ClipMap, rules: Rules, from: Vec3, yaw: f32) -> Option<Landing> {
    use vcod_cod4::pmove::{Cmd, WeaponMove};
    if !rules.mantle_enable || rules.mantle_anims.is_none() {
        return None;
    }
    let angle = cmd_short(yaw);
    let mut old = Cmd::default();
    bridge::mantle_walk(
        from,
        yaw,
        rules.mantle_check_radius,
        |a, b, mins, maxs, mask| ClipMap::trace(clip, a, b, mins, maxs, mask).into(),
        |ps: &mut PlayerState, server_time, jump, forward| {
            let cmd = Cmd {
                server_time,
                buttons: if jump { button::JUMP } else { 0 },
                angles: [0, angle, 0],
                forward_move: if forward { 127 } else { 0 },
                ..Default::default()
            };
            vcod_cod4::pmove::player_step(ps, &cmd, &mut old, clip, rules, WeaponMove::NONE);
        },
    )
}

/// A cmd angle as 1.7's server makes its cmd base: `(int)` of the stored float `deg * 182.04445f +
/// 0.5f`, masked (`cod4_lnxded` 0x8130adc..0x8130b29). The client truncates the double
/// ([`vcod_cod4::net::conn::cmd_angles`]), CoD2 1.3 without the half.
pub(crate) fn cmd_short(deg: f32) -> u16 {
    (cmd_angle(f64::from(deg)) & 0xffff) as u16
}

/// [`cmd_short`] before the mask. The server's base takes `viewangles -
/// delta_angles` on the x87 stack, so a difference comes in as an `f64`.
pub(crate) fn cmd_angle(deg: f64) -> i32 {
    (deg * f64::from(vcod_common::x87::SHORT_PER_DEG) + 0.5) as f32 as i32
}
