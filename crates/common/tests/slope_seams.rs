//! A walker on a terrain mesh at a high-fps client's cmd rate: its convex seams, a wall the slope
//! rises toward, and a patch kerb beside it (`docs/research/cod11-mantle.md`, "The ground snap" and
//! "What the collider does to a walker on a terrain seam").

use glam::Vec3;
use vcod_common::collision::{
    CONTENTS_SOLID, CollisionWorld, synthetic_world_patches, synthetic_world_tris,
};
use vcod_common::movetrace::MoveWorld;
use vcod_common::pmove::{PlayerState, PmInput, pmove};

const MINS: Vec3 = Vec3::new(-15.0, -15.0, 0.0);
const MAXS: Vec3 = Vec3::new(15.0, 15.0, 70.0);
/// A 125 fps client's cmd interval.
const DT: f32 = 0.008;

fn quad(a: Vec3, b: Vec3, c: Vec3, d: Vec3) -> [[Vec3; 3]; 2] {
    [[a, b, c], [a, c, d]]
}

/// `test_world`'s floor with a 15 degree ramp rising along +x from 0 to 400 and a wall brush across
/// it at x 200..230: a walker heading 60 degrees off +x slides along a wall the slope rises toward.
fn ramp_with_wall() -> CollisionWorld {
    let h = 400.0 * 15.0f32.to_radians().tan();
    let mut tris = Vec::new();
    tris.extend(quad(
        Vec3::new(0.0, -512.0, 0.0),
        Vec3::new(400.0, -512.0, h),
        Vec3::new(400.0, 512.0, h),
        Vec3::new(0.0, 512.0, 0.0),
    ));
    synthetic_world_tris(
        &[("textures/test/solid", CONTENTS_SOLID, 0)],
        &[
            (0, [-1024.0, -1024.0, -16.0], [1024.0, 1024.0, 0.0]),
            (0, [200.0, -512.0, -16.0], [230.0, 512.0, 300.0]),
        ],
        &tris,
    )
}

/// A convex seam between facets of 20 and 8 degrees, crossing y = 0 at x = 300. It runs diagonally,
/// so a box just past it is inside the steeper facet's box-expanded slab and under its top, as at
/// every ridge of a terrain mesh.
fn convex_seam() -> CollisionWorld {
    let a = |x: f32| x * 20.0f32.to_radians().tan();
    let b = |x: f32, y: f32| 0.14 * x - 0.04375 * y + 67.2;
    let mut tris = Vec::new();
    tris.extend(quad(
        Vec3::new(0.0, -512.0, 0.0),
        Vec3::new(400.0, -512.0, a(400.0)),
        Vec3::new(200.0, 512.0, a(200.0)),
        Vec3::new(0.0, 512.0, 0.0),
    ));
    tris.extend(quad(
        Vec3::new(400.0, -512.0, b(400.0, -512.0)),
        Vec3::new(1024.0, -512.0, b(1024.0, -512.0)),
        Vec3::new(1024.0, 512.0, b(1024.0, 512.0)),
        Vec3::new(200.0, 512.0, b(200.0, 512.0)),
    ));
    synthetic_world_tris(
        &[("textures/test/solid", CONTENTS_SOLID, 0)],
        &[(0, [-1024.0, -1024.0, -16.0], [1024.0, 1024.0, 0.0])],
        &tris,
    )
}

/// The floor with an 8-unit kerb of flat patches from x = 50 on: a top
/// and a vertical face.
fn patch_kerb() -> CollisionWorld {
    let mut tris = Vec::new();
    tris.extend(quad(
        Vec3::new(50.0, -200.0, 8.0),
        Vec3::new(1024.0, -200.0, 8.0),
        Vec3::new(1024.0, 200.0, 8.0),
        Vec3::new(50.0, 200.0, 8.0),
    ));
    tris.extend(quad(
        Vec3::new(50.0, -200.0, 0.0),
        Vec3::new(50.0, -200.0, 8.0),
        Vec3::new(50.0, 200.0, 8.0),
        Vec3::new(50.0, 200.0, 0.0),
    ));
    synthetic_world_patches(
        &[("textures/test/solid", CONTENTS_SOLID, 0)],
        &[(0, [-1024.0, -1024.0, -16.0], [1024.0, 1024.0, 0.0])],
        &tris,
    )
}

/// A patch never reads a moving start as solid, so the down trace reports the floor.
#[test]
fn a_box_beside_a_patch_kerb_finds_the_floor_under_it() {
    let w = patch_kerb();
    let start = Vec3::new(40.0, 0.0, 0.125);
    let down = w.box_trace(start, start - Vec3::Z * 0.25, MINS, MAXS);
    assert!(
        !down.startsolid && !down.allsolid,
        "the kerb top's slab read as solid: {down:?}"
    );
    assert!(
        down.fraction < 0.05 && down.normal.abs_diff_eq(Vec3::Z, 1e-3),
        "{down:?}"
    );
    // And the kerb face stops a walk into it from outside its reach.
    let start = Vec3::new(34.0, 0.0, 0.125);
    let into = w.box_trace(start, start + Vec3::X * 2.0, MINS, MAXS);
    assert!(
        into.fraction < 1.0 && into.normal.abs_diff_eq(-Vec3::X, 1e-3),
        "{into:?}"
    );
}

fn walk(w: &MoveWorld, start: Vec3, yaw: f32, frames: usize) -> (PlayerState, usize) {
    let mut ps = PlayerState::spawn(start, yaw);
    for _ in 0..80 {
        pmove(&mut ps, &PmInput::default(), w, 0.016, &[]);
    }
    assert!(ps.on_ground, "the walker never settled at {}", ps.origin);
    let forward = PmInput {
        forward: 1.0,
        ..Default::default()
    };
    let mut airborne = 0;
    for _ in 0..frames {
        pmove(&mut ps, &forward, w, DT, &[]);
        airborne += usize::from(!ps.on_ground);
    }
    (ps, airborne)
}

/// Each slide leaves upward velocity into the ground plane. Retail's snap runs regardless and clips
/// it out.
#[test]
fn a_wall_rubbing_walk_stays_on_the_ground_at_8_ms() {
    let w = ramp_with_wall();
    let w = MoveWorld::bare(&w);
    let (ps, airborne) = walk(&w, Vec3::new(120.0, -400.0, 40.0), 60.0, 550);
    assert!(ps.origin.y > 250.0, "the walk stalled at {}", ps.origin);
    assert_eq!(
        airborne, 0,
        "left the ground {airborne} frames, ending at {}",
        ps.origin
    );
}

#[test]
fn a_convex_seam_keeps_the_ground_at_8_ms() {
    let w = convex_seam();
    let w = MoveWorld::bare(&w);
    let (ps, airborne) = walk(&w, Vec3::new(-20.0, 0.0, 1.0), 0.0, 500);
    assert!(
        ps.origin.x > 340.0,
        "the walk never crossed the seam, at {}",
        ps.origin
    );
    assert_eq!(
        airborne, 0,
        "left the ground {airborne} frames, ending at {}",
        ps.origin
    );
}
