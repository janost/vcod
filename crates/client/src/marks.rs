//! Impact marks: `CG_ImpactMark` (cgame 0x30023560) has `R_MarkFragments`
//! (CoDMP.exe 0x4e8db0) clip a square onto the world's triangles and keeps each
//! piece as a pooled mark that `CG_AddMarks` (0x300238f0) fades.
//! docs/research/cod11-events-and-fx.md section 9; CoD4's, cod4-effects.md 21.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::ops::Range;

use glam::{Affine3A, Mat4, Vec3};
use vcod_common::contents::SURF_NOMARKS;
use vcod_common::mapworld::{MapWorld, NO_LIGHTMAP, TriangleSoup};
use vcod_common::model::Model;
use vcod_common::vis::Frustum;

use crate::cod4_fly::Part;

/// The cgame's mark pool, a fragment an entry (0x30023440 links 0x400 of 0x174 bytes).
pub const MAX_MARKS: usize = 1024;
/// A fragment's points past this are dropped (`0x300237f8`).
pub const MAX_MARK_VERTS: usize = 10;
/// `R_MarkFragments`' point and fragment budgets, as the cgame passes them.
const MAX_MARK_POINTS: usize = 0x400;
const MAX_MARK_FRAGMENTS: usize = 0x180;
/// The surface gather's list size (`0x4e9283`'s 0x1000).
const MAX_MARK_SURFACES: usize = 0x1000;
/// The chop's on-plane epsilon (0x4e8cf0 passes 0.5) and the facing test's
/// minimum `dot(triangle normal, mark normal)` (0x568e70, also 0.5).
const CLIP_EPSILON: f32 = 0.5;
const FACING_MIN: f32 = 0.5;
/// A clip polygon over this many points is dropped whole (0x4e86a0).
const MAX_CLIP_IN: usize = 0x3d;
/// `lifetime < 0` reads as this (0x30023597).
const DEFAULT_LIFE_MS: i32 = 20000;
/// CoD4's pools (0x49b5d0, cod4-effects.md 21), as [`Mark::cost`] counts.
const COD4_POOLS: [usize; 3] = [512, 2048, 3072];
/// The points they hold.
pub const COD4_POINTS: usize = COD4_POOLS[2] * 2;
/// The triangles and points of a CoD4 mark (0x625bc1, 0x625bc8), one past which is not placed.
const COD4_MAX_TRIS: usize = 255;
const COD4_MAX_POINTS: usize = 765;

/// How a mark goes over the end of its life (`CG_AddMarks`; [`Mark::rgba_at`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fade {
    /// All but UO's: the last half, the alpha from full.
    Alpha,
    /// The last half, the colour from its own.
    Colour,
    /// UO: the last 15 %, the alpha from its own (0x3002e946).
    UoAlpha,
}

/// One `Decal` element's call into `CG_ImpactMark`, with the values the
/// effect spawner sampled (CoDMP.exe 0x496896..0x4969b1).
#[derive(Clone, Debug, PartialEq)]
pub struct MarkRequest {
    pub shader: String,
    pub origin: Vec3,
    /// The surface normal the mark faces out along.
    pub dir: Vec3,
    /// Degrees about `dir` (`rotation`).
    pub orientation: f32,
    pub rgba: [f32; 4],
    /// Effects always pass 1: the fade window writes alpha, not colour.
    pub fade: Fade,
    /// Half the square's side (`size`).
    pub radius: f32,
    /// Milliseconds (`life`); negative reads as 20 s. `None` is CoD4's, which stays until the
    /// pool needs its place.
    pub life_ms: Option<i32>,
    /// The entity a CoD4 bullet struck, which takes marks of its own ([`MarkPool::strike`]).
    pub entity: Option<u32>,
}

/// An entity as a frame draws it, for the marks on it.
pub struct MarkEntity<'a> {
    pub body: MarkBody<'a>,
    /// The bones `hidePart` hid, bone `b` at word `b >> 5`, bit `0x80000000 >> (b & 31)`.
    pub hidden: [u32; 4],
}

pub enum MarkBody<'a> {
    Model {
        model: &'a Model,
        parts: &'a [Part],
        /// Its place in the frame's `Renderer::set_dynamic_models`.
        instance: usize,
    },
    Brush {
        /// Into `MapWorld::models`.
        model: usize,
        pose: Mat4,
    },
}

/// What lights a surface and the marks on it.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SurfaceLight {
    pub lightmap: u16,
    /// CoD4's, `MapWorld::soup_probes` and `soup_lights`; 0 elsewhere.
    pub probe: u8,
    pub primary: u8,
}

impl SurfaceLight {
    pub const NONE: SurfaceLight = SurfaceLight {
        lightmap: NO_LIGHTMAP,
        probe: 0,
        primary: 0,
    };
}

/// A clipped point: position, the mark's own texture coordinates and the
/// surface's lightmap coordinates and normal.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct MarkVert {
    pub pos: [f32; 3],
    pub st: [f32; 2],
    pub lm: [f32; 2],
    pub normal: [f32; 3],
}

/// One clipped triangle, `R_MarkFragments`' `markFragment_t` with the
/// light of the surface it came from (the renderer picks the shader's
/// lightmapped copy per fragment, 0x4e9369).
#[derive(Clone, Debug, PartialEq)]
pub struct Fragment {
    pub light: SurfaceLight,
    pub verts: Vec<MarkVert>,
}

#[derive(Copy, Clone, Debug)]
struct ClipVert {
    pos: Vec3,
    lm: [f32; 2],
    normal: Vec3,
}

struct MarkSurface {
    light: SurfaceLight,
    /// `MapWorld::surface_types` of its material.
    types: u32,
    mins: Vec3,
    maxs: Vec3,
    tris: Range<usize>,
    /// Into `Surfaces::chunks`.
    chunks: Range<usize>,
}

/// Triangles that take marks, by surface.
#[derive(Default)]
struct Surfaces {
    list: Vec<MarkSurface>,
    tris: Vec<[ClipVert; 3]>,
    /// Per run of [`CHUNK`] triangles of a surface, their box.
    chunks: Vec<(Vec3, Vec3)>,
}

/// Triangles a chunk box covers.
const CHUNK: usize = 16;

impl Surfaces {
    fn push(
        &mut self,
        light: SurfaceLight,
        types: u32,
        tris: impl IntoIterator<Item = [ClipVert; 3]>,
    ) {
        let (first, first_chunk) = (self.tris.len(), self.chunks.len());
        self.tris.extend(tris);
        let new = &self.tris[first..];
        if new.is_empty() {
            return;
        }
        let none = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
        self.chunks.extend(new.chunks(CHUNK).map(|run| {
            let all = run.iter().flatten();
            all.fold(none, |(lo, hi), c| (lo.min(c.pos), hi.max(c.pos)))
        }));
        let boxes = self.chunks[first_chunk..].iter();
        let (mins, maxs) = boxes.fold(none, |(lo, hi), c| (lo.min(c.0), hi.max(c.1)));
        self.list.push(MarkSurface {
            light,
            types,
            mins,
            maxs,
            tris: first..self.tris.len(),
            chunks: first_chunk..self.chunks.len(),
        });
    }
}

/// A placement of a static model that takes marks.
struct Placed {
    /// Its place in `MapWorld::static_lods`.
    at: u32,
    /// Into `MarkWorld::meshes`.
    mesh: usize,
    to_world: Affine3A,
    light: SurfaceLight,
    /// The lightmap coordinates of all its vertices, which find its lighting.
    lm: [f32; 2],
    mins: Vec3,
    maxs: Vec3,
}

impl Placed {
    fn vert(&self, v: &ClipVert) -> ClipVert {
        ClipVert {
            pos: self.to_world.transform_point3(v.pos),
            lm: self.lm,
            normal: self
                .to_world
                .transform_vector3(v.normal)
                .normalize_or_zero(),
        }
    }
}

/// An entity model's triangles that take marks, in the bind pose, a surface for each bone of one.
struct EntityMesh {
    surfaces: Surfaces,
    /// Per surface.
    bones: Vec<u8>,
}

