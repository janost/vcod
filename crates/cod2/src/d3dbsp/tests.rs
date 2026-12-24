//! Synthetic files: record decoding and the validation errors.

use super::*;

/// Builds a file from per-lump byte blobs.
#[derive(Clone)]
struct Map {
    lumps: Vec<Vec<u8>>,
}

fn le(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|w| w.to_le_bytes()).collect()
}

fn f(x: f32) -> u32 {
    x.to_bits()
}

impl Map {
    /// The smallest map that passes: one material, plane, brush, surface
    /// (one triangle), node, two leafs, model, a PVS and an entity string.
    fn minimal() -> Self {
        let mut lumps = vec![Vec::new(); LUMP_COUNT];
        let mut mat = vec![0u8; 72];
        mat[..6].copy_from_slice(b"caulk\0");
        mat[0x40..0x44].copy_from_slice(&0x80u32.to_le_bytes());
        mat[0x44..0x48].copy_from_slice(&0x2000_0005u32.to_le_bytes());
        lumps[lump::MATERIALS] = mat;
        lumps[lump::PLANES] = le(&[f(0.0), f(0.0), f(1.0), f(8.0)]);
        // Six axial sides then one plane side.
        let mut sides = Vec::new();
        for b in [-1.0f32, 1.0, -2.0, 2.0, -3.0, 3.0] {
            sides.extend(le(&[f(b), 0]));
        }
        sides.extend(le(&[0, 0]));
        lumps[lump::BRUSH_SIDES] = sides;
        lumps[lump::BRUSHES] = [7i16.to_le_bytes(), 0i16.to_le_bytes()].concat();
        let mut surf = Vec::new();
        surf.extend(0i16.to_le_bytes());
        surf.extend(NO_LIGHTMAP.to_le_bytes());
        surf.extend(0i32.to_le_bytes());
        surf.extend(3u16.to_le_bytes());
        surf.extend(3u16.to_le_bytes());
        surf.extend(0i32.to_le_bytes());
        lumps[lump::SURFACES] = surf;
        let mut verts = Vec::new();
        for k in 0..3 {
            let mut v = vec![0u8; 68];
            v[0..4].copy_from_slice(&(k as f32).to_le_bytes());
            v[0x18..0x1c].copy_from_slice(&[1, 2, 3, 4]);
            v[0x2c..0x30].copy_from_slice(&1.0f32.to_le_bytes());
            v[0x3c..0x40].copy_from_slice(&1.0f32.to_le_bytes());
            verts.extend(v);
        }
        lumps[lump::VERTS] = verts;
        lumps[lump::INDICES] = [0u16, 1, 2].iter().flat_map(|i| i.to_le_bytes()).collect();
        // Node 0: plane 0, children leaf 1 and leaf 1.
        lumps[lump::NODES] = le(&[0, -2i32 as u32, -2i32 as u32, 0, 0, 0, 0, 0, 0]);
        let mut leafs = le(&[-1i32 as u32, 0, 0, 0, 0, 0, -1i32 as u32, 0, 0]);
        leafs.extend(le(&[0, 0, 0, 0, 0, 1, -1i32 as u32, 0, 0]));
        lumps[lump::LEAFS] = leafs;
        lumps[lump::LEAF_BRUSHES] = le(&[0]);
        lumps[lump::MODELS] = le(&[
            f(-1.0),
            f(-2.0),
            f(-3.0),
            f(1.0),
            f(2.0),
            f(3.0),
            0,
            1,
            0,
            0,
            0,
            1,
        ]);
        lumps[lump::VISIBILITY] = le(&[1, 8, 1, 0]);
        lumps[lump::ENTITIES] = b"{\n\"classname\" \"worldspawn\"\n}\n\0".to_vec();
        Self { lumps }
    }

    fn bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend(MAGIC);
        out.extend(VERSION.to_le_bytes());
        let mut at = HEADER_BYTES as u32;
        for l in &self.lumps {
            let off = if l.is_empty() { 0 } else { at };
            out.extend(le(&[l.len() as u32, off]));
            at += l.len() as u32;
        }
        for l in &self.lumps {
            out.extend(l);
        }
        out
    }

    fn with(mut self, i: usize, b: Vec<u8>) -> Self {
        self.lumps[i] = b;
        self
    }

    fn parse(&self) -> Result<D3dBsp> {
        D3dBsp::parse(&self.bytes())
    }
}

