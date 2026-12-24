use glam::Vec3;

use super::selfcol::{Bone, closest, self_pair};
use super::world::{Pieces, brush, tris};
use super::*;
use crate::collision::{BrushFaces, Piece};
use crate::ode::body::DISABLED;
use crate::ode::joint::Kind;
use crate::ode::mass::Mass;
use crate::ode::math::IDENTITY;
use crate::ode::world::Params;

/// An axial box brush as the zones carry one: each face's neighbours in
/// the order whose winding (0x5998e0) runs clockwise seen from outside,
/// as every winding of mp_crash's does (`capsule_world`).
pub(crate) fn cuboid(mins: [f32; 3], maxs: [f32; 3]) -> BrushFaces {
    let planes = BrushFaces::axial_planes(mins, maxs).to_vec();
    let n = |i: usize| Vec3::from(planes[i].0);
    let adjacent = (0..6)
        .map(|i| {
            let others: Vec<usize> = (0..6).filter(|&j| j >> 1 != i >> 1).collect();
            let mut ring = vec![others[0]];
            while ring.len() < 4 {
                let cur = *ring.last().unwrap();
                let next = others
                    .iter()
                    .copied()
                    .find(|&j| j >> 1 != cur >> 1 && n(cur).cross(n(j)).dot(n(i)) < 0.0)
                    .unwrap();
                ring.push(next);
            }
            ring.iter().map(|&j| j as u8).collect()
        })
        .collect();
    BrushFaces {
        planes,
        adjacent,
        surface: vec![0; 6],
    }
}

/// A world of brushes alone, every one in reach.
pub(crate) struct Brushes(pub(crate) Vec<BrushFaces>);

impl Pieces for Brushes {
    fn pieces(&self, _: Vec3, _: Vec3, _: Vec3, _: u32) -> Vec<Piece> {
        (0..self.0.len()).map(Piece::Brush).collect()
    }
    fn brush(&self, b: usize) -> BrushFaces {
        self.0[b].clone()
    }
}

/// The brushes' world swept: nothing in the way.
impl crate::ode::phys::Clip for Brushes {
    fn sweep(&self, _: Vec3, _: Vec3, _: Vec3, _: Vec3) -> crate::ragdoll::Sweep {
        crate::ragdoll::Sweep {
            fraction: 1.0,
            normal: Vec3::Z,
            startsolid: false,
        }
    }
    fn bounds(&self) -> (Vec3, Vec3) {
        (Vec3::splat(-4096.0), Vec3::splat(4096.0))
    }
}

fn flat(cap: &Capsule, f: &BrushFaces) -> Vec<ContactGeom> {
    let mut out = Vec::new();
    brush(
        &mut out,
        MAX_CONTACTS,
        &capsule::Seg::new(cap.centre, cap.axis, cap.radius, cap.half_len),
        f,
    );
    out.iter_mut().for_each(|c| c.normal = c.normal.map(|x| -x));
    out
}

#[test]
fn a_box_brushs_windings_run_clockwise_from_outside() {
    let f = cuboid([-64.0, -32.0, -16.0], [64.0, 32.0, 0.0]);
    for i in 0..6 {
        let v: Vec<Vec3> = f.winding(i, 0x100).into_iter().map(Vec3::from).collect();
        assert_eq!(v.len(), 4, "face {i}");
        let area = (v[1] - v[0]).cross(v[2] - v[0]);
        assert!(area.dot(Vec3::from(f.planes[i].0)) < 0.0, "face {i}");
    }
}