impl EntityMesh {
    /// Of a surface with [`Part::marks`] all of a triangle's vertices are on one bone.
    fn of(model: &Model, parts: &[Part]) -> EntityMesh {
        let mut out = EntityMesh {
            surfaces: Surfaces::default(),
            bones: Vec::new(),
        };
        let surfaces = model.lods.first().map_or(&[][..], |l| &l.surfaces);
        for (s, types) in (surfaces.iter().zip(parts)).filter_map(|(s, p)| Some((s, p.marks?))) {
            let mut by_bone = BTreeMap::<u8, Vec<[ClipVert; 3]>>::new();
            for tri in s.indices.as_chunks::<3>().0 {
                let v = tri.map(|i| &s.verts[usize::from(i)]);
                by_bone
                    .entry(v[0].bone_indices[0])
                    .or_default()
                    .push(v.map(|v| ClipVert {
                        pos: v.pos.into(),
                        lm: [0.0; 2],
                        normal: v.normal.into(),
                    }));
            }
            for (bone, tris) in by_bone {
                out.surfaces.push(SurfaceLight::NONE, types, tris);
                out.bones.push(bone);
            }
        }
        out
    }
}

/// The box around the box `lo` to `hi` moved by `by`.
fn moved_box(by: &Affine3A, lo: Vec3, hi: Vec3) -> (Vec3, Vec3) {
    let half = (hi - lo) * 0.5;
    let at = by.transform_point3((lo + hi) * 0.5);
    let m = by.matrix3;
    let reach = m.x_axis.abs() * half.x + m.y_axis.abs() * half.y + m.z_axis.abs() * half.z;
    let reach = Vec3::from(reach);
    (at - reach, at + reach)
}

/// What a mark shader asks for.
struct MarkShader {
    /// The surface types a surface must be of to take it.
    needs: u32,
    /// Its shader on static models, and what that one needs.
    on_models: Option<(String, u32)>,
}

/// The triangles that take marks: model 0's drawn soups whose material lacks
/// `nomarks`, in soup order, and CoD4's brush models and static models at LOD 0
/// (cod4-effects.md 21). No other game's brush model or prop does.
#[derive(Default)]
pub struct MarkWorld {
    world: Surfaces,
    /// CoD4's brush models', by `MapWorld::models`; none for model 0.
    brushes: Vec<Surfaces>,
    /// Entity models' by name, each made on its first hit.
    entities: HashMap<String, EntityMesh>,
    /// The static models' surfaces, each in its model's space.
    meshes: Vec<Surfaces>,
    placed: Vec<Placed>,
    /// CoD4's, by name. Any other shader falls on every surface of the world alone.
    shaders: HashMap<String, MarkShader>,
}

impl MarkWorld {
    /// `drawn(material)` says whether the renderer draws the soup at all
    /// (sky and nodraw soups never reach the cells' surface lists).
    pub fn build(bsp: &MapWorld, drawn: impl Fn(u16) -> bool) -> MarkWorld {
        let types = |m: usize| bsp.surface_types.get(m).copied().unwrap_or(0);
        let takes = |soup: &TriangleSoup| {
            let flags = bsp
                .materials
                .get(soup.material as usize)
                .map_or(0, |m| m.surface_flags);
            flags & SURF_NOMARKS == 0 && drawn(soup.material)
        };
        let tris = |soup: &TriangleSoup| {
            let fv = soup.first_vertex as usize;
            let fi = soup.first_index as usize;
            let idx = bsp.indices.get(fi..fi + soup.index_count as usize);
            let idx = idx.unwrap_or_default().as_chunks::<3>().0;
            idx.iter().filter_map(move |tri| {
                let vert = |i: u16| {
                    bsp.verts.get(fv + i as usize).map(|v| ClipVert {
                        pos: Vec3::from_array(v.pos),
                        lm: v.lm_uv,
                        normal: Vec3::from_array(v.normal),
                    })
                };
                Some([vert(tri[0])?, vert(tri[1])?, vert(tri[2])?])
            })
        };
        let light = |si: usize| SurfaceLight {
            lightmap: bsp.soups[si].lightmap,
            probe: bsp.soup_probes.get(si).copied().unwrap_or(0),
            primary: bsp.soup_lights.get(si).copied().unwrap_or(0),
        };

        let of_soups = |soups: &mut dyn Iterator<Item = usize>| {
            let mut out = Surfaces::default();
            for (si, soup) in soups.map(|si| (si, &bsp.soups[si])) {
                let probe = bsp.soup_probes.get(si).copied();
                // a CoD4 mark's set reads both (cod4-effects.md 21)
                let unlit = probe == Some(0) || (probe.is_some() && soup.lightmap == NO_LIGHTMAP);
                if takes(soup) && !unlit {
                    let types = types(soup.material.into());
                    out.push(light(si), types, tris(soup));
                }
            }
            out
        };
        let mut models = (bsp.models.iter())
            .map(|m| m.first_soup as usize..(m.first_soup + m.num_soups) as usize);
        let mut world = models.next().unwrap_or(0..bsp.soups.len());
        let mut out = MarkWorld::default();
        if bsp.mark_materials.is_empty() {
            out.world = of_soups(&mut world);
        } else {
            // 0x622a80 and 0x623303 read what the trees and cull groups list; the soups after it
            // are the no-decal copies of the same surfaces
            let mut listed = vec![false; bsp.soups.len()];
            let nodes = bsp.aabb_nodes.iter().map(|n| (n.first_soup, n.soup_count));
            let groups = bsp.cull_groups.iter().map(|g| (g.first_soup, g.soup_count));
            for si in nodes.chain(groups).flat_map(|(first, n)| first..first + n) {
                listed[si as usize] = true;
            }
            out.world = of_soups(&mut world.filter(|&si| listed[si]));
            out.brushes.push(Surfaces::default());
            out.brushes
                .extend(models.map(|mut soups| of_soups(&mut soups)));
        }

        let mut mesh_of: HashMap<u32, usize> = HashMap::new();
        for (at, l) in bsp.static_lods.iter().enumerate() {
            let Some(&(_, first, count)) = l.lods.first().filter(|l| l.2 > 0) else {
                continue;
            };
            let axes = l.axis.map(|a| Vec3::from_array(a) * l.scale);
            let to_world = Affine3A::from_cols(
                axes[0].into(),
                axes[1].into(),
                axes[2].into(),
                Vec3::from_array(l.origin).into(),
            );
            let first = first as usize;
            let soups = &bsp.soups[first..first + count as usize];
            // the model's space, off its first placement
            let mesh = *mesh_of.entry(l.mesh).or_insert_with(|| {
                let to_model = to_world.inverse();
                let mut mesh = Surfaces::default();
                for soup in soups.iter().filter(|s| takes(s)) {
                    let local = tris(soup).map(|t| {
                        t.map(|v| ClipVert {
                            pos: to_model.transform_point3(v.pos),
                            normal: to_model.transform_vector3(v.normal),
                            ..v
                        })
                    });
                    mesh.push(SurfaceLight::NONE, types(soup.material.into()), local);
                }
                out.meshes.push(mesh);
                out.meshes.len() - 1
            });
            let boxes = out.meshes[mesh].list.iter().map(|s| (s.mins, s.maxs));
            let around = boxes.reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)));
            let vert = soups.iter().find_map(|s| tris(s).next()).map(|t| t[0]);
            let Some(((lo, hi), vert)) = around.zip(vert) else {
                continue;
            };
            let (mins, maxs) = moved_box(&to_world, lo, hi);
            out.placed.push(Placed {
                at: at as u32,
                mesh,
                to_world,
                light: light(first),
                lm: vert.lm,
                mins,
                maxs,
            });
        }

        let shader = |m: u32| (bsp.materials[m as usize].name.clone(), types(m as usize));
        out.shaders = (bsp.mark_materials.iter())
            .map(|&(on_world, on_models)| {
                let (name, needs) = shader(on_world);
                let on_models = on_models.map(shader);
                (name, MarkShader { needs, on_models })
            })
            .collect();
        out
    }

    /// The lights of the world's and the brush models' surfaces, each once.
    pub fn lights(&self) -> BTreeSet<SurfaceLight> {
        let all = std::iter::once(&self.world).chain(&self.brushes);
        all.flat_map(|s| &s.list).map(|s| s.light).collect()
    }

    /// The lights of the static models, each once.
    pub fn model_lights(&self) -> BTreeSet<SurfaceLight> {
        self.placed.iter().map(|p| p.light).collect()
    }

    /// `shader`'s own on static models.
    pub fn on_models(&self, shader: &str) -> Option<&str> {
        let (name, _) = self.shaders.get(shader)?.on_models.as_ref()?;
        Some(name)
    }
}

impl MarkBody<'_> {
    pub fn stands(&self) -> Stands {
        match *self {
            MarkBody::Model { instance, .. } => Stands::Instance(instance),
            MarkBody::Brush { model, pose } => Stands::Brush(model, pose),
        }
    }
}

