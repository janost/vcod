//! Which soups a camera sees: retail's portal walk, plus two passes on CoD1
//! maps that mark more than retail for sightlines over low geometry
//! (docs/research/bsp-ibsp59-format.md, "How the retail client draws the
//! world", the passes and their cost in its last item).

use crate::fguard;
use crate::mapworld;
use crate::mapworld::MapWorld;
use glam::{BVec4A, Mat4, Vec3, Vec4};

/// CoD1's world far plane distance (0x4e1670): `r_zfar` when it is not 0,
/// else a linear fog's end; a plane only above 0 (0x4e470f). The cap it
/// takes the larger of stays 0 in MP (cod11-shader-scripts.md 8.4.1).
pub fn far_plane(r_zfar: f32, linear_fog_end: Option<f32>) -> Option<f32> {
    let d = if r_zfar != 0.0 {
        r_zfar
    } else {
        linear_fog_end.unwrap_or(0.0)
    };
    (d > 0.0).then_some(d)
}

/// Planes as `(n, d)`, inside where `n·p + d >= 0`.
#[derive(Clone, Debug)]
pub struct Frustum {
    pub planes: Vec<(Vec3, f32)>,
}

impl Frustum {
    /// Gribb-Hartmann on a column-major clip matrix with 0..1 depth.
    pub fn from_view_proj(m: Mat4) -> Self {
        let r = |i| m.row(i);
        let rows = [
            r(3) + r(0),
            r(3) - r(0),
            r(3) + r(1),
            r(3) - r(1),
            r(2),
            r(3) - r(2),
        ];
        let planes = rows
            .iter()
            .map(|v| {
                let n = v.truncate();
                let len = n.length();
                (n / len, v.w / len)
            })
            .collect();
        Frustum { planes }
    }

    /// The camera frustum's far plane (its sixth) moved to `far` along `fwd`, as CoD1's world walk
    /// builds it (0x4e4720..0x4e47cf: normal `-fwd`, 0.001 past `far`).
    pub fn with_far(mut self, eye: Vec3, fwd: Vec3, far: f32) -> Self {
        if let Some(p) = self.planes.get_mut(5) {
            *p = (-fwd, fwd.dot(eye) + far + 0.001);
        }
        self
    }

    pub fn contains_point(&self, p: Vec3) -> bool {
        self.planes.iter().all(|(n, d)| n.dot(p) + d >= 0.0)
    }

    /// Conservative: tests the corner furthest along each plane normal.
    pub fn intersects_aabb(&self, lo: Vec3, hi: Vec3) -> bool {
        self.planes.iter().all(|(n, d)| {
            let p = Vec3::select(n.cmpge(Vec3::ZERO), hi, lo);
            n.dot(p) + d >= 0.0
        })
    }

    /// One plane per polygon edge through `eye`, oriented so the polygon's
    /// centroid is inside; the child frustum of a portal.
    pub fn from_polygon(eye: Vec3, poly: &[Vec3]) -> Self {
        let centroid = poly.iter().sum::<Vec3>() / poly.len() as f32;
        let planes = (0..poly.len())
            .filter_map(|i| {
                let a = poly[i] - eye;
                let b = poly[(i + 1) % poly.len()] - eye;
                let n = a.cross(b).try_normalize()?;
                let n = if n.dot(centroid - eye) >= 0.0 { n } else { -n };
                Some((n, -n.dot(eye)))
            })
            .collect();
        Frustum { planes }
    }

    /// [`Self::from_polygon`] plus the four bevel planes of `r_portalbevels` (CoDMP.exe `0x4e19b0`,
    /// on by default): one through the eye and each edge of the portal's screen box. They keep a
    /// frustum that near-plane clipping left too wide from admitting cells beside the portal.
    /// `inverse` is `view_proj`'s.
    pub fn from_polygon_beveled(
        eye: Vec3,
        poly: &[Vec3],
        (view_proj, inverse): (Mat4, Mat4),
    ) -> Self {
        let mut f = Self::from_polygon(eye, poly);
        let (mut s0, mut s1, mut t0, mut t1) = (1.0f32, -1.0f32, 1.0f32, -1.0f32);
        for &v in poly {
            let c = view_proj * glam::Vec4::new(v.x, v.y, v.z, 1.0);
            let (s, t) = (c.x / c.w, c.y / c.w);
            s0 = s0.min(s);
            s1 = s1.max(s);
            t0 = t0.min(t);
            t1 = t1.max(t);
        }
        let (s0, s1, t0, t1) = (
            fguard::clamp(s0, -1.0, 1.0),
            fguard::clamp(s1, -1.0, 1.0),
            fguard::clamp(t0, -1.0, 1.0),
            fguard::clamp(t1, -1.0, 1.0),
        );
        // unproject the clip-space point (mind the perspective divide), then
        // aim the ray from the eye
        let ray = |s: f32, t: f32| {
            let p = inverse.mul_vec4(glam::Vec4::new(s, t, 1.0, 1.0));
            ((p.truncate() / p.w) - eye).normalize()
        };
        let centroid = poly.iter().sum::<Vec3>() / poly.len() as f32;
        // Clamping can collapse the box along an axis: merge corners on the same spot, so a segment
        // yields one plane through its two rays.
        let mut uniq: Vec<(f32, f32)> = Vec::new();
        for c in [(s0, t0), (s1, t0), (s1, t1), (s0, t1)] {
            if !uniq
                .iter()
                .any(|p| (p.0 - c.0).abs() < 1e-4 && (p.1 - c.1).abs() < 1e-4)
            {
                uniq.push(c);
            }
        }
        if uniq.len() > 1 {
            for k in 0..uniq.len() {
                let (sa, ta) = uniq[k];
                let (sb, tb) = uniq[(k + 1) % uniq.len()];
                let (ra, rb) = (ray(sa, ta), ray(sb, tb));
                // near-collinear rays mean a collapsed edge: skip it
                if ra.dot(rb) > 0.999_999 {
                    continue;
                }
                if let Some(mut n) = ra.cross(rb).try_normalize() {
                    // contains the eye by construction; point it so the portal
                    // polygon stays on the inside, like the edge planes above
                    if n.dot(centroid - eye) < 0.0 {
                        n = -n;
                    }
                    f.planes.push((n, -n.dot(eye)));
                }
            }
        }
        f
    }
}

/// A frustum's planes four to a block, for the box tests of a cell's marks. Each lane sums in
/// [`Frustum::intersects_aabb`]'s order and a short block repeats the last plane, so every answer
/// is the same bit for bit (cod4-client-perf.md 45).
struct Planes4(Vec<([Vec4; 4], [BVec4A; 3])>);

impl Planes4 {
    fn of(f: &Frustum) -> Planes4 {
        Planes4(
            f.planes
                .chunks(4)
                .map(|c| {
                    let lane = |k: usize| c[k.min(c.len() - 1)];
                    let col = |g: &dyn Fn((Vec3, f32)) -> f32| {
                        Vec4::new(g(lane(0)), g(lane(1)), g(lane(2)), g(lane(3)))
                    };
                    let n = [col(&|p| p.0.x), col(&|p| p.0.y), col(&|p| p.0.z)];
                    let d = col(&|p| p.1);
                    // the corner furthest along each normal, as `intersects_aabb` picks it
                    let pos = n.map(|v| v.cmpge(Vec4::ZERO));
                    ([n[0], n[1], n[2], d], pos)
                })
                .collect(),
        )
    }

    /// [`Frustum::intersects_aabb`].
    fn hold(&self, lo: Vec3, hi: Vec3) -> bool {
        self.0.iter().all(|([nx, ny, nz, d], [px, py, pz])| {
            let x = Vec4::select(*px, Vec4::splat(hi.x), Vec4::splat(lo.x));
            let y = Vec4::select(*py, Vec4::splat(hi.y), Vec4::splat(lo.y));
            let z = Vec4::select(*pz, Vec4::splat(hi.z), Vec4::splat(lo.z));
            (*nx * x + *ny * y + *nz * z + *d).cmpge(Vec4::ZERO).all()
        })
    }
}

/// [`WorldVis::walk_queued`]'s portal state: the points each queued portal gathered, the single
/// portal that queued it (`None` once two did), the chain the current cell was entered through, the
/// shallowest visit that queued it, and the min-heap.
struct PortalQueue {
    points: Vec<Vec<Vec3>>,
    queued: Vec<bool>,
    depth: Vec<u8>,
    parent: Vec<Option<usize>>,
    ancestor: Vec<bool>,
    heap: std::collections::BinaryHeap<std::cmp::Reverse<(OrdF32, usize)>>,
    /// The portals the eye stands in that the current visit nests in.
    direct: u32,
    /// The steps the walk may take ([`VisStats::work`]).
    limit: usize,
}

/// The steps ([`VisStats::work`]) after which a view is walked again with the moved near plane.
/// Stock maps take up to 1.03 million from spawn points and cell middles (CoD2's mp_harbor).
const FIRST_WALK_MAX: usize = 5 << 18;

/// The steps of that second walk: a stock map takes up to 440,000 (CoD4's mp_pipeline).
const PORTAL_WORK_MAX: usize = 1 << 23;

/// How deep portals the eye stands in may nest: a stock map nests two.
const DIRECT_DEPTH_MAX: u32 = 64;

#[derive(Clone, Copy, PartialEq)]
struct OrdF32(f32);
impl Eq for OrdF32 {}
impl PartialOrd for OrdF32 {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for OrdF32 {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        self.0.total_cmp(&o.0)
    }
}

impl PortalQueue {
    fn push(&mut self, dist: f32, pi: usize) {
        self.queued[pi] = true;
        self.heap.push(std::cmp::Reverse((OrdF32(dist), pi)));
    }

    fn pop(&mut self) -> Option<(f32, usize)> {
        let std::cmp::Reverse((d, pi)) = self.heap.pop()?;
        self.queued[pi] = false;
        Some((d.0, pi))
    }

    /// `R_SetAncestorListStatus`: the portal and the parents it was queued
    /// by, while they have one.
    fn set_ancestors(&mut self, mut p: Option<usize>, on: bool, work: &mut usize) {
        // a set mark ends a cycle
        while let Some(pi) = p.filter(|&pi| self.ancestor[pi] != on) {
            *work += 1;
            self.ancestor[pi] = on;
            p = self.parent[pi];
        }
    }
}

/// The convex hull of points on a plane with normal `n`, wound around it
/// (`Com_ConvexHull` on the portal's hull axes).
fn convex_hull_on_plane(points: &[Vec3], n: Vec3) -> Vec<Vec3> {
    if points.len() < 3 {
        return Vec::new();
    }
    let u = n.any_orthonormal_vector();
    let v = n.cross(u);
    let mut pts: Vec<(f32, f32, Vec3)> = points.iter().map(|&p| (p.dot(u), p.dot(v), p)).collect();
    pts.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    pts.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-3 && (a.1 - b.1).abs() < 1e-3);
    if pts.len() < 3 {
        return Vec::new();
    }
    let cross = |o: &(f32, f32, Vec3), a: &(f32, f32, Vec3), b: &(f32, f32, Vec3)| {
        (a.0 - o.0) * (b.1 - o.1) - (a.1 - o.1) * (b.0 - o.0)
    };
    let mut hull: Vec<(f32, f32, Vec3)> = Vec::with_capacity(pts.len() * 2);
    for pass in 0..2 {
        let start = hull.len();
        let iter: Box<dyn Iterator<Item = &(f32, f32, Vec3)>> = if pass == 0 {
            Box::new(pts.iter())
        } else {
            Box::new(pts.iter().rev())
        };
        for p in iter {
            while hull.len() >= start + 2
                && cross(&hull[hull.len() - 2], &hull[hull.len() - 1], p) <= 0.0
            {
                hull.pop();
            }
            hull.push(*p);
        }
        hull.pop();
    }
    hull.into_iter().map(|p| p.2).collect()
}

/// Whether a popped portal's hull covers `min_area` of the screen, so its cell queues its own
/// portals (`R_VisitPortals`, CoD2 Mac 0xf14c0): by its NDC rectangle, then by the polygon. A point
/// within 0.125 of the eye plane (clip w) always clips.
fn clips_children(hull: &[Vec3], view_proj: Mat4, min_area: f32) -> bool {
    let mut ndc = Vec::with_capacity(hull.len());
    for &p in hull {
        let c = view_proj * p.extend(1.0);
        if c.w < 0.125 {
            return true;
        }
        ndc.push(glam::Vec2::new(c.x / c.w, c.y / c.w));
    }
    let (lo, hi) = ndc
        .iter()
        .fold((glam::Vec2::ONE, glam::Vec2::NEG_ONE), |(lo, hi), &v| {
            (lo.min(v), hi.max(v))
        });
    if (hi.x - lo.x) * (hi.y - lo.y) * 0.25 < min_area {
        return false;
    }
    // the shoelace sum, twice the area; retail's winding makes it
    // positive, vcod's hull may wind either way
    let n = ndc.len();
    let twice: f32 = (0..n)
        .map(|i| ndc[i].x * (ndc[(i + 1) % n].y - ndc[(i + n - 1) % n].y))
        .sum();
    (twice * 0.125).abs() >= min_area
}

