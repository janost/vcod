//! What a CoD4 1.7 level's pmove and script traces clip: the map's
//! `vcod_cod4::collision::ClipMap`, then the other clients' bodies and the
//! linked brush entities, as `SV_Trace` walks the world then the entities
//! (docs/research/cod4-pmove.md 15).

use std::rc::Rc;
use std::sync::Arc;

use glam::Vec3;
use vcod_cod4::collision::ClipMap;
use vcod_cod4::pmove::{self, PmWorld, Tr};

/// A client's body as `SV_LinkEntity` links it, feet origin and the box its last move left; or a
/// mantle's blockage, which its owner passes (`SV_Trace` skips an entity whose `r.ownerNum` is the
/// pass entity).
#[derive(Clone, Copy, Debug)]
pub struct Body4 {
    pub entity: u32,
    pub origin: Vec3,
    pub mins: Vec3,
    pub maxs: Vec3,
    pub contents: u32,
    pub owner: Option<u32>,
}

/// A brush entity linked with an inline model, where it stands.
pub type Brush4 = pmove::Brush;

/// One trace's world: the clip map, then each body (a temp box model of
/// `CONTENTS_BODY`) and brush entity but `pass` that cuts it shorter.
pub struct Cod4Clip<'a> {
    pub clip: &'a ClipMap,
    pub bodies: &'a [Body4],
    pub brushes: &'a [Brush4],
}

impl PmWorld for Cod4Clip<'_> {
    fn trace(&self, start: Vec3, end: Vec3, mins: Vec3, maxs: Vec3, pass: u32, mask: u32) -> Tr {
        let mut t = pmove::world_tr(&self.clip.trace(start, end, mins, maxs, mask));
        if t.fraction == 0.0 {
            return t;
        }
        // `SV_Trace` also passes a body sharing the pass entity's owner, but only a mantle block
        // has one, and only pmove meets it (cod4-collision.md 3.4.1.3).
        let clips =
            |b: &&Body4| b.entity != pass && b.owner != Some(pass) && mask & b.contents != 0;
        for b in self.bodies.iter().filter(clips) {
            // A client is a capsule; the mantle blocks stay boxes.
            if b.entity < pmove::MAX_CLIENTS as u32 {
                let body = vcod_common::movetrace::Body {
                    entity: b.entity,
                    origin: b.origin,
                    mins: b.mins,
                    maxs: b.maxs,
                    contents: b.contents,
                    capsule: true,
                };
                t.fold_capsule(start, end, mins, maxs, &body);
            } else {
                let mut c = vcod_common::collision::Trace::clear(end);
                c.fraction = t.fraction;
                vcod_common::collision::clip_entity_box(
                    &mut c,
                    start,
                    end,
                    mins,
                    maxs,
                    b.origin + b.mins,
                    b.origin + b.maxs,
                    b.contents,
                    b.entity,
                    vcod_common::patch::Arith::Kept,
                );
                t.fold_body(&c, b.contents, b.entity);
            }
            if t.fraction == 0.0 {
                return t;
            }
        }
        for b in self.brushes_past(pass) {
            t.fold_brush(self.clip, b, start, end, mins, maxs, mask);
            if t.fraction == 0.0 {
                break;
            }
        }
        t
    }
}

impl Cod4Clip<'_> {
    /// Whether the clip map and the brush entities but `pass` leave a line open in `SV_TracePassed`
    /// (0x817d0fe) and `SV_SightTrace` (0x817cf14), which keep no 1/8 off a brush. Bodies are not
    /// asked.
    pub fn sees(&self, start: Vec3, end: Vec3, pass: u32, mask: u32) -> bool {
        self.clip.world.sees(start, end, mask)
            && (self.brushes_past(pass)).all(|b| b.sees(self.clip, start, end, mask))
    }

    fn brushes_past(&self, pass: u32) -> impl Iterator<Item = &Brush4> {
        let models = 1..self.clip.submodels.len();
        (self.brushes.iter()).filter(move |b| b.entity != pass && models.contains(&b.model))
    }
}