/// `CG_ImpactMark`'s basis: the normal, then `axis[1] = axis[0] x axis[2]`
/// with `axis[2]` the perpendicular turned `orientation` degrees about the
/// normal. `None` for a zero normal.
pub fn mark_axes(dir: Vec3, orientation: f32) -> Option<[Vec3; 3]> {
    let a0 = dir.try_normalize()?;
    let a1 = perpendicular(a0);
    let a2 = rotate_about(a1, a0, orientation);
    Some([a0, a0.cross(a2), a2])
}

/// `PerpendicularVector` (cgame 0x3003a970): project the axis the vector
/// leans on least onto its plane.
fn perpendicular(v: Vec3) -> Vec3 {
    let a = v.to_array();
    let mut pos = 0;
    let mut min = 1.0f32;
    for (i, c) in a.iter().enumerate() {
        if c.abs() < min {
            pos = i;
            min = c.abs();
        }
    }
    let mut t = Vec3::ZERO;
    t[pos] = 1.0;
    (t - v * t.dot(v)).normalize_or_zero()
}

/// `RotatePointAroundVector`: `p` turned `degrees` about the unit `axis`.
fn rotate_about(p: Vec3, axis: Vec3, degrees: f32) -> Vec3 {
    let (s, c) = degrees.to_radians().sin_cos();
    p * c + axis.cross(p) * s + axis * axis.dot(p) * (1.0 - c)
}

/// The mark's square, wound as the cgame builds it.
fn mark_square(origin: Vec3, axis: &[Vec3; 3], r: f32) -> [Vec3; 4] {
    let (u, v) = (axis[1] * r, axis[2] * r);
    [
        origin - u - v,
        origin + u - v,
        origin + u + v,
        origin - u + v,
    ]
}

/// The box around a mark's cube.
fn mark_box(origin: Vec3, axis: &[Vec3; 3], radius: f32) -> (Vec3, Vec3) {
    let reach = axis.iter().map(|a| a.abs()).sum::<Vec3>() * radius;
    (origin - reach, origin + reach)
}

/// `R_ChopPolyBehindPlane` as 0x4e86a0 runs it: keep the side the normal
/// faces, points within the epsilon count as on the plane.
fn chop(input: &[ClipVert], normal: Vec3, dist: f32, out: &mut Vec<ClipVert>) {
    out.clear();
    if input.len() > MAX_CLIP_IN {
        return;
    }
    const FRONT: u8 = 0;
    const BACK: u8 = 1;
    const ON: u8 = 2;
    // on the stack: a mark's gather chops every triangle near it
    let mut dists = [0.0f32; MAX_CLIP_IN];
    let mut sides = [ON; MAX_CLIP_IN];
    for (i, p) in input.iter().enumerate() {
        let d = p.pos.dot(normal) - dist;
        dists[i] = d;
        sides[i] = if d > CLIP_EPSILON {
            FRONT
        } else if d < -CLIP_EPSILON {
            BACK
        } else {
            ON
        };
    }
    let sides = &sides[..input.len()];
    if !sides.contains(&FRONT) {
        return;
    }
    if !sides.contains(&BACK) {
        out.extend_from_slice(input);
        return;
    }
    let n = input.len();
    for i in 0..n {
        let p1 = input[i];
        match sides[i] {
            ON => {
                out.push(p1);
                continue;
            }
            FRONT => out.push(p1),
            _ => {}
        }
        let next = (i + 1) % n;
        if sides[next] == ON || sides[next] == sides[i] {
            continue;
        }
        let p2 = input[next];
        let denom = dists[i] - dists[next];
        let d = if denom == 0.0 { 0.0 } else { dists[i] / denom };
        out.push(ClipVert {
            pos: p1.pos + (p2.pos - p1.pos) * d,
            lm: [
                p1.lm[0] + (p2.lm[0] - p1.lm[0]) * d,
                p1.lm[1] + (p2.lm[1] - p1.lm[1]) * d,
            ],
            normal: p1.normal + (p2.normal - p1.normal) * d,
        });
    }
}

/// `R_MarkFragments` over the surfaces `list` of `set`, `placed`'s mesh or in `origin`'s own space:
/// the triangles within 60 degrees of the normal (`axis[0]`) and of the `needs` types, clipped to
/// the square of half-side `radius` and to `radius` either side of its plane.
fn mark_fragments(
    (set, list): (&Surfaces, &[MarkSurface]),
    placed: Option<&Placed>,
    needs: u32,
    origin: Vec3,
    axis: &[Vec3; 3],
    radius: f32,
) -> Vec<Fragment> {
    let points = mark_square(origin, axis, radius);
    let a0 = axis[0];
    // The gather box spans the square pushed radius out and 20 radii in.
    let (mut mins, mut maxs) = (Vec3::splat(262144.0), Vec3::splat(-262144.0));
    for p in points {
        for q in [p, p + a0 * radius, p + a0 * (radius * -20.0)] {
            mins = mins.min(q);
            maxs = maxs.max(q);
        }
    }
    if let Some(p) = placed {
        let (lo, hi) = mark_box(origin, axis, radius);
        (mins, maxs) = moved_box(&p.to_world.inverse(), lo, hi);
    }
    let edge = |i: usize| {
        let n = (points[(i + 1) % 4] - points[i])
            .cross(a0)
            .normalize_or_zero();
        (n, n.dot(points[i]))
    };
    let planes = [
        edge(0),
        edge(1),
        edge(2),
        edge(3),
        (a0, a0.dot(points[0]) - radius),
        (-a0, -a0.dot(points[0]) - radius),
    ];
    let st_scale = 0.5 / radius;

    let mut out: Vec<Fragment> = Vec::new();
    let mut used_points = 0usize;
    let (mut a, mut b) = (Vec::with_capacity(64), Vec::with_capacity(64));
    let surfaces = list
        .iter()
        .filter(|s| s.types & needs == needs)
        .filter(|s| s.mins.cmple(maxs).all() && s.maxs.cmpge(mins).all())
        .take(MAX_MARK_SURFACES);
    // A triangle wholly past one side of the gather box, grown by the
    // clip's epsilon, leaves nothing after the chops: skipped unchopped.
    let (lo, hi) = (mins - Vec3::splat(1.0), maxs + Vec3::splat(1.0));
    for surf in surfaces {
        // a chunk wholly past one side holds only triangles that are
        let tris = &set.tris[surf.tris.clone()];
        let runs = tris.chunks(CHUNK).zip(&set.chunks[surf.chunks.clone()]);
        let near = runs.filter(|(_, (clo, chi))| !(chi.cmplt(lo).any() || clo.cmpgt(hi).any()));
        for tri in near.flat_map(|(run, _)| run) {
            let [v0, v1, v2] = tri.map(|c| c.pos);
            if (v0.cmplt(lo) & v1.cmplt(lo) & v2.cmplt(lo)).any()
                || (v0.cmpgt(hi) & v1.cmpgt(hi) & v2.cmpgt(hi)).any()
            {
                continue;
            }
            let tri = placed.map_or(*tri, |p| tri.each_ref().map(|v| p.vert(v)));
            let [v0, v1, v2] = tri.map(|c| c.pos);
            let n = (v0 - v1).cross(v2 - v1).normalize_or_zero();
            if n.dot(a0) <= FACING_MIN {
                continue;
            }
            a.clear();
            a.extend_from_slice(&tri);
            for &(pn, pd) in &planes {
                chop(&a, pn, pd, &mut b);
                std::mem::swap(&mut a, &mut b);
                if a.is_empty() {
                    break;
                }
            }
            if a.is_empty() || a.len() > MAX_MARK_POINTS - used_points {
                continue;
            }
            used_points += a.len();
            out.push(Fragment {
                light: placed.map_or(surf.light, |p| p.light),
                verts: a
                    .iter()
                    .map(|c| {
                        let d = c.pos - origin;
                        MarkVert {
                            pos: c.pos.to_array(),
                            st: [
                                d.dot(axis[1]) * st_scale + 0.5,
                                d.dot(axis[2]) * st_scale + 0.5,
                            ],
                            lm: c.lm,
                            normal: c.normal.to_array(),
                        }
                    })
                    .collect(),
            });
            if out.len() == MAX_MARK_FRAGMENTS || used_points > MAX_MARK_POINTS - 3 {
                return out;
            }
        }
    }
    out
}

/// What a mark lies on.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum On {
    World,
    /// By its place in `MapWorld::static_lods`.
    Static(u32),
    /// By number: the bone of its model, `None` its brush model. The mark is in that one's space.
    Entity(u32, Option<u8>),
}