/// Whether `p`, on the winding's plane, lies inside it (`ProjectedWinding
/// ContainsCoplanarPoint`): on the inner side of every edge.
fn point_in_winding(p: Vec3, verts: &[Vec3], n: Vec3) -> bool {
    let mut sign = 0.0f32;
    for i in 0..verts.len() {
        let e = verts[(i + 1) % verts.len()] - verts[i];
        let s = n.dot(e.cross(p - verts[i]));
        if s != 0.0 {
            if sign != 0.0 && s.signum() != sign {
                return false;
            }
            sign = s.signum();
        }
    }
    // no side at all: a winding or a normal without area
    sign != 0.0
}

/// `poly` cut by `planes` until it has no area or `work` passes `limit`.
fn clip_to_planes(
    mut poly: Vec<Vec3>,
    planes: &[(Vec3, f32)],
    work: &mut usize,
    limit: usize,
) -> Vec<Vec3> {
    for &plane in planes {
        if poly.len() < 3 || *work > limit {
            break;
        }
        *work += poly.len();
        poly = clip_polygon(&poly, plane);
    }
    poly
}

/// Below this angular width (radians) a clipped portal is a numerical sliver
/// at a shared edge, not an opening: its cone loses planes or wobbles.
const SLIVER_EPS: f32 = 1e-4;
/// How far from a plane a point still counts as on it (units, 0x4e2d20).
const ON_PLANE: f32 = 1e-3;
/// The visits that end [`WorldVis::walk`]. Retail has no such end: a view of UO's mp_arnhem takes
/// 84,000 there.
const WALK_VISITS_MAX: usize = 1024;
/// Occluder box planes are pulled in by this (units) at build time, like
/// retail's `d - eps` at load, so a portal brushing a wall is not occluded.
const OCC_D_EPS: f32 = 1e-3;

/// The polygon's narrowest extent over its distance from `eye`: the angle
/// it subtends across its thin direction.
fn angular_width(eye: Vec3, poly: &[Vec3]) -> f32 {
    let mut area2 = 0.0;
    for i in 1..poly.len().saturating_sub(1) {
        area2 += (poly[i] - poly[0]).cross(poly[i + 1] - poly[0]).length();
    }
    let mut longest = 0.0f32;
    for i in 0..poly.len() {
        for j in i + 1..poly.len() {
            longest = longest.max((poly[i] - poly[j]).length());
        }
    }
    let dist = poly
        .iter()
        .map(|v| (*v - eye).length())
        .fold(f32::INFINITY, f32::min);
    if longest <= 0.0 || dist <= 0.0 {
        return 0.0;
    }
    area2 / longest / dist
}

/// Sutherland-Hodgman against one plane, keeping `n·p + d >= 0`.
pub fn clip_polygon(poly: &[Vec3], plane: (Vec3, f32)) -> Vec<Vec3> {
    let mut out = Vec::with_capacity(poly.len() + 1);
    clip_into(poly, &mut out, plane);
    out
}

/// [`clip_polygon`] of `poly` in place, with `cut` for the points.
fn clip_by(poly: &mut Vec<Vec3>, cut: &mut Vec<Vec3>, (n, d): (Vec3, f32)) {
    if poly.iter().all(|&p| n.dot(p) + d >= 0.0) {
        return;
    }
    cut.clear();
    clip_into(poly, cut, (n, d));
    std::mem::swap(poly, cut);
}

fn clip_into(poly: &[Vec3], out: &mut Vec<Vec3>, (n, d): (Vec3, f32)) {
    for i in 0..poly.len() {
        let a = poly[i];
        let b = poly[(i + 1) % poly.len()];
        let da = n.dot(a) + d;
        let db = n.dot(b) + d;
        if da >= 0.0 {
            out.push(a);
        }
        if (da >= 0.0) != (db >= 0.0) {
            let t = da / (da - db);
            out.push(a + (b - a) * t);
        }
    }
}

#[derive(Default, Clone, Debug)]
pub struct VisStats {
    pub cells_visited: usize,
    pub soups: usize,
    pub nodes_tested: usize,
    /// Occluder volumes built for the visited cells.
    pub occluders: usize,
    /// Portals hidden because they sat behind an occluder volume.
    pub portals_occluded: usize,
    /// No camera cell, or the walk was cut: every tree and cull group was
    /// frustum-tested.
    pub fallback: bool,
    /// The queued walk's steps: portals looked at, points against planes,
    /// boxes against four planes.
    pub work: usize,
    /// The walk ran out of steps and the frustum decided alone.
    pub cut: bool,
}

pub struct Visible {
    pub soups: Vec<bool>,
    pub cells: Vec<bool>,
    pub stats: VisStats,
    /// This walk's tree nodes whose subtree's soups are all marked and its
    /// cull groups marked: a revisit skips them, the marks the same
    /// (cod4-client-perf.md 49).
    group_done: Vec<bool>,
}

/// One occluder's geometry, resolved from lumps 12-15 at build time. Hidden
/// here (outside `bsp`) because it is per-frame eye work, not a lump parse.
struct Occ {
    /// Box planes, `d` pulled in by a hair: a portal brushing the wall is
    /// not occluded by it.
    planes: Vec<(Vec3, f32)>,
    verts: Vec<Vec3>,
    /// `(plane_a, plane_b, vert_a, vert_b)`; the two planes the edge shares
    /// and the two verts it spans.
    edges: Vec<[usize; 4]>,
}

pub struct WorldVis {
    name: String,
    /// A cut walk was logged.
    cut_logged: std::sync::atomic::AtomicBool,
    soup_bounds: Vec<(Vec3, Vec3)>,
    node_bounds: Vec<(Vec3, Vec3)>,
    /// Preorder end of each node's subtree; 0 for nodes no cell reaches.
    tree_end: Vec<u32>,
    aabb_nodes: Vec<mapworld::AabbNode>,
    cull_groups: Vec<mapworld::CullGroup>,
    cells: Vec<mapworld::Cell>,
    nodes: Vec<mapworld::Node>,
    leafs: Vec<mapworld::Leaf>,
    /// `(n, dist)`, front where `n·p - dist > 0`.
    planes: Vec<(Vec3, f32)>,
    cull_indices: Vec<u32>,
    /// Per cell, its range of `group_nodes`: the cell's cull groups as a
    /// box tree, so a cell whose static models lie out of view tests a few
    /// boxes, not one a placement ([`WorldVis::mark_cell`]).
    cell_groups: Vec<std::ops::Range<u32>>,
    group_nodes: Vec<GroupNode>,
    /// The groups the tree's leaves hold, into `cull_groups`.
    group_order: Vec<u32>,
    portals: Vec<mapworld::Portal>,
    portal_verts: Vec<Vec3>,
    occluders: Vec<Occ>,
    occluder_indices: Vec<u16>,
    /// Per brush model past the world, its bounds and its soups. No cell
    /// lists them; they draw only through their entity.
    brush_models: Vec<((Vec3, Vec3), std::ops::Range<usize>)>,
    portals_only: bool,
    min_clip_area: f32,
    min_recurse_depth: u8,
}

/// State threaded through the portal walk: the eye and the unnarrowed
/// frustum are fixed for the walk, the marks and the portal stack accumulate.
struct Walk<'a> {
    eye: Vec3,
    camera: &'a Frustum,
    /// The camera's matrix and its inverse, for the bevel planes of child frusta; `None` for
    /// synthetic tests.
    view_proj: Option<(Mat4, Mat4)>,
    vis: Visible,
    on_stack: Vec<bool>,
    /// Cells whose boundary portal an occluder volume hid; the post-walk
    /// frustum expansion must not reach them (an_occluder_hides_the_portal).
    sealed: Vec<bool>,
    /// Each cell's occluder volumes, built on its first visit: they depend
    /// on the cell and the eye alone, and the walk revisits cells.
    volumes: Vec<Option<std::rc::Rc<Volumes>>>,
    /// Each cell's [`InView`], built on its first visit.
    in_view: Vec<Option<InView>>,
}

/// A cell [`WorldVis::walk`] sees into.
struct Visit {
    cell: usize,
    /// The portal that led here and the visit that opened it.
    from: Option<(usize, usize)>,
    frustum: std::rc::Rc<Frustum>,
}

/// The part of a cell's AABB tree that the camera's frustum holds. A portal's frustum also touches
/// boxes beside the screen, and a walk can visit a cell hundreds of times.
#[derive(Clone)]
struct InView {
    nodes: Vec<GroupNode>,
    soups: Vec<u32>,
}

/// A cell's occluder volumes, each a set of planes.
type Volumes = Vec<Vec<(Vec3, f32)>>;

const EMPTY: (Vec3, Vec3) = (Vec3::INFINITY, Vec3::NEG_INFINITY);

/// One node of a cell's cull group tree: its box holds every group under
/// it, `end` is its subtree's preorder end, and a leaf lists its groups
/// (`first..first + count` of `WorldVis::group_order`).
#[derive(Clone, Copy)]
struct GroupNode {
    lo: Vec3,
    hi: Vec3,
    end: u32,
    first: u32,
    count: u32,
}

/// Groups a leaf of the tree holds at most.
const GROUP_LEAF: usize = 8;

/// The tree over `idx`'s groups, appended in preorder: split at the
/// median of the box centres along the longest axis down to
/// [`GROUP_LEAF`] groups.
fn build_group_tree(
    idx: &mut [u32],
    groups: &[mapworld::CullGroup],
    nodes: &mut Vec<GroupNode>,
    order: &mut Vec<u32>,
) {
    let bounds = |g: u32| {
        let g = &groups[g as usize];
        (Vec3::from(g.mins), Vec3::from(g.maxs))
    };
    let (lo, hi) = idx.iter().fold(EMPTY, |b, &g| union(b, bounds(g)));
    let at = nodes.len();
    nodes.push(GroupNode {
        lo,
        hi,
        end: 0,
        first: order.len() as u32,
        count: 0,
    });
    if idx.len() <= GROUP_LEAF {
        order.extend_from_slice(idx);
        nodes[at].count = idx.len() as u32;
    } else {
        let axis = (hi - lo).max_position();
        let centre = |g: u32| {
            let (a, b) = bounds(g);
            (a[axis] + b[axis]) * 0.5
        };
        idx.sort_by(|&a, &b| centre(a).total_cmp(&centre(b)));
        let (a, b) = idx.split_at_mut(idx.len() / 2);
        build_group_tree(a, groups, nodes, order);
        build_group_tree(b, groups, nodes, order);
    }
    nodes[at].end = nodes.len() as u32;
}

/// A soup's bounds over the vertices its indices reach (CoD2's `R_LoadSurfaces`, Mac 0xe4672): a
/// d3dbsp surface's vertex run is its whole material batch, so the run's bounds would be map-sized
/// (cod2-d3dbsp-format.md, "Surface bounds").
pub fn soup_bounds(bsp: &MapWorld, soup: usize) -> (Vec3, Vec3) {
    let s = &bsp.soups[soup];
    let (fv, fi) = (s.first_vertex as usize, s.first_index as usize);
    bsp.indices[fi..fi + s.index_count as usize]
        .iter()
        .filter_map(|&i| bsp.verts.get(fv + i as usize))
        .fold(EMPTY, |b, v| {
            union(b, (Vec3::from(v.pos), Vec3::from(v.pos)))
        })
}

fn union(a: (Vec3, Vec3), b: (Vec3, Vec3)) -> (Vec3, Vec3) {
    (a.0.min(b.0), a.1.max(b.1))
}

fn overlaps(a: (Vec3, Vec3), lo: Vec3, hi: Vec3) -> bool {
    lo.cmple(a.1).all() && hi.cmpge(a.0).all()
}