/// A level capsule half a unit into a box's top face: the face is the
/// reference, its two fan triangles give the segment's ends twice, the
/// local filter keeps one of each, and each is 0.5 deep along +z (after
/// 0x5a95a0 turns the normals out of the world).
#[test]
fn a_capsule_resting_on_a_flat_brush() {
    let f = cuboid([-64.0, -64.0, -16.0], [64.0, 64.0, 0.0]);
    let cap = Capsule {
        centre: [3.0, 2.0, 4.5],
        axis: [1.0, 0.0, 0.0],
        radius: 5.0,
        half_len: 10.0,
    };
    let c = flat(&cap, &f);
    assert_eq!(c.len(), 2, "{c:?}");
    for (g, x) in c.iter().zip([-7.0, 13.0]) {
        assert_eq!(g.normal, [0.0, 0.0, 1.0]);
        assert_eq!(g.depth, 0.5);
        assert_eq!(g.pos, [x, 2.0, -0.5]);
    }
    // Clear of the face by a unit: no contact.
    let up = Capsule {
        centre: [3.0, 2.0, 6.0],
        ..cap
    };
    assert!(flat(&up, &f).is_empty());
}

/// A capsule lying across the box's +x edge: the top face is still the
/// deepest with the centre in front of it, and the segment is clipped at
/// the face's rim, so the outer contact sits on the edge.
#[test]
fn a_capsule_crossing_a_brush_edge() {
    let f = cuboid([-64.0, -64.0, -16.0], [64.0, 64.0, 0.0]);
    let cap = Capsule {
        centre: [60.0, 0.0, 4.0],
        axis: [1.0, 0.0, 0.0],
        radius: 5.0,
        half_len: 10.0,
    };
    let c = flat(&cap, &f);
    assert_eq!(c.len(), 2, "{c:?}");
    let xs: Vec<f32> = c.iter().map(|g| g.pos[0]).collect();
    assert!(xs.contains(&50.0) && xs.contains(&64.0), "{xs:?}");
    assert!(
        c.iter()
            .all(|g| g.normal == [0.0, 0.0, 1.0] && g.depth == 1.0)
    );
}

/// Two triangles of a 30 degree slope rising along +x, a level capsule
/// lying on it across the slope 0.25 deep: along the slope's normal, its
/// segment pushed down by the radius and cut where it crosses the shared
/// edge, so each triangle gives a half and the two contacts on the edge
/// are one: three.
#[test]
fn a_capsule_on_a_slopes_triangles() {
    let (s, c30) = (0.5f32, 3f32.sqrt() / 2.0);
    let up = |x: f32, y: f32| Vec3::new(x * c30, y, x * s);
    let (a, b, cc, d) = (
        up(-50.0, -50.0),
        up(50.0, -50.0),
        up(50.0, 50.0),
        up(-50.0, 50.0),
    );
    // Fronts `(t2 - t0) x (t1 - t0)` up the slope's normal.
    let t = [[a, cc, b], [a, d, cc]];
    let n = Vec3::new(-s, 0.0, c30);
    let r = 4.0;
    let centre = n * (r - 0.25);
    let cap = Capsule {
        centre: centre.to_array(),
        axis: [0.0, 1.0, 0.0],
        radius: r,
        half_len: 8.0,
    };
    let (lo, hi) = cap.bounds();
    let mut out = Vec::new();
    tris(
        &mut out,
        MAX_CONTACTS,
        &capsule::Seg::new(cap.centre, cap.axis, r, 8.0),
        cull::radius(lo, hi, cap.centre),
        &t,
        7,
    );
    assert_eq!(out.len(), 3, "{out:?}");
    let ys: Vec<f32> = out.iter().map(|g| g.pos[1]).collect();
    assert_eq!(ys, [-8.0, 0.0, 8.0]);
    for g in &out {
        let gn = -Vec3::from(g.normal);
        assert!(gn.abs_diff_eq(n, 1e-6), "{gn}");
        assert!((g.depth - 0.25).abs() < 1e-4, "{}", g.depth);
        assert_eq!(g.surface, 7);
        let p = Vec3::from(g.pos);
        assert!((p.dot(n) + 0.25).abs() < 1e-4, "{p}");
    }
}

