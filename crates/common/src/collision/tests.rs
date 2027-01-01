use super::*;
use super::{build::*, clip::*, entities::*, masks::*, walk::*};
use crate::contents::cod1::{MASK_BLAST, MASK_SHOT};
use crate::net::protocol::{ENTITYNUM_NONE, ENTITYNUM_WORLD};

const KEPT: TraceBuild = TraceBuild::server(Arith::Kept);

/// A world clip that is one sky-only slab: only a mask carrying
/// `CONTENTS_SKY` (0x800) stops on it.
struct SkySlab;

impl WorldClip for SkySlab {
    fn trace(&self, _: Vec3, _: Vec3, _: Vec3, _: Vec3, mask: u32) -> crate::clipmap::ClipTrace {
        let hit = mask & 0x800 != 0;
        crate::clipmap::ClipTrace {
            fraction: if hit { 0.5 } else { 1.0 },
            normal: if hit { Vec3::Z } else { Vec3::ZERO },
            contents: if hit { 0x800 } else { 0 },
            ..crate::clipmap::ClipTrace::clear()
        }
    }
    fn point_contents(&self, _: Vec3) -> u32 {
        0
    }
    fn shot_mask(&self) -> u32 {
        crate::contents::cod2::MASK_SHOT
    }
    fn has_ladder(&self) -> bool {
        false
    }
}

/// The game's bullet mask carries sky where CoD1's does not.
#[test]
fn shot_trace_takes_the_world_clips_mask() {
    let mut world = test_world(&[]);
    let (start, end) = (Vec3::new(0.0, 0.0, 300.0), Vec3::new(0.0, 0.0, 100.0));
    assert_eq!(MASK_SHOT & 0x800, 0);
    world.set_world_clip(Arc::new(SkySlab));
    assert!(world.shot_trace(start, end).fraction < 1.0);
}

/// 1.1d `SV_Trace` 0x80916f4 against 1.1's cgame, 0x300290b0. Each entity holds the capsule the
/// floor stops at once.
#[test]
fn a_sweep_the_world_stops_at_once_meets_no_entity_but_on_a_cod1_client() {
    let (mins, maxs) = (Vec3::new(-15.0, -15.0, 0.0), Vec3::new(15.0, 15.0, 70.0));
    let at = Vec3::Z;
    let body = crate::movetrace::Body {
        entity: 7,
        origin: at,
        mins,
        maxs,
        contents: crate::movetrace::CONTENTS_BODY,
        capsule: true,
    };
    for (what, entity) in [
        ("pose", 1022),
        ("instance", 300),
        ("copy", 299),
        ("body", 7),
    ] {
        let mut world = submodel_test_world("", &[([-8.0, -8.0, 0.0], [8.0, 8.0, 64.0])]);
        world.set_model_linked(1, what == "pose");
        match what {
            "pose" => world.set_model_pose(1, at, Vec3::ZERO),
            "instance" => world.set_model_instance(300, 1, Some((at, Vec3::ZERO, 1))),
            "copy" => world.set_world_copy(299, Some((at, Vec3::ZERO, 1))),
            _ => {}
        }
        let bodies = if what == "body" { &[body][..] } else { &[] };
        for arith in [Arith::Kept, Arith::Stored, Arith::Msvc] {
            world = world.under(arith);
            let mover = crate::movetrace::MoveWorld::new(&world, bodies, 0);
            let t = mover.box_trace(Vec3::Z * 0.1, -Vec3::Z, mins, maxs, MASK_PLAYERSOLID);
            let got = (t.fraction, t.normal, t.allsolid, world.entity_num(&t));
            if arith == Arith::Msvc {
                assert!(t.fraction == 0.0 && t.allsolid, "{what}: {t:?}");
                assert_eq!(world.entity_num(&t), entity, "{what}");
            } else {
                assert_eq!(got, (0.0, Vec3::Z, false, ENTITYNUM_WORLD), "{what}");
            }
        }
    }
}

/// A tank's hull is an instance, and its trace named it over a nearer man.
#[test]
fn a_body_before_a_model_instance_is_what_the_sweep_hit() {
    let mut world = submodel_test_world("", &[([-8.0, -8.0, 0.0], [8.0, 8.0, 64.0])]);
    world.set_model_linked(1, false);
    world.set_model_instance(300, 1, Some((Vec3::X * 300.0, Vec3::ZERO, 1)));
    let (mins, maxs) = (Vec3::new(-15.0, -15.0, 0.0), Vec3::new(15.0, 15.0, 70.0));
    let body = crate::movetrace::Body {
        entity: 7,
        origin: Vec3::new(200.0, 0.0, 8.0),
        mins,
        maxs,
        contents: crate::movetrace::CONTENTS_BODY,
        capsule: true,
    };
    for arith in [Arith::Kept, Arith::Stored, Arith::Msvc] {
        world = world.under(arith);
        let mover = crate::movetrace::MoveWorld::new(&world, std::slice::from_ref(&body), 0);
        let (start, end) = (Vec3::Z * 8.0, Vec3::new(400.0, 0.0, 8.0));
        let t = mover.box_trace(start, end, mins, maxs, MASK_PLAYERSOLID);
        assert_eq!(mover.entity_num(&t), 7, "{arith:?}: {t:?}");
    }
}

/// `*1` is an exploder and a `bombzone`: `sd` keeps the gameobject and `_load.gsc` takes it out.
/// `*2` has `script_exploder` and no targetname, and stays solid.
#[test]
fn mp_depots_exploder_leaves_the_clip_under_sd() {
    let Some(fs) = crate::testing::game_fs() else {
        return;
    };
    let bsp = crate::bsp::parse(&fs.read("maps/mp/mp_depot.bsp").unwrap()).unwrap();
    let world = CollisionWorld::build(&bsp, &[]);
    world.unlink_script_brushes(&bsp.entities, "sd");
    assert!(!world.model_linked(1));
    assert!(world.model_linked(2));
}

/// The retail probe `probe_spawnclip` (movers doc 19): a ground trace 64 units up under a
/// script_brushmodel spawned at (0, 0, 64).
#[test]
fn a_world_copy_clips_where_its_entity_stands() {
    let world = submodel_test_world("", &[([400.0, -8.0, 0.0], [416.0, 8.0, 32.0])]);
    let down = |x: f32| {
        let t = world.shot_trace(Vec3::new(x, 0.0, 200.0), Vec3::new(x, 0.0, -100.0));
        (t.endpos.z.round(), world.entity_num(&t))
    };
    assert_eq!(down(0.0), (0.0, ENTITYNUM_WORLD));
    world.set_world_copy(299, Some((Vec3::new(0.0, 0.0, 64.0), Vec3::ZERO, 1)));
    assert_eq!(down(0.0), (64.0, 299));
    assert_eq!(down(408.0), (64.0, 299), "the floor copy, not the submodel");
    let (a, b) = (Vec3::new(408.0, 0.0, 200.0), Vec3::new(408.0, 0.0, 10.0));
    let whole = world.shot_trace(a, b);
    let half = |mask, limit| world.entity_trace(a, b, mask, limit, None);
    let t = half(MASK_SHOT, 1.0).unwrap();
    let ends = |t: &Trace| (t.fraction, t.endpos, world.entity_num(t));
    assert_eq!(ends(&t), ends(&whole), "the entity half of the trace");
    let behind = half(MASK_SHOT, t.fraction);
    assert!(behind.is_none(), "past the caller's own contact");
    assert!(half(CONTENTS_WATER, 1.0).is_none(), "off the mask");
    let past = world.entity_trace(a, b, MASK_SHOT, 1.0, Some(299)).unwrap();
    assert_eq!(
        past.endpos.z.round(),
        32.0,
        "past the copy, on the submodel"
    );
    assert_ne!(world.point_contents(Vec3::new(0.0, 0.0, 60.0)), 0);
    // `notSolid`: contents 0 meets no mask.
    world.set_world_copy(299, Some((Vec3::new(0.0, 0.0, 64.0), Vec3::ZERO, 0)));
    assert_eq!(down(0.0), (0.0, ENTITYNUM_WORLD));
    world.set_world_copy(299, Some((Vec3::new(0.0, 0.0, -8.0), Vec3::ZERO, 1)));
    assert_eq!(down(0.0), (0.0, ENTITYNUM_WORLD), "a copy below loses");
    world.set_world_copy(299, None);
    assert_eq!(down(0.0), (0.0, ENTITYNUM_WORLD));
    world.set_world_copy(299, Some((Vec3::new(0.0, 0.0, 64.0), Vec3::ZERO, 1)));
    assert_eq!(down(0.0), (64.0, 299));
    world.set_world_copy_contents(299, 0);
    assert_eq!(down(0.0), (0.0, ENTITYNUM_WORLD), "its contents written");
    world.set_world_copy_contents(299, 1);
    assert_eq!(down(0.0), (64.0, 299));
    world.clear_world_copies();
    assert_eq!(down(0.0), (0.0, ENTITYNUM_WORLD), "every copy cleared");
}

/// `CM_TransformedBoxTrace` turns the capsule's sphere offset into a
/// turned copy's frame, so the capsule stays upright in the world.
#[test]
fn a_turned_copy_keeps_its_capsule_upright() {
    let copy = |angles: [f32; 3]| WorldCopy {
        entity: 299,
        origin: Vec3::ZERO,
        axis: Some(crate::pmove::aim::angles_to_axis(angles).map(Vec3::from)),
        contents: 1,
    };
    let up = Vec3::new(0.0, 0.0, 20.0);
    for angles in [[30.0, 0.0, 0.0], [5.0, 45.0, 0.0], [-60.0, 120.0, 0.0]] {
        let c = copy(angles);
        let world = c.to_world_dir(c.sphere(up));
        assert!((world - up).length() < 1e-4, "{angles:?}: {world:?}");
    }
    assert_eq!(copy([0.0, 90.0, 0.0]).sphere(up), up);
}

/// `|sphere| + r` a side (`probe_tiltslab`, movers doc 22): a player rests on the top face of a
/// slab pitched 90 degrees, not 20 units into it.
#[test]
fn a_turned_capsule_meets_axial_sides_with_its_turned_box() {
    // The slab in its own frame, 4 thick along x; pitched 90 its +x face
    // is the world's top and the world's down is its +x.
    let planes = [
        (Vec3::NEG_X, 2.0),
        (Vec3::X, 2.0),
        (Vec3::NEG_Y, 28.0),
        (Vec3::Y, 28.0),
        (Vec3::NEG_Z, 48.0),
        (Vec3::Z, 48.0),
    ];
    let (mins, maxs) = (Vec3::new(-15.0, -15.0, -35.0), Vec3::new(15.0, 15.0, 35.0));
    let (start, end) = (Vec3::new(100.0, 0.0, 0.0), Vec3::ZERO);
    let stop = |sphere: Vec3| {
        let mut trace = Trace::clear(end);
        let sweep = capsule_sweep(start, end, mins, maxs);
        clip_brush_capsule(
            &mut trace,
            &sweep,
            sphere,
            &planes,
            &[],
            Prim::Brush(0),
            Arith::Kept,
            false,
        );
        start.x + (end.x - start.x) * trace.fraction
    };
    // Upright: the radius off the face.
    assert!((stop(Vec3::new(0.0, 0.0, 20.0)) - 17.125).abs() < 1e-3);
    // Pitched 90: the half height off it.
    assert!((stop(Vec3::new(-20.0, 0.0, 0.0)) - 37.125).abs() < 1e-3);
}

/// The push sweep passes through the copy it skips.
#[test]
fn a_pusher_copy_is_tested_on_its_own() {
    let world = submodel_test_world("", &[]);
    let (mins, maxs) = (Vec3::new(-15.0, -15.0, 0.0), Vec3::new(15.0, 15.0, 70.0));
    let at = Vec3::new(0.0, 0.0, 0.125);
    world.set_world_copy(171, Some((Vec3::new(0.0, 0.0, 8.0), Vec3::ZERO, 1)));
    let copy = Pusher::Copy(171);
    assert!(
        world
            .pusher_trace(copy, at, at, mins, maxs, MASK_PLAYERSOLID, true)
            .startsolid
    );
    assert!(
        !world
            .pusher_trace(Pusher::Copy(5), at, at, mins, maxs, MASK_PLAYERSOLID, true)
            .startsolid
    );
    assert!(world.box_position_test(at, mins, maxs, MASK_PLAYERSOLID));
    let up = at + Vec3::new(0.0, 0.0, 8.0);
    assert!(!world.box_position_test(up, mins, maxs, MASK_PLAYERSOLID));
    let t = world.box_trace_except(at, up, mins, maxs, MASK_PLAYERSOLID, Some(copy));
    assert!(!t.startsolid && t.fraction == 1.0);
    world.set_world_copy(171, Some((Vec3::new(0.0, 0.0, 8.0), Vec3::ZERO, 0)));
    assert!(
        !world.box_position_test(at, mins, maxs, MASK_PLAYERSOLID),
        "notSolid"
    );
}

/// A prop wall at x = 5000 facing -x, two triangles wound outward.
fn prop_wall(contents: u32) -> [ModelTri; 2] {
    let (a, b, c, d) = (
        Vec3::new(5000.0, -50.0, 0.0),
        Vec3::new(5000.0, 50.0, 0.0),
        Vec3::new(5000.0, 50.0, 100.0),
        Vec3::new(5000.0, -50.0, 100.0),
    );
    let mt = |tri| ModelTri {
        tri,
        contents,
        surface_flags: 21 << 20,
    };
    [mt([a, c, b]), mt([a, d, c])]
}