impl WorldVis {
    pub fn build(bsp: &MapWorld) -> Self {
        let soup_bounds: Vec<(Vec3, Vec3)> =
            (0..bsp.soups.len()).map(|s| soup_bounds(bsp, s)).collect();
        let mut node_bounds = vec![EMPTY; bsp.aabb_nodes.len()];
        let mut tree_end = vec![0u32; bsp.aabb_nodes.len()];
        for cell in &bsp.cells {
            let root = cell.first_aabb as usize;
            if root < bsp.aabb_nodes.len() && tree_end[root] == 0 {
                walk_bounds(
                    root,
                    0,
                    &bsp.aabb_nodes,
                    &soup_bounds,
                    &mut node_bounds,
                    &mut tree_end,
                );
            }
        }
        let (mut group_nodes, mut group_order) = (Vec::new(), Vec::new());
        let cell_groups = bsp
            .cells
            .iter()
            .map(|c| {
                let start = group_nodes.len() as u32;
                let mut idx: Vec<u32> = bsp
                    .cull_indices
                    .get(c.first_cull_index as usize..(c.first_cull_index + c.cull_count) as usize)
                    .unwrap_or_default()
                    .iter()
                    .copied()
                    .filter(|&g| (g as usize) < bsp.cull_groups.len())
                    .collect();
                if !idx.is_empty() {
                    build_group_tree(
                        &mut idx,
                        &bsp.cull_groups,
                        &mut group_nodes,
                        &mut group_order,
                    );
                }
                start..group_nodes.len() as u32
            })
            .collect();
        let brush_models = bsp
            .models
            .iter()
            .skip(1)
            .map(|m| m.first_soup as usize..(m.first_soup + m.num_soups) as usize)
            .filter(|r| !r.is_empty() && r.end <= soup_bounds.len())
            .map(|r| (r.clone().fold(EMPTY, |b, s| union(b, soup_bounds[s])), r))
            .collect();
        WorldVis {
            name: bsp.name.clone(),
            cut_logged: Default::default(),
            portals_only: bsp.portals_only,
            min_clip_area: bsp.portal_min_clip_area,
            min_recurse_depth: bsp.portal_min_recurse_depth,
            brush_models,
            soup_bounds,
            node_bounds,
            tree_end,
            aabb_nodes: bsp.aabb_nodes.clone(),
            cull_groups: bsp.cull_groups.clone(),
            cells: bsp.cells.clone(),
            nodes: bsp.nodes.clone(),
            leafs: bsp.leafs.clone(),
            planes: bsp
                .planes
                .iter()
                .map(|p| (Vec3::from(p.normal), p.dist))
                .collect(),
            cull_indices: bsp.cull_indices.clone(),
            cell_groups,
            group_nodes,
            group_order,
            portals: bsp.portals.clone(),
            portal_verts: bsp.portal_verts.iter().map(|&v| Vec3::from(v)).collect(),
            occluders: bsp
                .occluders
                .iter()
                .map(|oc| {
                    let pb = oc.first_plane as usize;
                    let planes = bsp.occluder_plane_indices[pb..pb + oc.num_planes as usize]
                        .iter()
                        .map(|&pi| {
                            let p = &bsp.planes[pi as usize];
                            (Vec3::from(p.normal), p.dist - OCC_D_EPS)
                        })
                        .collect();
                    let vb = oc.first_vert as usize;
                    let verts = bsp.portal_verts[vb..vb + oc.vert_count as usize]
                        .iter()
                        .map(|&v| Vec3::from(v))
                        .collect();
                    let eb = oc.first_edge as usize;
                    // edge vertex bytes are `first_vert + local (mod 256)`
                    let r = (oc.first_vert % 256) as usize;
                    let local = |b: u8| ((b as usize) + 256 - r) % 256;
                    let edges = bsp.occluder_edges[eb..eb + oc.num_edges as usize]
                        .iter()
                        .map(|e| [e[0] as usize, e[1] as usize, local(e[2]), local(e[3])])
                        .collect();
                    Occ {
                        planes,
                        verts,
                        edges,
                    }
                })
                .collect(),
            occluder_indices: bsp.occluder_indices.clone(),
        }
    }

    pub fn soup_count(&self) -> usize {
        self.soup_bounds.len()
    }

    pub fn cell_count(&self) -> usize {
        self.cells.len()
    }

    /// `None` without a tree or in a solid leaf. The back side (`n·p - dist <= 0`) is
    /// `children[1]`, as retail. Bounded to `nodes.len()` steps: a hostile file's child cycle must
    /// not spin forever.
    pub fn cell_for_point(&self, p: Vec3) -> Option<usize> {
        if self.nodes.is_empty() {
            return None;
        }
        let mut i = 0usize;
        for _ in 0..self.nodes.len() {
            let node = &self.nodes[i];
            let (n, dist) = self.planes[node.plane as usize];
            let c = node.children[usize::from(n.dot(p) - dist <= 0.0)];
            if c < 0 {
                let leaf = &self.leafs[(-(c as i64) - 1) as usize];
                return usize::try_from(leaf.cell)
                    .ok()
                    .filter(|&c| c < self.cells.len());
            }
            i = c as usize;
        }
        None
    }

    /// Frustum-only, as retail does when the eye is in no cell.
    pub fn visible_fallback(&self, frustum: &Frustum) -> Visible {
        let mut vis = self.empty_visible();
        vis.stats.fallback = true;
        for ci in 0..self.cells.len() {
            if self.mark_tree(self.cells[ci].first_aabb, frustum, &mut vis) {
                vis.cells[ci] = true;
                vis.stats.cells_visited += 1;
            }
        }
        for gi in 0..self.cull_groups.len() {
            self.mark_group(gi, frustum, &mut vis);
        }
        self.mark_brush_models(frustum, &mut vis);
        vis.stats.soups = vis.soups.iter().filter(|&&s| s).count();
        vis
    }

    /// Retail's walk when the eye is in a cell, the frustum fallback otherwise.
    /// A `view_proj` enables the bevel planes of child frusta (retail's
    /// `r_portalbevels`, default on); synthetic test frusta pass `None`.
    pub fn visible(&self, eye: Vec3, frustum: &Frustum, view_proj: Option<Mat4>) -> Visible {
        let Some(cell) = self.cell_for_point(eye) else {
            return self.visible_fallback(frustum);
        };
        let start = || Walk {
            eye,
            camera: frustum,
            view_proj: view_proj.map(|m| (m, m.inverse())),
            vis: self.empty_visible(),
            on_stack: vec![false; self.portals.len()],
            sealed: vec![false; self.cells.len()],
            volumes: vec![None; self.cells.len()],
            in_view: vec![None; self.cells.len()],
        };
        if self.portals_only {
            // retail's near plane, 0.1 behind the eye
            let near = (frustum.planes.get(4)).map(|&(fwd, _)| (fwd, 0.1 - fwd.dot(eye)));
            let mut work = 0;
            // retail's rule loses soups a player sees, so it only takes the
            // views that do not end without it (cod2-client-perf.md 9)
            for (near, limit) in [(None, FIRST_WALK_MAX), (near, PORTAL_WORK_MAX)] {
                let mut w = start();
                self.walk_queued(cell, frustum, near, limit, &mut w);
                work += w.vis.stats.work;
                if w.vis.stats.work <= limit {
                    self.mark_brush_models(frustum, &mut w.vis);
                    w.vis.stats.soups = w.vis.soups.iter().filter(|&&s| s).count();
                    w.vis.stats.work = work;
                    return w.vis;
                }
            }
            if !self
                .cut_logged
                .swap(true, std::sync::atomic::Ordering::Relaxed)
            {
                log::warn!(
                    "map {}: its portals take over {PORTAL_WORK_MAX} steps a view; the frustum alone decides what such a view draws",
                    self.name
                );
            }
            // too much drawn, never too little
            let mut vis = self.visible_fallback(frustum);
            vis.stats.work = work;
            vis.stats.cut = true;
            return vis;
        }
        let mut w = start();
        self.walk(cell, &mut w);
        // above a cell's top the eye looks over its portal-less walls, which
        // the graph treats as full height: such cells are open from above
        for (ci, c) in self.cells.iter().enumerate() {
            if ci == cell || c.maxs[2] >= eye.z {
                continue;
            }
            if self.mark_tree(c.first_aabb, frustum, &mut w.vis) {
                w.vis.cells[ci] = true;
            }
            for &gi in &self.cull_indices
                [c.first_cull_index as usize..(c.first_cull_index + c.cull_count) as usize]
            {
                self.mark_group(gi as usize, frustum, &mut w.vis);
            }
        }
        // The walk treats low walls (bulwarks, rails) as sealed. So every cell that shares a portal
        // with a visited one is tested against the camera frustum, to a fixpoint.
        let mut grew = true;
        while grew {
            grew = false;
            for (ci, c) in self.cells.iter().enumerate() {
                if w.vis.cells[ci] || w.sealed[ci] {
                    continue;
                }
                let touches_visited = (c.first_portal as usize
                    ..(c.first_portal + c.portal_count) as usize)
                    .any(|pi| w.vis.cells[self.portals[pi].cell as usize]);
                if !touches_visited
                    || !frustum.intersects_aabb(Vec3::from(c.mins), Vec3::from(c.maxs))
                {
                    continue;
                }
                if self.mark_tree(c.first_aabb, frustum, &mut w.vis) {
                    w.vis.cells[ci] = true;
                    w.vis.stats.cells_visited += 1;
                    grew = true;
                }
                for &gi in &self.cull_indices
                    [c.first_cull_index as usize..(c.first_cull_index + c.cull_count) as usize]
                {
                    self.mark_group(gi as usize, frustum, &mut w.vis);
                }
            }
        }
        self.mark_brush_models(frustum, &mut w.vis);
        w.vis.stats.soups = w.vis.soups.iter().filter(|&&s| s).count();
        w.vis
    }

    /// Retail's portal recursion (CoDMP 0x4e44d0), breadth first: at `WALK_VISITS_MAX` the long
    /// ways round are left out, not a cell beside the eye.
    fn walk(&self, cell: usize, w: &mut Walk) {
        let mut visits = vec![Visit {
            cell,
            from: None,
            frustum: std::rc::Rc::new(w.camera.clone()),
        }];
        let (mut poly, mut cut) = (Vec::new(), Vec::new());
        let mut at = 0;
        while at < visits.len() {
            let (cell, from) = (visits[at].cell, visits[at].from);
            let frustum = visits[at].frustum.clone();
            w.vis.cells[cell] = true;
            w.vis.stats.cells_visited += 1;
            self.mark_in_view(cell, &frustum, w);
            // A portal is hidden behind a volume when all its vertices are on the negative side of
            // every plane of it (CoDMP 0x4e2860). Built once against the fixed eye.
            let volumes = w.volumes[cell]
                .get_or_insert_with(|| std::rc::Rc::new(self.occluder_volumes(cell, w.eye)))
                .clone();
            w.vis.stats.occluders += volumes.len();
            let near = w.camera.planes.get(4).copied();
            let c = self.cells[cell];
            for pi in c.first_portal as usize..(c.first_portal + c.portal_count) as usize {
                if visits.len() >= WALK_VISITS_MAX {
                    break;
                }
                let p = self.portals[pi];
                let (n, dist) = self.planes[p.plane as usize];
                // the plane faces out of this cell; past it the portal shows nothing (0x4e4549)
                let side = n.dot(w.eye) - dist;
                if side > 0.0 {
                    continue;
                }
                let mut way = std::iter::successors(from, |&(_, v)| visits[v].from);
                if way.any(|(opened, _)| opened == pi) {
                    continue;
                }
                let verts = &self.portal_verts
                    [p.first_vert as usize..(p.first_vert + p.vert_count) as usize];
                if !volumes.is_empty() && self.portal_in_occluders(&p, &volumes) {
                    w.vis.stats.portals_occluded += 1;
                    w.sealed[p.cell as usize] = true;
                    continue;
                }
                poly.clear();
                poly.extend_from_slice(verts);
                // Only what lies past the entered portal shows through it: the way back lies on
                // its plane (0x4e2eff).
                if let Some((entered, _)) = from {
                    let (en, ed) = self.planes[self.portals[entered].plane as usize];
                    if verts.iter().all(|&v| en.dot(v) - ed <= ON_PLANE) {
                        continue;
                    }
                    clip_by(&mut poly, &mut cut, (en, -ed));
                }
                // A portal closer than the near plane still shows its cell, so that plane is left
                // out.
                for &plane in frustum.planes.iter().filter(|&&p| Some(p) != near) {
                    clip_by(&mut poly, &mut cut, plane);
                    if poly.len() < 3 {
                        break;
                    }
                }
                // an eye in the opening leaves a point or a polygon at no distance
                let stands_in = side >= -ON_PLANE && point_in_winding(w.eye, verts, n);
                if !stands_in && (poly.len() < 3 || angular_width(w.eye, &poly) < SLIVER_EPS) {
                    continue;
                }
                // within a unit of the plane the polygon degenerates: keep the parent (0x4e2f44)
                let next = if side >= -1.0 {
                    frustum.clone()
                } else {
                    let mut child = match w.view_proj {
                        Some(m) => Frustum::from_polygon_beveled(w.eye, &poly, m),
                        None => Frustum::from_polygon(w.eye, &poly),
                    };
                    // Every edge plane runs through the eye, so the cone reaches backwards and past
                    // the far plane: the camera's near and far planes cap it.
                    child
                        .planes
                        .extend_from_slice(w.camera.planes.get(4..6).unwrap_or_default());
                    std::rc::Rc::new(child)
                };
                visits.push(Visit {
                    cell: p.cell as usize,
                    from: Some((pi, at)),
                    frustum: next,
                });
            }
            at += 1;
        }
    }