/// The minimal map in a cell whose occluder has two planes that straddle
/// `EYE`, three vertices from slot 1 on, and `edge`.
fn occluded(edge: [u8; 4]) -> Map {
    let m = Map::minimal();
    let mut leafs = m.lumps[lump::LEAFS].clone();
    let cell = leafs.len() - 12;
    leafs[cell..cell + 4].copy_from_slice(&0i32.to_le_bytes());
    let planes = le(&[f(0.0), f(0.0), f(1.0), f(8.0), 0, 0, f(-1.0), f(-8.0)]);
    let verts = le(&[0, 0, 0, 0, 0, 0, f(9.0), 0, 0, 0, f(9.0), 0]);
    m.with(lump::LEAFS, leafs)
        .with(lump::PLANES, planes)
        .with(lump::PORTAL_VERTS, verts)
        .with(lump::OCCLUDERS, le(&[0, 1 << 16 | 2, 0, 1, 3]))
        .with(lump::OCCLUDER_PLANES, le(&[0, 1]))
        .with(lump::OCCLUDER_EDGES, edge.to_vec())
        .with(lump::OCCLUDER_INDICES, vec![0, 0])
        .with(lump::AABB_TREES, le(&[0, 1, 0]))
        .with(lump::CELLS, le(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]))
}

const EYE: glam::Vec3 = glam::Vec3::new(1.0, 2.0, 64.0);

/// The world's visibility from [`EYE`], as a frame asks it.
fn look(b: &D3dBsp) -> vcod_common::vis::Visible {
    use vcod_common::vis::{Frustum, WorldVis};
    let frustum = Frustum::from_view_proj(glam::Mat4::IDENTITY);
    WorldVis::build(&crate::world::from_bsp(b)).visible(EYE, &frustum, None)
}

fn err(m: &Map) -> String {
    format!("{:#}", m.parse().unwrap_err())
}

#[test]
fn minimal_map_decodes() {
    let b = Map::minimal().parse().unwrap();
    assert_eq!(b.materials[0].name, "caulk");
    assert_eq!(b.materials[0].surface_flags, 0x80);
    assert_eq!(b.planes[0].normal, Vec3::Z);
    assert_eq!(b.planes[0].dist, 8.0);
    assert_eq!(b.brushes[0].num_sides, 7);
    assert_eq!(b.brush_sides[1].bound(), 1.0);
    let bx = b.brush_box(0);
    assert_eq!(bx.mins, [-1.0, -2.0, -3.0]);
    assert_eq!(bx.maxs, [1.0, 2.0, 3.0]);
    assert_eq!(bx.contents, 0x1);
    assert_eq!(b.surfaces[0].lightmap, NO_LIGHTMAP);
    assert_eq!(b.verts[2].xyz.x, 2.0);
    assert_eq!(b.verts[0].color, [1, 2, 3, 4]);
    assert_eq!(b.verts[0].tangent, Vec3::X);
    assert_eq!(b.verts[0].binormal, Vec3::Y);
    assert_eq!(b.indices, [0, 1, 2]);
    assert_eq!(b.nodes[0].children, [-2, -2]);
    assert_eq!(b.leafs[1].leaf_brush_count, 1);
    assert_eq!(b.leafs[1].cell, -1);
    assert_eq!(b.models[0].brush_count, 1);
    let vis = b.visibility.as_ref().unwrap();
    assert!(vis.sees(0, 0));
    assert!(!vis.sees(0, 1));
    assert_eq!(b.entities, "{\n\"classname\" \"worldspawn\"\n}\n");
    let clip = crate::map::clip_map(&b).unwrap();
    assert_eq!(clip.leaf_brush_list, [0, 0]);
    assert_eq!(clip.leafs[0].brush_node, 0);
    assert_eq!(clip.leafs[1].brush_node, 1);
    assert_eq!(clip.brush_nodes.len(), 2);
}