/// 0x5a2320 on 18 contacts in three clusters (floor, a -x wall, a +y
/// wall), each a diamond of four with two inside, the middle one deepest:
/// out come each cluster's least and most along its two tangents and its
/// deepest, clusters in seed order (contact 104729 mod 18 = 5's first),
/// 15 in all.
#[test]
fn the_cut_keeps_retails_fifteen() {
    let diamond = [
        (0.0, 10.0),
        (10.0, 0.0),
        (20.0, 10.0),
        (10.0, 20.0),
        (10.0, 10.0),
        (10.0, 5.0),
    ];
    let mut c = Vec::new();
    type At = fn(f32, f32) -> [f32; 3];
    let walls: [(At, [f32; 3]); 3] = [
        (|x, y| [x, y, 0.0], [0.0, 0.0, 1.0]),
        (|y, z| [40.0, y, z], [-1.0, 0.0, 0.0]),
        (|x, z| [x, -40.0, z], [0.0, 1.0, 0.0]),
    ];
    for (at, normal) in walls {
        for (i, &(p, q)) in diamond.iter().enumerate() {
            c.push(ContactGeom {
                pos: at(p, q),
                normal,
                depth: if i == 4 { 2.0 } else { 1.0 },
                surface: 0,
            });
        }
    }
    let got = cut(&c);
    let idx: Vec<usize> = got
        .iter()
        .map(|g| c.iter().position(|h| h == g).unwrap())
        .collect();
    // Floor: T1 = z x y = -x, T2 = z x T1 = -y. The -x wall: T1 = -x x z
    // = y, T2 = -z. The +y wall: T1 = y x z = x, T2 = -z.
    assert_eq!(idx, [2, 3, 0, 1, 4, 6, 9, 8, 7, 10, 12, 15, 14, 13, 16]);
}

/// Two bones side by side exactly their scaled radii apart touch at depth
/// 0 (0x5bdb99 takes equal); a hair farther they do not. The contact
/// pushes bone `b`'s body (`b1`) away from `a`, `mu` `a`'s friction.
#[test]
fn two_bones_self_collide_at_the_threshold() {
    let dv = Dvars::default();
    // 3.6 + 2.4 reads 6.0000002 in the double sum, so 6 is just inside.
    for (dy, contacts) in [(6.0, 1), (6.01, 0)] {
        let mut world = World::new();
        world.params = Params::ragdoll();
        let ba = world.create_body();
        let bb = world.create_body();
        let a = Bone {
            body: ba,
            seg: [[0.0, 0.0, 0.0], [10.0, 0.0, 0.0]],
            radius: 3.0,
            friction: 0.4,
        };
        let b = Bone {
            body: bb,
            seg: [[2.0, dy, 0.0], [12.0, dy, 0.0]],
            radius: 2.0,
            friction: 0.9,
        };
        let (mut oa, mut ob) = (Obj::default(), Obj::default());
        self_pair(&mut world, &a, &mut oa, &b, &mut ob, &dv);
        assert_eq!(world.contact_count(), contacts, "dy {dy}");
        if contacts == 1 {
            let j = world.joint(world.contacts()[0]);
            assert_eq!(j.body, [Some(bb), Some(ba)]);
            let Kind::Contact(c) = &j.kind else { panic!() };
            assert_eq!(c.normal, [0.0, 1.0, 0.0]);
            assert!(c.depth.abs() < 1e-6, "{}", c.depth);
            assert!((c.pos[1] - 3.6).abs() < 1e-6, "{:?}", c.pos);
            assert_eq!(c.surface.mu, 0.4);
            assert_eq!((c.surface.soft_erp, c.surface.soft_cfm), (0.8, 1e-5));
        }
    }
    // Crossed segments meet at their middles.
    assert_eq!(
        closest(
            [[-5.0, 0.0, 0.0], [5.0, 0.0, 0.0]],
            [[0.0, -5.0, 1.0], [0.0, 5.0, 1.0]]
        ),
        (0.5, 0.5)
    );
}

