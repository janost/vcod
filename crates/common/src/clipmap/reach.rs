//! Boxes round what a sweep can clip, one for every thing the trace walks
//! enter, and the triangles' halves of the capsule kernel that no sweep
//! changes. Built once a map.

use std::sync::OnceLock;

use glam::Vec3;

use super::mesh4::{Face, corners};
use super::{BrushNode, ClipMap, CollBorder, CollTri, IndexedMesh};
use crate::bounds::Bounds;

/// Per entry of [`ClipMap`]'s arrays of the same name, a box round it.
#[derive(Clone, Debug)]
pub struct Reach {
    /// Round the leaves under the node.
    pub(super) nodes: Vec<Bounds>,
    /// Round the leaf's brush box and AABB tree roots: a sweep that misses
    /// it is culled by the leaf's own tests.
    pub(super) leafs: Vec<Bounds>,
    pub(super) aabbs: Vec<Bounds>,
    /// Round the brushes under the node.
    pub(super) brush_nodes: Vec<Bounds>,
    pub(super) brushes: Vec<Bounds>,
    /// Round the triangle, its edges and corners, indexed or not.
    pub(super) tris: Vec<Bounds>,
    /// Round the wall top.
    pub(super) borders: Vec<Bounds>,
    /// Per indexed triangle; the client's sweeps never ask for them.
    faces: OnceLock<Vec<Face>>,
}

impl Reach {
    pub(super) fn faces(&self, m: &IndexedMesh) -> &[Face] {
        self.faces
            .get_or_init(|| (0..m.tris.len()).map(|i| Face::of(m, i)).collect())
    }

    pub(super) fn of(map: &ClipMap) -> Reach {
        let brushes: Vec<Bounds> = (map.brushes.iter())
            .map(|b| Bounds::new(b.mins, b.maxs))
            .collect();
        // A brush node's children lie past it.
        let mut brush_nodes = vec![Bounds::NONE; map.brush_nodes.len()];
        for (n, node) in map.brush_nodes.iter().enumerate().rev() {
            brush_nodes[n] = match *node {
                // The walk stops at its contents.
                _ if node.contents() == 0 => Bounds::NONE,
                BrushNode::Leaf { first, count, .. } => map.leaf_brush_list[first as usize..]
                    [..count as usize]
                    .iter()
                    .fold(Bounds::NONE, |b, &i| b.union(&brushes[i as usize])),
                BrushNode::Split {
                    straddlers,
                    children,
                    ..
                } => {
                    let of = |c: u16| brush_nodes[n + c as usize];
                    let sides = of(children[0]).union(&of(children[1]));
                    if straddlers {
                        sides.union(&of(1))
                    } else {
                        sides
                    }
                }
            };
        }
        let aabbs: Vec<Bounds> = (map.aabbs.iter())
            .map(|t| Bounds::new(t.origin - t.half_size, t.origin + t.half_size))
            .collect();
        let leafs: Vec<Bounds> = (map.leafs.iter())
            .map(|l| {
                let brushes = if l.brush_contents != 0 {
                    Bounds::new(l.mins, l.maxs)
                } else {
                    Bounds::NONE
                };
                aabbs[l.first_aabb as usize..][..l.aabb_count as usize]
                    .iter()
                    .fold(brushes, |b, t| b.union(t))
            })
            .collect();
        let mut nodes = vec![Bounds::NONE; map.nodes.len()];
        fn fill(map: &ClipMap, n: i32, leafs: &[Bounds], out: &mut [Bounds]) -> Bounds {
            if n < 0 {
                return leafs[!n as usize];
            }
            let [a, b] = map.nodes[n as usize].children;
            let b = fill(map, a, leafs, out).union(&fill(map, b, leafs, out));
            out[n as usize] = b;
            b
        }
        if !nodes.is_empty() {
            fill(map, 0, &leafs, &mut nodes);
        }
        Reach {
            nodes,
            leafs,
            aabbs,
            brush_nodes,
            brushes,
            tris: match &map.indexed {
                None => map.tris.iter().map(|t| tri_bounds(map, t)).collect(),
                Some(m) => (0..m.tris.len()).map(|i| round(corners(m, i))).collect(),
            },
            borders: map.borders.iter().map(border_bounds).collect(),
            faces: OnceLock::new(),
        }
    }

    /// Every box unbounded: the walks with nothing passed by.
    #[cfg(test)]
    pub(super) fn unbounded(map: &ClipMap) -> Reach {
        let all = |n: usize| vec![Bounds::ALL; n];
        Reach {
            nodes: all(map.nodes.len()),
            leafs: all(map.leafs.len()),
            aabbs: all(map.aabbs.len()),
            brush_nodes: all(map.brush_nodes.len()),
            brushes: all(map.brushes.len()),
            tris: all(map
                .indexed
                .as_ref()
                .map_or(map.tris.len(), |m| m.tris.len())),
            borders: all(map.borders.len()),
            faces: OnceLock::new(),
        }
    }
}

/// A box round points; unbounded when one is not finite.
fn round(points: impl IntoIterator<Item = Vec3>) -> Bounds {
    points.into_iter().fold(Bounds::NONE, |b, p| {
        if p.is_finite() {
            b.union(&Bounds::new(p, p))
        } else {
            Bounds::ALL
        }
    })
}

/// The corners off the triangle's own three planes, which its `verts` need
/// not name, and what it names of corners and edges.
fn tri_bounds(map: &ClipMap, t: &CollTri) -> Bounds {
    let row = |v: &[f32; 4]| Vec3::new(v[0], v[1], v[2]).as_dvec3();
    let (n, s, u) = (row(&t.plane), row(&t.svec), row(&t.tvec));
    let [d, sw, uw] = [&t.plane, &t.svec, &t.tvec].map(|v| f64::from(v[3]));
    let det = n.dot(s.cross(u));
    let corner = |a: f64, b: f64| {
        ((d * s.cross(u) + (sw + a) * u.cross(n) + (uw + b) * n.cross(s)) / det).as_vec3()
    };
    let corners = [corner(0.0, 0.0), corner(1.0, 0.0), corner(0.0, 1.0)];
    let verts = (t.verts.iter()).filter_map(|&v| map.verts.get(usize::try_from(v).ok()?).copied());
    let edges = (t.edges.iter())
        .filter_map(|&e| map.edges.get(usize::try_from(e).ok()?))
        .flat_map(|e| {
            let along = e.dir_scaled / e.dir_scaled.length_squared();
            [e.origin, e.origin + along]
        });
    round(corners.into_iter().chain(verts).chain(edges))
}

/// The two ends of the wall top.
fn border_bounds(b: &CollBorder) -> Bounds {
    let [nx, ny, dist] = b.dist_eq;
    round([0.0, b.length].map(|along| {
        let s = b.start + along;
        Vec3::new(
            nx * dist + ny * s,
            ny * dist - nx * s,
            b.z_base + b.z_slope * along,
        )
    }))
}