#[test]
fn collision_records_decode() {
    let mut tri = le(&[f(0.0), f(0.0), f(1.0), f(0.0)]);
    tri.extend(le(&[f(1.0), 0, 0, 0, 0, f(1.0), 0, 0]));
    tri.extend(le(&[0, 1, 2, -1i32 as u32, 0, -1i32 as u32]));
    let mut cverts = Vec::new();
    for k in 0..3 {
        cverts.extend(le(&[0, f(k as f32), 0, 0]));
    }
    let edge = le(&[
        0,
        f(1.0),
        f(2.0),
        f(3.0),
        0,
        0,
        f(1.0),
        0,
        f(1.0),
        0,
        f(1.0),
        0,
        0,
        f(4.0),
    ]);
    let border = le(&[f(1.0), 0, f(5.0), f(6.0), f(0.5), f(-1.0), f(10.0)]);
    let part = [vec![0, 0, 1, 1], le(&[0, 0])].concat();
    let mut aabb = le(&[0, 0, 0, f(1.0), f(1.0), f(1.0)]);
    aabb.extend([0, 0, 1, 0]);
    aabb.extend(le(&[1]));
    aabb.extend(le(&[0, 0, 0, f(1.0), f(1.0), f(1.0)]));
    aabb.extend([0, 0, 0, 0]);
    aabb.extend(le(&[0]));
    let b = Map::minimal()
        .with(lump::COLL_TRIS, tri)
        .with(lump::COLL_VERTS, cverts)
        .with(lump::COLL_EDGES, edge)
        .with(lump::COLL_BORDERS, border)
        .with(lump::COLL_PARTITIONS, part)
        .with(lump::COLL_AABB_TREES, aabb)
        .parse()
        .unwrap();
    assert_eq!(b.coll_tris[0].verts, [0, 1, 2]);
    assert_eq!(b.coll_tris[0].edges, [-1, 0, -1]);
    assert_eq!(b.coll_tris[0].svec, [1.0, 0.0, 0.0, 0.0]);
    assert_eq!(b.coll_verts[2].xyz, Vec3::new(2.0, 0.0, 0.0));
    assert_eq!(b.coll_edges[0].origin, Vec3::new(1.0, 2.0, 3.0));
    assert_eq!(b.coll_edges[0].axis, [Vec3::Z, Vec3::Y]);
    assert_eq!(b.coll_edges[0].dir, Vec3::X);
    assert_eq!(b.coll_edges[0].length, 4.0);
    assert_eq!(b.coll_borders[0].dist_eq, [1.0, 0.0, 5.0]);
    assert_eq!(b.coll_borders[0].length, 10.0);
    assert_eq!(
        b.coll_partitions[0],
        CollPartition {
            unused: 0,
            tri_count: 1,
            border_count: 1,
            first_tri: 0,
            first_border: 0
        }
    );
    assert_eq!(b.coll_aabb_trees[0].child_count, 1);
    assert_eq!(b.coll_aabb_trees[0].child_or_partition, 1);
    assert_eq!(b.coll_aabb_trees[1].half_size, Vec3::ONE);
}

#[test]
fn light_grid_and_lightmaps_decode() {
    let mut page = vec![0u8; LIGHTMAP_PAGE_BYTES];
    page[0x10_0000] = 7;
    page[0x30_0000 + 5] = 9;
    let mut surf = Map::minimal().lumps[lump::SURFACES].clone();
    surf[2..4].copy_from_slice(&0i16.to_le_bytes());
    let grid = [
        le(&[0x0020_0401]),
        vec![0x41, 0x0f],
        1u16.to_le_bytes().to_vec(),
    ]
    .concat();
    let colours: Vec<u8> = (0..48).collect();
    let b = Map::minimal()
        .with(lump::LIGHTMAPS, page)
        .with(lump::SURFACES, surf)
        .with(lump::LIGHT_GRID_ENTRIES, grid)
        .with(lump::LIGHT_GRID_COLOURS, colours)
        .parse()
        .unwrap();
    assert_eq!(b.lightmaps.len(), 1);
    assert_eq!(b.lightmaps[0].rgba[1][0], 7);
    assert_eq!(b.lightmaps[0].rgba[0].len(), 512 * 512 * 4);
    assert_eq!(b.lightmaps[0].sun.len(), 1024 * 1024);
    assert_eq!(b.lightmaps[0].sun[5], 9);
    assert_eq!(
        b.light_grid[0],
        LightGridEntry {
            key: 0x0020_0401,
            low: 0x41,
            occlusion_mask: 0x0f,
            colour: 1
        }
    );
    assert_eq!(b.light_grid_colours[1].rgb[2][7], 47);
}