/// A ragdoll capsule body (`ragdoll_bone` 5 radius, 20 long, mass 3)
/// let go level 20 units over a floor brush in the ragdoll world at 17 ms
/// steps: it lands, comes to rest a little over a unit under its radius
/// over the floor (`phys_csl`'s 1 unit surface layer and the soft CFM let
/// it sink: 3.93), and
/// sleeps on the 53rd step whose sleep test (run first in the step) found
/// it under the sleep speeds.
#[test]
fn a_capsule_dropped_on_a_floor_rests_and_sleeps() {
    let floor = Brushes(vec![cuboid([-256.0, -256.0, -32.0], [256.0, 256.0, 0.0])]);
    let mut world = World::new();
    world.params = Params::ragdoll();
    let b = world.create_body();
    let (r, h) = (5.0f32, 5.0f32);
    let mut m = Mass::capped_cylinder(1.0, 1, r, h * 2.0);
    m.adjust(3.0);
    world.body_mut(b).pos = [0.0, 0.0, 25.0];
    world.body_mut(b).set_mass(m);
    world.body_mut(b).set_finite_rotation(true);
    world.body_mut(b).set_rotation(&IDENTITY);
    let mut obj = Obj {
        friction: 0.3,
        ..Obj::default()
    };
    let dv = Dvars::default();
    let adis = world.params.adis;
    let mut asleep = None;
    let mut last_moving = 0;
    for step in 1..=400 {
        let body = world.body(b);
        let cap = Capsule {
            centre: body.pos,
            axis: [body.r[0][0], body.r[1][0], body.r[2][0]],
            radius: r,
            half_len: h,
        };
        near_world(&mut world, b, &mut obj, &cap, &floor, &dv, RAGDOLL_WORLD);
        world.quick_step(0.017);
        world.zero_forces();
        world.empty_contacts();
        let body = world.body_mut(b);
        body.avel = body.avel.map(|x| (w(x) + w(x) * -0.01) as f32);
        let speed = |v: V3| dot_yx(v, v);
        if speed(body.lvel) > adis.linear_threshold || speed(body.avel) > adis.angular_threshold {
            last_moving = step;
        }
        if body.flags & DISABLED != 0 {
            asleep = Some(step);
            break;
        }
    }
    let at = asleep.expect("never slept");
    assert_eq!(
        at - (last_moving + 1),
        53,
        "moved last at {last_moving}, asleep at {at}"
    );
    let z = world.body(b).pos[2];
    assert!((3.9..4.0).contains(&z), "rests at {z}");
}

#[test]
fn five_or_more_contacts_keep_each_clusters_extremes_and_deepest() {
    let at = |x: f32, y: f32, z: f32, n: Vec3, depth: f32| (Vec3::new(x, y, z), n, depth);
    // A floor (one corner deepest, one a near twin of another), a wall
    // facing +x and one facing +y. The seed is contact 104729 % 10 = 9
    // (+y), then the floor's first (most against it), then the +x
    // wall's first (most against both).
    let c = [
        at(0.0, 0.0, 0.0, Vec3::Z, 0.1),
        at(0.05, 0.0, 0.0, Vec3::Z, 0.1),
        at(10.0, 0.0, 0.0, Vec3::Z, 0.1),
        at(10.0, 10.0, 0.0, Vec3::Z, 0.3),
        at(0.0, 10.0, 0.0, Vec3::Z, 0.1),
        at(0.0, 2.0, 1.0, Vec3::X, 0.1),
        at(0.0, 5.0, 4.0, Vec3::X, 0.1),
        at(0.0, 8.0, 2.0, Vec3::X, 0.1),
        at(3.0, 0.0, 2.0, Vec3::Y, 0.1),
        at(6.0, 0.0, 5.0, Vec3::Y, 0.1),
    ];
    // The +y wall's tangents are x and -z, the floor's -x and -y, the
    // +x wall's -y and -z: of each the least along both, the most along
    // both and the deepest, each once. The floor's twin and its corner
    // at (0, 10) go.
    assert_eq!(reduce(&c), [8, 9, 2, 3, 0, 7, 6, 5]);
    // A normal within 0.999 of another's mean joins its cluster: the
    // floor's tipped corner is one of its extremes, not a cluster.
    let tipped = Vec3::new(0.0, 0.01, 1.0).normalize();
    let floor = [
        at(0.0, 0.0, 0.0, Vec3::Z, 0.1),
        at(10.0, 0.0, 0.0, Vec3::Z, 0.1),
        at(10.0, 10.0, 0.0, tipped, 0.1),
        at(0.0, 10.0, 0.0, Vec3::Z, 0.1),
        at(5.0, 5.0, 0.0, Vec3::Z, 0.1),
    ];
    assert_eq!(reduce(&floor), [1, 2, 0]);
}