    /// `R_VisitPortals` (cod4-world.md 9.9, cod2-client-perf.md 9): each portal opens once, nearest
    /// first, through the hull of all points that reached it. `near` moves to each opening, as in
    /// retail; without it no near plane cuts a portal. The walk ends past `limit` steps.
    fn walk_queued(
        &self,
        cell: usize,
        frustum: &Frustum,
        near: Option<(Vec3, f32)>,
        limit: usize,
        w: &mut Walk,
    ) {
        let n = self.portals.len();
        let mut q = PortalQueue {
            points: vec![Vec::new(); n],
            queued: vec![false; n],
            depth: vec![0; n],
            parent: vec![None; n],
            ancestor: vec![false; n],
            heap: std::collections::BinaryHeap::new(),
            direct: 0,
            limit,
        };
        self.visit_queued(cell, None, 0, frustum, near, w, &mut q, true);
        // retail stops at 256 queued portals (`Com_Error`); a hostile graph
        // that requeues forever stops at the work budget instead
        while let Some((_, pi)) = q.pop() {
            let points = std::mem::take(&mut q.points[pi]);
            let p = self.portals[pi];
            let (pn, _) = self.planes[p.plane as usize];
            let hull = convex_hull_on_plane(&points, pn);
            // `angular_width` measures every pair of its points
            let pairs = hull.len() * hull.len();
            w.vis.stats.work += points.len() + pairs.min(limit);
            if w.vis.stats.work > limit {
                return;
            }
            if hull.len() < 3 || angular_width(w.eye, &hull) < SLIVER_EPS {
                continue;
            }
            let mut child = match w.view_proj {
                Some(m) => Frustum::from_polygon_beveled(w.eye, &hull, m),
                None => Frustum::from_polygon(w.eye, &hull),
            };
            child
                .planes
                .extend_from_slice(w.camera.planes.get(4..6).unwrap_or_default());
            // what lies nearer than the opening is not seen through it, the
            // portals around the eye above all (`R_PortalClipPlanes`)
            let near = near.map(|(fwd, d)| {
                let nearest = hull.iter().map(|&p| fwd.dot(p)).fold(f32::MAX, f32::min);
                (fwd, d.min(-nearest))
            });
            // CoD4's `r_portalMinRecurseDepth`: shallow portals always
            // queue their cell's portals (iw3mp.exe 0x60a6ca..0x60a6e0)
            let depth = q.depth[pi];
            let clip_children = match w.view_proj {
                _ if depth < self.min_recurse_depth => true,
                Some((m, _)) if self.min_clip_area > 0.0 => {
                    clips_children(&hull, m, self.min_clip_area)
                }
                _ => true,
            };
            self.visit_queued(
                p.cell as usize,
                Some(pi),
                depth.saturating_add(1),
                &child,
                near,
                w,
                &mut q,
                clip_children,
            );
        }
    }

    /// `R_VisitPortalsForCell`: a portal the eye stands in (within 1/8 unit of its plane) is
    /// entered at once under the same frustum. `depth` counts the portals opened on the way, 0 at
    /// the eye's cell; a queued portal keeps the shallowest (iw3mp.exe 0x60a289, 0x60a2aa).
    fn visit_queued(
        &self,
        cell: usize,
        parent: Option<usize>,
        depth: u8,
        frustum: &Frustum,
        near: Option<(Vec3, f32)>,
        w: &mut Walk,
        q: &mut PortalQueue,
        clip_children: bool,
    ) {
        w.vis.cells[cell] = true;
        w.vis.stats.cells_visited += 1;
        let c = self.cells[cell];
        self.mark_cell(cell, frustum, &mut w.vis);
        q.set_ancestors(parent, true, &mut w.vis.stats.work);
        let volumes = w.volumes[cell]
            .get_or_insert_with(|| std::rc::Rc::new(self.occluder_volumes(cell, w.eye)))
            .clone();
        w.vis.stats.occluders += volumes.len();
        // `near` cuts portals; surfaces keep the camera's (cod4-world.md 9.9)
        let camera_near = w.camera.planes.get(4);
        let sides = frustum.planes.iter().filter(|&p| Some(p) != camera_near);
        let planes: Vec<(Vec3, f32)> = sides.chain(&near).copied().collect();
        // a portal too small on screen to queue its cell's portals: the
        // cells beyond under this frustum instead (`DpvsClipChildren` 0)
        if let (false, Some(pp)) = (clip_children, parent) {
            let (pn, pd) = self.planes[self.portals[pp].plane as usize];
            let mut list = Vec::new();
            let work = &mut w.vis.stats.work;
            self.further_cells(
                cell,
                (pn, -pd),
                &planes,
                &volumes,
                w.eye,
                q,
                &mut list,
                work,
            );
            for c in list {
                w.vis.cells[c] = true;
                w.vis.stats.cells_visited += 1;
                self.mark_cell(c, frustum, &mut w.vis);
            }
            q.set_ancestors(parent, false, &mut w.vis.stats.work);
            return;
        }
        let occluder_planes: usize = volumes.iter().map(Vec::len).sum();
        for pi in c.first_portal as usize..(c.first_portal + c.portal_count) as usize {
            if w.vis.stats.work > q.limit {
                return;
            }
            w.vis.stats.work += 1;
            if q.ancestor[pi] {
                continue;
            }
            let p = self.portals[pi];
            let (n, dist) = self.planes[p.plane as usize];
            let side = n.dot(w.eye) - dist;
            if side > 0.0 {
                continue;
            }
            let verts =
                &self.portal_verts[p.first_vert as usize..(p.first_vert + p.vert_count) as usize];
            w.vis.stats.work += verts.len() * (1 + occluder_planes);
            if !volumes.is_empty() && self.portal_in_occluders(&p, &volumes) {
                w.vis.stats.portals_occluded += 1;
                continue;
            }
            if near.is_some_and(|(n, d)| verts.iter().all(|&v| n.dot(v) + d <= 0.0)) {
                continue;
            }
            if side > -0.125 {
                // the eye stands in the portal: enter it unnarrowed when the
                // eye lies inside its winding
                if point_in_winding(w.eye, verts, n) && !w.on_stack[pi] {
                    if q.direct == DIRECT_DEPTH_MAX {
                        w.vis.stats.work = q.limit + 1;
                        return;
                    }
                    q.direct += 1;
                    w.on_stack[pi] = true;
                    self.visit_queued(
                        p.cell as usize,
                        Some(pi),
                        depth.saturating_add(1),
                        frustum,
                        near,
                        w,
                        q,
                        clip_children,
                    );
                    w.on_stack[pi] = false;
                    q.direct -= 1;
                }
                continue;
            }
            let mut poly = verts.to_vec();
            if let Some(pp) = parent {
                let (pn, pd) = self.planes[self.portals[pp].plane as usize];
                poly = clip_polygon(&poly, (pn, -pd));
            }
            let poly = clip_to_planes(poly, &planes, &mut w.vis.stats.work, q.limit);
            if poly.len() < 3 {
                continue;
            }
            q.points[pi].extend_from_slice(&poly);
            if q.queued[pi] {
                if q.parent[pi] != parent {
                    q.parent[pi] = None;
                }
                q.depth[pi] = q.depth[pi].min(depth);
            } else {
                q.parent[pi] = parent;
                q.depth[pi] = depth;
                // nearest first: the winding's furthest point along the view
                let fwd = w.camera.planes.get(4).map_or(Vec3::ZERO, |p| p.0);
                let far = verts
                    .iter()
                    .map(|&v| fwd.dot(v - w.eye))
                    .fold(f32::MIN, f32::max);
                q.push(far, pi);
            }
        }
        q.set_ancestors(parent, false, &mut w.vis.stats.work);
    }

    /// `R_GetFurtherCellList_r` (CoD2 Mac 0xef68a): the cells beyond `cell`'s portals that face
    /// away from the eye, off the walk's path and clear of `volumes`, each once, with area left
    /// after `enter` and `planes`. Retail's list holds 384.
    fn further_cells(
        &self,
        cell: usize,
        enter: (Vec3, f32),
        planes: &[(Vec3, f32)],
        volumes: &Volumes,
        eye: Vec3,
        q: &PortalQueue,
        list: &mut Vec<usize>,
        work: &mut usize,
    ) {
        let c = &self.cells[cell];
        let occluder_planes: usize = volumes.iter().map(Vec::len).sum();
        for pi in c.first_portal as usize..(c.first_portal + c.portal_count) as usize {
            if *work > q.limit {
                return;
            }
            *work += 1 + list.len() / 8;
            let p = self.portals[pi];
            let next = p.cell as usize;
            if list.contains(&next) || q.ancestor[pi] {
                continue;
            }
            let (n, dist) = self.planes[p.plane as usize];
            if n.dot(eye) - dist > 0.0 {
                continue;
            }
            *work += p.vert_count as usize * (1 + occluder_planes);
            if !volumes.is_empty() && self.portal_in_occluders(&p, volumes) {
                continue;
            }
            let verts =
                &self.portal_verts[p.first_vert as usize..(p.first_vert + p.vert_count) as usize];
            let poly = clip_polygon(verts, enter);
            let poly = clip_to_planes(poly, planes, work, q.limit);
            if poly.len() < 3 || list.len() >= 384 {
                continue;
            }
            list.push(next);
            self.further_cells(next, enter, planes, volumes, eye, q, list, work);
        }
    }

    /// [`Self::mark_cell`] of what the camera sees of the cell.
    fn mark_in_view(&self, cell: usize, frustum: &Frustum, w: &mut Walk) {
        let v = w.in_view[cell].get_or_insert_with(|| self.in_view(cell, w.camera));
        let planes = Planes4::of(frustum);
        let mut i = 0;
        while let Some(n) = v.nodes.get(i) {
            w.vis.stats.nodes_tested += 1;
            if !planes.hold(n.lo, n.hi) {
                i = n.end as usize;
                continue;
            }
            for &s in &v.soups[n.first as usize..(n.first + n.count) as usize] {
                let s = s as usize;
                if !w.vis.soups[s] {
                    let (lo, hi) = self.soup_bounds[s];
                    w.vis.soups[s] = planes.hold(lo, hi);
                }
            }
            i += 1;
        }
        self.mark_groups(cell, &planes, &mut w.vis);
    }

    fn in_view(&self, cell: usize, camera: &Frustum) -> InView {
        let planes = Planes4::of(camera);
        let mut v = InView {
            nodes: Vec::new(),
            soups: Vec::new(),
        };
        let mut i = self.cells[cell].first_aabb as usize;
        let end = self.tree_end.get(i).map_or(i, |&e| e as usize);
        // the nodes above `i`: their end in the whole tree, their place in `v`
        let mut open: Vec<(usize, usize)> = Vec::new();
        while i < end {
            while let Some(&(_, at)) = open.last().filter(|&&(e, _)| e <= i) {
                v.nodes[at].end = v.nodes.len() as u32;
                open.pop();
            }
            let (lo, hi) = self.node_bounds[i];
            if !planes.hold(lo, hi) {
                i = self.tree_end[i] as usize;
                continue;
            }
            let node = &self.aabb_nodes[i];
            let first = v.soups.len() as u32;
            v.soups.extend(
                (node.first_soup..node.first_soup + node.soup_count).filter(|&s| {
                    let (lo, hi) = self.soup_bounds[s as usize];
                    planes.hold(lo, hi)
                }),
            );
            open.push((self.tree_end[i] as usize, v.nodes.len()));
            v.nodes.push(GroupNode {
                lo,
                hi,
                end: 0,
                first,
                count: v.soups.len() as u32 - first,
            });
            i += 1;
        }
        for (_, at) in open {
            v.nodes[at].end = v.nodes.len() as u32;
        }
        v
    }

    /// The cell's AABB tree and cull groups under `frustum`
    /// (`R_AddVisibleSurfacesInCell`).
    fn mark_cell(&self, cell: usize, frustum: &Frustum, vis: &mut Visible) {
        let c = &self.cells[cell];
        let planes = Planes4::of(frustum);
        self.mark_tree_in(c.first_aabb, &planes, vis);
        self.mark_groups(cell, &planes, vis);
    }

    fn mark_groups(&self, cell: usize, planes: &Planes4, vis: &mut Visible) {
        // the groups' tree: a box out of view holds groups out of view, so
        // the marks are the flat list's
        let range = self.cell_groups[cell].clone();
        let mut i = range.start;
        let mut tests = 0;
        while i < range.end {
            let n = self.group_nodes[i as usize];
            tests += 1 + n.count as usize;
            if !planes.hold(n.lo, n.hi) {
                i = n.end;
                continue;
            }
            for &gi in &self.group_order[n.first as usize..(n.first + n.count) as usize] {
                if vis.group_done[gi as usize] {
                    continue;
                }
                let g = &self.cull_groups[gi as usize];
                if planes.hold(Vec3::from(g.mins), Vec3::from(g.maxs)) {
                    vis.soups[g.first_soup as usize..(g.first_soup + g.soup_count) as usize]
                        .fill(true);
                    vis.group_done[gi as usize] = true;
                }
            }
            i += 1;
        }
        vis.stats.work += tests * planes.0.len();
    }