/// One impact in the pool, on one thing.
#[derive(Clone, Debug)]
pub struct Mark {
    pub on: On,
    /// Its static model is not drawn.
    hidden: bool,
    time_ms: i32,
    life_ms: Option<i32>,
    pub shader: String,
    fade: Fade,
    color: [f32; 4],
    /// The way the image's s and t run on the surface.
    pub axes: [[f32; 3]; 2],
    origin: Vec3,
    radius: f32,
    /// The last frame that drew it, or the one before it was placed ([`MarkPool::draw`]).
    drawn: u32,
    /// What it takes of [`COD4_POOLS`]: itself, its groups of two triangles in one light, its
    /// groups of two points.
    cost: [usize; 3],
    pub pieces: Vec<Fragment>,
}

impl Mark {
    /// The vertex colour bytes `CG_AddMarks` leaves at `now_ms`: the
    /// creation colour, then its [`Fade`].
    pub fn rgba_at(&self, now_ms: i32) -> [u8; 4] {
        let byte = |f: f32| f as i32 as u8;
        let mut out = self.color.map(|c| byte(c * 255.0));
        let Some(life_ms) = self.life_ms else {
            return out;
        };
        let remaining = self.time_ms.wrapping_add(life_ms).wrapping_sub(now_ms);
        let (share, from) = match self.fade {
            Fade::UoAlpha => (0.15, self.color[3]),
            Fade::Alpha | Fade::Colour => (0.5, 1.0),
        };
        let window = f64::from(life_ms) * share;
        if f64::from(remaining) < window {
            let fade = (f64::from(remaining) * f64::from(from) * 255.0 / window) as i32;
            if self.fade == Fade::Colour {
                for (o, c) in out.iter_mut().zip(self.color).take(3) {
                    *o = byte(fade as f32 * c);
                }
            } else {
                out[3] = fade as u8;
            }
        }
        out
    }

    /// A CoD4 mark, which has no end.
    pub fn stays(&self) -> bool {
        self.life_ms.is_none()
    }

    fn expired(&self, now_ms: i32) -> bool {
        self.life_ms
            .is_some_and(|life| self.time_ms.wrapping_add(life) < now_ms)
    }
}

/// The marks of one impact: the world's, then one of each static model it reaches. Their
/// fragments' points are capped at [`MAX_MARK_VERTS`]. A temporary mark (`markShadow`,
/// 0x300237f8) is drawn this frame only, never pooled.
pub fn place(world: &MarkWorld, req: &MarkRequest, now_ms: i32) -> Vec<Mark> {
    let axis = match mark_axes(req.dir, req.orientation) {
        Some(axis) if req.radius > 0.0 => axis,
        _ => return Vec::new(),
    };
    let shader = world.shaders.get(&req.shader);
    let cut = |set: &Surfaces, placed, needs| {
        mark_fragments(
            (set, &set.list),
            placed,
            needs,
            req.origin,
            &axis,
            req.radius,
        )
    };
    let pieces = cut(&world.world, None, shader.map_or(0, |s| s.needs));
    let mut out = Vec::new();
    if !pieces.is_empty() {
        out.extend(mark_of(req, &axis, now_ms, &req.shader, On::World, pieces));
    }
    if let Some((name, needs)) = shader.and_then(|s| s.on_models.as_ref()) {
        let (lo, hi) = mark_box(req.origin, &axis, req.radius);
        let near = |p: &&Placed| p.mins.cmple(hi).all() && p.maxs.cmpge(lo).all();
        for p in world.placed.iter().filter(near) {
            let pieces = cut(&world.meshes[p.mesh], Some(p), *needs);
            if !pieces.is_empty() {
                out.extend(mark_of(req, &axis, now_ms, name, On::Static(p.at), pieces));
            }
        }
    }
    out
}

/// The marks of `req` on `entity`, one for each surface and bone or one for a brush model, in the
/// space of what each lies on (0x625690, 0x49bf80). `bone` poses the entity.
fn place_on(
    world: &mut MarkWorld,
    req: &MarkRequest,
    now_ms: i32,
    entity: u32,
    ent: &MarkEntity,
    bone: &dyn Fn(u8) -> Affine3A,
) -> Vec<Mark> {
    let axis = match mark_axes(req.dir, req.orientation) {
        Some(axis) if req.radius > 0.0 => axis,
        _ => return Vec::new(),
    };
    let Some(shader) = world.shaders.get(&req.shader) else {
        return Vec::new();
    };
    let cut = |set: &Surfaces, list: &[MarkSurface], needs, at: Affine3A, name: &str, on: On| {
        let to = at.inverse();
        let (origin, axis) = (
            to.transform_point3(req.origin),
            axis.map(|a| to.transform_vector3(a)),
        );
        let pieces = mark_fragments((set, list), None, needs, origin, &axis, req.radius);
        if pieces.is_empty() {
            return None;
        }
        let mark = mark_of(req, &axis, now_ms, name, on, pieces)?;
        Some(Mark { origin, ..mark })
    };
    match ent.body {
        MarkBody::Brush { model, pose } => {
            let Some(set) = world.brushes.get(model) else {
                return Vec::new();
            };
            let (at, on) = (Affine3A::from_mat4(pose), On::Entity(entity, None));
            let mark = cut(set, &set.list, shader.needs, at, &req.shader, on);
            mark.into_iter().collect()
        }
        MarkBody::Model { model, parts, .. } => {
            let Some((name, needs)) = &shader.on_models else {
                return Vec::new();
            };
            if !world.entities.contains_key(&model.name) {
                let mesh = EntityMesh::of(model, parts);
                world.entities.insert(model.name.clone(), mesh);
            }
            let mesh = &world.entities[&model.name];
            let bones = mesh.surfaces.list.iter().zip(&mesh.bones);
            let shown = bones.filter(|(_, b)| !hides(&ent.hidden, **b));
            let of_one = |(s, &b): (&MarkSurface, &u8)| {
                let (one, on) = (std::slice::from_ref(s), On::Entity(entity, Some(b)));
                cut(&mesh.surfaces, one, *needs, bone(b), name, on)
            };
            shown.filter_map(of_one).collect()
        }
    }
}

/// Whether [`MarkEntity::hidden`] has `bone`.
fn hides(hidden: &[u32; 4], bone: u8) -> bool {
    let word = hidden.get(usize::from(bone >> 5));
    word.is_some_and(|w| w & (0x8000_0000 >> (bone & 31)) != 0)
}

/// `pieces` as a mark of `shader`, or none for a CoD4 mark of too many triangles.
fn mark_of(
    req: &MarkRequest,
    axis: &[Vec3; 3],
    now_ms: i32,
    shader: &str,
    on: On,
    mut pieces: Vec<Fragment>,
) -> Option<Mark> {
    let mut tris = BTreeMap::<SurfaceLight, usize>::new();
    let (mut points, mut too_many) = (0, false);
    for p in &mut pieces {
        p.verts.truncate(MAX_MARK_VERTS);
        let new = p.verts.len() - 2;
        // the indices of the new ones against the triangles left (0x623f63)
        too_many |= tris.values().sum::<usize>() + new * 3 > COD4_MAX_TRIS;
        *tris.entry(p.light).or_default() += new;
        points += p.verts.len();
    }
    too_many |= points > COD4_MAX_POINTS;
    if req.life_ms.is_none() && too_many {
        return None;
    }
    Some(Mark {
        on,
        hidden: false,
        time_ms: now_ms,
        life_ms: (req.life_ms).map(|l| if l < 0 { DEFAULT_LIFE_MS } else { l }),
        shader: shader.to_string(),
        fade: req.fade,
        color: req.rgba,
        axes: [axis[1], axis[2]].map(|a| a.to_array()),
        origin: req.origin,
        radius: req.radius,
        drawn: 0,
        cost: [
            1,
            tris.values().map(|n| n.div_ceil(2)).sum(),
            points.div_ceil(2),
        ],
        pieces,
    })
}

/// Where a frame draws an entity with marks.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Stands {
    /// By its place in the frame's `Renderer::set_dynamic_models`.
    Instance(usize),
    /// Into `MapWorld::models`, and its pose.
    Brush(usize, Mat4),
}

/// An entity with marks: its number and its model, by which 0x435130 tells it from the next one
/// of that number.
struct Carrier {
    entity: u32,
    model: Carried,
    /// [`MarkEntity::hidden`] as of the last frame that drew it.
    hidden: [u32; 4],
    /// `None`: this frame does not draw it.
    stands: Option<Stands>,
}

#[derive(PartialEq)]
enum Carried {
    Model(String),
    Brush(usize),
}