/// Contents 0x8000010, no SOLID bit. A shot that starts inside it, where a glass leg's nudge puts
/// the next one, leaves it.
#[test]
fn a_glass_brush_clips_and_reports_its_contents() {
    let glass = 0x8000010;
    let face = |x: f32| {
        let c = |y: f32, z: f32| Vec3::new(x, y, z);
        [
            [c(-64.0, 0.0), c(64.0, 0.0), c(64.0, 128.0)],
            [c(-64.0, 0.0), c(64.0, 128.0), c(-64.0, 128.0)],
        ]
    };
    let world = synthetic_world_tris(
        &[
            ("textures/test/solid", CONTENTS_SOLID, 0),
            ("textures/test/glass", glass, 0x900000),
        ],
        &[(1, [40.0, -64.0, 0.0], [42.0, 64.0, 128.0])],
        &face(42.0),
    );
    let (start, end) = (Vec3::new(0.0, 0.0, 60.0), Vec3::new(100.0, 0.0, 60.0));
    let t = world.shot_trace(start, end);
    assert!(
        (t.endpos.x - (40.0 - SURFACE_CLIP_EPSILON)).abs() < 1e-3,
        "{t:?}"
    );
    assert_eq!(world.hit_contents(&t), glass);
    assert_eq!(sound_material(t.surface_flags), 9);
    let mins = Vec3::new(-15.0, -15.0, 0.0);
    let maxs = Vec3::new(15.0, 15.0, 70.0);
    let moved = world.box_trace(start - Vec3::Z * 60.0, end - Vec3::Z * 60.0, mins, maxs);
    assert!(moved.fraction < 1.0, "a player stops at the pane");
    assert!(world.missile_trace(start, end).fraction < 1.0);

    let inside = world.shot_trace(Vec3::new(40.125, 0.0, 60.0), end);
    assert_eq!(inside.fraction, 1.0, "{inside:?}");
    assert_eq!(world.hit_contents(&inside), 0);
}

/// A 0x2080 kerb brush stops a shot, a blast probe, a missile and a
/// falling item, and a player walks through it.
#[test]
fn a_kerb_brush_clips_every_mask_but_the_players() {
    let kerb = 0x2080;
    let world = synthetic_world(
        &[("textures/test/kerb", kerb, 0)],
        &[(0, [-64.0, -64.0, -16.0], [64.0, 64.0, 0.0])],
    );
    let (above, below) = (Vec3::new(0.0, 0.0, 32.0), Vec3::new(0.0, 0.0, -32.0));
    let shot = world.shot_trace(above, below);
    assert!(shot.fraction < 1.0, "{shot:?}");
    assert_eq!(world.hit_contents(&shot), kerb);
    assert!(world.point_trace(above, below, MASK_BLAST, true).fraction < 1.0);
    let item = world.item_trace(above, below, -Vec3::ONE, Vec3::ONE, 0x81);
    assert!(item.fraction < 1.0, "{item:?}");
    assert_eq!(world.point_contents(Vec3::new(0.0, 0.0, -8.0)), kerb);

    let (mins, maxs) = (Vec3::new(-15.0, -15.0, 0.0), Vec3::new(15.0, 15.0, 70.0));
    assert!(world.missile_trace(above, below).fraction < 1.0);
    assert_eq!(world.box_trace(above, below, mins, maxs).fraction, 1.0);
}

#[test]
fn model_triangles_clip_a_shot() {
    let (start, end) = (Vec3::new(4900.0, 0.0, 50.0), Vec3::new(5100.0, 0.0, 50.0));
    let bare = CollisionWorld::build(&tiny_world(), &[]);
    assert_eq!(bare.shot_trace(start, end).fraction, 1.0);
    let world = CollisionWorld::build(&tiny_world(), &prop_wall(CONTENTS_SOLID));
    let t = world.shot_trace(start, end);
    assert!(
        t.fraction < 1.0 && (t.endpos.x - (5000.0 - SURFACE_CLIP_EPSILON)).abs() < 1e-3,
        "{t:?}"
    );
    assert!(t.normal.abs_diff_eq(-Vec3::X, 1e-4), "{t:?}");
    assert_eq!(sound_material(t.surface_flags), 21);
    assert!(matches!(t.hit, Some(Prim::Model(_))), "{t:?}");
    // From behind, the same wall is open.
    assert_eq!(world.shot_trace(end, start).fraction, 1.0);
    // A segment past the triangle's edge misses by more than the epsilon.
    let over = world.shot_trace(start + Vec3::Z * 50.2, end + Vec3::Z * 50.2);
    assert_eq!(over.fraction, 1.0, "{over:?}");
    // Glass stops a shot too; a canopy (contents 0) stops nothing.
    let glass = CollisionWorld::build(&tiny_world(), &prop_wall(CONTENTS_GLASS));
    assert!(glass.shot_trace(start, end).fraction < 1.0);
    let canopy = CollisionWorld::build(&tiny_world(), &prop_wall(0));
    assert_eq!(canopy.shot_trace(start, end).fraction, 1.0);
}

/// A wall at x 10 facing -x and a floor at z 0 under it, each a quad, as
/// the surfaces of one placed model in the order `wall_first` picks; each
/// surface's bounds hug its quad a hundredth thick.
fn wall_and_floor(wall_first: bool, origin: Vec3, axis: glam::Mat3) -> StaticModels {
    let quad = |a: Vec3, b: Vec3, c: Vec3, d: Vec3| {
        [[a, b, c], [a, c, d]].map(|tri| ModelTri {
            tri,
            contents: CONTENTS_SOLID,
            surface_flags: 0,
        })
    };
    let (y, z) = (5.0, 5.0);
    let wall = quad(
        Vec3::new(10.0, -y, -z),
        Vec3::new(10.0, -y, z),
        Vec3::new(10.0, y, z),
        Vec3::new(10.0, y, -z),
    );
    let floor = quad(
        Vec3::new(5.0, -y, 0.0),
        Vec3::new(15.0, -y, 0.0),
        Vec3::new(15.0, y, 0.0),
        Vec3::new(5.0, y, 0.0),
    );
    let surf = |i: usize, tris: &[ModelTri; 2]| {
        let (lo, hi) = tris.iter().flat_map(|t| t.tri).fold(
            (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)),
            |(lo, hi), v| (lo.min(v), hi.max(v)),
        );
        ModelSurf {
            tris: 2 * i..2 * i + 2,
            rot: glam::Quat::IDENTITY,
            pos: Vec3::ZERO,
            mins: lo - Vec3::splat(0.01),
            maxs: hi + Vec3::splat(0.01),
        }
    };
    let order = if wall_first {
        [wall, floor]
    } else {
        [floor, wall]
    };
    StaticModels {
        tris: order.iter().flatten().copied().collect(),
        surfs: vec![surf(0, &order[0]), surf(1, &order[1])],
        placed: vec![StaticModel {
            origin,
            axis,
            surfs: 0..2,
        }],
    }
}

/// The segment crosses wall and floor at one point, the floor at a slant so its backed-off fraction
/// is the smaller (combat doc 2.7.2): walked first it wins, walked second it is never tried.
#[test]
fn the_static_walk_skips_a_later_surface_entered_past_the_hit() {
    // Clear of the tiny world's brush and patch.
    let at = Vec3::new(5000.0, 0.0, 50.0);
    let (start, end) = (
        at + Vec3::new(0.0, 0.0, 1.0),
        at + Vec3::new(20.0, 0.0, -1.0),
    );
    let wall = (10.0 - SURFACE_CLIP_EPSILON) / 20.0;
    let floor = (1.0 - SURFACE_CLIP_EPSILON) / 2.0;
    for (wall_first, fraction, normal) in [(true, wall, -Vec3::X), (false, floor, Vec3::Z)] {
        let statics = wall_and_floor(wall_first, at, glam::Mat3::IDENTITY);
        let t = CollisionWorld::with_statics(&tiny_world(), &statics, KEPT).shot_trace(start, end);
        assert!((t.fraction - fraction).abs() < 1e-6, "{wall_first}: {t:?}");
        assert!(t.normal.abs_diff_eq(normal, 1e-6), "{wall_first}: {t:?}");
        let tris: Vec<ModelTri> = statics
            .tris
            .iter()
            .map(|t| ModelTri {
                tri: t.tri.map(|v| v + at),
                ..*t
            })
            .collect();
        let at_once = CollisionWorld::build(&tiny_world(), &tris).shot_trace(start, end);
        assert!((at_once.fraction - floor).abs() < 1e-6, "{at_once:?}");
    }
}

/// At `modelscale` 2 a shot stops 0.25 world units off the wall, the normal turned back
/// (`cod_lnxded` 0x8051984).
#[test]
fn a_static_model_clips_in_its_scaled_frame() {
    let axis = crate::props::rotation(Vec3::new(0.0, 90.0, 0.0))
        * glam::Mat3::from_diagonal(Vec3::splat(2.0));
    let origin = Vec3::new(5000.0, 0.0, 50.0);
    let statics = wall_and_floor(true, origin, axis);
    let world = CollisionWorld::with_statics(&tiny_world(), &statics, KEPT);
    // The wall, model x 10, stands at world y 20 facing -y.
    let t = world.shot_trace(
        origin + Vec3::new(0.0, 0.0, 6.0),
        origin + Vec3::new(0.0, 40.0, 6.0),
    );
    assert!(
        (t.fraction - (20.0 - 2.0 * SURFACE_CLIP_EPSILON) / 40.0).abs() < 1e-6,
        "{t:?}"
    );
    assert!(t.normal.abs_diff_eq(-Vec3::Y, 1e-5), "{t:?}");
}

/// 400 triangles, from slivers to some hundred units, every fifth a twin of the one before it.
#[test]
fn a_big_surface_of_a_static_model_answers_as_its_flat_walk() {
    let mut seed = 5u32;
    let mut r = move |span: f32| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        ((seed >> 8) as f32 / (1 << 24) as f32 - 0.5) * span
    };
    let mut at = move |span: f32| Vec3::new(r(span), r(span), r(span));
    let mut tris: Vec<ModelTri> = Vec::new();
    for i in 0..400 {
        let (a, size) = (at(300.0), [0.02, 2.0, 20.0, 400.0][i % 4]);
        let twin = tris.last().filter(|_| i % 5 == 4).map(|t| t.tri);
        tris.push(ModelTri {
            tri: twin.unwrap_or_else(|| [a, a + at(100.0), a + at(size)]),
            contents: CONTENTS_SOLID,
            surface_flags: i as u32,
        });
    }
    let origin = Vec3::new(5000.0, 0.0, 50.0);
    let statics = StaticModels {
        surfs: vec![ModelSurf {
            tris: 0..tris.len(),
            rot: glam::Quat::IDENTITY,
            pos: Vec3::ZERO,
            mins: Vec3::splat(-400.0),
            maxs: Vec3::splat(400.0),
        }],
        placed: vec![StaticModel {
            origin,
            axis: glam::Mat3::IDENTITY,
            surfs: 0..1,
        }],
        tris,
    };
    let world = CollisionWorld::with_statics(&tiny_world(), &statics, KEPT);
    let mut hits = 0;
    for i in 0..4000 {
        // Every other line just past a triangle's corner, inside the clip's slack.
        let [a, b, c] = statics.tris[i % 400].tri;
        let (s, past) = (at(500.0), a - ((c - a) + (b - a)) * 0.0009);
        let e = [at(500.0), past + (past - s)][i % 2];
        let (start, end) = (origin + s, origin + e);
        let (s, e) = (start - origin, end - origin);
        let flat = clip_model_surfs(s, e, &statics.tris, &statics.surfs, MASK_SHOT, 1.0);
        let t = world.shot_trace(start, end);
        let tree = t.hit.map(|_| (t.fraction, t.normal, t.surface_flags));
        assert_eq!(tree, flat, "{start} {end}");
        hits += u32::from(flat.is_some());
    }
    assert!(hits > 300, "{hits} hits");
}

/// `trap_Trace` and `trap_TraceCapsule` leave the static models to the locational trace.
#[test]
fn model_triangles_never_meet_a_movement_trace() {
    let world = CollisionWorld::build(&tiny_world(), &prop_wall(CONTENTS_SOLID));
    let (start, end) = (Vec3::new(4900.0, 0.0, 10.0), Vec3::new(5100.0, 0.0, 10.0));
    assert_eq!(
        world.box_trace(start, end, Vec3::ZERO, Vec3::ZERO).fraction,
        1.0
    );
    let mins = Vec3::new(-15.0, -15.0, 0.0);
    let maxs = Vec3::new(15.0, 15.0, 70.0);
    assert_eq!(world.box_trace(start, end, mins, maxs).fraction, 1.0);
    assert!(world.shot_trace(start, end).fraction < 1.0);
}
use crate::mapworld::{self, MapWorld};
use glam::Vec3;

/// One axial brush (-64,-64,-16)..(64,64,0), one upward triangle patch
/// at z=10 over x,y in 100..200.
pub(crate) fn tiny_world() -> MapWorld {
    let dist = |v: f32| v.to_bits();
    let side = |v: f32| mapworld::BrushSide {
        plane_or_dist: dist(v),
        material: 0,
    };
    let mut bsp = MapWorld {
        materials: vec![mapworld::Material {
            name: "textures/test/solid".into(),
            surface_flags: 0,
            content_flags: 0x1,
        }],
        brush_sides: vec![
            side(-64.0),
            side(64.0), // xmin, xmax
            side(-64.0),
            side(64.0), // ymin, ymax
            side(-16.0),
            side(0.0), // zmin, zmax
        ],
        brushes: vec![mapworld::Brush {
            first_side: 0,
            num_sides: 6,
            material: 0,
        }],
        models: vec![mapworld::Model {
            mins: [-64.0, -64.0, -16.0],
            maxs: [64.0, 64.0, 0.0],
            first_soup: 0,
            num_soups: 0,
            first_brush: 0,
            partitions: (0, 0),
            num_brushes: 1,
        }],
        ..Default::default()
    };
    push_tri_patches(
        &mut bsp,
        &[[
            Vec3::new(100.0, 100.0, 10.0),
            Vec3::new(200.0, 100.0, 10.0),
            Vec3::new(100.0, 200.0, 10.0),
        ]],
        0,
    );
    bsp
}

fn vert(pos: [f32; 3]) -> mapworld::DrawVert {
    mapworld::DrawVert {
        pos,
        uv: [0.0; 2],
        lm_uv: [0.0; 2],
        normal: [0.0, 0.0, 1.0],
        color: [255; 4],
    }
}

#[test]
fn builds_brush_planes_from_axial_bounds() {
    let world = CollisionWorld::build(&tiny_world(), &[]);
    assert_eq!(world.brushes.len(), 1);
    let planes = &world.brushes[0].planes;
    assert_eq!(planes.len(), 6);
    // zmax face: normal +Z, dist 0
    assert!(
        planes
            .iter()
            .any(|(n, d)| n.abs_diff_eq(Vec3::Z, 1e-6) && *d == 0.0)
    );
    // xmin face: normal -X, dist 64 (inside test: -x <= 64  =>  x >= -64)
    assert!(
        planes
            .iter()
            .any(|(n, d)| n.abs_diff_eq(-Vec3::X, 1e-6) && *d == 64.0)
    );
}