/// A cylinder of radius 10 and half height 3 half a unit into a floor
/// brush's top: flat (axis z), the best axis is the normal and the cap
/// (0x5a09a0) gives its eight rim points, the first at `x . r`; on its
/// side (axis x), the side line's two ends (0x5a02b0). Each 0.5 deep
/// along +z.
#[test]
fn a_cylinder_on_a_floor_meets_it_with_its_cap_or_its_side() {
    use super::brushgeom::NARROW_MAX_LENGTH;
    use super::cylinder::{Cylinder, collide_world};
    let floor = Brushes(vec![cuboid([-256.0, -256.0, -32.0], [256.0, 256.0, 0.0])]);
    let on = |direction: usize, z: f32| {
        let cy = Cylinder::new(
            [0.0, 0.0, z],
            &IDENTITY,
            direction,
            10.0,
            3.0,
            [0.0, 0.0, z],
            NARROW_MAX_LENGTH,
        );
        collide_world(&floor, &cy, crate::ragdoll::CLIP_MASK, MAX_CONTACTS)
    };
    let flat = on(3, 2.5);
    assert_eq!(flat.len(), 8);
    for c in &flat {
        assert_eq!((c.normal, c.depth, c.pos[2]), ([0.0, 0.0, 1.0], 0.5, -0.5));
        assert!(
            (Vec3::from(c.pos).truncate().length() - 10.0).abs() < 1e-4,
            "{c:?}"
        );
    }
    assert_eq!(flat[0].pos, [0.0, 10.0, -0.5]);
    let side = on(1, 9.5);
    let ends: Vec<_> = side.iter().map(|c| (c.pos, c.normal, c.depth)).collect();
    assert_eq!(
        ends,
        [
            ([3.0, 0.0, -0.5], [0.0, 0.0, 1.0], 0.5),
            ([-3.0, 0.0, -0.5], [0.0, 0.0, 1.0], 0.5)
        ]
    );
}

/// A contact at `pos` with normal `normal` and surface flags `surface`.
/// 0x59c300's cull (0x596c70): a triangle on `x + y + z = 40`, 23 units
/// off a cube brush geom's centre and facing away from it, has a corner
/// behind each face's plane, so no brush face nor its own plane parts
/// them (0x59bd00). Past the cull's sphere (the walk box's half diagonal,
/// 13.7) retail never collides it; collided, it gave four contacts 25
/// deep.
#[test]
fn a_brush_geom_never_meets_a_triangle_past_the_cull() {
    use super::brushgeom::{BrushGeom, NARROW_MAX_LENGTH, tris};
    let faces = cuboid([-4.0; 3], [4.0; 3]);
    let brush = crate::assets::model::PhysBrush {
        mins: [-4.0; 3],
        maxs: [4.0; 3],
        adjacent: faces.adjacent,
        ..Default::default()
    };
    let g = BrushGeom::new(&brush, [0.0; 3], [0.0; 3], &IDENTITY, NARROW_MAX_LENGTH);
    let wall = [
        Vec3::new(100.0, -30.0, -30.0),
        Vec3::new(-30.0, -30.0, 100.0),
        Vec3::new(-30.0, 100.0, -30.0),
    ];
    let (lo, hi) = g.bounds();
    assert!((cull::radius(lo, hi, [0.0; 3]) - 13.73).abs() < 0.01);
    let mut out = Vec::new();
    tris(&mut out, MAX_CONTACTS, &g, &[wall], 0);
    assert!(out.is_empty(), "{out:?}");
}