/// A `CollisionWorld` for the shared script traces: no BSP of its own, every query goes through the
/// clip map (`CollisionWorld::set_world_clip`).
pub fn level_world(clip: Arc<ClipMap>) -> Rc<crate::world::World> {
    let map = vcod_common::mapworld::MapWorld::default();
    let mut collision = vcod_common::collision::CollisionWorld::build(&map, &[]);
    collision.set_world_clip(clip);
    Rc::new(crate::world::World {
        collision,
        vis: map.visibility(),
        spawn: ([0.0; 3], 0.0),
        spawn_points: Vec::new(),
        spawns: Vec::new(),
        hazards: Vec::new(),
        rubble: Vec::new(),
        nav_cover: Vec::new(),
        nav_goals: Vec::new(),
        level: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use vcod_cod4::collision::{CONTENTS_SOLID, MASK_PLAYERSOLID, Submodel};
    use vcod_common::clipmap::{self, BrushNode, CBrush, CLeaf, CNode, CPlane};

    fn leaf(b: &CBrush, brush_node: u32) -> CLeaf {
        CLeaf {
            first_aabb: 0,
            aabb_count: 0,
            brush_contents: CONTENTS_SOLID,
            terrain_contents: 0,
            mins: b.mins - Vec3::splat(0.125),
            maxs: b.maxs + Vec3::splat(0.125),
            brush_node,
        }
    }

    fn brush(mins: Vec3, maxs: Vec3) -> CBrush {
        CBrush {
            mins,
            maxs,
            contents: CONTENTS_SOLID,
            sides: Vec::new(),
            axial_material: [[0; 3]; 2],
        }
    }

    /// A world wall at x 64..96 and submodel 1, a block round the origin.
    fn wall_and_block() -> ClipMap {
        let wall = brush(
            Vec3::new(64.0, -100.0, -100.0),
            Vec3::new(96.0, 100.0, 100.0),
        );
        let block = brush(Vec3::splat(-32.0), Vec3::splat(32.0));
        let (world_leaf, block_leaf) = (leaf(&wall, 1), leaf(&block, 2));
        let world = clipmap::ClipMap {
            planes: vec![CPlane {
                normal: Vec3::Z,
                dist: -1000.0,
                kind: 2,
                signbits: 0,
            }],
            nodes: vec![CNode {
                plane: 0,
                children: [-1, -1],
            }],
            leafs: vec![world_leaf],
            brush_nodes: vec![
                BrushNode::Leaf {
                    first: 0,
                    count: 0,
                    contents: 0,
                },
                BrushNode::Leaf {
                    first: 0,
                    count: 1,
                    contents: CONTENTS_SOLID,
                },
                BrushNode::Leaf {
                    first: 1,
                    count: 1,
                    contents: CONTENTS_SOLID,
                },
            ],
            leaf_brush_list: vec![0, 1],
            brushes: vec![wall, block],
            materials: vec![(0, CONTENTS_SOLID)],
            verts: Vec::new(),
            edges: Vec::new(),
            tris: Vec::new(),
            borders: Vec::new(),
            partitions: Vec::new(),
            aabbs: Vec::new(),
            indexed: None,
            reach: Default::default(),
        };
        let sub = |leaf| Submodel {
            mins: Vec3::splat(-32.0),
            maxs: Vec3::splat(32.0),
            radius: 56.0,
            leaf,
        };
        ClipMap::new(
            "wall_and_block".into(),
            0,
            world,
            vec![sub(world_leaf), sub(block_leaf)],
            Vec::new(),
        )
    }

    #[test]
    fn leaving_a_brush_entity_still_stops_on_the_wall_behind_it() {
        let clip = wall_and_block();
        let brushes = [Brush4 {
            entity: 70,
            model: 1,
            origin: Vec3::ZERO,
            angles: Vec3::ZERO,
        }];
        let world = Cod4Clip {
            clip: &clip,
            bodies: &[],
            brushes: &brushes,
        };
        let (start, end) = (Vec3::ZERO, Vec3::new(128.0, 0.0, 0.0));
        let alone =
            pmove::world_tr(&clip.trace(start, end, Vec3::ZERO, Vec3::ZERO, MASK_PLAYERSOLID));
        assert!(alone.fraction < 0.5 && !alone.startsolid, "{alone:?}");
        let t = world.trace(start, end, Vec3::ZERO, Vec3::ZERO, 1023, MASK_PLAYERSOLID);
        assert_eq!(t.fraction, alone.fraction, "{t:?}");
        assert_eq!(t.entity_num, alone.entity_num);
        assert!(t.startsolid);
    }

    /// cod4-collision.md 3.4.1.9: the wall's face at x 64, the block's at y 32, turned or not.
    #[test]
    fn a_sight_line_reaches_a_point_on_a_face_where_a_trace_stops_short() {
        let clip = wall_and_block();
        for (yaw, face) in [(0.0, 32.0), (45.0, 32.0 * std::f32::consts::SQRT_2)] {
            let brushes = [Brush4 {
                entity: 70,
                model: 1,
                origin: Vec3::ZERO,
                angles: Vec3::new(0.0, yaw, 0.0),
            }];
            let world = Cod4Clip {
                clip: &clip,
                bodies: &[],
                brushes: &brushes,
            };
            let from_wall = Vec3::new(50.0, 80.0, 0.0);
            let from_block = Vec3::new(0.0, 90.0, 0.0);
            for (start, over, under) in [
                (from_wall, from_wall.with_x(63.99), from_wall.with_x(64.01)),
                (from_block, Vec3::Y * (face + 0.01), Vec3::Y * (face - 0.01)),
            ] {
                let sees = |end| world.sees(start, end, 1023, CONTENTS_SOLID);
                let t = world.trace(start, over, Vec3::ZERO, Vec3::ZERO, 1023, CONTENTS_SOLID);
                assert!(t.fraction < 1.0, "{yaw} {over}: the trace keeps 1/8");
                assert!(sees(over), "{yaw} {over}");
                assert!(!sees(under), "{yaw} {under}");
            }
            // Past the block's upright edge, 0.05 off it.
            let (s, c) = (yaw + 45.0f32).to_radians().sin_cos();
            let past = Vec3::new(c, s, 0.0) * (32.0 * std::f32::consts::SQRT_2 + 0.05);
            let along = Vec3::new(s, -c, 0.0) * 40.0;
            let (from, to) = (past + along, past - along);
            let t = world.trace(from, to, Vec3::ZERO, Vec3::ZERO, 1023, CONTENTS_SOLID);
            assert!(t.fraction < 0.51, "{yaw}: the trace meets the edge");
            assert!(world.sees(from, to, 1023, CONTENTS_SOLID), "{yaw}: edge");
            let through = |pass| world.sees(from_block, -from_block, pass, CONTENTS_SOLID);
            assert!(!through(1023) && through(70), "{yaw}: the pass entity");
        }
    }

    #[test]
    fn a_body_stops_a_sweep_but_for_its_own_and_its_climber() {
        use vcod_cod4::collision::CONTENTS_BODY;
        let clip = wall_and_block();
        let body = |entity: u32, owner: Option<u32>| Body4 {
            entity,
            origin: Vec3::new(32.0, 0.0, 0.0),
            mins: Vec3::new(-15.0, -15.0, 0.0),
            maxs: Vec3::new(15.0, 15.0, 70.0),
            contents: CONTENTS_BODY,
            owner,
        };
        let (start, end) = (Vec3::new(0.0, 0.0, 30.0), Vec3::new(60.0, 0.0, 30.0));
        let sweep = |bodies: &[Body4], pass: u32| {
            let world = Cod4Clip {
                clip: &clip,
                bodies,
                brushes: &[],
            };
            world.trace(start, end, Vec3::ZERO, Vec3::ZERO, pass, MASK_PLAYERSOLID)
        };
        let open = sweep(&[], 1023);
        assert_eq!(open.fraction, 1.0, "the wall is past the end: {open:?}");
        let player = [body(3, None)];
        let met = sweep(&player, 1023);
        assert!(met.fraction < 0.5 && met.entity_num == 3, "{met:?}");
        assert_eq!(sweep(&player, 3).fraction, 1.0);
        let block = [body(100, Some(5))];
        let met = sweep(&block, 1023);
        assert!(met.fraction < 0.5 && met.entity_num == 100, "{met:?}");
        assert_eq!(sweep(&block, 5).fraction, 1.0);
        assert_eq!(sweep(&block, 100).fraction, 1.0);
        // A mask without CONTENTS_BODY passes both.
        let world = Cod4Clip {
            clip: &clip,
            bodies: &player,
            brushes: &[],
        };
        assert_eq!(
            world
                .trace(start, end, Vec3::ZERO, Vec3::ZERO, 1023, CONTENTS_SOLID)
                .fraction,
            1.0
        );
    }
}
