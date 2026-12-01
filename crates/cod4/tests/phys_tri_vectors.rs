//! The ODE port's triangle cull, its radius and the cylinder against
//! triangles against iw3mp.exe 1.7's instructions (cod4-gsc.md 3.6.11):
//! `fixtures/clip/ode-tris-1.7-client.txt`, 0x596c70, 0x5616f0 and 0x5a17c0
//! run in `tools/re/x87emu.py` on generated inputs. No install needed.

use glam::Vec3;
use vcod_cod4::ode::collide::cylinder::{self, Cylinder};
use vcod_cod4::ode::collide::{ContactGeom, cull};
use vcod_cod4::ode::math::V3;

const VECTORS: &str = include_str!("fixtures/clip/ode-tris-1.7-client.txt");

/// A line's words before and after its `->`, numbers as written (floats
/// as their bits).
fn lines(kind: &str) -> impl Iterator<Item = (Vec<u32>, Vec<u32>)> + '_ {
    VECTORS.lines().filter_map(move |l| {
        let rest = l.strip_prefix(kind)?.strip_prefix(' ')?;
        let (a, b) = rest.split_once(" -> ")?;
        let word = |w: &str| {
            if w.len() == 8 {
                u32::from_str_radix(w, 16).expect("hex word")
            } else {
                w.parse().expect("int")
            }
        };
        Some((
            a.split(' ').map(word).collect(),
            b.split(' ').map(word).collect(),
        ))
    })
}

fn v(w: &[u32]) -> V3 {
    std::array::from_fn(|k| f32::from_bits(w[k]))
}

fn bits(v: V3) -> [u32; 3] {
    v.map(f32::to_bits)
}

/// 0x5616f0 and its root: `a` is eax's `hi - c`, `b` the stack's `lo - c`.
#[test]
fn the_cull_radius_is_retails() {
    let mut n = 0;
    for (i, o) in lines("rad") {
        let (a, b) = (v(&i[0..3]), v(&i[3..6]));
        let r = cull::radius(Vec3::from(b), Vec3::from(a), [0.0; 3]);
        assert_eq!(r.to_bits(), o[0], "{a:?} {b:?}");
        n += 1;
    }
    assert!(n >= 100, "{n} cases");
}

/// 0x596c70: whether it passes the triangle, and the plane it hands back.
#[test]
fn the_triangle_cull_is_retails() {
    let (mut n, mut culled) = (0, 0);
    for (i, o) in lines("cull") {
        let t = [v(&i[0..3]), v(&i[3..6]), v(&i[6..9])];
        let (c, r) = (v(&i[9..12]), f32::from_bits(i[12]));
        let ours = cull::tri(&t, c, r);
        match (o[0], ours) {
            (0, None) => culled += 1,
            (1, Some((nrm, d))) => {
                assert_eq!(bits(nrm), [o[1], o[2], o[3]], "{t:?} {c:?} {r}");
                assert_eq!(d.to_bits(), o[4], "{t:?} {c:?} {r}");
            }
            (ret, ours) => panic!("retail {ret}, ours {ours:?}: {t:?} {c:?} {r}"),
        }
        n += 1;
    }
    assert!(n >= 360 && culled >= 300, "{n} cases, {culled} culled");
}

/// 0x5a17c0 on a cylinder's context and a partition's triangles: the
/// contacts, bit for bit, the edge and corner arms among them.
#[test]
fn a_cylinder_meets_triangles_as_retail() {
    let (mut n, mut contacts) = (0, 0);
    for (i, o) in lines("cyl") {
        let (axis, narrow) = (i[0] as usize, i[1] != 0);
        let f = &i[2..];
        let cy = Cylinder {
            centre: v(&f[0..3]),
            cols: [v(&f[3..6]), v(&f[6..9]), v(&f[9..12])],
            axis: axis - 1,
            radius: f32::from_bits(f[12]),
            half_height: f32::from_bits(f[13]),
            body: v(&f[14..17]),
            narrow,
        };
        let cull_r = f[17];
        let rest = &f[18..];
        let (tris, tail) = rest.split_at(rest.len() - 2);
        let tris: Vec<[Vec3; 3]> = tris
            .chunks(9)
            .map(|t| [0, 3, 6].map(|k| Vec3::from(v(&t[k..k + 3]))))
            .collect();
        let (surface, room) = (tail[0], tail[1] as usize);
        let (lo, hi) = cy.bounds();
        assert_eq!(cull::radius(lo, hi, cy.centre).to_bits(), cull_r, "{cy:?}");

        let mut ours = Vec::new();
        cylinder::tris(&mut ours, room, &cy, &tris, surface);
        let theirs: Vec<ContactGeom> = o[1..]
            .chunks(8)
            .map(|c| ContactGeom {
                pos: v(&c[0..3]),
                normal: v(&c[3..6]),
                depth: f32::from_bits(c[6]),
                surface: c[7],
            })
            .collect();
        assert_eq!(theirs.len(), o[0] as usize);
        let key = |c: &ContactGeom| (bits(c.pos), bits(c.normal), c.depth.to_bits(), c.surface);
        assert_eq!(
            ours.iter().map(key).collect::<Vec<_>>(),
            theirs.iter().map(key).collect::<Vec<_>>(),
            "{cy:?} {tris:?}"
        );
        contacts += theirs.len();
        n += 1;
    }
    assert!(n > 200 && contacts > 200, "{n} cases, {contacts} contacts");
}