/// The one brush of a zone of one xmodel: a cube of half side 4 with
/// `sides` sides that have no plane, `edges` its edge bytes, each face's
/// run four of them on from four times its index.
fn zoned_cube(sides: u32, edges: &[u8]) -> crate::assets::model::PhysBrush {
    use crate::assets::world::tests::{le, zone};
    const INLINE: u32 = u32::MAX;
    let put = |b: &mut Vec<u8>, at: usize, v: &[u8]| b[at..at + v.len()].copy_from_slice(v);
    let mut body = le(&[0, 0, 1, INLINE, 3, INLINE]);
    let mut model = vec![0u8; 0xDC];
    put(&mut model, 0, &le(&[INLINE]));
    put(&mut model, 216, &le(&[INLINE]));
    body.extend(model);
    body.extend(b"cube\0");
    let mut list = vec![0u8; 0x2C];
    put(&mut list, 0, &le(&[1, INLINE]));
    let mut geom = vec![0u8; 0x44];
    put(&mut geom, 0, &le(&[INLINE]));
    let (lo, hi) = ((-4.0f32).to_bits(), 4.0f32.to_bits());
    let mut brush = le(&[lo, lo, lo, 0, hi, hi, hi, sides, INLINE]);
    brush.resize(0x50, 0);
    for i in 0..6 {
        let j = 3 * (i & 1) + (i >> 1);
        put(&mut brush, 0x34 + 2 * j, &(4 * i as i16).to_le_bytes());
        brush[0x40 + j] = 4;
    }
    put(&mut brush, 48, &le(&[INLINE]));
    put(&mut brush, 72, &le(&[edges.len() as u32]));
    body.extend(list);
    body.extend(geom);
    body.extend(brush);
    body.extend(vec![0u8; 0xC * sides as usize]);
    body.extend(edges);
    let data = zone(body);
    let z = crate::zone::Zone::open(&data[..]).unwrap();
    let w = crate::walk::walk(z, crate::walk::WalkOptions { keep_bulk: true }).unwrap();
    let list = w.assets.xmodels[0].phys_geoms.as_ref().unwrap();
    list.geoms[0].brush.clone().unwrap()
}

/// A model brush off a zone whose edge bytes name faces it lacks, or whose
/// side has no plane, loses those runs and meets the world without a
/// panic; the same brush with its own bytes keeps them.
#[test]
fn a_zones_brush_with_bad_edge_bytes_still_collides() {
    use super::brushgeom::{BrushGeom, NARROW_MAX_LENGTH, collide_world};
    let faces = cuboid([-4.0; 3], [4.0; 3]);
    let good = faces.adjacent.concat();
    let floor = Brushes(vec![cuboid([-50.0, -50.0, -10.0], [50.0, 50.0, 0.0])]);
    let contacts = |b: &crate::assets::model::PhysBrush| {
        let at = [0.0, 0.0, 3.5];
        let g = BrushGeom::new(b, [0.0; 3], at, &IDENTITY, NARROW_MAX_LENGTH);
        collide_world(&floor, &g, crate::ragdoll::CLIP_MASK, MAX_CONTACTS).len()
    };
    let b = zoned_cube(0, &good);
    assert_eq!(b.adjacent, faces.adjacent);
    assert!(contacts(&b) > 0);

    let mut bad = good.clone();
    bad[1] = 200;
    let b = zoned_cube(0, &bad);
    assert!(b.adjacent[0].is_empty());
    assert_eq!(b.adjacent[1..], faces.adjacent[1..]);
    contacts(&b);
    contacts(&zoned_cube(0, &[200; 24]));

    let mut past_the_side = good;
    past_the_side[1] = 6;
    let b = zoned_cube(1, &past_the_side);
    assert!(b.adjacent.iter().all(Vec::is_empty), "{:?}", b.adjacent);
    contacts(&b);
}