#[test]
fn builds_patches_and_answers_aabb_queries() {
    let world = CollisionWorld::build(&tiny_world(), &[]);
    assert_eq!(world.patches.len(), 1);
    let mut out = Vec::new();
    world.candidates(
        Vec3::new(140.0, 140.0, 0.0),
        Vec3::new(150.0, 150.0, 20.0),
        &mut out,
    );
    assert!(out.iter().any(|p| matches!(p, Prim::Patch(_))));
    out.clear();
    world.candidates(
        Vec3::new(0.0, 0.0, -8.0),
        Vec3::new(1.0, 1.0, 8.0),
        &mut out,
    );
    assert!(out.iter().any(|p| matches!(p, Prim::Brush(_))));
    out.clear();
    world.candidates(
        Vec3::new(9000.0, 9000.0, 0.0),
        Vec3::new(9001.0, 9001.0, 1.0),
        &mut out,
    );
    assert!(out.is_empty());
}

#[test]
fn builds_mp_pavlov_world() {
    let Some(data) = crate::testing::real_bsp() else {
        return;
    };
    let bsp = crate::bsp::parse(&data).unwrap();
    let world = CollisionWorld::build(&bsp, &[]);
    // model 0's 7575 solid+playerclip brushes plus its two stray
    // non-trigger submodel clips; the 32 trigger brushes stay hollow
    assert_eq!(world.brushes.len(), 7577);
    // terrain triangles and lump 24's patches
    assert!(world.tris.len() > 4_000, "{}", world.tris.len());
    assert_eq!(world.patches.len(), bsp.patches.len());
    // a query around a known spawn; only holds if candidates() walks from the root
    let mut out = Vec::new();
    world.candidates(
        Vec3::new(-9100.0, 8950.0, -50.0),
        Vec3::new(-8800.0, 9250.0, 150.0),
        &mut out,
    );
    assert!(!out.is_empty());
}

/// Six triangle patches 1000 units apart along X: the median split
/// yields a 3-node BVH, so root (0) and last-pushed node (2) differ and
/// a walk that starts anywhere but the root misses the low-X leaf.
fn spread_tris_world() -> MapWorld {
    const N: usize = 6;
    let tris: Vec<[Vec3; 3]> = (0..N)
        .map(|i| {
            let ox = i as f32 * 1000.0;
            [
                Vec3::new(ox, 0.0, 10.0),
                Vec3::new(ox + 10.0, 0.0, 10.0),
                Vec3::new(ox, 10.0, 10.0),
            ]
        })
        .collect();
    let mut bsp = MapWorld {
        materials: vec![mapworld::Material {
            name: "textures/test/solid".into(),
            surface_flags: 0,
            content_flags: 0x1,
        }],
        models: vec![mapworld::Model {
            mins: [0.0, 0.0, 0.0],
            maxs: [0.0, 0.0, 0.0],
            first_soup: 0,
            num_soups: 0,
            first_brush: 0,
            partitions: (0, 0),
            num_brushes: 0,
        }],
        ..Default::default()
    };
    push_tri_patches(&mut bsp, &tris, 0);
    bsp
}

fn world() -> CollisionWorld {
    CollisionWorld::build(&tiny_world(), &[])
}

#[test]
fn ray_down_hits_brush_top() {
    let t = world().box_trace(
        Vec3::new(0.0, 0.0, 100.0),
        Vec3::new(0.0, 0.0, -100.0),
        Vec3::ZERO,
        Vec3::ZERO,
    );
    assert!(t.fraction < 1.0 && !t.startsolid);
    assert!(t.normal.abs_diff_eq(Vec3::Z, 1e-5));
    // stops SURFACE_CLIP_EPSILON-ish above the face at z=0
    assert!((t.endpos.z - 0.0).abs() < 0.2, "endpos {}", t.endpos);
}

#[test]
fn box_down_rests_on_brush_by_its_mins() {
    let t = world().box_trace(
        Vec3::new(0.0, 0.0, 100.0),
        Vec3::new(0.0, 0.0, -100.0),
        Vec3::new(-15.0, -15.0, 0.0),
        Vec3::new(15.0, 15.0, 70.0),
    );
    // bbox mins.z = 0 => origin comes to rest at the face, z ~ 0
    assert!(t.fraction < 1.0 && (t.endpos.z - 0.0).abs() < 0.2);
}

/// It enters the side 0.005 before it leaves the top; Q3's backed-off leave would clear the edge
/// (coduo-vehicles.md 17.5).
#[test]
fn a_box_sweep_over_an_edge_leaves_without_the_epsilon() {
    let (mins, maxs) = (Vec3::splat(-1.0), Vec3::splat(1.0));
    let (start, end) = (Vec3::new(-70.05, 0.0, -4.0), Vec3::new(-60.05, 0.0, 6.0));
    let block = world().box_sweep(start, end, mins, maxs, 0x1, None);
    // The same box as a model 128 up, moved up as much again.
    let up = Vec3::Z * 128.0;
    let door = submodel_test_world("", &[([-64.0, -64.0, 112.0], [64.0, 64.0, 128.0])]);
    door.set_model_pose(1, up, Vec3::ZERO);
    let posed = door.box_trace(start + up * 2.0, end + up * 2.0, mins, maxs);
    let mut entity = Trace::clear(end);
    let (lo, hi) = (Vec3::new(-64.0, -64.0, -16.0), Vec3::new(64.0, 64.0, 0.0));
    clip_entity_box(
        &mut entity,
        start,
        end,
        mins,
        maxs,
        lo,
        hi,
        1,
        7,
        Arith::Kept,
    );
    for (what, t) in [("block", block), ("posed", posed), ("entity box", entity)] {
        assert!((t.fraction - 0.4925).abs() < 1e-5, "{what}: {t:?}");
        assert!(t.normal.abs_diff_eq(-Vec3::X, 1e-6), "{what}: {t:?}");
    }
}

#[test]
fn miss_returns_full_fraction() {
    let t = world().box_trace(
        Vec3::new(500.0, 500.0, 100.0),
        Vec3::new(500.0, 500.0, 50.0),
        Vec3::ZERO,
        Vec3::ZERO,
    );
    assert_eq!(t.fraction, 1.0);
    assert_eq!(t.endpos, Vec3::new(500.0, 500.0, 50.0));
}

#[test]
fn start_inside_brush_is_startsolid() {
    let t = world().box_trace(
        Vec3::new(0.0, 0.0, -8.0),
        Vec3::new(0.0, 0.0, -8.0),
        Vec3::ZERO,
        Vec3::ZERO,
    );
    assert!(t.startsolid && t.allsolid && t.fraction == 0.0);
}

#[test]
fn ray_down_hits_triangle() {
    let t = world().box_trace(
        Vec3::new(120.0, 120.0, 100.0),
        Vec3::new(120.0, 120.0, -100.0),
        Vec3::ZERO,
        Vec3::ZERO,
    );
    assert!(t.fraction < 1.0);
    assert!(t.normal.abs_diff_eq(Vec3::Z, 1e-4));
    assert!((t.endpos.z - 10.0).abs() < 0.2);
}

#[test]
fn box_sideways_into_triangle_edge_stops_outside() {
    let t = world().box_trace(
        Vec3::new(50.0, 120.0, 10.0),
        Vec3::new(150.0, 120.0, 10.0),
        Vec3::splat(-5.0),
        Vec3::splat(5.0),
    );
    assert!(t.fraction < 1.0);
    assert!(
        t.endpos.x <= 95.5,
        "box center should stop before the edge, got {}",
        t.endpos.x
    );
}

#[test]
fn answers_aabb_queries_across_a_multi_node_bvh() {
    let world = CollisionWorld::build(&spread_tris_world(), &[]);
    assert_eq!(world.patches.len(), 6);

    // low-X triangle: only reachable from the true root
    let mut out = Vec::new();
    world.candidates(
        Vec3::new(-5.0, -5.0, 0.0),
        Vec3::new(15.0, 15.0, 20.0),
        &mut out,
    );
    assert!(out.iter().any(|p| matches!(p, Prim::Patch(0))));

    // high-X triangle (index 5)
    out.clear();
    let ox = 5.0 * 1000.0;
    world.candidates(
        Vec3::new(ox - 5.0, -5.0, 0.0),
        Vec3::new(ox + 15.0, 15.0, 20.0),
        &mut out,
    );
    assert!(out.iter().any(|p| matches!(p, Prim::Patch(5))));

    // nowhere near any triangle
    out.clear();
    world.candidates(
        Vec3::new(50_000.0, 50_000.0, 0.0),
        Vec3::new(50_001.0, 50_001.0, 1.0),
        &mut out,
    );
    assert!(out.is_empty());
}

/// Every prim clipped, no traversal: the oracle for the ordered walk.
fn brute_trace(world: &CollisionWorld, start: Vec3, end: Vec3, mins: Vec3, maxs: Vec3) -> Trace {
    let mut trace = Trace::clear(end);
    let capsule = Capsule::of(mins, maxs);
    let sweep = capsule_sweep(start, end, mins, maxs);
    for brushes in [true, false] {
        for (prim, _) in &world.prims {
            if trace.fraction <= 0.0 || brushes != matches!(prim, Prim::Brush(_)) {
                continue;
            }
            match *prim {
                Prim::Brush(i) => {
                    let brush = &world.brushes[i as usize];
                    clip_brush_capsule(
                        &mut trace,
                        &sweep,
                        capsule.offset,
                        &brush.planes,
                        &brush.side_surface_flags,
                        *prim,
                        Arith::Kept,
                        false,
                    );
                }
                Prim::Terrain(i) => {
                    let sw = TraceInput::new(start, end, mins, maxs, capsule, u32::MAX);
                    world.clip_terrain(i, &sw, &mut trace);
                }
                Prim::Tri(_) => unreachable!(),
                Prim::Patch(i) => {
                    clip_patch(
                        &mut trace,
                        start,
                        end,
                        capsule,
                        &world.patches[i as usize],
                        Arith::Kept,
                        *prim,
                    );
                }
                // A movement trace never clips the static models.
                Prim::Static(_) => {}
                // Never stored in world.prims.
                Prim::Model(_) | Prim::Body(_) | Prim::Clip(_) => unreachable!(),
            }
        }
    }
    trace.endpos = cm_endpos(start, end, mins, maxs, trace.fraction, Arith::Kept);
    trace
}

/// Deterministic xorshift, so a failure reproduces.
fn rng(seed: &mut u64) -> f32 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    (*seed >> 40) as f32 / (1u64 << 24) as f32
}

fn check_against_brute(world: &CollisionWorld, lo: Vec3, hi: Vec3, sweeps: usize, seed: u64) {
    let mut s = seed;
    let mut hits = 0;
    for _ in 0..sweeps {
        let r = |s: &mut u64| Vec3::new(rng(s), rng(s), rng(s));
        let start = lo + (hi - lo) * r(&mut s);
        let end = lo + (hi - lo) * r(&mut s);
        let (mins, maxs) = if rng(&mut s) < 0.5 {
            (Vec3::ZERO, Vec3::ZERO)
        } else {
            (Vec3::new(-15.0, -15.0, 0.0), Vec3::new(15.0, 15.0, 60.0))
        };
        let a = world.box_trace(start, end, mins, maxs);
        let b = brute_trace(world, start, end, mins, maxs);
        assert!(
            (a.fraction - b.fraction).abs() <= 1e-5,
            "{start} -> {end}: {a:?} vs {b:?}"
        );
        assert_eq!(
            (a.startsolid, a.allsolid),
            (b.startsolid, b.allsolid),
            "{start} -> {end}"
        );
        if a.fraction < 1.0 {
            hits += 1;
            assert!(
                a.normal.abs_diff_eq(b.normal, 1e-4),
                "{start} -> {end}: {a:?} vs {b:?}"
            );
        }
    }
    assert!(hits > 20, "too few hits to trust the oracle: {hits}");
}

#[test]
fn ordered_walk_matches_brute_force_on_synthetic_worlds() {
    let w = spread_tris_world();
    // bounds hug triangle 0 so 300 sweeps land plenty of hits
    check_against_brute(
        &CollisionWorld::build(&w, &[]),
        Vec3::new(-20.0, -20.0, -20.0),
        Vec3::new(30.0, 30.0, 30.0),
        300,
        0x9E3779B97F4A7C15,
    );
    let w = test_world(&[(Vec3::new(50.0, -400.0, 0.0), Vec3::new(100.0, 400.0, 100.0))]);
    check_against_brute(
        &w,
        Vec3::new(-300.0, -300.0, -50.0),
        Vec3::new(300.0, 300.0, 200.0),
        300,
        0xD1B54A32D192ED03,
    );
}

#[test]
fn the_leaf_replay_matches_a_second_walk_on_mp_pavlov() {
    let Some(fs) = crate::testing::game_fs() else {
        return;
    };
    let bsp = crate::bsp::parse(&fs.read("maps/mp/mp_pavlov.bsp").unwrap()).unwrap();
    // With the props, so a shot walks the static models' subtree.
    let world =
        CollisionWorld::with_statics(&bsp, &crate::props::static_models(&fs, &bsp.entities), KEPT);
    assert_ne!(world.models_root, u32::MAX);
    let (lo, hi) = crate::mesh::map_bounds(&bsp);
    let mut s = 0x9E3779B97F4A7C15u64;
    let mut hits = 0;
    for i in 0..3000 {
        let r = |s: &mut u64| Vec3::new(rng(s), rng(s), rng(s));
        let start = Vec3::from(lo) + (Vec3::from(hi) - Vec3::from(lo)) * r(&mut s);
        let end = start + (r(&mut s) - Vec3::splat(0.5)) * if i % 2 == 0 { 100.0 } else { 2000.0 };
        let (mins, maxs) = if i % 3 == 0 {
            (Vec3::ZERO, Vec3::ZERO)
        } else {
            (Vec3::new(-15.0, -15.0, 0.0), Vec3::new(15.0, 15.0, 70.0))
        };
        let both = |f: &dyn Fn() -> Trace| {
            TWO_WALKS.set(false);
            let a = f();
            TWO_WALKS.set(true);
            let b = f();
            TWO_WALKS.set(false);
            (a, b)
        };
        for (a, b) in [
            both(&|| world.box_trace(start, end, mins, maxs)),
            both(&|| world.shot_trace(start, end)),
        ] {
            assert_eq!(
                a.fraction.to_bits(),
                b.fraction.to_bits(),
                "{start} -> {end}"
            );
            assert_eq!(a.endpos, b.endpos);
            assert_eq!(a.normal, b.normal);
            assert_eq!(
                (a.startsolid, a.allsolid, format!("{:?}", a.hit)),
                (b.startsolid, b.allsolid, format!("{:?}", b.hit))
            );
            assert_eq!(a.surface_flags, b.surface_flags);
            hits += usize::from(a.fraction < 1.0);
        }
        let clear = world.shot_trace(start, end).fraction >= 1.0;
        assert_eq!(world.line_clear(start, end), clear, "{start} -> {end}");
    }
    assert!(hits > 1000, "{hits}");
}