#[test]
fn header_errors() {
    let good = Map::minimal().bytes();
    assert!(D3dBsp::parse(&good[..100]).is_err());
    let mut magic = good.clone();
    magic[0] = b'X';
    assert!(format!("{:#}", D3dBsp::parse(&magic).unwrap_err()).contains("magic"));
    let mut version = good.clone();
    version[4] = 59;
    assert!(format!("{:#}", D3dBsp::parse(&version).unwrap_err()).contains("version"));
    let mut past = good.clone();
    let o = 8 + 8 * lump::ENTITIES;
    past[o..o + 4].copy_from_slice(&1_000_000u32.to_le_bytes());
    assert!(format!("{:#}", D3dBsp::parse(&past).unwrap_err()).contains("past end"));
    let mut inside = good;
    inside[o + 4..o + 8].copy_from_slice(&4u32.to_le_bytes());
    assert!(format!("{:#}", D3dBsp::parse(&inside).unwrap_err()).contains("offset"));
}

#[test]
fn validation_errors() {
    let m = Map::minimal();
    let cases: Vec<(Map, &str)> = vec![
        (m.clone().with(lump::PLANES, vec![0; 15]), "funny lump size"),
        (m.clone().with(lump::MATERIALS, vec![]), "no materials"),
        (
            m.clone().with(
                lump::BRUSHES,
                [5i16, 0].iter().flat_map(|x| x.to_le_bytes()).collect(),
            ),
            "less than 6",
        ),
        (
            m.clone().with(
                lump::BRUSHES,
                [7i16, 3].iter().flat_map(|x| x.to_le_bytes()).collect(),
            ),
            "materialNum",
        ),
        (m.clone().with(lump::LEAF_BRUSHES, le(&[4])), "brushIndex"),
        (
            m.clone().with(
                lump::INDICES,
                [0u16, 1, 3].iter().flat_map(|i| i.to_le_bytes()).collect(),
            ),
            "index past",
        ),
        (
            m.clone()
                .with(lump::NODES, le(&[0, 5, -2i32 as u32, 0, 0, 0, 0, 0, 0])),
            "child 5",
        ),
        (m.clone().with(lump::VISIBILITY, le(&[2, 8, 1])), "lump 36"),
        (
            m.clone()
                .with(lump::LIGHTMAPS, vec![0; LIGHTMAP_PAGE_BYTES]),
            "lightmap pages",
        ),
        (
            m.clone().with(lump::COLL_TRIS, vec![0xff; 72]).with(
                lump::COLL_PARTITIONS,
                [vec![0, 0, 1, 0], le(&[1, 0])].concat(),
            ),
            "triangle run",
        ),
        (
            m.clone().with(lump::CULL_GROUP_INDICES, le(&[0])),
            "cull group index",
        ),
    ];
    for (map, want) in cases {
        let e = err(&map);
        assert!(e.contains(want), "want {want:?}, got {e:?}");
    }
    // A brush plane side out of range.
    let mut sides = m.lumps[lump::BRUSH_SIDES].clone();
    sides[48..52].copy_from_slice(&9u32.to_le_bytes());
    assert!(err(&m.clone().with(lump::BRUSH_SIDES, sides)).contains("plane 9"));
    // Leaf cluster past the PVS.
    let mut leafs = m.lumps[lump::LEAFS].clone();
    leafs[36..40].copy_from_slice(&3i32.to_le_bytes());
    assert!(err(&m.clone().with(lump::LEAFS, leafs)).contains("cluster 3"));
    // A render AABB tree whose children run off the lump.
    let cell = le(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    let tree = le(&[0, 0, 2]);
    let e = err(&m.with(lump::CELLS, cell).with(lump::AABB_TREES, tree));
    assert!(e.contains("leaves lump 22"), "{e}");
}

/// Cells that all name one deep render AABB tree validate in one pass over
/// it, not one walk per cell.
#[test]
fn cells_sharing_one_aabb_tree_validate_in_linear_time() {
    let n = 30_000u32;
    let tree: Vec<u32> = (0..n).flat_map(|i| [0, 0, u32::from(i + 1 < n)]).collect();
    let cells: Vec<u32> = (0..n).flat_map(|_| [0u32; 13]).collect();
    let m = Map::minimal()
        .with(lump::CELLS, le(&cells))
        .with(lump::AABB_TREES, le(&tree));
    let took = vcod_common::testing::fastest(|| {
        assert_eq!(m.parse().unwrap().cells.len(), n as usize);
    });
    assert!(took < std::time::Duration::from_secs(1), "{took:?}");
}

/// A node cycle, a node with two parents and a lump-34 node listed by two
/// parents are refused at parse, before any walker follows them.
#[test]
fn trees_that_are_not_trees_are_refused() {
    let m = Map::minimal();
    let node = |c0: i32, c1: i32| le(&[0, c0 as u32, c1 as u32, 0, 0, 0, 0, 0, 0]);
    let e = err(&m.clone().with(lump::NODES, node(0, -2)));
    assert!(e.contains("reached twice"), "{e}");
    let shared = [node(1, 1), node(-2, -2)].concat();
    let e = err(&m.clone().with(lump::NODES, shared));
    assert!(e.contains("reached twice"), "{e}");

    let mut tri = le(&[f(0.0), f(0.0), f(1.0), f(0.0)]);
    tri.extend(le(&[0; 8]));
    tri.extend(le(&[-1i32 as u32; 6]));
    let part = [vec![0, 0, 1, 0], le(&[0, 0])].concat();
    let aabb = |children: u8, first: u32| {
        let mut a = le(&[0, 0, 0, f(1.0), f(1.0), f(1.0)]);
        a.extend([0, 0, children, 0]);
        a.extend(le(&[first]));
        a
    };
    let with_aabbs = |trees: Vec<u8>| {
        m.clone()
            .with(lump::COLL_TRIS, tri.clone())
            .with(lump::COLL_PARTITIONS, part.clone())
            .with(lump::COLL_AABB_TREES, trees)
    };
    let tree = [aabb(2, 1), aabb(0, 0), aabb(0, 0)].concat();
    assert!(with_aabbs(tree).parse().is_ok());
    // node 0 lists 1 and 2, node 1 lists 2 again
    let dag = [aabb(2, 1), aabb(1, 2), aabb(0, 0)].concat();
    let e = err(&with_aabbs(dag));
    assert!(e.contains("two parents"), "{e}");
}

/// An occluder edge names two of the occluder's own planes and two of its
/// own vertices, a vertex by its lump slot's low byte; others are refused
/// before a frame indexes with them.
#[test]
fn an_occluder_edge_past_its_planes_or_vertices_is_refused() {
    let b = occluded([0, 1, 1, 3]).parse().unwrap();
    assert_eq!(look(&b).stats.occluders, 1);
    for edge in [[5, 0, 1, 1], [0, 2, 1, 1], [0, 1, 0, 1], [0, 1, 1, 4]] {
        let e = err(&occluded(edge));
        assert!(e.contains("occluder 0: edge"), "{edge:?}: {e}");
    }
}

/// The minimal map with an occluder, mutated, through the parse and what a
/// level builds off it first: the neutral world, its visibility, the clip
/// map and a trace.
#[test]
fn noise_never_panics() {
    let good = occluded([0, 1, 1, 3]).bytes();
    vcod_common::testing::fuzz("d3dbsp", &good, 2000, |b| {
        let Ok(bsp) = D3dBsp::parse(b) else {
            return;
        };
        look(&bsp);
        if let Ok(clip) = crate::map::clip_map(&bsp) {
            let (a, z) = (glam::Vec3::splat(-64.0), glam::Vec3::splat(64.0));
            clip.trace(a, z, glam::Vec3::splat(-15.0), glam::Vec3::splat(15.0), !0);
        }
    });
}

/// `CMod_LoadLeafs` keeps a leaf's collision AABB run as `u16` words and
/// its cluster as an `i16`; `CMod_LoadNodes` keeps each child as an `i16`.
/// Values past them are the loaders' errors (BUG-125).
#[test]
fn leaf_and_node_words_past_their_runtime_width_are_refused() {
    let leaf = |cluster: i32, first: u32, count: u32| {
        let mut l = le(&[-1i32 as u32, 0, 0, 0, 0, 0, -1i32 as u32, 0, 0]);
        l.extend(le(&[
            cluster as u32,
            0,
            first,
            count,
            0,
            1,
            -1i32 as u32,
            0,
            0,
        ]));
        l
    };
    let m = Map::minimal().with(lump::LEAFS, leaf(0, 0x1_0000, 0));
    assert!(
        err(&m).contains("firstCollAabbIndex exceeded"),
        "{}",
        err(&m)
    );
    let m = Map::minimal().with(lump::LEAFS, leaf(0, 0, 0x1_0000));
    assert!(err(&m).contains("collAabbCount exceeded"), "{}", err(&m));
    let m = Map::minimal()
        .with(lump::VISIBILITY, Vec::new())
        .with(lump::LEAFS, leaf(0x8000, 0, 0));
    assert!(err(&m).contains("cluster exceeded"), "{}", err(&m));
    let m = Map::minimal().with(
        lump::NODES,
        le(&[0, -2i32 as u32, 0x8000, 0, 0, 0, 0, 0, 0]),
    );
    assert!(err(&m).contains("children exceeded"), "{}", err(&m));
}

/// Records that each name the whole of one run: a load would copy or walk
/// the run once a record.
#[test]
fn refuses_records_that_share_one_run() {
    let m = Map::minimal();
    let four = |m: &Map, at: usize, record: &[u8], n: usize| m.clone().with(at, record.repeat(n));
    let surface = m.lumps[lump::SURFACES].clone();
    assert!(four(&m, lump::SURFACES, &surface, 4).parse().is_ok());
    let e = err(&four(&m, lump::SURFACES, &surface, 5));
    assert!(e.contains("surface indices overlap"), "{e}");
    let model = m.lumps[lump::MODELS].clone();
    let e = err(&four(&m, lump::MODELS, &model, 5));
    assert!(e.contains("model surfaces overlap"), "{e}");
    let leaf = m.lumps[lump::LEAFS][36..].to_vec();
    let e = err(&four(&m, lump::LEAFS, &leaf, 5));
    assert!(e.contains("leaf brushes overlap"), "{e}");
}

/// Leafs that each list one root over a wide tree: the root is listed a few
/// times, the tree under it would be walked once a leaf.
#[test]
fn refuses_leafs_that_share_one_collision_tree() {
    let map = |leafs: usize| {
        let mut trees = le(&[0, 0, 0, 0, 0, 0, 100 << 16, 1]);
        trees.extend(le(&[0; 8]).repeat(100));
        let leaf = le(&[0, 0, 0, 1, 0, 0, -1i32 as u32, 0, 0]);
        Map::minimal()
            .with(lump::COLL_TRIS, le(&[0; 18]))
            .with(lump::COLL_VERTS, le(&[0; 4]))
            .with(lump::COLL_EDGES, le(&[0; 14]))
            .with(lump::COLL_PARTITIONS, le(&[1 << 16, 0, 0]))
            .with(lump::COLL_AABB_TREES, trees)
            .with(lump::LEAFS, leaf.repeat(leafs))
    };
    map(4).parse().unwrap();
    let e = err(&map(5));
    assert!(e.contains("collision aabbs overlap"), "{e}");
}

#[test]
fn refuses_a_leaf_area_no_map_has() {
    let with_area = |area: i32| {
        let m = Map::minimal();
        let mut leafs = m.lumps[lump::LEAFS].clone();
        leafs[4..8].copy_from_slice(&area.to_le_bytes());
        m.with(lump::LEAFS, leafs)
    };
    assert!(with_area(255).parse().is_ok());
    let e = err(&with_area(100_000));
    assert!(e.contains("area 100000"), "{e}");
}