fn contact(pos: V3, normal: V3, surface: u32) -> ContactGeom {
    ContactGeom {
        pos,
        normal,
        depth: 0.5,
        surface,
    }
}

/// 0x5a5de0: a body of mass 10 coming down at 30 u/s onto two floor
/// contacts has 300 of momentum into them, past the default 250: a sound
/// at the contacts' mean, in the row's slot for the first contact's
/// surface type (metal, 13). At 20 u/s, 200, none; nor rising.
#[test]
fn an_impact_sounds_past_the_least_momentum_into_the_contacts() {
    let mut world = World::new();
    let id = world.create_body();
    let b = world.body_mut(id);
    let mut m = Mass::unit();
    m.adjust(10.0);
    b.set_mass(m);
    let c = [
        contact([1.0, 0.0, 0.0], [0.0, 0.0, 1.0], 13 << 20 | 1),
        contact([3.0, 2.0, 0.0], [0.0, 0.0, 1.0], 7 << 20),
    ];
    let mut at = |vz: f32| {
        let b = world.body_mut(id);
        b.lvel = [0.0, 0.0, vz];
        impact(world.body(id), &c, 2, 250.0)
    };
    assert_eq!(
        at(-30.0),
        Some(Impact {
            slot: 2 * SURFACE_TYPES + 13,
            pos: [2.0, 1.0, 0.0]
        })
    );
    assert_eq!(at(-20.0), None);
    assert_eq!(at(30.0), None);
    // a preset never registered plays nothing
    world.body_mut(id).lvel = [0.0, 0.0, -30.0];
    assert_eq!(impact(world.body(id), &c, -1, 250.0), None);
}

/// 0x5a23e0 on a kept floor contact of a body of mass 50 inside one
/// region's inner radius: `(min + u (max - min)) (1 - (50/200)^3) 50
/// 1000/17` up at the contact through `Phys_ObjAddForce` (another `1000 /
/// 17`), `u` the CRT's first draw; a wall's contact (normal z 0) takes none.
#[test]
fn a_jitter_lifts_a_body_at_its_floor_contacts() {
    let mut world = World::new();
    let id = world.create_body();
    let mut m = Mass::unit();
    m.adjust(50.0);
    world.body_mut(id).set_mass(m);
    world.body_mut(id).pos = [0.0, 0.0, 1.0];
    let regions = [JitterRegion::new([0.0, 0.0, 100.0], 64.0, 128.0, 1.0, 3.0)];
    let mut rand = MsvcRand::default();
    let mut j = Jitter {
        regions: &regions,
        msec_step: 17,
        max_mass: 200.0,
        rand: &mut rand,
    };
    let c = vec![
        contact([0.0, 0.0, 0.0], [0.0, 0.0, 1.0], 0),
        contact([5.0, 0.0, 1.0], [1.0, 0.0, 0.0], 0),
    ];
    let mut obj = Obj::default();
    let surface = world_surface(&obj, &Dvars::default(), 0);
    contact_pass(
        &mut world,
        c,
        [Some((id, &mut obj)), None],
        surface,
        Some(&mut j),
    );
    let u = (MsvcRand::default().next() as f64 / 32768.0) as f32;
    let per = 1000.0 / 17.0;
    let want = (1.0 + u as f64 * 2.0) * (1.0 - 0.25f64.powi(3)) * 50.0 * per * per;
    let f = world.body(id).facc;
    assert_eq!((f[0], f[1]), (0.0, 0.0));
    assert!((f[2] as f64 - want).abs() < want * 1e-5, "{f:?} {want}");
    assert_eq!(world.contact_count(), 2);
}