    /// The cell's occluder volumes against `eye` (CoDMP 0x4e2860): each front-facing box plane, and
    /// a plane through the eye for every silhouette edge whose two planes straddle it.
    fn occluder_volumes(&self, cell: usize, eye: Vec3) -> Volumes {
        let c = &self.cells[cell];
        let list = &self.occluder_indices
            [c.first_occluder as usize..(c.first_occluder + c.occluder_count) as usize];
        list.iter()
            .filter_map(|&oi| {
                let occ = &self.occluders[oi as usize];
                let front: Vec<bool> = occ.planes.iter().map(|&(n, d)| n.dot(eye) > d).collect();
                if front.iter().all(|&f| !f) {
                    // every wall points away: the eye is past the occluder
                    return None;
                }
                let mut planes: Vec<(Vec3, f32)> = occ
                    .planes
                    .iter()
                    .zip(&front)
                    .filter_map(|(&(n, d), &f)| if f { Some((n, d)) } else { None })
                    .collect();
                for e in &occ.edges {
                    if front[e[0]] != front[e[1]] {
                        let a = occ.verts[e[2]] - eye;
                        let b = occ.verts[e[3]] - eye;
                        if let Some(mut n) = a.cross(b).try_normalize() {
                            // orient toward the occluder (its centroid is the
                            // negative side), so what lies beyond is under it
                            let centroid = occ.verts.iter().sum::<Vec3>() / occ.verts.len() as f32;
                            if n.dot(centroid - eye) > 0.0 {
                                n = -n;
                            }
                            // hidden side reads `n·v <= d`; the eye sits on the
                            // plane by construction, eps behind it hides just
                            planes.push((n, n.dot(eye) - OCC_D_EPS));
                        }
                    }
                }
                if planes.is_empty() {
                    None
                } else {
                    Some(planes)
                }
            })
            .collect()
    }

    /// Portal hidden when every vertex is on the negative side of every
    /// plane of one volume (CoDMP 0x4e2cc0).
    fn portal_in_occluders(&self, p: &mapworld::Portal, volumes: &[Vec<(Vec3, f32)>]) -> bool {
        let verts =
            &self.portal_verts[p.first_vert as usize..(p.first_vert + p.vert_count) as usize];
        volumes.iter().any(|volume| {
            volume
                .iter()
                .all(|&(n, d)| verts.iter().all(|&v| n.dot(v) <= d))
        })
    }

    /// In the fallback the frustum decides alone; otherwise the prop must
    /// also touch a visited cell, retail's per-cell static model list.
    pub fn prop_visible(&self, vis: &Visible, frustum: &Frustum, lo: Vec3, hi: Vec3) -> bool {
        if !frustum.intersects_aabb(lo, hi) {
            return false;
        }
        vis.stats.fallback
            || self
                .cells
                .iter()
                .zip(&vis.cells)
                .any(|(c, &v)| v && overlaps((Vec3::from(c.mins), Vec3::from(c.maxs)), lo, hi))
    }

    fn empty_visible(&self) -> Visible {
        Visible {
            soups: vec![false; self.soup_bounds.len()],
            cells: vec![false; self.cells.len()],
            stats: VisStats::default(),
            group_done: vec![false; self.cull_groups.len()],
        }
    }

    /// Preorder walk with `tree_end` skipping culled subtrees. Returns
    /// whether the root itself intersected the frustum.
    fn mark_tree(&self, root: u32, frustum: &Frustum, vis: &mut Visible) -> bool {
        self.mark_tree_in(root, &Planes4::of(frustum), vis)
    }

    fn mark_tree_in(&self, root: u32, planes: &Planes4, vis: &mut Visible) -> bool {
        let root = root as usize;
        if root >= self.aabb_nodes.len() {
            return false;
        }
        let end = self.tree_end[root] as usize;
        let mut i = root;
        let mut root_hit = false;
        let mut soups = 0;
        let nodes = vis.stats.nodes_tested;
        while i < end {
            vis.stats.nodes_tested += 1;
            let (lo, hi) = self.node_bounds[i];
            if !planes.hold(lo, hi) {
                i = self.tree_end[i] as usize;
                continue;
            }
            if i == root {
                root_hit = true;
            }
            let node = &self.aabb_nodes[i];
            soups += node.soup_count as usize;
            // a soup an earlier visit marked stays marked: no test
            for s in node.first_soup as usize..(node.first_soup + node.soup_count) as usize {
                if !vis.soups[s] {
                    let (lo, hi) = self.soup_bounds[s];
                    vis.soups[s] = planes.hold(lo, hi);
                }
            }
            i += 1;
        }
        vis.stats.work += (vis.stats.nodes_tested - nodes + soups) * planes.0.len();
        root_hit
    }

    /// Every brush model whose bounds the frustum meets. Its soups are in no cell's tree: retail
    /// draws it as its entity's ref entity, so the caller drops the soups of a model no snapshot
    /// entity carries (docs/research/cod11-movers.md, "The client").
    fn mark_brush_models(&self, frustum: &Frustum, vis: &mut Visible) {
        for ((lo, hi), soups) in &self.brush_models {
            if frustum.intersects_aabb(*lo, *hi) {
                vis.soups[soups.clone()].fill(true);
            }
        }
    }

    /// Group bounds only; retail marks every surface of a hit group.
    fn mark_group(&self, gi: usize, frustum: &Frustum, vis: &mut Visible) {
        if vis.group_done[gi] {
            return;
        }
        let g = &self.cull_groups[gi];
        if frustum.intersects_aabb(Vec3::from(g.mins), Vec3::from(g.maxs)) {
            vis.soups[g.first_soup as usize..(g.first_soup + g.soup_count) as usize].fill(true);
            vis.group_done[gi] = true;
        }
    }
}

/// Stock trees are a few levels deep; past this the file is hostile.
const MAX_TREE_DEPTH: usize = 128;

/// Bottom-up bounds and preorder ends; returns the index after the subtree. A hostile forest's
/// out-of-range or repeated child is skipped, and `depth` stops at `MAX_TREE_DEPTH`.
fn walk_bounds(
    i: usize,
    depth: usize,
    nodes: &[mapworld::AabbNode],
    soup_bounds: &[(Vec3, Vec3)],
    node_bounds: &mut [(Vec3, Vec3)],
    tree_end: &mut [u32],
) -> usize {
    if depth > MAX_TREE_DEPTH {
        return i;
    }
    let node = nodes[i];
    let mut b = (node.first_soup as usize..(node.first_soup + node.soup_count) as usize)
        .fold(EMPTY, |b, s| union(b, soup_bounds[s]));
    let mut j = i + 1;
    for _ in 0..node.child_count {
        if j >= nodes.len() || tree_end[j] != 0 {
            break;
        }
        let child = j;
        j = walk_bounds(child, depth + 1, nodes, soup_bounds, node_bounds, tree_end);
        b = union(b, node_bounds[child]);
    }
    node_bounds[i] = b;
    tree_end[i] = j as u32;
    j
}