/// The floor brush at x 232..552, y 1096..1408 on mp_carentan is cobble (17) with a wood top (21);
/// retail's steps are wood (probe_surfside, docs/research/bsp-ibsp59-format.md).
#[test]
fn a_trace_reports_the_side_it_stops_on() {
    let Some(data) = crate::testing::game_fs().and_then(|fs| fs.read("maps/mp/mp_carentan.bsp"))
    else {
        return;
    };
    let bsp = crate::bsp::parse(&data).unwrap();
    let world = CollisionWorld::build(&bsp, &[]);
    let t = world.point_trace(
        Vec3::new(450.0, 1252.0, 40.0),
        Vec3::new(450.0, 1252.0, 0.0),
        MASK_PLAYERSOLID,
        false,
    );
    let Some(Prim::Brush(b)) = t.hit else {
        panic!("{:?}", t.hit);
    };
    assert_eq!(
        &*world.brushes[b as usize].material,
        "textures/normandy/floors/rock@cobbl_patrn1a"
    );
    assert_eq!(sound_material(t.surface_flags), 21);
}

/// At (817.4, 694.6) on mp_carentan: brush 3882's material 4 before brush 3880's 21, as retail
/// 1.1d, 1.5b and UO step there (the patchwalk captures, bsp-ibsp59-format.md "The leaf walk").
#[test]
fn a_capsule_on_two_floor_brushes_reads_the_first_in_leaf_order() {
    let Some(data) = crate::testing::game_fs().and_then(|fs| fs.read("maps/mp/mp_carentan.bsp"))
    else {
        return;
    };
    let bsp = crate::bsp::parse(&data).unwrap();
    let at = Vec3::new(817.44934, 694.5726, 8.125);
    let (mins, maxs) = (Vec3::new(-15.0, -15.0, 0.0), Vec3::new(15.0, 15.0, 70.0));
    for arith in [Arith::Kept, Arith::Stored] {
        let none = StaticModels::default();
        let world = CollisionWorld::with_statics(&bsp, &none, TraceBuild::server(arith));
        let t = world.move_trace(
            at + Vec3::Z * 0.25,
            at - Vec3::Z * 0.25,
            mins,
            maxs,
            MASK_PLAYERSOLID,
        );
        assert_eq!(t.fraction, 0.5, "{arith:?}");
        assert_eq!(sound_material(t.surface_flags), 4, "{arith:?} {:?}", t.hit);
    }
}

/// Model 0 in retail's leaf order alone, then the rest as `walk_tree`
/// clips it after its leaf walk, no prim left out by its box: retail's answer to a trace.
fn leaf_order_trace(
    world: &CollisionWorld,
    start: Vec3,
    end: Vec3,
    mins: Vec3,
    maxs: Vec3,
    boxed: bool,
) -> Trace {
    let capsule = if boxed {
        Capsule::wide(mins, maxs)
    } else {
        Capsule::of(mins, maxs)
    };
    let sweep = TraceInput {
        boxed,
        long: None,
        ..TraceInput::new(start, end, mins, maxs, capsule, MASK_PLAYERSOLID)
    };
    let mut trace = Trace::clear(end);
    world.clip_leaf_walk::<false>(world.leaf_walk.as_ref().unwrap(), &sweep, &mut trace);
    world.trace_world(&mut Walk::new(sweep, true), &mut trace);
    trace
}

/// A standing player's sweeps, as a capsule and as a box, and long rays (bsp-ibsp59-format.md, "The
/// leaf walk"): near ties, stops at 0, and terrain no leaf on the walk lists.
#[test]
fn near_ties_read_as_retails_leaf_order() {
    let (mins, maxs) = (Vec3::new(-15.0, -15.0, 0.0), Vec3::new(15.0, 15.0, 70.0));
    for map in ["mp_depot", "mp_brecourt"] {
        let Some(data) =
            crate::testing::game_fs_11().and_then(|fs| fs.read(&format!("maps/mp/{map}.bsp")))
        else {
            return;
        };
        let bsp = crate::bsp::parse(&data).unwrap();
        let world = CollisionWorld::build(&bsp, &[]);
        let (lo, hi) = crate::mesh::map_bounds(&bsp);
        let (lo, hi) = (Vec3::from(lo), Vec3::from(hi));
        let mut s = 0x2545F4914F6CDD1Du64;
        let (mut traces, mut stopped, mut wrong) = (0, 0, Vec::new());
        for k in 0..6000 {
            let r = |s: &mut u64| Vec3::new(rng(s), rng(s), rng(s));
            let p = lo + (hi - lo) * r(&mut s);
            let down = world.move_trace(p, p - Vec3::Z * 2000.0, mins, maxs, MASK_PLAYERSOLID);
            if down.fraction >= 1.0 || down.startsolid {
                continue;
            }
            let o = down.endpos;
            let (a, b) = match k % 3 {
                0 => (o + Vec3::Z * 0.25, o - Vec3::Z * 0.25),
                1 => {
                    let run = (r(&mut s) - Vec3::splat(0.5)).with_z(0.0) * 40.0;
                    (o + Vec3::Z * 0.125, o + run + Vec3::Z * 0.125)
                }
                _ => (o + Vec3::Z * 18.0, o - Vec3::Z * 9.0),
            };
            let eye = o + Vec3::Z * 60.0;
            let far = eye + (r(&mut s) - Vec3::splat(0.5)) * 8192.0;
            let none = Vec3::ZERO;
            for (a, b, mins, maxs, boxed) in [
                (a, b, mins, maxs, k % 2 == 1),
                (eye, far, none, none, false),
                (o + Vec3::Z * 18.0, far, mins, maxs, false),
            ] {
                let ours =
                    world.trace_shape(a, b, mins, maxs, MASK_PLAYERSOLID, false, None, boxed);
                let retail = leaf_order_trace(&world, a, b, mins, maxs, boxed);
                traces += 1;
                stopped += usize::from(maxs == none && ours.fraction < 1.0);
                let key = |t: &Trace| {
                    (
                        t.fraction.to_bits(),
                        t.normal.to_array().map(f32::to_bits),
                        t.surface_flags,
                        t.startsolid,
                        t.allsolid,
                    )
                };
                if key(&ours) != key(&retail) {
                    wrong.push(format!(
                        "{map} {a} -> {b} boxed {boxed}: {ours:?} vs {retail:?}"
                    ));
                }
            }
        }
        assert!(
            traces > 6000 && stopped > 1000,
            "{map}: {traces}, {stopped}"
        );
        assert!(
            wrong.is_empty(),
            "{} of {traces}:\n{}",
            wrong.len(),
            wrong.join("\n")
        );
    }
}

/// mp_depot: brushes 182 and 193 both stop a run at 0, and a step-down starts in brush 5285 past
/// the floor; mp_railyard: two terrain triangles at 0 (bsp-ibsp59-format.md, "The leaf walk").
#[test]
fn a_capsule_stopped_at_0_reads_the_first_in_leaf_order() {
    let Some(fs) = crate::testing::game_fs_11() else {
        return;
    };
    let (mins, maxs) = (Vec3::new(-15.0, -15.0, 0.0), Vec3::new(15.0, 15.0, 70.0));
    for (map, a, b) in [
        (
            "mp_depot",
            [-2682.3232, -1800.0657, -31.750011],
            [-2674.6855, -1785.2223, -31.750011],
        ),
        (
            "mp_depot",
            [978.2998, 1853.0566, 42.067444],
            [978.2998, 1853.0566, 15.067444],
        ),
        (
            "mp_railyard",
            [2404.5742, 4883.2344, -95.75002],
            [2411.0657, 4897.0728, -95.75002],
        ),
    ] {
        let bsp = crate::bsp::parse(&fs.read(&format!("maps/mp/{map}.bsp")).unwrap()).unwrap();
        let world = CollisionWorld::build(&bsp, &[]);
        let (a, b) = (Vec3::from(a), Vec3::from(b));
        let ours = world.trace_shape(a, b, mins, maxs, MASK_PLAYERSOLID, false, None, false);
        let retail = leaf_order_trace(&world, a, b, mins, maxs, false);
        assert_eq!(ours.fraction, 0.0, "{map} {a}");
        assert_eq!(
            (ours.hit, ours.normal, ours.surface_flags, ours.allsolid),
            (
                retail.hit,
                retail.normal,
                retail.surface_flags,
                retail.allsolid
            ),
            "{map} {a}"
        );
    }
}