/// The live marks in the order they are drawn.
#[derive(Default)]
pub struct MarkPool {
    marks: VecDeque<Mark>,
    carriers: Vec<Carrier>,
    /// The last frame drawn.
    frame: u32,
    /// Bumped whenever a mark is added or removed.
    generation: u64,
}

impl MarkPool {
    /// `CG_ImpactMark` for a permanent mark.
    pub fn impact(&mut self, world: &MarkWorld, req: &MarkRequest, now_ms: i32) {
        self.add(place(world, req, now_ms));
    }

    /// The marks of `req` on the entity it struck. `bone` poses the entity.
    pub fn strike(
        &mut self,
        world: &mut MarkWorld,
        req: &MarkRequest,
        now_ms: i32,
        (entity, ent): (u32, &MarkEntity),
        bone: &dyn Fn(u8) -> Affine3A,
    ) {
        let marks = place_on(world, req, now_ms, entity, ent, bone);
        if !marks.is_empty() && !self.carriers.iter().any(|c| c.entity == entity) {
            self.carriers.push(Carrier {
                entity,
                model: match ent.body {
                    MarkBody::Model { model, .. } => Carried::Model(model.name.clone()),
                    MarkBody::Brush { model, .. } => Carried::Brush(model),
                },
                hidden: ent.hidden,
                stands: Some(ent.body.stands()),
            });
        }
        self.add(marks);
    }