/// Two box cells, A at x < 0 and B at x > 0, joined by a square portal in
/// the x = 0 plane; one soup in each cell and one cull-group soup in A.
/// Always compiled: the client's gather tests use it.
#[doc(hidden)]
pub fn two_cell_world() -> MapWorld {
    use crate::mapworld::{
        AabbNode, Cell, CullGroup, DrawVert, Leaf, Material, Node, Plane, Portal, TriangleSoup,
    };
    let vert = |x: f32, y: f32, z: f32| DrawVert {
        pos: [x, y, z],
        uv: [0.0; 2],
        lm_uv: [0.0; 2],
        normal: [0.0, 0.0, 1.0],
        color: [255; 4],
    };
    // three triangles: A's, B's, and A's cull group up on the +Y wall. `soups`
    // reorders them, so soup 0 is the cull group, soup 1 is A, soup 2 is B
    let tri = |x: f32, y: f32| {
        [
            vert(x, y, -10.0),
            vert(x + 10.0, y, -10.0),
            vert(x, y, 10.0),
        ]
    };
    let verts: Vec<DrawVert> = [tri(-50.0, 0.0), tri(50.0, 0.0), tri(-50.0, 80.0)].concat();
    let soup = |i: u32| TriangleSoup {
        material: 0,
        lightmap: mapworld::NO_LIGHTMAP,
        first_vertex: i * 3,
        vertex_count: 3,
        index_count: 3,
        first_index: 0,
    };
    MapWorld {
        materials: vec![Material {
            name: "textures/test/wall".into(),
            surface_flags: 0,
            content_flags: 1,
        }],
        soups: vec![soup(2), soup(0), soup(1)],
        verts,
        indices: vec![0, 1, 2],
        planes: vec![
            Plane {
                normal: [1.0, 0.0, 0.0],
                dist: 0.0,
            },
            Plane {
                normal: [-1.0, 0.0, 0.0],
                dist: 0.0,
            },
        ],
        cull_groups: vec![CullGroup {
            mins: [-50.0, 80.0, -10.0],
            maxs: [-40.0, 80.0, 10.0],
            first_soup: 0,
            soup_count: 1,
        }],
        cull_indices: vec![0],
        portal_verts: vec![
            [0.0, -50.0, -50.0],
            [0.0, 50.0, -50.0],
            [0.0, 50.0, 50.0],
            [0.0, -50.0, 50.0],
            [0.0, -50.0, -50.0],
            [0.0, -50.0, 50.0],
            [0.0, 50.0, 50.0],
            [0.0, 50.0, -50.0],
        ],
        aabb_nodes: vec![
            AabbNode {
                first_soup: 1,
                soup_count: 1,
                child_count: 0,
            },
            AabbNode {
                first_soup: 2,
                soup_count: 1,
                child_count: 0,
            },
        ],
        cells: vec![
            Cell {
                mins: [-100.0, -100.0, -100.0],
                maxs: [0.0, 100.0, 100.0],
                first_aabb: 0,
                first_portal: 0,
                portal_count: 1,
                first_cull_index: 0,
                cull_count: 1,
                first_occluder: 0,
                occluder_count: 0,
            },
            Cell {
                mins: [0.0, -100.0, -100.0],
                maxs: [100.0, 100.0, 100.0],
                first_aabb: 1,
                first_portal: 1,
                portal_count: 1,
                first_cull_index: 1,
                cull_count: 0,
                first_occluder: 0,
                occluder_count: 0,
            },
        ],
        // a portal's plane faces out of its cell: A's points +X, B's points -X
        portals: vec![
            Portal {
                plane: 0,
                cell: 1,
                first_vert: 0,
                vert_count: 4,
            },
            Portal {
                plane: 1,
                cell: 0,
                first_vert: 4,
                vert_count: 4,
            },
        ],
        // front of plane 0 (x > 0) is B = leaf 1, back is A = leaf 0
        nodes: vec![Node {
            plane: 0,
            children: [-2, -1],
            mins: [-100; 3],
            maxs: [100; 3],
        }],
        leafs: vec![
            Leaf {
                cluster: 0,
                area: 0,
                cell: 0,
            },
            Leaf {
                cluster: 1,
                area: 0,
                cell: 1,
            },
        ],
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[allow(unused_imports)]
    use crate::mapworld::{
        AabbNode, Cell, DrawVert, Leaf, Material, Node, Plane, Portal, TriangleSoup,
    };

    /// Nearest corner along each normal: true only when the whole box is inside.
    fn fully_inside(f: &Frustum, lo: Vec3, hi: Vec3) -> bool {
        f.planes.iter().all(|(n, d)| {
            let p = Vec3::select(n.cmpge(Vec3::ZERO), lo, hi);
            n.dot(p) + d >= 0.0
        })
    }

    #[test]
    fn slivers_are_narrower_than_doorways() {
        let eye = Vec3::new(-1000.0, 0.0, 0.0);
        let door = [
            Vec3::new(0.0, -30.0, -60.0),
            Vec3::new(0.0, 30.0, -60.0),
            Vec3::new(0.0, 30.0, 60.0),
            Vec3::new(0.0, -30.0, 60.0),
        ];
        assert!(angular_width(eye, &door) > 0.05);
        let sliver = [
            Vec3::new(0.0, -30.0, 0.0),
            Vec3::new(0.0, 30.0, 0.0),
            Vec3::new(0.0, 30.0, 0.01),
            Vec3::new(0.0, -30.0, 0.01),
        ];
        assert!(angular_width(eye, &sliver) < SLIVER_EPS);
    }

    #[test]
    fn a_cell_below_the_eye_is_seen_from_above() {
        let mut b = two_cell_world();
        b.cells[0].maxs[2] = 300.0;
        let vis = WorldVis::build(&b);
        let eye = Vec3::new(-50.0, 0.0, 150.0);
        assert_eq!(vis.cell_for_point(eye), Some(0));
        // the ray to B's soup crosses x = 0 at z ~ 79, above the portal's top edge
        let v = vis.visible(eye, &frustum_at(eye, Vec3::new(0.6, 0.0, -0.8)), None);
        assert!(!v.stats.fallback);
        assert!(v.soups[2], "B's soup is seen over the portal's top edge");
        // at eye height inside the cells the portal alone decides
        let eye = Vec3::new(-50.0, 0.0, 0.0);
        let v = vis.visible(eye, &frustum_at(eye, Vec3::new(0.6, 0.0, -0.8)), None);
        assert!(!v.soups[2], "below B's top the ray misses the portal");
        // a CoD4 world walks its portals alone, over the top or not
        b.portals_only = true;
        let vis = WorldVis::build(&b);
        let eye = Vec3::new(-50.0, 0.0, 150.0);
        let v = vis.visible(eye, &frustum_at(eye, Vec3::new(0.6, 0.0, -0.8)), None);
        assert!(!v.soups[2], "portals only: B stays hidden");
    }

    #[test]
    fn high_flight_over_mp_brecourt_does_not_pop() {
        let Some(fs) = crate::testing::game_fs() else {
            return;
        };
        let data = crate::testing::stock_file(&fs, "maps/mp/mp_brecourt.bsp");
        let b = crate::bsp::parse(&data).unwrap();
        let vis = WorldVis::build(&b);
        let (lo, hi) = crate::mesh::map_bounds(&b);
        let (lo, hi) = (Vec3::from(lo), Vec3::from(hi));
        let z = hi.z - 300.0;
        let y = (lo.y + hi.y) * 0.5;
        let dir = Vec3::new(
            std::f32::consts::FRAC_1_SQRT_2,
            0.0,
            -std::f32::consts::FRAC_1_SQRT_2,
        );
        let mut prev: Option<(Visible, Frustum)> = None;
        let mut x = lo.x;
        while x <= hi.x {
            let eye = Vec3::new(x, y, z);
            let f = frustum_at(eye, dir);
            let v = vis.visible(eye, &f, None);
            // a sample inside solid falls back to the frustum, which cannot pop
            if v.stats.fallback {
                prev = None;
                x += 48.0;
                continue;
            }
            if let Some((pv, pf)) = &prev {
                for (s, (a, b_)) in pv.soups.iter().zip(&v.soups).enumerate() {
                    if a == b_ {
                        continue;
                    }
                    let (slo, shi) = vis.soup_bounds[s];
                    assert!(
                        !(fully_inside(&f, slo, shi) && fully_inside(pf, slo, shi)),
                        "soup {s} popped at x = {x}: {a} -> {b_}"
                    );
                }
            }
            prev = Some((v, f));
            x += 48.0;
        }
    }

    /// 90 degree vertical FOV, square aspect, looking along `dir` from `eye`.
    pub(crate) fn frustum_at(eye: Vec3, dir: Vec3) -> Frustum {
        let view = glam::camera::rh::view::look_to_mat4(eye, dir, Vec3::Z);
        let proj =
            glam::camera::rh::proj::directx::perspective(90f32.to_radians(), 1.0, 4.0, 10000.0);
        Frustum::from_view_proj(proj * view)
    }

    #[test]
    fn far_plane_follows_r_zfar_then_linear_fog() {
        assert_eq!(far_plane(0.0, None), None, "no far plane");
        assert_eq!(far_plane(0.0, Some(3000.0)), Some(3000.0));
        assert_eq!(far_plane(500.0, Some(3000.0)), Some(500.0), "r_zfar wins");
        assert_eq!(far_plane(-5.0, Some(3000.0)), None, "a negative r_zfar");
        let f = frustum_at(Vec3::ZERO, Vec3::X).with_far(Vec3::ZERO, Vec3::X, 500.0);
        let at = |x: f32| (Vec3::new(x, -10.0, -10.0), Vec3::new(x + 50.0, 10.0, 10.0));
        let (lo, hi) = at(480.0);
        assert!(f.intersects_aabb(lo, hi), "its nearest corner is inside");
        let (lo, hi) = at(500.01);
        assert!(!f.intersects_aabb(lo, hi), "wholly past the plane");
    }

    #[test]
    fn frustum_classifies_points() {
        let f = frustum_at(Vec3::ZERO, Vec3::X);
        assert!(f.contains_point(Vec3::new(100.0, 0.0, 0.0)));
        assert!(
            f.contains_point(Vec3::new(100.0, 90.0, 0.0)),
            "inside the 45 degree half angle"
        );
        assert!(
            !f.contains_point(Vec3::new(100.0, 110.0, 0.0)),
            "outside it"
        );
        assert!(!f.contains_point(Vec3::new(-100.0, 0.0, 0.0)), "behind");
        assert!(
            !f.contains_point(Vec3::new(1.0, 0.0, 0.0)),
            "before the near plane"
        );
        assert!(
            f.intersects_aabb(Vec3::new(50.0, 200.0, -1.0), Vec3::new(400.0, 300.0, 1.0)),
            "box crossing the edge"
        );
        assert!(
            !f.intersects_aabb(Vec3::new(50.0, 200.0, -1.0), Vec3::new(60.0, 300.0, 1.0)),
            "box fully outside"
        );
    }

    #[test]
    fn four_lane_box_test_answers_as_the_plane_by_plane_one() {
        let mut seed = 0x2545_f491_u32;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            // a few values exactly 0 or -0, the rest spread over -8..8
            match seed % 16 {
                0 => 0.0,
                1 => -0.0,
                k => (seed >> 8) as f32 / (1u32 << 24) as f32 * 16.0 - 8.0 + (k % 2) as f32,
            }
        };
        for _ in 0..2000 {
            let f = Frustum {
                planes: (0..(next().abs() as usize % 10))
                    .map(|_| (Vec3::new(next(), next(), next()), next()))
                    .collect(),
            };
            let four = Planes4::of(&f);
            for _ in 0..20 {
                let (a, b) = (
                    Vec3::new(next(), next(), next()),
                    Vec3::new(next(), next(), next()),
                );
                for (lo, hi) in [(a.min(b), a.max(b)), (a, a), EMPTY] {
                    assert_eq!(
                        four.hold(lo, hi),
                        f.intersects_aabb(lo, hi),
                        "{f:?} {lo} {hi}"
                    );
                }
            }
        }
    }

    #[test]
    fn bevel_planes_add_the_screen_box_without_ejecting_the_portal() {
        // The projection is partly clamped away, yet the edge planes still carry the quad and the
        // four extra ones must not reject it.
        let eye = Vec3::new(-200.0, 0.0, 0.0);
        let poly = [
            Vec3::new(50.0, -20.0, 140.0),
            Vec3::new(50.0, 20.0, 140.0),
            Vec3::new(50.0, 20.0, 160.0),
            Vec3::new(50.0, -20.0, 160.0),
        ];
        let view = glam::camera::rh::view::look_to_mat4(eye, Vec3::X, Vec3::Z);
        let proj =
            glam::camera::rh::proj::directx::perspective(90f32.to_radians(), 1.0, 4.0, 10000.0);
        let view_proj = proj * view;
        let beveled = Frustum::from_polygon_beveled(eye, &poly, (view_proj, view_proj.inverse()));
        let plain = Frustum::from_polygon(eye, &poly).planes.len();
        assert!(beveled.planes.len() > plain && beveled.planes.len() <= plain + 4);
        // verts sit on their own edge planes; float noise demands an epsilon
        let inside = |p: Vec3| beveled.planes.iter().all(|(n, d)| n.dot(p) + d > -1e-2);
        for v in &poly {
            assert!(inside(*v), "the portal itself stays in");
        }
        let midpoint = eye.lerp(poly[0], 0.5) + Vec3::Y;
        assert!(inside(midpoint), "the cone interior too");
    }

    /// Corner rays may collapse.
    #[test]
    fn bevel_planes_survive_a_fully_offscreen_portal() {
        let eye = Vec3::ZERO;
        let poly = [
            Vec3::new(50.0, -5.0, 100.0),
            Vec3::new(50.0, 5.0, 100.0),
            Vec3::new(50.0, 5.0, 110.0),
            Vec3::new(50.0, -5.0, 110.0),
        ];
        let view = glam::camera::rh::view::look_to_mat4(eye, Vec3::X, Vec3::Z);
        let proj =
            glam::camera::rh::proj::directx::perspective(90f32.to_radians(), 1.0, 4.0, 10000.0);
        let beveled =
            Frustum::from_polygon_beveled(eye, &poly, (proj * view, (proj * view).inverse()));
        for v in &poly {
            assert!(
                beveled.planes.iter().all(|(n, d)| n.dot(*v) + d > -1e-2),
                "verts survive their own edge planes plus the bevels"
            );
        }
    }

    /// Retail 0x4e2860/0x4e2cc0.
    #[test]
    fn an_occluder_hides_the_portal_behind_it() {
        let mut b = occluder_world();
        b.cells[1].occluder_count = 0;
        let bare = WorldVis::build(&b);
        let eye = Vec3::new(-250.0, 0.0, 0.0);
        let f = frustum_at(eye, Vec3::X);
        let v = bare.visible(eye, &f, None);
        assert!(!v.stats.fallback);
        assert!(v.soups[2], "C's soup seen without the occluder");
        assert_eq!(v.stats.portals_occluded, 0);

        b.cells[1].occluder_count = 1;
        let vis = WorldVis::build(&b);
        let v = vis.visible(eye, &f, None);
        assert!(!v.stats.fallback);
        assert_eq!(v.stats.occluders, 1, "B built its volume");
        assert_eq!(v.stats.portals_occluded, 1, "the C-portal was hidden");
        assert!(!v.soups[2], "C is unreachable behind the slab");
        assert!(v.soups[1], "B itself is still drawn");
    }

    /// Every store keeps its corners in a run of lump 11 and hides behind
    /// real slab geometry with portal walks intact.
    fn occluder_world() -> MapWorld {
        let vert = |x: f32, y: f32, z: f32| DrawVert {
            pos: [x, y, z],
            uv: [0.0; 2],
            lm_uv: [0.0; 2],
            normal: [0.0, 0.0, 1.0],
            color: [255; 4],
        };
        // one soup per cell at -150 / 0 / +150
        let tri = |x: f32| {
            [
                vert(x, 0.0, -10.0),
                vert(x + 10.0, 0.0, -10.0),
                vert(x, 0.0, 10.0),
            ]
        };
        let verts: Vec<DrawVert> = [tri(-150.0), tri(0.0), tri(150.0)].concat();
        let soup = |i: u32| TriangleSoup {
            material: 0,
            lightmap: mapworld::NO_LIGHTMAP,
            first_vertex: i * 3,
            vertex_count: 3,
            index_count: 3,
            first_index: 0,
        };
        let p = |normal: [f32; 3], dist: f32| Plane { normal, dist };
        let plane = |normal: [f32; 3], dist: f32| p(normal, dist);
        let plane_idx = |normal: [f32; 3], dist: f32, planes: &mut Vec<Plane>| {
            planes.push(plane(normal, dist));
            planes.len() as u32 - 1
        };
        let mut planes: Vec<Plane> = vec![plane([1.0, 0.0, 0.0], 0.0)]; // placeholder
        planes.clear();
        // portal planes: A/B walls at x=-100, B/C walls at x=+100
        let ab_front = plane_idx([1.0, 0.0, 0.0], -100.0, &mut planes);
        let ab_back = plane_idx([-1.0, 0.0, 0.0], 100.0, &mut planes);
        let bc_front = plane_idx([1.0, 0.0, 0.0], 100.0, &mut planes);
        let bc_back = plane_idx([-1.0, 0.0, 0.0], -100.0, &mut planes);
        // occluder slab x [0,10], y/z [-60,60]: six outward walls
        let s_xp = plane_idx([1.0, 0.0, 0.0], 10.0, &mut planes);
        let s_xn = plane_idx([-1.0, 0.0, 0.0], 0.0, &mut planes);
        let s_yp = plane_idx([0.0, 1.0, 0.0], 60.0, &mut planes);
        let s_yn = plane_idx([0.0, -1.0, 0.0], 60.0, &mut planes);
        let s_zp = plane_idx([0.0, 0.0, 1.0], 60.0, &mut planes);
        let s_zn = plane_idx([0.0, 0.0, -1.0], 60.0, &mut planes);

        // pool: 8 slab corners first, then two portal quads
        let corner = |x: u8, y: u8, z: u8| {
            [
                if x == 1 { 10.0 } else { 0.0 },
                if y == 1 { 60.0 } else { -60.0 },
                if z == 1 { 60.0 } else { -60.0 },
            ]
        };
        let mut portal_verts: Vec<[f32; 3]> = (0u8..8)
            .map(|c| corner(c >> 2 & 1, c >> 1 & 1, c & 1))
            .collect();
        let quad = |x: f32, base: usize, out: &mut Vec<[f32; 3]>| {
            out.extend_from_slice(&[
                [x, -50.0, -50.0],
                [x, 50.0, -50.0],
                [x, 50.0, 50.0],
                [x, -50.0, 50.0],
            ]);
            base as u32
        };
        let _ = quad(-100.0, 8, &mut portal_verts); // slots 8..12
        let bc_base = quad(100.0, 12, &mut portal_verts); // slots 12..16

        // Cube corners x*4+y*2+z: 0=(0,-60,-60) .. 7=(10,60,60); plane ids 0..6 =
        // [+x,-x,+y,-y,+z,-z]. Each edge carries the two walls it borders and its endpoint slots.
        let edges: Vec<[u8; 4]> = vec![
            // along x, faces +-y / +-z
            [3, 5, 0, 4],
            [3, 4, 1, 5],
            [2, 5, 2, 6],
            [2, 4, 3, 7],
            // along y, faces +-x / +-z
            [1, 5, 0, 2],
            [1, 4, 1, 3],
            [0, 5, 4, 6],
            [0, 4, 5, 7],
            // along z, faces +-x / +-y
            [1, 3, 0, 1],
            [1, 2, 2, 3],
            [0, 3, 4, 5],
            [0, 2, 6, 7],
        ];
        MapWorld {
            materials: vec![Material {
                name: "textures/test/wall".into(),
                surface_flags: 0,
                content_flags: 1,
            }],
            soups: vec![soup(0), soup(1), soup(2)],
            verts,
            indices: vec![0, 1, 2],
            planes,
            portal_verts,
            occluders: vec![mapworld::Occluder {
                first_plane: 0,
                num_planes: 6,
                num_edges: edges.len() as u16,
                first_edge: 0,
                first_vert: 0,
                vert_count: 8,
            }],
            occluder_plane_indices: vec![s_xp, s_xn, s_yp, s_yn, s_zp, s_zn],
            occluder_edges: edges,
            occluder_indices: vec![0],
            aabb_nodes: vec![
                AabbNode {
                    first_soup: 0,
                    soup_count: 1,
                    child_count: 0,
                },
                AabbNode {
                    first_soup: 1,
                    soup_count: 1,
                    child_count: 0,
                },
                AabbNode {
                    first_soup: 2,
                    soup_count: 1,
                    child_count: 0,
                },
            ],
            cells: vec![
                Cell {
                    mins: [-300.0, -300.0, -300.0],
                    maxs: [-100.0, 300.0, 300.0],
                    first_aabb: 0,
                    first_portal: 0,
                    portal_count: 1,
                    first_cull_index: 0,
                    cull_count: 0,
                    first_occluder: 0,
                    occluder_count: 0,
                },
                Cell {
                    mins: [-100.0, -300.0, -300.0],
                    maxs: [100.0, 300.0, 300.0],
                    first_aabb: 1,
                    first_portal: 1,
                    portal_count: 2,
                    first_cull_index: 0,
                    cull_count: 0,
                    first_occluder: 0,
                    occluder_count: 1,
                },
                Cell {
                    mins: [100.0, -300.0, -300.0],
                    maxs: [300.0, 300.0, 300.0],
                    first_aabb: 2,
                    first_portal: 3,
                    portal_count: 1,
                    first_cull_index: 0,
                    cull_count: 0,
                    first_occluder: 0,
                    occluder_count: 0,
                },
            ],
            portals: vec![
                Portal {
                    plane: ab_front,
                    cell: 1,
                    first_vert: 8,
                    vert_count: 4,
                },
                Portal {
                    plane: ab_back,
                    cell: 0,
                    first_vert: 8,
                    vert_count: 4,
                },
                Portal {
                    plane: bc_front,
                    cell: 2,
                    first_vert: bc_base,
                    vert_count: 4,
                },
                Portal {
                    plane: bc_back,
                    cell: 1,
                    first_vert: bc_base,
                    vert_count: 4,
                },
            ],
            // BSP route: front of the A/B wall is B or C, back of it A; the B/C wall
            // then splits B (back) from C (front)
            nodes: vec![
                Node {
                    plane: ab_front,
                    children: [1, -1],
                    mins: [-300; 3],
                    maxs: [300; 3],
                },
                Node {
                    plane: bc_front,
                    children: [-3, -2],
                    mins: [-100; 3],
                    maxs: [300; 3],
                },
            ],
            leafs: vec![
                Leaf {
                    cluster: 0,
                    area: 0,
                    cell: 0,
                },
                Leaf {
                    cluster: 1,
                    area: 0,
                    cell: 1,
                },
                Leaf {
                    cluster: 2,
                    area: 0,
                    cell: 2,
                },
            ],
            ..Default::default()
        }
    }

    #[test]
    fn queued_walk_opens_each_portal_once() {
        let mut b = two_cell_world();
        b.portals_only = true;
        let vis = WorldVis::build(&b);
        let eye = Vec3::new(-50.0, 0.0, 0.0);
        let v = vis.visible(eye, &frustum_at(eye, Vec3::X), None);
        assert!(v.soups[2], "B's soup through the portal");
        assert_eq!(v.stats.cells_visited, 2);
        let v = vis.visible(eye, &frustum_at(eye, -Vec3::X), None);
        assert!(!v.soups[2], "B behind the eye");

        // the eye stands in two portals to B; two more, one behind the
        // other, lead from B back to A
        let plane = |dist: f32| Plane {
            normal: [1.0, 0.0, 0.0],
            dist,
        };
        let mut b = many_portals(2, plane(0.0), square());
        for (i, x) in [50.0, 60.0].into_iter().enumerate() {
            b.portals[2 + i].plane = b.planes.len() as _;
            b.portals[2 + i].first_vert = b.portal_verts.len() as _;
            b.planes.push(plane(x));
            b.portal_verts
                .extend(square().into_iter().map(|[_, y, z]| [x, y, z]));
        }
        let v = WorldVis::build(&b).visible(Vec3::ZERO, &frustum_at(Vec3::ZERO, Vec3::X), None);
        assert!(v.soups[2] && !v.stats.cut, "{:?}", v.stats);
        assert_eq!(v.stats.cells_visited, 5, "back into the eye's own portals");

        let sq = |x0: f32, y0: f32| {
            [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)]
                .map(|(x, y)| Vec3::new(x0 + x, y0 + y, 5.0))
        };
        let mut pts = sq(0.0, 0.0).to_vec();
        pts.extend(sq(5.0, 5.0));
        let hull = convex_hull_on_plane(&pts, Vec3::Z);
        assert_eq!(hull.len(), 6, "{hull:?}");
        let area: f32 = (1..hull.len() - 1)
            .map(|i| (hull[i] - hull[0]).cross(hull[i + 1] - hull[0]).z * 0.5)
            .sum();
        assert!((area.abs() - 200.0).abs() < 1e-3, "{area}");
    }

    /// A world of cells A and B with `n` portals each way, every one on
    /// `plane` with the winding `verts`.
    fn many_portals(n: usize, plane: Plane, verts: Vec<[f32; 3]>) -> MapWorld {
        let mut b = two_cell_world();
        b.portals_only = true;
        b.planes.push(plane);
        let portal = |cell: u32| Portal {
            plane: b.planes.len() as u32 - 1,
            cell,
            first_vert: 0,
            vert_count: verts.len() as u32,
        };
        b.portals = [vec![portal(1); n], vec![portal(0); n]].concat();
        b.portal_verts = verts;
        for (i, c) in b.cells.iter_mut().enumerate() {
            c.first_portal = (i * n) as _;
            c.portal_count = n as _;
        }
        b
    }

    /// A square on x = 0 around the origin.
    fn square() -> Vec<[f32; 3]> {
        [(-50.0, -50.0), (50.0, -50.0), (50.0, 50.0), (-50.0, 50.0)]
            .map(|(y, z)| [0.0, y, z])
            .to_vec()
    }

    /// The walk ends at its budget and draws what the frustum holds.
    fn assert_cut(name: &str, b: &MapWorld, eye: Vec3) {
        let vis = WorldVis::build(b);
        let f = frustum_at(eye, Vec3::X);
        let v = vis.visible(eye, &f, None);
        assert!(v.stats.cut && v.stats.fallback, "{name}: {:?}", v.stats);
        assert!(
            v.stats.work < 2 * PORTAL_WORK_MAX,
            "{name}: {} steps",
            v.stats.work
        );
        assert_eq!(v.soups, vis.visible_fallback(&f).soups, "{name}");
        assert!(v.soups[2], "{name}: B's soup");
    }

    /// 12 each way are 12 factorial squared paths.
    #[test]
    fn portals_around_the_eye_stop_at_the_work_budget() {
        let eye = Vec3::new(-50.0, 0.0, 0.0);
        let tiny = |x: f32| Plane {
            normal: [x, 0.0, 0.0],
            dist: 0.0,
        };
        assert_cut("tiny normals", &many_portals(12, tiny(1e-6), square()), eye);
        // a normal of nothing puts the eye inside no winding
        let b = many_portals(12, tiny(0.0), square());
        let v = WorldVis::build(&b).visible(eye, &frustum_at(eye, Vec3::X), None);
        assert!(!v.stats.cut && v.stats.cells_visited == 1, "{:?}", v.stats);
    }

    /// One portal's winding has so many points that a single look at it passes the budget.
    #[test]
    fn queued_portals_stop_at_the_work_budget() {
        let eye = Vec3::new(-50.0, 0.0, 0.0);
        let facing = || Plane {
            normal: [1.0, 0.0, 0.0],
            dist: 0.0,
        };
        assert_cut("2048 portals", &many_portals(2048, facing(), square()), eye);
        let round = (0..20_000)
            .map(|i| {
                let (s, c) = (i as f32 / 20_000.0 * std::f32::consts::TAU).sin_cos();
                [0.0, 20.0 * c, 20.0 * s]
            })
            .collect();
        assert_cut("20,000 points", &many_portals(1, facing(), round), eye);
    }

    /// On the 1 MB stack Windows gives the main thread.
    #[test]
    fn a_chain_of_portals_around_the_eye_keeps_the_stack() {
        let n = 20_000;
        let plane = Plane {
            normal: [1e-6, 0.0, 0.0],
            dist: 0.0,
        };
        let mut b = many_portals(1, plane, square());
        let (portal, cell) = (b.portals[0], b.cells[1]);
        b.portals = (1..=n).map(|cell| Portal { cell, ..portal }).collect();
        b.cells.resize(n as usize + 1, cell);
        for (i, c) in b.cells.iter_mut().enumerate() {
            c.first_portal = i as _;
            c.portal_count = u32::from(i < n as usize) as _;
        }
        std::thread::Builder::new()
            .stack_size(1 << 20)
            .spawn(move || assert_cut("chain", &b, Vec3::new(-50.0, 0.0, 0.0)))
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn builds_node_bounds_from_soups() {
        let vis = WorldVis::build(&two_cell_world());
        assert_eq!(vis.soup_count(), 3);
        assert_eq!(vis.cell_count(), 2);
        let (lo, hi) = vis.node_bounds[0];
        assert_eq!(
            (lo, hi),
            (Vec3::new(-50.0, 0.0, -10.0), Vec3::new(-40.0, 0.0, 10.0))
        );
        let (lo, hi) = vis.node_bounds[1];
        assert_eq!(
            (lo, hi),
            (Vec3::new(50.0, 0.0, -10.0), Vec3::new(60.0, 0.0, 10.0))
        );
        assert_eq!(vis.tree_end, vec![1, 2]);
    }

    #[test]
    fn nested_tree_unions_bounds_and_skips_a_culled_grandchild() {
        use crate::mapworld::AabbNode;
        let mut bsp = two_cell_world();
        // In preorder: a root over child A, whose single child carries A's soup, and leaf child B.
        // Only the grandchild shows that a sibling is skipped untested.
        bsp.aabb_nodes = vec![
            AabbNode {
                first_soup: 0,
                soup_count: 0,
                child_count: 2,
            }, // 0: root
            AabbNode {
                first_soup: 0,
                soup_count: 0,
                child_count: 1,
            }, // 1: A
            AabbNode {
                first_soup: 1,
                soup_count: 1,
                child_count: 0,
            }, // 2: A's grandchild
            AabbNode {
                first_soup: 2,
                soup_count: 1,
                child_count: 0,
            }, // 3: B
        ];
        bsp.cells[0].first_aabb = 0;
        bsp.cells[1].first_aabb = 0;
        let vis = WorldVis::build(&bsp);
        assert_eq!(vis.tree_end, vec![4, 3, 3, 4]);
        assert_eq!(
            vis.node_bounds[0],
            union(vis.node_bounds[1], vis.node_bounds[3]),
            "root's bounds are the union of A's and B's"
        );
        let (a_lo, a_hi) = vis.node_bounds[1];
        let (g_lo, g_hi) = vis.node_bounds[2];
        assert!(
            a_lo.cmple(g_lo).all() && a_hi.cmpge(g_hi).all(),
            "A's bounds include its grandchild's"
        );

        // eye between A and B, facing B: A (x -50..-40) is behind the
        // camera and fails outright, B (x 50..60) is ahead and passes.
        let eye = Vec3::new(40.0, 0.0, 0.0);
        let f = frustum_at(eye, Vec3::X);
        let mut v = vis.empty_visible();
        assert!(vis.mark_tree(0, &f, &mut v), "root is hit through B");
        assert!(!v.soups[1], "A's soup, behind the eye, is not visible");
        assert!(v.soups[2], "B's soup is visible");
        // root(1) + A(2, fails) + B(3) = 3: A's failure jumps straight to
        // its tree_end (3), so its grandchild at index 2 is never tested.
        assert_eq!(v.stats.nodes_tested, 3);
        let walked = vis.visible(eye, &f, None);
        assert_eq!(walked.soups, v.soups, "the walk's cut of the tree");
    }

    /// mp_powcamp's bombzone sheds keep their front wall, roof and crates in `script_brushmodel`
    /// `*2` and `*8`, whose soups no cell lists.
    #[test]
    fn mp_powcamp_shed_brush_model_is_visible_from_the_yard() {
        let Some(fs) = crate::testing::game_fs() else {
            return;
        };
        let data = crate::testing::stock_file(&fs, "maps/MP/mp_powcamp.bsp");
        let bsp = crate::bsp::parse(&data).unwrap();
        let vis = WorldVis::build(&bsp);
        let m = &bsp.models[2];
        let shed = m.first_soup as usize..(m.first_soup + m.num_soups) as usize;
        assert!(!shed.is_empty(), "*2 carries the shed's surfaces");
        let eye = Vec3::new(416.0, 1000.0, 60.0);
        let v = vis.visible(eye, &frustum_at(eye, Vec3::Y), None);
        assert!(shed.clone().all(|s| v.soups[s]), "the shed faces the eye");
        let v = vis.visible(eye, &frustum_at(eye, -Vec3::Y), None);
        assert!(
            shed.clone().all(|s| !v.soups[s]),
            "the shed is behind the eye"
        );
    }

    /// The deck looks over the bulwark at ocean cells the portal walk seals off.
    #[test]
    fn mp_ship_ocean_visible_from_the_deck() {
        let Some(fs) = crate::testing::game_fs() else {
            return;
        };
        let data = crate::testing::stock_file(&fs, "maps/MP/mp_ship.bsp");
        let bsp = crate::bsp::parse(&data).unwrap();
        let vis = WorldVis::build(&bsp);
        let ocean_soup = bsp
            .soups
            .iter()
            .position(|s| {
                bsp.materials[s.material as usize]
                    .name
                    .contains("mp_ship_ocean")
            })
            .expect("mp_ship carries the ocean");
        // the spectator spot from the live comparison, aimed over the rail
        let eye = Vec3::new(1354.0, 845.0, -282.0);
        let frustum = frustum_at(eye, Vec3::new(1.0, 0.12, 0.0).normalize());
        let v = vis.visible(eye, &frustum, None);
        assert!(
            v.soups[ocean_soup],
            "the ocean soup must be visible from the deck"
        );
    }

    #[test]
    fn a_deep_child_chain_stops_at_the_depth_cap() {
        use crate::mapworld::AabbNode;
        let mut bsp = two_cell_world();
        let mut chain = vec![
            AabbNode {
                first_soup: 1,
                soup_count: 0,
                child_count: 1,
            };
            200
        ];
        chain[199].child_count = 0;
        bsp.aabb_nodes = chain;
        bsp.cells[0].first_aabb = 0;
        bsp.cells[1].first_aabb = 0;
        let vis = WorldVis::build(&bsp);
        assert_ne!(vis.tree_end[0], 0, "the root was walked");
        assert_eq!(
            vis.tree_end[MAX_TREE_DEPTH + 1],
            0,
            "the walk stopped at the cap"
        );
    }

    #[test]
    fn finds_the_cell_of_a_point() {
        let vis = WorldVis::build(&two_cell_world());
        assert_eq!(vis.cell_for_point(Vec3::new(-50.0, 0.0, 0.0)), Some(0));
        assert_eq!(vis.cell_for_point(Vec3::new(50.0, 0.0, 0.0)), Some(1));
        let no_tree = WorldVis::build(&MapWorld {
            nodes: vec![],
            ..two_cell_world()
        });
        assert_eq!(no_tree.cell_for_point(Vec3::ZERO), None);

        let solid = WorldVis::build(&MapWorld {
            leafs: vec![
                mapworld::Leaf {
                    cluster: 0,
                    area: 0,
                    cell: -1,
                },
                mapworld::Leaf {
                    cluster: 1,
                    area: 0,
                    cell: 1,
                },
            ],
            ..two_cell_world()
        });
        assert_eq!(
            solid.cell_for_point(Vec3::new(-50.0, 0.0, 0.0)),
            None,
            "a solid leaf (cell -1) has no cell"
        );
    }

    #[test]
    fn frustum_fallback_marks_whatever_the_frustum_contains() {
        let vis = WorldVis::build(&two_cell_world());
        let eye = Vec3::new(-90.0, 0.0, 0.0);
        let f = frustum_at(eye, Vec3::X);
        let v = vis.visible_fallback(&f);
        assert!(v.stats.fallback);
        assert_eq!(
            v.soups,
            vec![false, true, true],
            "both cells' soups are ahead, the cull group is off to the side"
        );
        assert_eq!(v.cells, vec![true, true]);
        let v = vis.visible_fallback(&frustum_at(eye, -Vec3::X));
        assert_eq!(v.soups, vec![false, false, false]);
        let v = vis.visible_fallback(&frustum_at(Vec3::new(-45.0, 0.0, 0.0), Vec3::Y));
        assert_eq!(
            v.soups,
            vec![true, false, false],
            "the cull group is straight up +Y"
        );
    }

    #[test]
    fn props_need_the_frustum_and_in_portal_mode_a_visited_cell() {
        let vis = WorldVis::build(&two_cell_world());
        let f = frustum_at(Vec3::new(-90.0, 0.0, 0.0), Vec3::X);
        let mut v = vis.visible_fallback(&f);
        assert!(vis.prop_visible(
            &v,
            &f,
            Vec3::new(40.0, -5.0, -5.0),
            Vec3::new(60.0, 5.0, 5.0)
        ));
        assert!(
            !vis.prop_visible(
                &v,
                &f,
                Vec3::new(-95.0, 90.0, -5.0),
                Vec3::new(-94.0, 95.0, 5.0)
            ),
            "outside the frustum"
        );
        v.stats.fallback = false;
        v.cells = vec![true, false];
        assert!(
            !vis.prop_visible(
                &v,
                &f,
                Vec3::new(40.0, -5.0, -5.0),
                Vec3::new(60.0, 5.0, 5.0)
            ),
            "in B, which was not visited"
        );
        assert!(vis.prop_visible(
            &v,
            &f,
            Vec3::new(-60.0, -5.0, -5.0),
            Vec3::new(-40.0, 5.0, 5.0)
        ));
    }

    #[test]
    fn mp_pavlov_fallback_draws_less_than_everything() {
        let Some(data) = crate::testing::real_bsp() else {
            return;
        };
        let bsp = crate::bsp::parse(&data).unwrap();
        let vis = WorldVis::build(&bsp);
        let (origin, yaw) = crate::bsp::find_spawn(&bsp.entities).unwrap();
        let eye = Vec3::from(origin) + Vec3::Z * 60.0;
        let dir = Vec3::new(yaw.to_radians().cos(), yaw.to_radians().sin(), 0.0);
        let v = vis.visible_fallback(&frustum_at(eye, dir));
        let n = v.soups.iter().filter(|&&s| s).count();
        assert!(n > 0 && n < bsp.soups.len(), "{n} of {}", bsp.soups.len());
        assert_eq!(v.stats.soups, n);
    }

    #[test]
    fn clips_a_polygon_against_a_plane() {
        let square = [
            Vec3::new(-1.0, -1.0, 0.0),
            Vec3::new(1.0, -1.0, 0.0),
            Vec3::new(1.0, 1.0, 0.0),
            Vec3::new(-1.0, 1.0, 0.0),
        ];
        // keep x >= 0
        let half = clip_polygon(&square, (Vec3::X, 0.0));
        assert_eq!(half.len(), 4);
        assert!(half.iter().all(|p| p.x >= -1e-6));
        assert!(half.iter().any(|p| (p.x - 1.0).abs() < 1e-6));
        // keep x >= 2: nothing survives
        assert!(clip_polygon(&square, (Vec3::X, -2.0)).is_empty());
        // keep x >= -5: untouched
        assert_eq!(clip_polygon(&square, (Vec3::X, 5.0)).len(), 4);
    }

    #[test]
    fn frustum_from_polygon_contains_what_the_portal_shows() {
        let eye = Vec3::new(-100.0, 0.0, 0.0);
        let portal = [
            Vec3::new(0.0, -50.0, -50.0),
            Vec3::new(0.0, 50.0, -50.0),
            Vec3::new(0.0, 50.0, 50.0),
            Vec3::new(0.0, -50.0, 50.0),
        ];
        let f = Frustum::from_polygon(eye, &portal);
        assert_eq!(f.planes.len(), 4);
        assert!(f.contains_point(Vec3::new(100.0, 0.0, 0.0)));
        assert!(
            f.contains_point(Vec3::new(100.0, 90.0, 0.0)),
            "just inside the cone through the edge"
        );
        assert!(!f.contains_point(Vec3::new(100.0, 110.0, 0.0)));
        assert!(!f.contains_point(Vec3::new(100.0, 0.0, 120.0)));
        // reversed winding gives the same volume
        let rev: Vec<Vec3> = portal.iter().rev().copied().collect();
        let g = Frustum::from_polygon(eye, &rev);
        assert!(g.contains_point(Vec3::new(100.0, 90.0, 0.0)));
        assert!(!g.contains_point(Vec3::new(100.0, 110.0, 0.0)));
    }

    #[test]
    fn portal_walk_sees_the_neighbour_only_through_the_portal() {
        let vis = WorldVis::build(&two_cell_world());
        let eye = Vec3::new(-90.0, 0.0, 0.0);
        let v = vis.visible(eye, &frustum_at(eye, Vec3::X), None);
        assert!(!v.stats.fallback);
        assert_eq!(v.cells, vec![true, true]);
        assert_eq!(v.soups, vec![false, true, true]);
        // facing away: B is not visited, its soup stays hidden
        let v = vis.visible(eye, &frustum_at(eye, -Vec3::X), None);
        assert_eq!(v.cells, vec![true, false]);
        assert_eq!(v.soups, vec![false, false, false]);
        // looking +X but from high up in A so the portal square is below the frustum
        let eye = Vec3::new(-10.0, 0.0, 90.0);
        let v = vis.visible(eye, &frustum_at(eye, Vec3::X), None);
        assert_eq!(v.cells, vec![true, false], "portal outside the frustum");
        // eye in no cell: fallback. The fixture's single-plane tree puts every
        // point in a cell, so this needs the solid-leaf (cell -1) variant.
        let solid = WorldVis::build(&MapWorld {
            leafs: vec![
                mapworld::Leaf {
                    cluster: 0,
                    area: 0,
                    cell: -1,
                },
                mapworld::Leaf {
                    cluster: 1,
                    area: 0,
                    cell: 1,
                },
            ],
            ..two_cell_world()
        });
        let eye = Vec3::new(-90.0, 0.0, 0.0);
        let v = solid.visible(eye, &frustum_at(eye, Vec3::X), None);
        assert!(v.stats.fallback);
    }

    #[test]
    fn a_portal_within_a_unit_opens_its_cell_once() {
        let seen = |b: &MapWorld, x: f32, dir: Vec3| {
            let eye = Vec3::new(x, 0.0, 0.0);
            let v = WorldVis::build(b).visible(eye, &frustum_at(eye, dir), None);
            (v.cells, v.stats.cells_visited)
        };
        let mut b = two_cell_world();
        for (name, x) in [("nearer than the near plane", -0.5), ("on its plane", 0.0)] {
            assert_eq!(seen(&b, x, Vec3::X), (vec![true, true], 2), "{name}");
        }
        // A's portal stands a unit inside A, the eye is past it and looks back
        b.portals[0].plane = b.planes.len() as u32;
        b.planes.push(Plane {
            normal: [1.0, 0.0, 0.0],
            dist: -1.0,
        });
        for v in &mut b.portal_verts[..4] {
            v[0] = -1.0;
        }
        assert_eq!(seen(&b, -0.5, -Vec3::X), (vec![true, false], 1), "passed");
    }

    #[test]
    fn mp_pavlov_portal_walk_is_a_subset_of_the_fallback() {
        let Some(data) = crate::testing::real_bsp() else {
            return;
        };
        let bsp = crate::bsp::parse(&data).unwrap();
        let vis = WorldVis::build(&bsp);
        let mut spawns = 0;
        let mut tighter = 0;
        for e in crate::bsp::entity_blocks(&bsp.entities) {
            let Some(origin) = e.get("origin").and_then(|s| crate::bsp::parse_vec3(s)) else {
                continue;
            };
            if !e.get("classname").is_some_and(|c| c.starts_with("mp_")) {
                continue;
            }
            let yaw: f32 = e
                .get("angle")
                .and_then(|a| a.trim().parse().ok())
                .unwrap_or(0.0);
            let eye = Vec3::from(origin) + Vec3::Z * 60.0;
            let dir = Vec3::new(yaw.to_radians().cos(), yaw.to_radians().sin(), 0.0);
            let f = frustum_at(eye, dir);
            let walk = vis.visible(eye, &f, None);
            if walk.stats.fallback {
                continue;
            }
            let all = vis.visible_fallback(&f);
            for (w, a) in walk.soups.iter().zip(&all.soups) {
                assert!(
                    !w || *a,
                    "portal walk drew a soup the frustum alone would not"
                );
            }
            spawns += 1;
            if walk.stats.soups < all.stats.soups {
                tighter += 1;
            }
            if spawns == 5 {
                break;
            }
        }
        assert!(spawns >= 3, "found {spawns} spawns inside cells");
        assert!(
            tighter >= 1,
            "portals never culled anything the frustum kept"
        );
    }
}