/// Every stock 1.1 map (`LEAF_MAPS` narrows it, `LEAF_SAMPLES` spots a map): each difference from
/// the leaf walk, `in` (the walk enters an open leaf) or `out` (only solid ones). Run in release.
#[test]
#[ignore = "tool: a census, COD_DIR at 1.1, every stock map; run in release"]
fn leaf_order_census() {
    let Some(fs) = crate::testing::game_fs_11() else {
        return;
    };
    let maps = std::env::var("LEAF_MAPS").unwrap_or_else(|_| {
        "mp_brecourt mp_carentan mp_chateau mp_dawnville mp_depot mp_harbor mp_hurtgen \
         mp_pavlov mp_powcamp mp_railyard mp_rocket mp_ship"
            .into()
    });
    let samples: usize = std::env::var("LEAF_SAMPLES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(30000);
    let (mins, maxs) = (Vec3::new(-15.0, -15.0, 0.0), Vec3::new(15.0, 15.0, 70.0));
    let (mut total, mut zeros, mut wrong) = (0usize, 0usize, Vec::new());
    for map in maps.split_whitespace() {
        let bsp = crate::bsp::parse(&fs.read(&format!("maps/mp/{map}.bsp")).unwrap()).unwrap();
        let world = CollisionWorld::build(&bsp, &[]);
        let walk = world.leaf_walk.as_ref().unwrap();
        let (lo, hi) = crate::mesh::map_bounds(&bsp);
        let (lo, hi) = (Vec3::from(lo), Vec3::from(hi));
        let mut s = 0x2545F4914F6CDD1Du64;
        for k in 0..samples {
            let r = |s: &mut u64| Vec3::new(rng(s), rng(s), rng(s));
            let p = lo + (hi - lo) * r(&mut s);
            let down = world.move_trace(p, p - Vec3::Z * 2000.0, mins, maxs, MASK_PLAYERSOLID);
            if down.fraction >= 1.0 || down.startsolid {
                continue;
            }
            let o = down.endpos;
            let (a, b) = match k % 3 {
                0 => (o + Vec3::Z * 0.25, o - Vec3::Z * 0.25),
                1 => {
                    let run = (r(&mut s) - Vec3::splat(0.5)).with_z(0.0) * 40.0;
                    (o + Vec3::Z * 0.125, o + run + Vec3::Z * 0.125)
                }
                _ => (o + Vec3::Z * 18.0, o - Vec3::Z * 9.0),
            };
            let mid = (mins + maxs) * 0.5;
            let mut open = false;
            walk.visit(
                (a + mid).to_array(),
                (b + mid).to_array(),
                (maxs - mid).to_array(),
                false,
                1.0,
                |_| crate::bounds::Bounds::ALL,
                |leaf, _, _| {
                    open |= bsp.leafs[leaf as usize].cluster >= 0;
                    1.0
                },
            );
            for boxed in [false, true] {
                let ours =
                    world.trace_shape(a, b, mins, maxs, MASK_PLAYERSOLID, false, None, boxed);
                let retail = leaf_order_trace(&world, a, b, mins, maxs, boxed);
                total += 1;
                zeros += usize::from(!boxed && ours.fraction <= 0.0);
                let key = |t: &Trace| {
                    (
                        t.fraction.to_bits(),
                        t.normal.to_array().map(f32::to_bits),
                        t.surface_flags,
                        t.startsolid,
                        t.allsolid,
                    )
                };
                if key(&ours) != key(&retail) {
                    wrong.push(format!(
                        "{} {map} {a} -> {b} boxed {boxed}: {:?} {:?} {} vs {:?} {:?} {}",
                        if open { "in" } else { "out" },
                        ours.hit,
                        ours.normal,
                        ours.fraction,
                        retail.hit,
                        retail.normal,
                        retail.fraction
                    ));
                }
            }
        }
    }
    println!(
        "{total} traces, {zeros} capsules stopped at 0, {} differ",
        wrong.len()
    );
    for w in &wrong {
        println!("  {w}");
    }
}

#[test]
fn ordered_walk_matches_brute_force_on_mp_pavlov() {
    let Some(data) = crate::testing::real_bsp() else {
        return;
    };
    let bsp = crate::bsp::parse(&data).unwrap();
    let world = CollisionWorld::build(&bsp, &[]);
    let (lo, hi) = crate::mesh::map_bounds(&bsp);
    // short sweeps so most of them hit something
    let mut s = 0x2545F4914F6CDD1Du64;
    let mut hits = 0;
    for _ in 0..200 {
        let r = |s: &mut u64| Vec3::new(rng(s), rng(s), rng(s));
        let start = Vec3::from(lo) + (Vec3::from(hi) - Vec3::from(lo)) * r(&mut s);
        let end = start + (r(&mut s) - Vec3::splat(0.5)) * 600.0;
        let a = world.box_trace(start, end, Vec3::ZERO, Vec3::ZERO);
        let b = brute_trace(&world, start, end, Vec3::ZERO, Vec3::ZERO);
        assert!(
            (a.fraction - b.fraction).abs() <= 1e-5,
            "{start} -> {end}: {a:?} vs {b:?}"
        );
        assert_eq!((a.startsolid, a.allsolid), (b.startsolid, b.allsolid));
        hits += (a.fraction < 1.0) as usize;
    }
    assert!(hits > 20, "{hits}");
}

/// Model 0: floor z -16..0 over +-1024. Model 1: a door brush local
/// (-8..8)^2 x 0..64 plus a stray render triangle at local x -60..-20,
/// placed by an entity at (200, 0, 0).
fn two_model_world(classname: &str) -> MapWorld {
    let dist = |v: f32| v.to_bits();
    let side = |v: f32| mapworld::BrushSide {
        plane_or_dist: dist(v),
        material: 0,
    };
    let mut brush_sides = Vec::new();
    let mut push_box = |lo: [f32; 3], hi: [f32; 3]| {
        for axis in 0..3 {
            brush_sides.push(side(lo[axis]));
            brush_sides.push(side(hi[axis]));
        }
    };
    push_box([-1024.0, -1024.0, -16.0], [1024.0, 1024.0, 0.0]);
    push_box([-8.0, -8.0, 0.0], [8.0, 8.0, 64.0]);
    MapWorld {
        materials: vec![mapworld::Material {
            name: "textures/test/solid".into(),
            surface_flags: 0,
            content_flags: 0x1,
        }],
        soups: vec![mapworld::TriangleSoup {
            material: 0,
            lightmap: mapworld::NO_LIGHTMAP,
            first_vertex: 0,
            vertex_count: 3,
            index_count: 3,
            first_index: 0,
        }],
        verts: vec![
            vert([-60.0, 0.0, 30.0]),
            vert([-20.0, 0.0, 30.0]),
            vert([-60.0, 40.0, 30.0]),
        ],
        indices: vec![0, 1, 2],
        entities: format!(
            "{{\n\"classname\" \"{classname}\"\n\"model\" \"*1\"\n\"origin\" \"200 0 0\"\n}}"
        ),
        brush_sides,
        brushes: vec![
            mapworld::Brush {
                first_side: 0,
                num_sides: 6,
                material: 0,
            },
            mapworld::Brush {
                first_side: 6,
                num_sides: 6,
                material: 0,
            },
        ],
        models: vec![
            mapworld::Model {
                mins: [-1024.0; 3],
                maxs: [1024.0; 3],
                first_soup: 1,
                num_soups: 0,
                first_brush: 0,
                partitions: (0, 0),
                num_brushes: 1,
            },
            mapworld::Model {
                mins: [-8.0, -8.0, 0.0],
                maxs: [8.0, 8.0, 64.0],
                first_soup: 0,
                num_soups: 1,
                first_brush: 1,
                partitions: (0, 0),
                num_brushes: 1,
            },
        ],
        ..Default::default()
    }
}

/// What the nav build's walk memo reuses walks by.
#[test]
fn a_recording_covers_each_query_and_a_change_names_its_boxes() {
    let world = CollisionWorld::build(&two_model_world("script_brushmodel"), &[]);
    let (mins, maxs) = (Vec3::new(-15.0, -15.0, 0.0), Vec3::new(15.0, 15.0, 70.0));
    let p = Vec3::new(-50.0, 30.0, 5.0);
    let ((), outer) = recorded(|| {
        world.box_trace(
            Vec3::new(0.0, 0.0, 10.0),
            Vec3::new(100.0, 0.0, 10.0),
            mins,
            maxs,
        );
        let (_, inner) = recorded(|| world.point_contents(p));
        assert_eq!(inner, Reach { lo: p, hi: p });
    });
    assert_eq!(
        outer,
        Reach {
            lo: Vec3::new(-50.0, -15.0, 5.0),
            hi: Vec3::new(115.0, 30.0, 80.0)
        }
    );
    assert!(recorded(|| ()).1.is_empty());

    let brush = Reach {
        lo: Vec3::new(192.0, -8.0, 0.0),
        hi: Vec3::new(208.0, 8.0, 64.0),
    };
    let far = Reach {
        lo: Vec3::new(260.0, -8.0, 0.0),
        hi: Vec3::new(300.0, 8.0, 64.0),
    };
    let before = world.clip_state();
    assert!(before.changed(&world.clip_state()).is_empty());
    world.set_model_linked(1, false);
    let changed = before.changed(&world.clip_state());
    assert!(!changed.is_empty());
    assert!(
        changed
            .iter()
            .all(|b| b.meets(&brush, 0.0) && !b.meets(&far, 0.0))
    );
    world.set_model_linked(1, true);
    let parked = Reach {
        lo: brush.lo + Vec3::new(-200.0, 300.0, 0.0),
        hi: brush.hi + Vec3::new(-200.0, 300.0, 0.0),
    };
    world.set_model_instance(7, 1, Some((Vec3::new(0.0, 300.0, 0.0), Vec3::ZERO, 1)));
    let changed = before.changed(&world.clip_state());
    assert_eq!(changed.len(), 1);
    assert!(changed[0].meets(&parked, 0.0) && !changed[0].meets(&brush, 0.0));

    let off = Vec3::splat(35.0);
    let level = |x: f32| Vec3::new(x, 500.0, 100.0);
    let clear = |w: &CollisionWorld| w.box_trace(level(-54.61), level(221.54), off, off);
    assert_eq!(clear(&world).endpos.x, 221.54);
    let world = world.under(Arith::Stored);
    assert_eq!(
        clear(&world).endpos.x,
        221.53996,
        "the end as 1.5b stores it"
    );
}

#[test]
fn submodel_brush_collides_at_its_entity_origin() {
    let world = CollisionWorld::build(&two_model_world("script_brushmodel"), &[]);
    let t = world.box_trace(
        Vec3::new(150.0, 0.0, 32.0),
        Vec3::new(250.0, 0.0, 32.0),
        Vec3::ZERO,
        Vec3::ZERO,
    );
    assert!(t.fraction < 1.0, "ray should hit the placed door: {t:?}");
    assert!(
        (t.endpos.x - 192.0).abs() < 1.0,
        "should stop at the door face, got {t:?}"
    );
}

/// A prop face flush with a door's face (`cod_lnxded` 0x80916f4).
#[test]
fn a_static_model_wins_a_tie_with_a_submodel() {
    let face = |x: f32| {
        let c = |y: f32, z: f32| Vec3::new(x, y, z);
        let mt = |tri| ModelTri {
            tri,
            contents: CONTENTS_SOLID,
            surface_flags: 21 << 20,
        };
        [
            mt([c(-8.0, 0.0), c(8.0, 64.0), c(8.0, 0.0)]),
            mt([c(-8.0, 0.0), c(-8.0, 64.0), c(8.0, 64.0)]),
        ]
    };
    let (start, end) = (Vec3::new(150.0, 0.0, 32.0), Vec3::new(250.0, 0.0, 32.0));
    let door = CollisionWorld::build(&two_model_world("script_brushmodel"), &[]);
    let alone = door.shot_trace(start, end);
    assert!(matches!(alone.hit, Some(Prim::Brush(_))), "{alone:?}");
    let world = CollisionWorld::build(&two_model_world("script_brushmodel"), &face(192.0));
    let t = world.shot_trace(start, end);
    assert_eq!(t.fraction, alone.fraction);
    assert!(matches!(t.hit, Some(Prim::Model(_))), "{t:?}");
    assert_eq!(sound_material(t.surface_flags), 21);
}

#[test]
fn a_posed_submodel_clips_where_its_entity_is() {
    let world = CollisionWorld::build(&two_model_world("script_brushmodel"), &[]);
    let ray = |w: &CollisionWorld| {
        w.box_trace(
            Vec3::new(150.0, 0.0, 32.0),
            Vec3::new(350.0, 0.0, 32.0),
            Vec3::ZERO,
            Vec3::ZERO,
        )
        .endpos
        .x
    };
    world.set_model_pose(1, Vec3::new(300.0, 0.0, 0.0), Vec3::ZERO);
    assert!((ray(&world) - 292.0).abs() < 0.5, "{}", ray(&world));
    assert_ne!(world.point_contents(Vec3::new(300.0, 0.0, 32.0)), 0);
    assert_eq!(world.point_contents(Vec3::new(200.0, 0.0, 32.0)), 0);

    world.set_model_pose(1, Vec3::new(200.0, 0.0, 0.0), Vec3::new(0.0, 45.0, 0.0));
    let corner = 200.0 - 8.0 * std::f32::consts::SQRT_2;
    assert!((ray(&world) - corner).abs() < 0.5, "{}", ray(&world));

    world.set_model_pose(1, Vec3::new(200.0, 0.0, 0.0), Vec3::ZERO);
    assert!((ray(&world) - 192.0).abs() < 0.5, "{}", ray(&world));
}

#[test]
fn model_instances_clip_where_their_entities_stand() {
    let world = CollisionWorld::build(&two_model_world("script_brushmodel"), &[]);
    world.set_model_linked(1, false);
    let ray = |w: &CollisionWorld, skip: Option<Pusher>| {
        let t = w.trace_with_mask(
            Vec3::new(150.0, 0.0, 32.0),
            Vec3::new(450.0, 0.0, 32.0),
            Vec3::ZERO,
            Vec3::ZERO,
            MASK_PLAYERSOLID,
            false,
            skip,
        );
        (t.endpos.x, w.entity_num(&t))
    };
    assert_eq!(ray(&world, None).1, ENTITYNUM_NONE);
    world.set_model_instance(300, 1, Some((Vec3::new(250.0, 0.0, 0.0), Vec3::ZERO, 1)));
    world.set_model_instance(301, 1, Some((Vec3::new(400.0, 0.0, 0.0), Vec3::ZERO, 1)));
    let (x, e) = ray(&world, None);
    assert!((x - 242.0).abs() < 0.5 && e == 300, "{x} {e}");
    let (x, e) = ray(&world, Some(Pusher::Copy(300)));
    assert!((x - 392.0).abs() < 0.5 && e == 301, "{x} {e}");
    world.set_model_instance(300, 1, Some((Vec3::new(250.0, 0.0, 0.0), Vec3::ZERO, 0x4)));
    assert_eq!(ray(&world, None).1, 301, "contents off the mask");
    world.set_model_instance(301, 1, None);
    world.set_model_instance(300, 1, None);
    assert_eq!(ray(&world, None).1, ENTITYNUM_NONE);
}

/// Every coordinate is a multiple of 1/256, so moving a sweep with its brush rounds nothing. In the
/// second round the mover stands on the floor, which stops him before any entity.
#[test]
fn a_moved_brush_clips_as_at_its_spawn_place() {
    let (lo, hi) = ([-24.0, -40.0, 200.0], [24.0, 40.0, 264.0]);
    let worlds = [Arith::Kept, Arith::Stored].map(|arith| {
        let mover = || submodel_test_world("", &[(lo, hi)]).under(arith);
        let hull = mover();
        hull.set_model_linked(1, false);
        let floor = test_world(&[]).under(arith);
        let copy = test_world(&[(lo.into(), hi.into())]).under(arith);
        (mover(), floor, mover(), hull, copy)
    });
    let mut seed = 0x4492u64;
    let mut draw = |span: i64| (crate::rng::xorshift(&mut seed) >> 16) as i64 % (2 * span) - span;
    for on_floor in [false, true] {
        for i in 0..2000 {
            let (mins, maxs) = [
                (Vec3::ZERO, Vec3::ZERO),
                (Vec3::splat(-4.0), Vec3::splat(4.0)),
                (Vec3::new(-15.0, -15.0, 0.0), Vec3::new(15.0, 15.0, 70.0)),
            ][i % 3];
            let mut q = |units: i64| draw(units * 256) as f32 / 256.0;
            let mid = Vec3::Z * 232.0;
            let mut start = mid + Vec3::new(q(100), q(100), q(100));
            let mut end = start + Vec3::new(q(64), q(64), q(64));
            let near = q(1).abs() / 4.0;
            // A third of the starts stand a hair off a face, a third of the sweeps pass an edge.
            let axis = i / 9 % 3;
            let off = |k: usize, by: f32| match (i / 27 + k) % 2 {
                0 => hi[k] - mins[k] + by,
                _ => lo[k] - maxs[k] - by,
            };
            if i % 9 < 3 {
                start[axis] = off(axis, near);
                end = start + (mid - start) / 8.0;
            } else if i % 9 < 6 {
                let mut edge = mid;
                for k in [(axis + 1) % 3, (axis + 2) % 3] {
                    edge[k] = off(k, -near / 2.0);
                }
                end = edge * 2.0 - start;
            }
            let mut by = Vec3::new(500.0 + q(100).round(), q(400).round(), q(100).abs().round());
            if on_floor {
                start.z = near / 4.0 - mins.z;
                end.z = start.z - 1.0 - q(8).abs();
                // The brush holds him.
                by = Vec3::new(
                    start.x.round() + 300.0,
                    start.y.round(),
                    start.z.round() - 200.0,
                );
                (start.x, end.x) = (start.x + 300.0, end.x + 300.0);
            }
            let shift = if on_floor { Vec3::ZERO } else { by };
            for (still, floor, posed, hull, copy) in &worlds {
                posed.set_model_pose(1, by, Vec3::ZERO);
                hull.set_model_instance(300, 1, Some((by, Vec3::ZERO, 1)));
                copy.set_world_copy(299, Some((by, Vec3::ZERO, 1)));
                let plain = if on_floor { floor } else { still };
                let clip = |w: &CollisionWorld, by: Vec3| {
                    let t = w.box_trace(start + by, end + by, mins, maxs);
                    let bits = (t.fraction.to_bits(), t.normal.to_array().map(f32::to_bits));
                    (bits, t.startsolid, t.allsolid)
                };
                let want = clip(plain, Vec3::ZERO);
                assert!(!on_floor || want.0.0 == 0, "{i}: the floor stops him");
                for (what, w) in [("pose", posed), ("instance", hull), ("copy", copy)] {
                    let arith = w.arith();
                    assert_eq!(clip(w, shift), want, "{what} {arith:?} {i} {on_floor}");
                }
            }
        }
    }
}

/// UO 0x8059875: the jeep's collmap under a corpse its hull drove into (coduo-vehicles.md 11.7).
#[test]
fn a_contact_at_zero_ends_a_turned_instance_s_brushes() {
    let mut bsp = two_model_world("script_brushmodel");
    for (lo, hi) in [(-6.0f32, 6.0), (-6.0, 6.0), (60.0, 90.0)] {
        for v in [lo, hi] {
            bsp.brush_sides.push(mapworld::BrushSide {
                plane_or_dist: v.to_bits(),
                material: 0,
            });
        }
    }
    bsp.brushes.push(mapworld::Brush {
        first_side: 12,
        num_sides: 6,
        material: 0,
    });
    bsp.models[1].num_brushes = 2;
    let world = CollisionWorld::build(&bsp, &[]);
    world.set_model_linked(1, false);
    let at = Vec3::new(500.0, 0.0, 0.0);
    world.set_model_instance(300, 1, Some((at, Vec3::new(0.0, 90.0, 0.0), 1)));
    // A capsule resting a twentieth over the first brush's top, inside
    // the second from start to end.
    let (mins, maxs) = (Vec3::new(-4.0, -4.0, 0.0), Vec3::new(4.0, 4.0, 16.0));
    let start = at + Vec3::new(0.0, 0.0, 64.05);
    let t = world.trace_with_mask(
        start,
        start - Vec3::Z * 0.5,
        mins,
        maxs,
        MASK_PLAYERSOLID,
        false,
        None,
    );
    assert!(!t.allsolid && !t.startsolid, "{t:?}");
    assert_eq!(t.fraction, 0.0);
    assert!((t.normal - Vec3::Z).length() < 1e-5, "{:?}", t.normal);
    assert_eq!(world.entity_num(&t), 300);
}

#[test]
fn an_unlinked_model_instance_clips_again_once_relinked() {
    let world = CollisionWorld::build(&two_model_world("script_brushmodel"), &[]);
    let ray = |w: &CollisionWorld| {
        let t = w.trace_with_mask(
            Vec3::new(150.0, 0.0, 32.0),
            Vec3::new(450.0, 0.0, 32.0),
            Vec3::ZERO,
            Vec3::ZERO,
            MASK_PLAYERSOLID,
            false,
            None,
        );
        w.entity_num(&t)
    };
    assert_eq!(ray(&world), ENTITYNUM_WORLD, "the submodel itself");
    world.set_model_linked(1, false);
    assert_eq!(ray(&world), ENTITYNUM_NONE, "the submodel unlinked");
    world.set_model_instance(300, 1, Some((Vec3::new(250.0, 0.0, 0.0), Vec3::ZERO, 1)));
    assert!(world.unlink_model_instance(301).is_none());
    assert_eq!(ray(&world), 300);
    let unlinked = world.unlink_model_instance(300).unwrap();
    assert_eq!(ray(&world), ENTITYNUM_NONE);
    world.relink_model_instance(unlinked);
    assert_eq!(ray(&world), 300);
    world.clear_model_instances();
    assert_eq!(ray(&world), ENTITYNUM_NONE, "every instance cleared");
}

#[test]
fn a_model_trace_sees_only_that_model() {
    let world = CollisionWorld::build(&two_model_world("script_brushmodel"), &[]);
    let floor = Vec3::new(0.0, 0.0, -8.0);
    assert!(
        !world
            .model_trace(
                1,
                floor,
                floor,
                Vec3::ZERO,
                Vec3::ZERO,
                MASK_PLAYERSOLID,
                true
            )
            .startsolid
    );
    let door = Vec3::new(200.0, 0.0, 32.0);
    assert!(
        world
            .model_trace(
                1,
                door,
                door,
                Vec3::ZERO,
                Vec3::ZERO,
                MASK_PLAYERSOLID,
                true
            )
            .startsolid
    );
}

#[test]
fn trigger_submodels_do_not_collide() {
    let world = CollisionWorld::build(&two_model_world("trigger_multiple"), &[]);
    let t = world.box_trace(
        Vec3::new(150.0, 0.0, 32.0),
        Vec3::new(250.0, 0.0, 32.0),
        Vec3::ZERO,
        Vec3::ZERO,
    );
    assert_eq!(t.fraction, 1.0, "trigger brushes must stay hollow: {t:?}");
}

#[test]
fn submodel_render_triangles_leave_collision() {
    let world = CollisionWorld::build(&two_model_world("script_brushmodel"), &[]);
    // through the triangle's untranslated local spot: only the floor may stop this
    let t = world.box_trace(
        Vec3::new(-40.0, 20.0, 30.0),
        Vec3::new(-40.0, 20.0, -100.0),
        Vec3::ZERO,
        Vec3::ZERO,
    );
    assert!(
        (t.endpos.z - 0.0).abs() < 0.5,
        "should land on the floor, got {t:?}"
    );
}

fn water_world() -> MapWorld {
    let dist = |v: f32| v.to_bits();
    let side = |m: u32, v: f32| mapworld::BrushSide {
        plane_or_dist: dist(v),
        material: m,
    };
    let mut brush_sides = Vec::new();
    let mut brushes = Vec::new();
    for (m, lo, hi) in [
        (0u32, [-256.0, -256.0, -16.0], [256.0, 256.0, 0.0]),
        (1u32, [100.0, -100.0, -16.0], [300.0, 100.0, 36.0]),
    ] {
        for axis in 0..3 {
            brush_sides.push(side(m, lo[axis]));
            brush_sides.push(side(m, hi[axis]));
        }
        brushes.push(mapworld::Brush {
            first_side: (brushes.len() * 6) as u32,
            num_sides: 6,
            material: m as u16,
        });
    }
    MapWorld {
        materials: vec![
            mapworld::Material {
                name: "textures/test/solid".into(),
                surface_flags: 0,
                content_flags: 0x1,
            },
            mapworld::Material {
                name: "textures/common/water".into(),
                surface_flags: 0,
                content_flags: 0x20,
            },
        ],
        brush_sides,
        brushes,
        models: vec![mapworld::Model {
            mins: [-256.0; 3],
            maxs: [256.0; 3],
            first_soup: 0,
            num_soups: 0,
            first_brush: 0,
            partitions: (0, 0),
            num_brushes: 2,
        }],
        ..Default::default()
    }
}

#[test]
fn water_is_contents_and_stops_a_shot() {
    let world = CollisionWorld::build(&water_world(), &[]);
    assert_ne!(
        world.point_contents(Vec3::new(200.0, 0.0, 10.0)) & CONTENTS_WATER,
        0,
        "inside the pool"
    );
    assert_eq!(
        world.point_contents(Vec3::new(200.0, 0.0, 60.0)) & CONTENTS_WATER,
        0,
        "above the surface"
    );
    assert_eq!(
        world.point_contents(Vec3::new(0.0, 0.0, -8.0)) & CONTENTS_WATER,
        0,
        "dry ground next to the pool"
    );
    let at = |x: f32, z: f32| Vec3::new(x, 0.0, z);
    for (from, to, fraction, name) in [
        (at(200.0, 82.0), at(200.0, 18.0), 0.7168, "into the pool"),
        (at(200.0, 18.0), at(200.0, 82.0), 1.0, "out of it"),
        (at(200.0, 10.0), at(210.0, 20.0), 0.0, "wholly in it"),
        (at(200.0, 60.0), at(210.0, 55.0), 1.0, "over it"),
    ] {
        let t = world.shot_trace(from, to);
        assert!(
            (t.fraction - fraction).abs() < 1e-3,
            "{name}: {}",
            t.fraction
        );
        assert_eq!(world.line_clear(from, to), fraction == 1.0, "{name}");
        let blast = world.point_trace(from, to, MASK_BLAST, true);
        assert_eq!(blast.fraction, 1.0, "a blast {name}");
    }
}

/// One flagged playerclip wall at x 50..54 spanning y -200..200, z 0..100.
fn ladder_wall_world(surface_flags: u32) -> MapWorld {
    let dist = |v: f32| v.to_bits();
    let side = |v: f32| mapworld::BrushSide {
        plane_or_dist: dist(v),
        material: 0,
    };
    MapWorld {
        materials: vec![mapworld::Material {
            name: "textures/common/ladder".into(),
            surface_flags,
            content_flags: 0x10000,
        }],
        brush_sides: vec![
            side(50.0),
            side(54.0),
            side(-200.0),
            side(200.0),
            side(0.0),
            side(100.0),
        ],
        brushes: vec![mapworld::Brush {
            first_side: 0,
            num_sides: 6,
            material: 0,
        }],
        models: vec![mapworld::Model {
            mins: [50.0, -200.0, 0.0],
            maxs: [54.0, 200.0, 100.0],
            first_soup: 0,
            num_soups: 0,
            first_brush: 0,
            partitions: (0, 0),
            num_brushes: 1,
        }],
        ..Default::default()
    }
}

#[test]
fn trace_reports_ladder_surface_flag() {
    let world = CollisionWorld::build(&ladder_wall_world(0x8), &[]);
    let t = world.box_trace(
        Vec3::new(0.0, 0.0, 50.0),
        Vec3::new(100.0, 0.0, 50.0),
        Vec3::new(-15.0, -15.0, 0.0),
        Vec3::new(15.0, 15.0, 60.0),
    );
    assert!(t.fraction < 1.0 && t.surface_flags & 0x8 != 0, "{t:?}");
    let plain = CollisionWorld::build(&ladder_wall_world(0x0), &[]);
    let t = plain.box_trace(
        Vec3::new(0.0, 0.0, 50.0),
        Vec3::new(100.0, 0.0, 50.0),
        Vec3::new(-15.0, -15.0, 0.0),
        Vec3::new(15.0, 15.0, 60.0),
    );
    assert!(t.fraction < 1.0 && t.surface_flags == 0, "{t:?}");
}

/// `surface_flags` bits 20-24.
#[test]
fn triangle_hits_carry_the_sound_material() {
    let mut bsp = tiny_world();
    bsp.materials[0].surface_flags = 6 << 20; // dirt
    let world = CollisionWorld::build(&bsp, &[]);
    // straight down through the z=10 triangle
    let t = world.box_trace(
        Vec3::new(150.0, 150.0, 30.0),
        Vec3::new(150.0, 150.0, -8.0),
        Vec3::ZERO,
        Vec3::ZERO,
    );
    assert!(t.fraction < 1.0 && t.normal.z > 0.9, "{t:?}");
    assert_eq!(super::sound_material(t.surface_flags), 6);
}

/// A caulk brush with a plaster +y face (`cod_lnxded` 0x8055565, bsp-ibsp59-format.md lump 3).
#[test]
fn a_brush_hit_reports_the_struck_sides_material() {
    let mut bsp = synthetic_bsp(
        &[
            ("textures/common/caulk", CONTENTS_SOLID, 0x400a0),
            ("textures/test/plaster", CONTENTS_SOLID, 16 << 20),
        ],
        &[(0, [0.0, 0.0, 0.0], [64.0, 64.0, 64.0])],
    );
    bsp.brush_sides[3].material = 1;
    let world = CollisionWorld::build(&bsp, &[]);
    let face = |t: Trace| (t.fraction < 1.0).then(|| super::sound_material(t.surface_flags));
    let side = |mins: Vec3, maxs: Vec3| {
        world.box_trace(
            Vec3::new(32.0, 120.0, 32.0),
            Vec3::new(32.0, 32.0, 32.0),
            mins,
            maxs,
        )
    };
    assert_eq!(face(side(Vec3::ZERO, Vec3::ZERO)), Some(16));
    assert_eq!(face(side(Vec3::splat(-4.0), Vec3::splat(4.0))), Some(16));
    let capsule = world.box_trace(
        Vec3::new(32.0, 140.0, 0.0),
        Vec3::new(32.0, 32.0, 0.0),
        Vec3::new(-15.0, -15.0, 0.0),
        Vec3::new(15.0, 15.0, 70.0),
    );
    assert_eq!(face(capsule), Some(16));
    let top = world.box_trace(
        Vec3::new(32.0, 32.0, 120.0),
        Vec3::new(32.0, 32.0, 32.0),
        Vec3::ZERO,
        Vec3::ZERO,
    );
    assert_eq!(face(top), Some(0));
}

#[test]
fn point_contents_matches_a_scan_of_every_brush() {
    let Some(fs) = crate::testing::game_fs() else {
        return;
    };
    let bsp = crate::bsp::parse(&fs.read("maps/mp/mp_carentan.bsp").unwrap()).unwrap();
    let world = CollisionWorld::build(&bsp, &[]);
    let scan = |p: Vec3| {
        let water = world.water.iter().any(|v| {
            p.cmple(v.hi).all()
                && p.cmpge(v.lo).all()
                && v.planes.iter().all(|&(n, d)| n.dot(p) <= d)
        });
        world
            .prims
            .iter()
            .filter_map(|(prim, _)| match prim {
                Prim::Brush(b) => Some(&world.brushes[*b as usize]),
                _ => None,
            })
            .filter(|b| world.brush_linked(b) && b.planes.iter().all(|&(n, d)| n.dot(p) <= d))
            .fold(if water { CONTENTS_WATER } else { 0 }, |c, b| {
                c | b.content_flags
            })
    };
    let mut hits = 0;
    for (_, b) in world.prims.iter().step_by(7) {
        let (lo, hi) = (Vec3::from(b.lo), Vec3::from(b.hi));
        for p in [(lo + hi) * 0.5, lo, hi, hi + Vec3::ONE] {
            let want = scan(p);
            hits += usize::from(want != 0);
            assert_eq!(world.point_contents(p), want, "at {p}");
        }
    }
    assert!(hits > 100, "only {hits} samples inside a brush");
}

#[test]
fn harbor_water_volumes_and_ladder_flags_survive_build() {
    let Some(fs) = crate::testing::game_fs() else {
        return;
    };
    let data = crate::testing::stock_file(&fs, "maps/mp/mp_harbor.bsp");
    let bsp = crate::bsp::parse(&data).unwrap();

    let axial_bounds = |b: &crate::mapworld::Brush| -> ([f32; 3], [f32; 3]) {
        let sides = &bsp.brush_sides[b.first_side as usize..][..b.num_sides as usize];
        let mut lo = [0.0f32; 3];
        let mut hi = [0.0f32; 3];
        for axis in 0..3 {
            lo[axis] = f32::from_bits(sides[axis * 2].plane_or_dist);
            hi[axis] = f32::from_bits(sides[axis * 2 + 1].plane_or_dist);
        }
        (lo, hi)
    };

    let water = bsp
        .brushes
        .iter()
        .find(|b| bsp.materials[b.material as usize].content_flags & 0x20 != 0);
    let ladders: Vec<&crate::mapworld::Brush> = bsp
        .brushes
        .iter()
        .filter(|b| bsp.materials[b.material as usize].surface_flags & 0x8 != 0)
        .collect();
    let (Some(water), Some(_)) = (water, ladders.first()) else {
        panic!("census says harbor has water and ladders");
    };

    let world = CollisionWorld::build(&bsp, &[]);

    let (wlo, whi) = axial_bounds(water);
    let mid = Vec3::new(
        (wlo[0] + whi[0]) * 0.5,
        (wlo[1] + whi[1]) * 0.5,
        (wlo[2] + whi[2]) * 0.5,
    );
    assert_ne!(
        world.point_contents(mid) & CONTENTS_WATER,
        0,
        "water brush interior at {mid}"
    );
    assert_eq!(
        world.point_contents(mid + Vec3::Z * (whi[2] - wlo[2] + 8.0)) & CONTENTS_WATER,
        0,
        "above the water surface"
    );

    // Ladder volumes sit inside staircases and walls; probe each from a
    // few offsets along its thinnest axis until one reports the flag.
    let player_box = (Vec3::new(-15.0, -15.0, 0.0), Vec3::new(15.0, 15.0, 60.0));
    let mut flagged = false;
    for ladder in &ladders {
        let (llo, lhi) = axial_bounds(ladder);
        let ex = lhi[0] - llo[0];
        let ey = lhi[1] - llo[1];
        let center = Vec3::new(
            (llo[0] + lhi[0]) * 0.5,
            (llo[1] + lhi[1]) * 0.5,
            ((llo[2] + lhi[2]) * 0.5).min(llo[2] + 40.0),
        );
        let dir = if ex < ey { Vec3::X } else { Vec3::Y };
        let span = (if ex < ey { ex } else { ey }) * 0.5;
        for back in [24.0, 40.0, 64.0] {
            for sign in [-1.0, 1.0] {
                let t = world.box_trace(
                    center - dir * sign * (span + back),
                    center,
                    player_box.0,
                    player_box.1,
                );
                if !t.startsolid && t.fraction < 1.0 && t.surface_flags & 0x8 != 0 {
                    flagged = true;
                }
            }
        }
    }
    assert!(flagged, "no approach reported the ladder flag");
}

/// Axial-free test helper: one triangle patch per entry against named
/// `(name, contents, surface)` materials. Model 0 only, no brushes.
fn synthetic_patch_world(
    materials: &[(&str, u32, u32)],
    tris: &[(usize, [[f32; 3]; 3])],
) -> CollisionWorld {
    let mut bsp = MapWorld {
        materials: materials
            .iter()
            .map(|(name, content, surface)| crate::mapworld::Material {
                name: name.to_string(),
                surface_flags: *surface,
                content_flags: *content,
            })
            .collect(),
        models: vec![crate::mapworld::Model {
            mins: [0.0; 3],
            maxs: [0.0; 3],
            first_soup: 0,
            num_soups: 0,
            first_brush: 0,
            partitions: (0, 0),
            num_brushes: 0,
        }],
        ..Default::default()
    };
    for (mat, tri) in tris {
        push_tri_patches(&mut bsp, &[tri.map(Vec3::from_array)], *mat as u16);
    }
    CollisionWorld::build(&bsp, &[])
}

/// TRANSLUCENT|WINDOW is a terrain word no patch carries, so it stands for any word outside every
/// mask; the fence's is TRANSLUCENT|PLAYERCLIP|MONSTERCLIP.
const BUSH_WALL: (&str, u32, u32) = (
    "textures/global_use/foliage_masked@bushwall1",
    0x2000_0002,
    8_454_176,
);
const IRON_FENCE: (&str, u32, u32) = (
    "textures/austria/transparents/metal_masked@ironfence1a",
    0x2003_0000,
    13_713_440,
);

/// A wall facing -x, toward a trace from the origin.
fn wall_tri(x: f32) -> [[f32; 3]; 3] {
    [[x, -50.0, 0.0], [x, -50.0, 100.0], [x, 50.0, 0.0]]
}

#[test]
fn a_patch_outside_every_mask_clips_nothing() {
    let world = synthetic_patch_world(&[BUSH_WALL], &[(0, wall_tri(100.0))]);
    assert_eq!(world.patches.len(), 1);
    let (start, end) = (Vec3::new(0.0, 0.0, 50.0), Vec3::new(200.0, 0.0, 50.0));
    assert_eq!(
        world.box_trace(start, end, Vec3::ZERO, Vec3::ZERO).fraction,
        1.0
    );
    assert_eq!(world.shot_trace(start, end).fraction, 1.0);
}

#[test]
fn a_playerclip_fence_patch_stops_movement_but_not_shots() {
    let world = synthetic_patch_world(&[IRON_FENCE], &[(0, wall_tri(100.0))]);
    let (start, end) = (Vec3::new(0.0, 0.0, 50.0), Vec3::new(200.0, 0.0, 50.0));
    let box_mins = Vec3::new(-15.0, -15.0, 0.0);
    let box_maxs = Vec3::new(15.0, 15.0, 60.0);
    let movement = world.box_trace(start, end, box_mins, box_maxs);
    assert!(movement.fraction < 1.0, "players are stopped: {movement:?}");
    let shot = world.shot_trace(start, end);
    assert_eq!(shot.fraction, 1.0, "bullets pass playerclip-only geometry");
}

/// A 64 x 64 arch whose middle control row stands 64 up peaks at 32; its box is the subdivided
/// grid's grown by a unit (`cod_lnxded` 0x804e26d-0x804e314).
#[test]
fn a_curved_patch_collides_and_is_culled_by_its_curve() {
    let mut bsp = synthetic_bsp(&[("textures/test/solid", CONTENTS_SOLID, 0)], &[]);
    bsp.collision_verts = (0..3)
        .flat_map(|j| {
            (0..3).map(move |i| [i as f32 * 32.0, j as f32 * 32.0, (i % 2) as f32 * 64.0])
        })
        .collect();
    bsp.patches.push(crate::mapworld::PatchPart {
        material: 0,
        width: 3,
        height: 3,
        tolerance: 4,
        first_vert: 0,
    });
    let world = CollisionWorld::build(&bsp, &[]);
    let box_ = &world.patches[0].collide;
    assert_eq!((box_.mins, box_.maxs), ([-1.0; 3], [65.0, 65.0, 33.0]));

    // A shot down the crown stops on it, one that ends 1.5 over it never
    // reaches the clip, and a player walks over it with his feet above.
    let shot = world.shot_trace(Vec3::new(32.0, 32.0, 60.0), Vec3::new(32.0, 32.0, 20.0));
    assert!((shot.endpos.z - 32.125).abs() < 0.01, "{shot:?}");
    let short = world.shot_trace(Vec3::new(32.0, 32.0, 60.0), Vec3::new(32.0, 32.0, 33.5));
    assert_eq!(short.fraction, 1.0);
    let (mins, maxs) = (Vec3::new(-15.0, -15.0, 0.0), Vec3::new(15.0, 15.0, 70.0));
    let over = world.box_trace(
        Vec3::new(-40.0, 32.0, 34.0),
        Vec3::new(104.0, 32.0, 34.0),
        mins,
        maxs,
    );
    assert_eq!(over.fraction, 1.0, "{over:?}");
    let into = world.box_trace(
        Vec3::new(-40.0, 32.0, 20.0),
        Vec3::new(104.0, 32.0, 20.0),
        mins,
        maxs,
    );
    assert!(into.fraction < 1.0, "{into:?}");
}

#[test]
fn a_solid_patch_stops_movement_and_shots_from_its_front() {
    let world = synthetic_patch_world(
        &[("textures/test/solid", 0x1, 5 << 20)],
        &[(0, wall_tri(100.0))],
    );
    let (start, end) = (Vec3::new(0.0, 0.0, 50.0), Vec3::new(200.0, 0.0, 50.0));
    let t = world.box_trace(start, end, Vec3::ZERO, Vec3::ZERO);
    assert!(t.fraction < 1.0, "movement stops");
    assert_eq!(world.hit_contents(&t), 0x1);
    assert_eq!(sound_material(t.surface_flags), 5);
    assert!(world.shot_trace(start, end).fraction < 1.0, "shots stop");
    assert_eq!(
        world.shot_trace(end, start).fraction,
        1.0,
        "the back is open"
    );
}

/// `turret_ab`'s round (`mp_carentan-dm-turret-15.txt` at 30000) and a ray beside it, under retail
/// (`client-probes/probe_patchshot`): only 1.1d stops the round, on patch 136.
#[test]
fn the_15_turret_round_slips_a_seam_1_1_closes() {
    let Some(fs) = crate::testing::game_fs() else {
        return;
    };
    let data = crate::testing::stock_file(&fs, "maps/mp/mp_carentan.bsp");
    let bsp = crate::bsp::parse(&data).unwrap();
    let [world, stored] = [Arith::Kept, Arith::Stored].map(|a| {
        CollisionWorld::with_statics(&bsp, &StaticModels::default(), TraceBuild::server(a))
    });
    let muzzle = Vec3::new(1706.721, 1822.8395, 28.679152);
    let end = Vec3::new(-3318.5461, -4644.5234, -140.95471);
    let up = Vec3::new(0.0, 0.0, 0.1);
    let shot = |s, e| world.shot_trace(s, e).fraction;
    let shot_15 = |s, e| stored.shot_trace(s, e).fraction;
    assert!((shot(muzzle, end) - 0.0633128).abs() < 1e-6);
    assert!((shot(muzzle + up, end + up) - 0.111953).abs() < 1e-6);
    assert!((shot_15(muzzle, end) - 0.111953).abs() < 1e-6);
    assert!((shot_15(muzzle + up, end + up) - 0.0633132).abs() < 1e-6);
}

/// Retail's `bulletTrace` along 790 segments (`tests/fixtures/patch/mp_carentan-seams.txt`). The
/// fraction and its distance, as the gsc prints them, tell two fractions a bit apart.
#[test]
fn patch_seams_clip_as_each_retail_build() {
    let Some(fs) = crate::testing::game_fs() else {
        return;
    };
    let data = crate::testing::stock_file(&fs, "maps/mp/mp_carentan.bsp");
    let bsp = crate::bsp::parse(&data).unwrap();
    // The probe ran as a dm gametype, and a round meets the props too.
    let props = crate::props::static_models(&fs, &bsp.entities);
    let worlds = [Arith::Kept, Arith::Stored].map(|arith| {
        let world = CollisionWorld::with_statics(&bsp, &props, TraceBuild::server(arith));
        world.unlink_script_brushes(&bsp.entities, "dm");
        world
    });
    let text = std::fs::read_to_string(crate::manifest_path!(
        "/tests/fixtures/patch/mp_carentan-seams.txt"
    ))
    .unwrap();
    // Six significant digits, as `%g` prints them.
    let close = |ours: f32, printed: f32| {
        (ours - printed).abs() <= 6e-6 * printed.abs().max(ours.abs()) + 1e-6
    };
    let mut bad = Vec::new();
    let mut lines = 0;
    for line in text.lines().filter(|l| !l.starts_with('#')) {
        let v: Vec<f32> = line.split(' ').map(|w| w.parse().unwrap()).collect();
        let (start, end) = (Vec3::new(v[1], v[2], v[3]), Vec3::new(v[4], v[5], v[6]));
        for (world, f, d) in [(&worlds[0], v[8], v[9]), (&worlds[1], v[10], v[11])] {
            let ours = world.shot_trace(start, end).fraction;
            let delta = (ours - v[7]) * 1_000_000.0;
            if !close(ours, f) || !close(delta, d) {
                bad.push(format!(
                    "{} {:?}: ours {ours} ({delta}), retail {f} ({d})",
                    v[0],
                    world.arith()
                ));
            }
        }
        lines += 1;
    }
    assert_eq!(lines, 790);
    assert!(
        bad.is_empty(),
        "{} of 1580 off retail:\n{}",
        bad.len(),
        bad.join("\n")
    );
}

/// Retail's `bulletTrace` and a falling item (`tests/fixtures/patch/leafgate.txt`) over patches the
/// leaves under them do not list, and over patches a submodel owns.
#[test]
fn lump_24_clips_from_its_leaves_or_as_its_submodel() {
    let Some(fs) = crate::testing::game_fs() else {
        return;
    };
    assert_eq!(check_leaf_fixture(&fs, Some("dm"), "leafgate.txt"), 23);
}

/// Retail 1.1d from over mp_powcamp's terrain past its playable walls, where the walk enters only
/// solid leaves (`tests/fixtures/patch/outterrain.txt`, bsp-ibsp59-format.md "The leaf walk").
#[test]
fn terrain_out_of_the_world_never_clips() {
    let Some(fs) = crate::testing::game_fs_11() else {
        return;
    };
    assert_eq!(check_leaf_fixture(&fs, Some("dm"), "outterrain.txt"), 12);
}

/// mp_brecourt's terrain record 385 (five points, no triangle) and mp_carentan's four patches.
#[test]
fn unlisted_lump_24_on_stock_1_1_maps() {
    let Some(fs) = crate::testing::game_fs_11() else {
        return;
    };
    let mut found = Vec::new();
    for map in [
        "mp_brecourt",
        "mp_carentan",
        "mp_chateau",
        "mp_dawnville",
        "mp_depot",
        "mp_harbor",
        "mp_hurtgen",
        "mp_pavlov",
        "mp_powcamp",
        "mp_railyard",
        "mp_rocket",
        "mp_ship",
    ] {
        let bsp = crate::bsp::parse(&fs.read(&format!("maps/mp/{map}.bsp")).unwrap()).unwrap();
        let listed = LeafWalk::listed(&bsp).unwrap();
        let (terrain, patches) = partition_owners(&bsp);
        for (i, t) in bsp.terrain.iter().enumerate() {
            if terrain[i] == 0 && !listed.terrain[i] {
                found.push(format!("{map} terrain {i} indices {}", t.index_count));
            }
        }
        for (i, (&owner, &on)) in patches.iter().zip(&listed.patches).enumerate() {
            if owner == 0 && !on {
                found.push(format!("{map} patch {i}"));
            }
        }
    }
    assert_eq!(
        found,
        [
            "mp_brecourt terrain 385 indices 0",
            "mp_carentan patch 69",
            "mp_carentan patch 109",
            "mp_carentan patch 283",
            "mp_carentan patch 284",
        ]
    );
}

/// Replays a `tests/fixtures/patch/` file of retail point traces and item traces straight down; the
/// number of lines checked. `gametype` names the `_gameobjects` pass the run had, `None` none.
fn check_leaf_fixture(fs: &crate::pk3::Pk3Fs, gametype: Option<&str>, file: &str) -> usize {
    let text = std::fs::read_to_string(format!(
        "{}/tests/fixtures/patch/{file}",
        crate::manifest_dir!()
    ))
    .unwrap();
    let mut worlds = std::collections::HashMap::new();
    let mut checked = 0;
    for line in text.lines().filter(|l| !l.starts_with('#')) {
        let w: Vec<&str> = line.split(' ').collect();
        let data = fs.read(&format!("maps/mp/{}.bsp", w[0])).unwrap();
        let world = worlds.entry(w[0]).or_insert_with(|| {
            let bsp = crate::bsp::parse(&data).unwrap();
            let props = crate::props::static_models(fs, &bsp.entities);
            let world = CollisionWorld::with_statics(&bsp, &props, KEPT);
            if let Some(g) = gametype {
                world.unlink_script_brushes(&bsp.entities, g);
            }
            // mp_ship.gsc deletes the docks outside `re`.
            for block in crate::bsp::entity_blocks(&bsp.entities) {
                if block.get("targetname").is_some_and(|t| t == "dock")
                    && let Some(n) = block
                        .get("model")
                        .and_then(|m| m.strip_prefix('*'))
                        .and_then(|n| n.parse().ok())
                {
                    world.set_model_linked(n, false);
                }
            }
            world
        });
        let v = |i: usize| w[i].parse::<f32>().unwrap();
        let start = Vec3::new(v(1), v(2), v(3));
        let end = start - Vec3::Z * 400.0;
        if w[4] == "to" {
            let (end, at) = (Vec3::new(v(5), v(6), v(7)), Vec3::new(v(9), v(10), v(11)));
            let t = world.shot_trace(start, end);
            assert!(
                (t.fraction - v(8)).abs() <= 1e-4 && t.endpos.distance(at) <= 0.02,
                "{line}: ours {} at {}",
                t.fraction,
                t.endpos
            );
        } else if w[4] == "round" {
            let t = world.shot_trace(start, Vec3::new(v(5), v(6), v(7)));
            let ours = match (
                t.fraction < 1.0,
                world.shot_contents(&t) & CONTENTS_GLASS != 0,
            ) {
                (false, _) => "clear",
                (_, true) => "through",
                _ => "stops",
            };
            assert_eq!(ours, w[8], "{line}");
        } else if w[4] == "blast" {
            let t = world.point_trace(start, Vec3::new(v(5), v(6), v(7)), MASK_BLAST, true);
            assert_eq!(t.fraction >= 1.0, w[8] == "hits", "{line}");
        } else if w[4] == "walk" {
            let end = Vec3::new(v(5), v(6), v(7));
            let (mins, maxs) = (Vec3::new(-15.0, -15.0, 0.0), Vec3::new(15.0, 15.0, 70.0));
            let t = world.box_trace(start, end, mins, maxs);
            let off = (t.endpos - Vec3::new(v(8), v(9), v(10)))
                .truncate()
                .length();
            assert!(off < 0.3, "{line}: ours {}", t.endpos);
        } else if w[4] == "west" {
            let t = world.shot_trace(start, start - Vec3::X * 80.0);
            assert!(
                (t.fraction - v(5)).abs() <= 1e-6 && (t.endpos.x - v(6)).abs() <= 0.01,
                "{line}: ours {} at {}",
                t.fraction,
                t.endpos.x
            );
        } else if w[4] == "point" {
            let t = world.shot_trace(start, end);
            assert!(
                (t.fraction - v(5)).abs() <= 1e-6 && (t.endpos.z - v(6)).abs() <= 0.01,
                "{line}: ours {} at {}",
                t.fraction,
                t.endpos.z
            );
        } else {
            let t = world.item_trace(start, end, Vec3::splat(-1.0), Vec3::splat(1.0), 0x491);
            // A landing lifts the item by up to a unit; one that falls
            // through keeps falling past the sweep's end.
            let z = v(5);
            let ok = if z < end.z {
                t.fraction == 1.0
            } else {
                (t.endpos.z..=t.endpos.z + 1.0).contains(&z)
            };
            assert!(ok, "{line}: ours {} at {}", t.fraction, t.endpos.z);
        }
        let clear = world.shot_trace(start, end).fraction >= 1.0;
        assert_eq!(world.line_clear(start, end), clear, "{line}");
        checked += 1;
    }
    checked
}

/// The side's backed-off fraction is under the deck's, but the deck's surface comes first
/// (coduo-vehicles.md 13.3, "A blast on a hull").
#[test]
fn a_later_surface_past_the_best_fraction_is_not_clipped() {
    let tri = |a: [f32; 3], b: [f32; 3], c: [f32; 3]| ModelTri {
        tri: [Vec3::from(a), Vec3::from(b), Vec3::from(c)],
        contents: 1,
        surface_flags: 0,
    };
    // The deck faces +z at z 0, the side +y at y 0 below it; each
    // surface's bounds a unit deep behind its face.
    let tris = [
        tri([-10.0, -10.0, 0.0], [10.0, -10.0, 0.0], [0.0, 10.0, 0.0]),
        tri([-10.0, 0.0, -10.0], [0.0, 0.0, 10.0], [10.0, 0.0, -10.0]),
    ];
    let surf = |i: usize, mins: [f32; 3], maxs: [f32; 3]| ModelSurf {
        tris: i..i + 1,
        rot: glam::Quat::IDENTITY,
        pos: Vec3::ZERO,
        mins: Vec3::from(mins),
        maxs: Vec3::from(maxs),
    };
    let surfs = [
        surf(0, [-10.0, -10.0, -1.0], [10.0, 10.0, 0.0]),
        surf(1, [-10.0, -1.0, -10.0], [10.0, 0.0, 10.0]),
    ];
    let (start, end) = (Vec3::new(0.0, 0.1, 1.0), Vec3::new(0.0, -0.4, -5.0));
    let whole = clip_model_tris(start, end, &tris, 1, 1.0).unwrap();
    assert_eq!(whole.1.y, 1.0, "every triangle at once: the side");
    let posed = clip_model_surfs(start, end, &tris, &surfs, 1, 1.0).unwrap();
    assert_eq!(posed.1.z, 1.0, "a surface at a time: the deck");
    assert!((posed.0 - (1.0 - 0.125) / 6.0).abs() < 1e-6, "{}", posed.0);
}

/// A sixteenth short of the face or on it misses (cod11-combat.md 14.8.1).
#[test]
fn a_sight_test_needs_the_end_past_the_face() {
    let cube: Vec<(Vec3, f32)> = [
        Vec3::X,
        Vec3::NEG_X,
        Vec3::Y,
        Vec3::NEG_Y,
        Vec3::Z,
        Vec3::NEG_Z,
    ]
    .into_iter()
    .map(|n| (n, 16.0))
    .collect();
    let from = Vec3::new(-100.0, 3.0, 2.0);
    let to = |x: f32| Vec3::new(x, 3.0, 2.0);
    assert_eq!(super::sight_meets_brush(from, to(-16.0625), &cube), None);
    assert_eq!(super::sight_meets_brush(from, to(-16.0), &cube), None);
    assert!(super::sight_meets_brush(from, to(-15.9375), &cube).is_some());
    assert_eq!(super::sight_meets_brush(Vec3::ZERO, from, &cube), Some(0.0));
    let off_the_face = super::sight_meets_brush(to(-16.0), from, &cube);
    assert_eq!(off_the_face, None, "a start on the face it leaves");
}

/// The whole map shares one budget.
#[test]
fn patches_past_the_maps_work_are_refused() {
    let map = |n: usize| {
        let mut w = tiny_world();
        let bump = |i: usize, j: usize| ((i ^ j) & 1) as f32 * 3000.0;
        w.collision_verts = (0..9)
            .map(|k| (k % 3, k / 3))
            .map(|(i, j)| [i as f32 * 3000.0, j as f32 * 3000.0, bump(i, j)])
            .collect();
        let patch = crate::mapworld::PatchPart {
            material: 0,
            width: 3,
            height: 3,
            tolerance: 1,
            first_vert: 0,
        };
        w.patches = vec![patch; n];
        w
    };
    let work = 1 << 26;
    let build = |n| CollisionWorld::within(&map(n), &StaticModels::loose(&[]), KEPT, work);
    assert!(
        build(1).is_ok(),
        "one refused patch leaves the map its budget"
    );
    let e = build(10_000).map(|_| ()).unwrap_err().to_string();
    assert!(e.contains("of 10000 is past the work"), "{e}");
}

mod uo {
    use super::*;

    /// mp_arnhem's dom props, under a retail UO bulletTrace
    /// (`tests/fixtures/patch/domprops-uo.txt`, bsp-ibsp59-format.md "The leaf walk").
    #[test]
    fn a_submodel_of_terrain_clips_at_its_entity() {
        let Some(fs) = crate::testing::uo_fs() else {
            return;
        };
        assert_eq!(check_leaf_fixture(&fs, None, "domprops-uo.txt"), 4);
    }

    /// Retail UO's `bulletTrace` and a falling item (`tests/fixtures/patch/terrainleaf-uo.txt`). No
    /// stock 1.1 map has such a partition with a triangle.
    #[test]
    fn unlisted_terrain_never_clips() {
        let Some(fs) = crate::testing::uo_fs() else {
            return;
        };
        assert_eq!(
            check_leaf_fixture(&fs, Some("dm"), "terrainleaf-uo.txt"),
            12
        );
    }

    /// Retail UO's traces, rounds, blasts, items and a player on partitions of each contents word
    /// (`tests/fixtures/patch/partcontents-uo.txt`).
    #[test]
    fn a_partition_stops_what_its_word_shares_a_bit_with() {
        let Some(fs) = crate::testing::uo_fs() else {
            return;
        };
        assert_eq!(
            check_leaf_fixture(&fs, Some("tdm"), "partcontents-uo.txt"),
            63
        );
    }

    /// Two partitions' faces on mp_italy, 2.5 units apart along a ray at 4 degrees: 0.125 off its
    /// plane the first stop lies outside the box of its own partition.
    #[test]
    fn a_grazing_ray_stops_before_the_partitions_box() {
        let Some(fs) = crate::testing::uo_fs() else {
            return;
        };
        let bsp = crate::bsp::parse(&fs.read("maps/mp/mp_italy.bsp").unwrap()).unwrap();
        let none = StaticModels::default();
        let world = CollisionWorld::with_statics(&bsp, &none, TraceBuild::server(Arith::Stored));
        let (a, b) = (
            Vec3::new(-1703.1289, -10632.337, 140.8147),
            Vec3::new(6096.934, -8197.143, -440.31458),
        );
        let t = world.shot_trace(a, b);
        assert!((t.fraction - 0.250702).abs() < 1e-6, "{t:?}");
    }

    /// Retail UO passes mp_streets' arch corner 391 from behind and stops on its mirror 393
    /// (`tests/fixtures/patch/patchside-uo.txt`, bsp-ibsp59-format.md "The leaf walk").
    #[test]
    fn a_patch_stops_traces_from_its_front_only() {
        let Some(fs) = crate::testing::uo_fs() else {
            return;
        };
        let text = std::fs::read_to_string(format!(
            "{}/tests/fixtures/patch/patchside-uo.txt",
            crate::manifest_dir!()
        ))
        .unwrap();
        let bsp = crate::bsp::parse(&fs.read("maps/mp/mp_streets.bsp").unwrap()).unwrap();
        let props = crate::props::static_models(&fs, &bsp.entities);
        let world = CollisionWorld::with_statics(&bsp, &props, TraceBuild::server(Arith::Stored));
        let mut checked = 0;
        for line in text.lines().filter(|l| !l.starts_with('#')) {
            let w: Vec<&str> = line.split(' ').collect();
            let v = |i: usize| w[i].parse::<f32>().unwrap();
            let start = Vec3::new(v(1), v(2), v(3));
            let end = start + Vec3::X * if w[4] == "front" { -40.0 } else { 40.0 };
            let t = world.shot_trace(start, end);
            assert!(
                t.fraction == v(5) && (t.endpos.x - v(6)).abs() <= 0.01 && t.normal.x == v(7),
                "{line}: ours {} at {} normal {}",
                t.fraction,
                t.endpos.x,
                t.normal.x
            );
            checked += 1;
        }
        assert_eq!(checked, 6);
    }

    /// Patches 68 and 69 stand in open air; retail 1.5b passes them
    /// (`tests/fixtures/patch/neuvilleleaf-15.txt`).
    #[test]
    fn neuvilles_unlisted_patches_never_clip() {
        let Some(fs) = crate::testing::game_fs_15() else {
            return;
        };
        assert_eq!(
            check_leaf_fixture(&fs, Some("dm"), "neuvilleleaf-15.txt"),
            6
        );
    }

    /// `placeSpawnpoint`'s ceiling check meets caulk brush 2647's pushed-out underside 40 units off
    /// it; retail 1.5b's drop does not (`tests/fixtures/spawnpoints/placebits-retail.txt`).
    #[test]
    fn a_brush_no_leaf_on_the_walk_lists_never_clips() {
        let Some(fs) = crate::testing::game_fs_15() else {
            return;
        };
        let data = crate::testing::stock_file(&fs, "maps/mp/mp_neuville.bsp");
        let world = CollisionWorld::build(&crate::bsp::parse(&data).unwrap(), &[]);
        let start = Vec3::new(-14688.0, 5072.0, 8.0);
        let (mins, maxs) = (Vec3::new(-15.0, -15.0, 0.0), Vec3::new(15.0, 15.0, 70.0));
        let up = world.box_trace(start, start + Vec3::Z * 128.0, mins, maxs);
        assert_eq!((up.fraction, up.hit), (1.0, None));
    }
}