    /// Where this frame draws the entities with marks. One of another model takes its marks along
    /// (0x49c960), a bone that was hidden its own (0x49ca60).
    pub fn carry<'a>(&mut self, state: &dyn Fn(u32) -> Option<MarkEntity<'a>>) {
        let mut carriers = std::mem::take(&mut self.carriers);
        carriers.retain_mut(|c| {
            let ent = state(c.entity);
            c.stands = ent.as_ref().map(|e| e.body.stands());
            let Some(ent) = ent else {
                return true;
            };
            let same = match (&c.model, &ent.body) {
                (Carried::Model(name), MarkBody::Model { model, .. }) => *name == model.name,
                (Carried::Brush(was), MarkBody::Brush { model, .. }) => was == model,
                _ => false,
            };
            if !same {
                self.free(|m| matches!(m.on, On::Entity(n, _) if n == c.entity));
            } else if ent.hidden != c.hidden {
                let hid = |b: Option<u8>| b.is_some_and(|b| hides(&ent.hidden, b));
                self.free(|m| matches!(m.on, On::Entity(n, b) if n == c.entity && hid(b)));
                c.hidden = ent.hidden;
            }
            same
        });
        self.carriers = carriers;
    }

    /// The marks on entity `n` go, as with one the next snapshot lacks (0x44dfeb).
    pub fn free_entity(&mut self, n: u32) {
        if self.carriers.iter().any(|c| c.entity == n) {
            self.free(|m| matches!(m.on, On::Entity(e, _) if e == n));
            self.carriers.retain(|c| c.entity != n);
        }
    }

    /// Where this frame draws entity `n`.
    pub fn stands(&self, n: u32) -> Option<Stands> {
        self.carriers.iter().find(|c| c.entity == n)?.stands
    }

    fn free(&mut self, gone: impl Fn(&Mark) -> bool) {
        let before = self.marks.len();
        self.marks.retain(|m| !gone(m));
        self.generation += u64::from(self.marks.len() != before);
    }

    fn add(&mut self, marks: Vec<Mark>) {
        for mut mark in marks {
            mark.drawn = self.frame;
            match mark.life_ms {
                Some(_) => self.free_oldest(mark.pieces.len()),
                None => self.free_unseen(mark.cost),
            }
            let at = self.place_of(&mark);
            self.marks.insert(at, mark);
            self.generation += 1;
        }
    }

    /// Where a new mark is drawn. `CG_AddMarks` walks its list backwards, the newest first. CoD4's
    /// (0x49ba20) comes before the first of its material and light on the same thing, but before
    /// all of them if it overlaps one that lies ahead of that.
    fn place_of(&self, new: &Mark) -> usize {
        if !new.stays() {
            return 0;
        }
        let same_thing = |m: &Mark| match (m.on, new.on) {
            (On::Entity(a, _), On::Entity(b, _)) => a == b,
            (a, b) => a == b,
        };
        let with = |m: &Mark| (m.on, m.pieces.first().map(|p| p.light));
        let (mut first, mut after) = (None, self.marks.len());
        for (i, m) in (self.marks.iter().enumerate()).filter(|(_, m)| same_thing(m)) {
            let first = *first.get_or_insert(i);
            if m.shader == new.shader && with(m) == with(new) {
                return i;
            }
            if m.origin.distance_squared(new.origin) < (m.radius + new.radius).powi(2) {
                return first;
            }
            after = i + 1;
        }
        after
    }

    /// CoD1's full pool frees the oldest marks, every one placed at the same time as the oldest
    /// (0x300234d0).
    fn free_oldest(&mut self, need: usize) {
        while self.len() + need > MAX_MARKS
            && let Some(t) = self.marks.back().map(|m| m.time_ms)
        {
            while self.marks.back().is_some_and(|m| m.time_ms == t) {
                self.marks.pop_back();
            }
        }
    }

    /// CoD4's full pool frees the mark drawn longest ago, of those the oldest (0x49b910).
    fn free_unseen(&mut self, need: [usize; 3]) {
        let mut left = COD4_POOLS;
        for (i, left) in left.iter_mut().enumerate() {
            *left -= self.marks.iter().map(|m| m.cost[i]).sum::<usize>();
        }
        while left.iter().zip(need).any(|(left, need)| *left < need)
            && let Some(at) =
                (0..self.marks.len()).min_by_key(|&i| (self.marks[i].drawn, self.marks[i].time_ms))
            && let Some(gone) = self.marks.remove(at)
        {
            for (left, cost) in left.iter_mut().zip(gone.cost) {
                *left += cost;
            }
        }
    }

    /// A frame draws the marks in `view` (`FX_CullSphere`, 0x4a6290), those on a static model or
    /// an entity with it. `culled` says that a static model is too far off to draw, `seen` that an
    /// instance is in view.
    pub fn draw(
        &mut self,
        view: &Frustum,
        culled: impl Fn(u32) -> bool,
        seen: impl Fn(usize) -> bool,
    ) {
        self.frame += 1;
        let carriers: Vec<(u32, Option<Mat4>, bool)> = (self.carriers.iter())
            .map(|c| match c.stands {
                Some(Stands::Instance(i)) => (c.entity, None, seen(i)),
                Some(Stands::Brush(_, pose)) => (c.entity, Some(pose), true),
                None => (c.entity, None, false),
            })
            .collect();
        let in_view = |at: Vec3, radius: f32| {
            let culls = |(n, d): &(Vec3, f32)| n.dot(at) + d <= -radius;
            !view.planes.iter().any(culls)
        };
        for m in &mut self.marks {
            let drawn = match m.on {
                On::Entity(n, _) => {
                    let c = carriers.iter().find(|c| c.0 == n);
                    c.is_some_and(|&(_, pose, seen)| match pose {
                        Some(pose) => in_view(pose.transform_point3(m.origin), m.radius),
                        None => seen,
                    })
                }
                On::World | On::Static(_) => {
                    let hidden = matches!(m.on, On::Static(at) if culled(at));
                    if hidden != m.hidden {
                        m.hidden = hidden;
                        self.generation += 1;
                    }
                    !hidden && in_view(m.origin, m.radius)
                }
            };
            if drawn {
                m.drawn = self.frame;
            }
        }
    }

    /// Frees the marks whose life ran out (`CG_AddMarks`' first test).
    pub fn expire(&mut self, now_ms: i32) {
        self.free(|m| m.expired(now_ms));
    }

    /// Changes whenever the set of marks to draw does (not their fade).
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The marks to draw, in that order.
    pub fn draw_order(&self) -> impl Iterator<Item = &Mark> {
        self.marks.iter().filter(|m| !m.hidden)
    }

    /// The fragments of its marks.
    pub fn len(&self) -> usize {
        self.marks.iter().map(|m| m.pieces.len()).sum()
    }

    pub fn clear(&mut self) {
        self.marks.clear();
        self.carriers.clear();
        self.generation += 1;
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A world of one floor quad at z = 0 spanning +-64, normal +z.
    pub(crate) fn floor() -> MarkWorld {
        floor_of(1)
    }

    /// The floor cut into `n` by `n` quads.
    fn floor_of(n: usize) -> MarkWorld {
        let c = |x: usize, y: usize| {
            let lm = [x, y].map(|v| v as f32 / n as f32);
            ClipVert {
                pos: Vec3::new(lm[0] * 128.0 - 64.0, lm[1] * 128.0 - 64.0, 0.0),
                lm,
                normal: Vec3::Z,
            }
        };
        // wound so (v0 - v1) x (v2 - v1) is +z
        let quad = |x, y| {
            let (a, b, cc, d) = (c(x, y), c(x + 1, y), c(x + 1, y + 1), c(x, y + 1));
            [[a, d, cc], [a, cc, b]]
        };
        let tris: Vec<_> = (0..n * n).flat_map(|i| quad(i % n, i / n)).collect();
        let light = SurfaceLight {
            lightmap: 3,
            ..SurfaceLight::NONE
        };
        let mut world = MarkWorld::default();
        world.world.push(light, 0x10, tris);
        world
    }

    fn on_floor(needs: u32, origin: Vec3, axis: &[Vec3; 3], radius: f32) -> Vec<Fragment> {
        let world = floor().world;
        mark_fragments((&world, &world.list), None, needs, origin, axis, radius)
    }

    fn request(origin: Vec3, radius: f32) -> MarkRequest {
        MarkRequest {
            shader: "gfx/impact/bullethole1".into(),
            origin,
            dir: Vec3::Z,
            orientation: 0.0,
            rgba: [1.0; 4],
            fade: Fade::Alpha,
            radius,
            life_ms: Some(8000),
            entity: None,
        }
    }

    fn area(verts: &[MarkVert]) -> f32 {
        let p: Vec<Vec3> = verts.iter().map(|v| Vec3::from_array(v.pos)).collect();
        (1..p.len() - 1)
            .map(|i| (p[i] - p[0]).cross(p[i + 1] - p[0]).length() * 0.5)
            .sum()
    }

    #[test]
    fn basis_is_orthonormal_with_the_normal_first() {
        for (dir, rot) in [(Vec3::Z, 0.0), (Vec3::new(1.0, 2.0, -0.5), 137.0)] {
            let [a0, a1, a2] = mark_axes(dir, rot).unwrap();
            assert!((a0 - dir.normalize()).length() < 1e-6);
            for (x, y) in [(a0, a1), (a0, a2), (a1, a2)] {
                assert!(x.dot(y).abs() < 1e-5);
            }
            assert!((a1.length() - 1.0).abs() < 1e-5 && (a2.length() - 1.0).abs() < 1e-5);
        }
        assert!(mark_axes(Vec3::ZERO, 0.0).is_none());
    }

    #[test]
    fn a_mark_inside_one_face_clips_to_its_square() {
        let axis = mark_axes(Vec3::Z, 30.0).unwrap();
        let frags = on_floor(0, Vec3::new(10.0, 5.0, 0.0), &axis, 4.0);
        // the square straddles the quad's diagonal on this placement or
        // not; either way the pieces add up to the 8x8 square
        let total: f32 = frags.iter().map(|f| area(&f.verts)).sum();
        assert!((total - 64.0).abs() < 1e-3, "area {total}");
        for f in &frags {
            assert_eq!(f.light.lightmap, 3);
            for v in &f.verts {
                assert!(v.st.iter().all(|&s| (-1e-4..=1.0 + 1e-4).contains(&s)));
                assert!(v.pos[2].abs() < 1e-6);
                // lightmap coordinates interpolate with the position
                assert!((v.lm[0] - (v.pos[0] + 64.0) / 128.0).abs() < 1e-5);
            }
        }
    }

    #[test]
    fn a_mark_over_the_edge_keeps_only_the_part_on_the_face() {
        let axis = mark_axes(Vec3::Z, 0.0).unwrap();
        let frags = on_floor(0, Vec3::new(62.0, 0.0, 0.0), &axis, 4.0);
        let total: f32 = frags.iter().map(|f| area(&f.verts)).sum();
        assert!((total - 6.0 * 8.0).abs() < 1e-3, "area {total}");
    }

    #[test]
    fn faces_turned_away_or_out_of_depth_take_nothing() {
        let down = mark_axes(-Vec3::Z, 0.0).unwrap();
        assert!(on_floor(0, Vec3::ZERO, &down, 4.0).is_empty());
        // 61 degrees off the face normal fails the 0.5 facing test
        let tilt = Vec3::new(61f32.to_radians().sin(), 0.0, 61f32.to_radians().cos());
        let tilted = mark_axes(tilt, 0.0).unwrap();
        assert!(on_floor(0, Vec3::ZERO, &tilted, 4.0).is_empty());
        // a mark more than its radius above the face misses it
        let up = mark_axes(Vec3::Z, 0.0).unwrap();
        assert!(on_floor(0, Vec3::new(0.0, 0.0, 5.0), &up, 4.0).is_empty());
        assert!(!on_floor(0, Vec3::new(0.0, 0.0, 3.0), &up, 4.0).is_empty());
        let on = |needs| !on_floor(needs, Vec3::ZERO, &up, 4.0).is_empty();
        assert!(on(0x10), "concrete's mark on concrete");
        assert!(!on(0x100), "glass's mark on concrete");
    }

    #[test]
    fn chop_keeps_the_front_and_counts_near_points_as_on() {
        let tri = [
            ClipVert {
                pos: Vec3::new(0.0, 0.0, 0.0),
                lm: [0.0, 0.0],
                normal: Vec3::Z,
            },
            ClipVert {
                pos: Vec3::new(10.0, 0.0, 0.0),
                lm: [1.0, 0.0],
                normal: Vec3::Z,
            },
            ClipVert {
                pos: Vec3::new(0.0, 10.0, 0.0),
                lm: [0.0, 1.0],
                normal: Vec3::Z,
            },
        ];
        let mut out = Vec::new();
        chop(&tri, Vec3::X, 5.0, &mut out);
        assert_eq!(out.len(), 3);
        assert!(out.iter().all(|v| v.pos.x >= 5.0 - 1e-5));
        // the cut points carry interpolated lightmap coordinates
        assert!(out.iter().all(|v| (v.lm[0] - v.pos.x / 10.0).abs() < 1e-6));
        // every point within 0.5 of the plane counts as on it, and a
        // polygon with nothing in front is dropped
        chop(&tri, Vec3::Z, -0.4, &mut out);
        assert!(out.is_empty(), "no point in front");
        chop(&tri, Vec3::Z, -0.6, &mut out);
        assert_eq!(out.len(), 3);
    }

    #[test]
    fn a_full_pool_frees_the_marks_its_game_frees() {
        let world = floor();
        let mut pool = MarkPool::default();
        // straddling the diagonal: two fragments per impact
        let req = request(Vec3::ZERO, 4.0);
        pool.impact(&world, &req, 0);
        let per = pool.len();
        assert_eq!(per, 2);
        let mut t = 1;
        while pool.len() + per <= MAX_MARKS {
            pool.impact(&world, &req, t);
            t += 1;
        }
        assert_eq!(pool.len(), MAX_MARKS);
        pool.impact(&world, &req, t);
        assert_eq!(pool.len(), MAX_MARKS);
        assert!(pool.draw_order().all(|m| m.time_ms != 0));
        assert_eq!(pool.draw_order().next().unwrap().time_ms, t);

        // cod4-effects.md 21: the times of the first `n` marks left of `count` at `at(time)`,
        // a frame drawn after each from above the floor's half at y < 0
        let times = |world: &MarkWorld, radius, count, at: fn(i32) -> Vec3, n| {
            let (eye, down) = (Vec3::new(0.0, -40.0, 30.0), -89f32.to_radians());
            let view = crate::camera::view_proj_from(eye, 0.0, down, 0.0, 60.0, 1.0);
            let mut pool = MarkPool::default();
            for t in 0..count {
                let req = MarkRequest {
                    life_ms: None,
                    ..request(at(t), radius)
                };
                pool.impact(world, &req, t);
                pool.draw(&Frustum::from_view_proj(view), |_| false, |_| false);
            }
            let mut left: Vec<i32> = pool.marks.iter().map(|m| m.time_ms).collect();
            left.sort_unstable();
            left.truncate(n);
            left
        };
        let seen = |_| Vec3::new(0.0, -40.0, 0.0);
        assert_eq!(times(&world, 4.0, 512, seen, 2), [0, 1], "512 marks fit");
        assert_eq!(times(&world, 4.0, 514, seen, 2), [2, 3], "the oldest go");
        let some_unseen = |t| Vec3::new(0.0, if t == 1 || t == 3 { 50.0 } else { -40.0 }, 0.0);
        assert_eq!(
            times(&world, 4.0, 514, some_unseen, 3),
            [0, 2, 4],
            "those out of view go first"
        );
        // 242 triangles of three points each: 363 of the 3072 groups of points
        let fine = floor_of(11);
        assert_eq!(times(&fine, 64.0, 8, |_| Vec3::ZERO, 1), [0]);
        assert_eq!(
            times(&fine, 64.0, 9, |_| Vec3::ZERO, 1),
            [1],
            "out of points"
        );
        // 288 triangles
        let finer = floor_of(12);
        let mut whole = request(Vec3::ZERO, 64.0);
        assert_eq!(place(&finer, &whole, 0).len(), 1);
        whole.life_ms = None;
        assert!(place(&finer, &whole, 0).is_empty(), "too many triangles");
    }

    /// 0x49ba20.
    #[test]
    fn a_cod4_mark_lies_under_the_ones_it_overlaps() {
        let world = floor();
        let mut pool = MarkPool::default();
        // radius 4: x 0 and 6 overlap, 40 and 50 nothing
        for (t, (shader, x)) in (1..).zip([
            ("dirt", 0.0),
            ("rock", 40.0),
            ("rock", 6.0),
            ("dirt", 0.0),
            ("rock", 50.0),
            ("wood", 50.0),
        ]) {
            let mut req = request(Vec3::X * x, 4.0);
            (req.shader, req.life_ms) = (shader.into(), None);
            pool.impact(&world, &req, t);
        }
        let order: Vec<i32> = pool.draw_order().map(|m| m.time_ms).collect();
        // 3 under 1; 4 under 3; 5 before the first rock; 6 under 5
        assert_eq!(order, [6, 4, 5, 3, 1, 2]);
    }

    /// cod4-effects.md 21, over a map of a floor and two placements of one model.
    #[test]
    fn a_static_model_takes_a_mark_of_its_own() {
        let quad = |z: f32| {
            [
                [-32.0, -32.0, z],
                [32.0, -32.0, z],
                [32.0, 32.0, z],
                [-32.0, 32.0, z],
            ]
        };
        let names = ["wc/floor", "mc/box", "mc/grass", "wc/hole", "mc/hole"];
        let mut bsp = MapWorld {
            materials: names
                .map(|name| vcod_common::mapworld::Material {
                    name: name.into(),
                    surface_flags: if name == "mc/grass" { SURF_NOMARKS } else { 0 },
                    content_flags: 0,
                })
                .to_vec(),
            surface_types: vec![0x10, 0x30, 0x30, 0x10, 0x20],
            mark_materials: vec![(3, Some(4))],
            indices: vec![0, 3, 2, 0, 2, 1],
            aabb_nodes: vec![vcod_common::mapworld::AabbNode {
                first_soup: 0,
                soup_count: 1,
                child_count: 0,
            }],
            models: vec![vcod_common::mapworld::Model {
                mins: [0.0; 3],
                maxs: [0.0; 3],
                first_soup: 0,
                num_soups: 2,
                first_brush: 0,
                num_brushes: 0,
                partitions: (0, 0),
            }],
            ..Default::default()
        };
        let axes = |rows: [Vec3; 3]| rows.map(|r| r.to_array());
        let flat = axes([Vec3::X, Vec3::Y, Vec3::Z]);
        let turned = axes([Vec3::Y, Vec3::Z, Vec3::X]);
        let mut soup =
            |material: u16, z: f32, axis: [[f32; 3]; 3], scale: f32, origin: Vec3, light: u8| {
                let row = |v: [f32; 3]| (0..3).map(|k| Vec3::from(axis[k]) * v[k]).sum::<Vec3>();
                let first_vertex = bsp.verts.len() as u32;
                bsp.verts
                    .extend(quad(z).map(|p| vcod_common::bsp::DrawVert {
                        pos: (origin + row(p) * scale).to_array(),
                        uv: [0.0; 2],
                        lm_uv: [f32::from(light); 2],
                        normal: row([0.0, 0.0, 1.0]).to_array(),
                        color: [255; 4],
                    }));
                bsp.soup_probes.push(1);
                bsp.soup_lights.push(light);
                bsp.soups.push(TriangleSoup {
                    material,
                    lightmap: if material == 0 { 3 } else { NO_LIGHTMAP },
                    first_vertex,
                    vertex_count: 4,
                    index_count: 6,
                    first_index: 0,
                });
            };
        soup(0, 0.0, flat, 2.0, Vec3::ZERO, 1);
        // the floor's no-decal copy, which no tree lists
        soup(0, 0.0, flat, 2.0, Vec3::ZERO, 1);
        let placed = [(flat, 2.0, Vec3::X * 128.0), (turned, 0.5, Vec3::Z * 100.0)];
        for (light, (axis, scale, origin)) in (7..).zip(placed) {
            soup(1, 0.0, axis, scale, origin, light);
            soup(2, 0.5, axis, scale, origin, light);
        }
        bsp.static_lods = (0..)
            .zip(placed)
            .map(
                |(i, (axis, scale, origin))| vcod_common::mapworld::StaticLod {
                    origin: origin.to_array(),
                    axis,
                    scale,
                    mesh: 5,
                    cull_dist: 1e6,
                    casts: true,
                    lods: vec![(1e6, 2 + 2 * i, 2)],
                },
            )
            .collect();
        let world = MarkWorld::build(&bsp, |_| true);

        let hole = |shader: &str, origin, dir| {
            let req = MarkRequest {
                shader: shader.into(),
                dir,
                life_ms: None,
                ..request(origin, 4.0)
            };
            let marks = place(&world, &req, 0);
            let of = |m: &Mark| {
                let total = m.pieces.iter().map(|f| area(&f.verts)).sum::<f32>();
                let first = &m.pieces[0];
                (
                    m.shader.clone(),
                    total.round() as i32,
                    first.light.primary,
                    first.verts[0].lm[0],
                )
            };
            (marks.iter().map(of).collect::<Vec<_>>(), marks)
        };
        let on_model = |light: u8, area| ("mc/hole".to_string(), area, light, f32::from(light));
        let (got, marks) = hole("wc/hole", Vec3::X * 128.0, Vec3::Z);
        assert_eq!(got, [on_model(7, 64)]);
        assert!(
            marks[0].pieces[0]
                .verts
                .iter()
                .all(|v| v.pos[2].abs() < 1e-3)
        );
        let (got, marks) = hole("wc/hole", Vec3::Z * 100.0, Vec3::X);
        assert_eq!(got, [on_model(8, 64)], "turned and half its size");
        let v = marks[0].pieces[0].verts[0];
        assert!(v.pos[0].abs() < 1e-3 && v.normal[0] > 0.999, "{v:?}");
        // the edge the floor and the first box share
        let (got, _) = hole("wc/hole", Vec3::X * 64.0, Vec3::Z);
        assert_eq!(got.len(), 2, "one each: {got:?}");
        assert_eq!((&*got[0].0, got[0].1, got[0].2), ("wc/hole", 32, 1));
        assert_eq!(got[1], on_model(7, 32));
        let (got, _) = hole("gfx/hole", Vec3::X * 64.0, Vec3::Z);
        assert_eq!(got.len(), 1, "a shader without one for models: {got:?}");

        // the model past its cull distance, and back
        let mut pool = MarkPool::default();
        let req = MarkRequest {
            shader: "wc/hole".into(),
            life_ms: None,
            ..request(Vec3::X * 64.0, 4.0)
        };
        pool.impact(&world, &req, 0);
        let all = Frustum { planes: Vec::new() };
        for (gone, left) in [(true, 1), (true, 1), (false, 2), (false, 2)] {
            let before = (pool.generation(), pool.draw_order().count());
            pool.draw(&all, |model| gone && model == 0, |_| false);
            assert_eq!(pool.draw_order().count(), left);
            assert_eq!(pool.generation() == before.0, before.1 == left);
        }
    }

    /// A world of `n` brush models like the floor, whose `wc/hole` is `mc/hole` on a model.
    pub(crate) fn with_brushes(n: usize) -> MarkWorld {
        let hole = MarkShader {
            needs: 0x10,
            on_models: Some(("mc/hole".into(), 0x20)),
        };
        MarkWorld {
            brushes: std::iter::repeat_with(|| floor().world).take(n).collect(),
            shaders: HashMap::from([("wc/hole".to_string(), hole)]),
            ..MarkWorld::default()
        }
    }

    /// cod4-effects.md 21.1, on a model with the floor's quad on bone 0, a half up on bone 1 and,
    /// of several bones, on bone 2.
    #[test]
    fn an_entity_keeps_its_marks_as_long_as_it_is_the_same() {
        let quad = |bone: u8| vcod_common::model::Surface {
            verts: [[-64.0, -64.0], [64.0, -64.0], [64.0, 64.0], [-64.0, 64.0]]
                .map(|[x, y]| vcod_common::model::Vertex {
                    pos: [x, y, f32::from(bone) * 0.5],
                    normal: [0.0, 0.0, 1.0],
                    uv: [0.0; 2],
                    bone_indices: [bone, 0, 0, 0],
                    bone_weights: [1.0, 0.0, 0.0, 0.0],
                    color: [255; 4],
                    tangent: [0.0; 3],
                    binormal: [0.0; 3],
                })
                .to_vec(),
            indices: vec![0, 3, 2, 0, 2, 1],
            material: 0,
            tiles: false,
        };
        let model = |name: &str| {
            let mut m = Model::rig(name, Vec::new());
            m.lods[0].surfaces = [0, 1, 2].map(quad).to_vec();
            m
        };
        let (door, wreck) = (model("door"), model("wreck"));
        let parts = [Some(0x30), Some(0x20), None].map(|marks| Part {
            bits: [0; 4],
            marks,
        });
        let on = |model, hidden| MarkEntity {
            body: MarkBody::Model {
                model,
                parts: &parts,
                instance: 4,
            },
            hidden: [hidden, 0, 0, 0],
        };
        let brush = |model| MarkEntity {
            body: MarkBody::Brush {
                model,
                pose: Mat4::from_translation(Vec3::X * 100.0),
            },
            hidden: [0; 4],
        };
        let mut world = with_brushes(3);
        let mut pool = MarkPool::default();
        // stood up a hundred units off, facing back at the origin
        let stood = Affine3A::from_rotation_translation(
            glam::Quat::from_rotation_arc(Vec3::Z, Vec3::NEG_X),
            Vec3::X * 100.0,
        );
        let req = |dir| MarkRequest {
            shader: "wc/hole".into(),
            dir,
            life_ms: None,
            entity: Some(70),
            ..request(Vec3::X * 100.0, 4.0)
        };
        let mut shoot = |pool: &mut MarkPool, ent: &MarkEntity| {
            let (dir, at) = match ent.body {
                MarkBody::Model { .. } => (Vec3::NEG_X, stood),
                MarkBody::Brush { .. } => (Vec3::Z, Affine3A::IDENTITY),
            };
            pool.strike(&mut world, &req(dir), 0, (70, ent), &|_| at);
            pool.marks.len()
        };
        assert_eq!(
            shoot(&mut pool, &on(&door, 0)),
            2,
            "one a bone, none on the skinned"
        );
        for m in &pool.marks {
            let On::Entity(70, Some(bone)) = m.on else {
                panic!("{:?}", m.on);
            };
            assert_eq!(m.shader, "mc/hole");
            for v in m.pieces.iter().flat_map(|p| &p.verts) {
                let [x, y, z] = v.pos;
                let flat = (z - f32::from(bone) * 0.5).abs() < 1e-3;
                assert!(
                    flat && x.abs() < 4.1 && y.abs() < 4.1,
                    "in its model's space: {v:?}"
                );
            }
        }
        // each a frame's entity 70 and the marks left
        let hid = 0x4000_0000;
        let frames: [(&str, Option<MarkEntity>, usize); 4] = [
            ("not drawn", None, 2),
            ("as it was", Some(on(&door, 0)), 2),
            ("bone 1 hidden", Some(on(&door, hid)), 1),
            ("another model of its number", Some(on(&wreck, hid)), 0),
        ];
        for (what, ent, want) in frames {
            let ent = std::cell::Cell::new(ent);
            pool.carry(&|_| ent.take());
            assert_eq!(pool.marks.len(), want, "{what}");
        }
        assert_eq!(
            shoot(&mut pool, &on(&wreck, hid)),
            1,
            "none on the hidden bone"
        );
        pool.free_entity(71);
        assert_eq!(pool.marks.len(), 1);
        pool.free_entity(70);
        assert_eq!(pool.marks.len(), 0, "gone from a snapshot");

        assert_eq!(shoot(&mut pool, &brush(1)), 1);
        assert_eq!(pool.marks[0].shader, "wc/hole");
        assert!((pool.marks[0].origin - Vec3::ZERO).length() < 1e-3);
        for (model, want) in [(1, 1), (2, 0)] {
            pool.carry(&|_| Some(brush(model)));
            assert_eq!(pool.marks.len(), want, "brush model {model}");
        }
    }

    #[test]
    fn the_generation_moves_with_the_set_not_with_time() {
        let world = floor();
        let mut pool = MarkPool::default();
        let g0 = pool.generation();
        pool.impact(&world, &request(Vec3::ZERO, 4.0), 0);
        let g1 = pool.generation();
        assert_ne!(g0, g1);
        pool.expire(100);
        assert_eq!(pool.generation(), g1);
        pool.expire(9000);
        assert_ne!(pool.generation(), g1);
    }

    #[test]
    fn marks_fade_over_the_end_of_their_life_then_expire() {
        let world = floor();
        let mut pool = MarkPool::default();
        let mut req = request(Vec3::new(30.0, -20.0, 0.0), 2.0);
        req.rgba = [0.5, 0.25, 1.0, 0.75];
        pool.impact(&world, &req, 1000);
        let m = pool.draw_order().next().unwrap().clone();
        assert_eq!(m.rgba_at(1000), [127, 63, 255, 191]);
        assert_eq!(m.rgba_at(5000), [127, 63, 255, 191]);
        // 2000 ms left of 8000: 2000 * 255 / 4000
        assert_eq!(m.rgba_at(7000), [127, 63, 255, 127]);
        assert_eq!(m.rgba_at(9000), [127, 63, 255, 0]);
        let mut dim = m.clone();
        dim.fade = Fade::Colour;
        assert_eq!(dim.rgba_at(7000), [63, 31, 127, 191]);
        dim.fade = Fade::UoAlpha;
        let alpha = [5000, 7800, 8400, 9000].map(|t| dim.rgba_at(t)[3]);
        assert_eq!(
            alpha,
            [191, 191, 95, 0],
            "UO's last 1200 ms, off its own alpha"
        );

        pool.expire(9000);
        assert_eq!(pool.len(), 1);
        pool.expire(9001);
        assert_eq!(pool.len(), 0);

        // cod4-effects.md 21
        req.life_ms = None;
        pool.impact(&world, &req, 1000);
        pool.expire(3_600_000);
        let m = pool.draw_order().next().expect("a CoD4 mark has no end");
        assert_eq!(m.rgba_at(3_600_000), [127, 63, 255, 191]);
    }

    #[test]
    fn negative_life_reads_as_twenty_seconds() {
        let world = floor();
        let mut pool = MarkPool::default();
        let mut req = request(Vec3::new(30.0, -20.0, 0.0), 2.0);
        req.life_ms = Some(-1);
        pool.impact(&world, &req, 0);
        assert_eq!(pool.draw_order().next().unwrap().life_ms, Some(20000));
    }

    #[test]
    fn nomarks_and_undrawn_soups_take_no_marks() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let raw = vcod_common::testing::stock_file(&fs, "maps/mp/mp_carentan.bsp");
        let bsp = vcod_common::bsp::parse(&raw).unwrap();
        let all = MarkWorld::build(&bsp, |_| true);
        let none = MarkWorld::build(&bsp, |_| false);
        // the chunk boxes skip only triangles the box test skips: the same
        // fragments as with boxes that never skip
        let mut wide = MarkWorld::build(&bsp, |_| true);
        wide.world
            .chunks
            .fill((Vec3::splat(f32::MIN), Vec3::splat(f32::MAX)));
        let mut frags = 0;
        for soup in bsp.soups[..bsp.models[0].num_soups as usize]
            .iter()
            .step_by(7)
        {
            let v = bsp.verts[soup.first_vertex as usize];
            for radius in [4.0, 32.0] {
                let mut req = request(Vec3::from_array(v.pos), radius);
                req.dir = Vec3::from_array(v.normal);
                let [got, wide] = [&all, &wide].map(|w| {
                    let marks = place(w, &req, 0).into_iter();
                    marks.flat_map(|m| m.pieces).collect::<Vec<_>>()
                });
                assert_eq!(got, wide);
                frags += got.len();
            }
        }
        assert!(frags > 1000, "{frags}");
        assert!(!all.world.tris.is_empty());
        assert!(none.world.tris.is_empty());
        let world_soups = bsp.models[0].num_soups as usize;
        assert!(all.world.list.len() < world_soups, "nomarks soups dropped");
    }
}
