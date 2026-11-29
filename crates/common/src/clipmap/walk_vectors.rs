//! `cod4_lnxded`'s whole position test, `CM_Trace` on model 0 with the
//! start at the end, run by tools/re/x87emu.py on generated clip maps
//! (cod4-collision.md 3.3), read back through [`ClipMap::trace_as`].

use glam::Vec3;

use super::{
    BrushNode, CBrush, CLeaf, CNode, CPlane, ClipMap, ClipTrace, CollAabbTree, CollPartition,
    IndexedMesh, TraceFloats,
};

const VECTORS: &str = include_str!("../../../cod4/tests/fixtures/clip/postest-walk-1.7-server.txt");

/// The fraction's bits, `startsolid`, `allsolid`, contents, surface flags,
/// material and `walkable`.
type Out = (u32, bool, bool, u32, u32, i64, bool);

struct Case {
    line: &'static str,
    map: ClipMap,
    start: Vec3,
    mins: Vec3,
    maxs: Vec3,
    mask: u32,
    want: Out,
}

struct Tokens<'a>(std::str::SplitWhitespace<'a>);

impl Tokens<'_> {
    fn next(&mut self) -> &str {
        self.0.next().expect("a token")
    }
    fn int<T: std::str::FromStr>(&mut self) -> T
    where
        T::Err: std::fmt::Debug,
    {
        self.next().parse().unwrap()
    }
    fn float(&mut self) -> f32 {
        f32::from_bits(u32::from_str_radix(self.next(), 16).unwrap())
    }
    fn vec(&mut self) -> Vec3 {
        Vec3::new(self.float(), self.float(), self.float())
    }
    /// A section's tag and count.
    fn section(&mut self, tag: &str) -> usize {
        assert_eq!(self.next(), tag);
        self.int()
    }
}

fn out(t: &mut Tokens) -> Out {
    let flag = |s: &str| s == "1";
    (
        u32::from_str_radix(t.next(), 16).unwrap(),
        flag(t.next()),
        flag(t.next()),
        t.int(),
        t.int(),
        t.int(),
        flag(t.next()),
    )
}

/// `CMod_LoadPlanes`' type and sign bits.
fn plane(normal: Vec3, dist: f32) -> CPlane {
    let kind = (0..3).find(|&k| normal[k] == 1.0).unwrap_or(3) as u8;
    let signbits = (0..3).filter(|&k| normal[k] < 0.0).map(|k| 1u8 << k).sum();
    CPlane {
        normal,
        dist,
        kind,
        signbits,
    }
}

fn case(line: &'static str) -> Case {
    let (ins, outs) = line.split_once(" -> ").unwrap();
    let mut t = Tokens(ins.split_whitespace());
    assert_eq!(t.next(), "walk");
    let (start, mins, maxs) = (t.vec(), t.vec(), t.vec());
    let mask = t.int();
    let n = t.section("P");
    let planes = (0..n).map(|_| plane(t.vec(), t.float())).collect();
    let n = t.section("N");
    let nodes = (0..n)
        .map(|_| CNode {
            plane: t.int(),
            children: [t.int(), t.int()],
        })
        .collect();
    let n = t.section("L");
    let leafs = (0..n)
        .map(|_| CLeaf {
            first_aabb: t.int(),
            aabb_count: t.int(),
            brush_contents: t.int(),
            terrain_contents: t.int(),
            mins: t.vec(),
            maxs: t.vec(),
            brush_node: t.int(),
        })
        .collect();
    let n = t.section("BN");
    let brush_nodes = (0..n)
        .map(|_| {
            let (axis, count, contents): (u8, i16, u32) = (t.int(), t.int(), t.int());
            let (dist, clearance) = (t.float(), t.float());
            let children = [t.int(), t.int()];
            let first = t.int();
            if count > 0 {
                BrushNode::Leaf {
                    first,
                    count: count as u16,
                    contents,
                }
            } else {
                BrushNode::Split {
                    axis,
                    dist,
                    clearance,
                    straddlers: count < 0,
                    children,
                    contents,
                }
            }
        })
        .collect();
    let n = t.section("BL");
    let leaf_brush_list = (0..n).map(|_| t.int()).collect();
    let n = t.section("BR");
    let brushes = (0..n)
        .map(|_| {
            let (mins, maxs, contents) = (t.vec(), t.vec(), t.int());
            let sides = t.int::<usize>();
            CBrush {
                mins,
                maxs,
                contents,
                sides: (0..sides).map(|_| (t.int(), 0)).collect(),
                axial_material: [[0; 3]; 2],
            }
        })
        .collect();
    let n = t.section("M");
    let materials = (0..n).map(|_| (t.int(), t.int())).collect();
    let n = t.section("A");
    let aabbs = (0..n)
        .map(|_| CollAabbTree {
            origin: t.vec(),
            half_size: t.vec(),
            material: t.int(),
            child_count: t.int(),
            child_or_partition: t.int(),
        })
        .collect();
    let n = t.section("PT");
    let partitions = (0..n)
        .map(|_| CollPartition {
            unused: 0,
            tri_count: t.int(),
            border_count: 0,
            first_tri: t.int(),
            first_border: 0,
        })
        .collect();
    let n = t.section("V");
    let verts = (0..n).map(|_| t.vec()).collect();
    let n = t.section("T");
    let tris: Vec<[u16; 3]> = (0..n).map(|_| [t.int(), t.int(), t.int()]).collect();
    assert!(t.0.next().is_none(), "{line}");
    let walkable = vec![0; tris.len() * 3 / 8 + 1];
    let map = ClipMap {
        planes,
        nodes,
        leafs,
        brush_nodes,
        leaf_brush_list,
        brushes,
        materials,
        verts: Vec::new(),
        edges: Vec::new(),
        tris: Vec::new(),
        borders: Vec::new(),
        partitions,
        aabbs,
        indexed: Some(IndexedMesh {
            verts,
            tris,
            walkable,
        }),
        reach: Default::default(),
    };
    let outs = outs.split(" | ").next().unwrap();
    let want = out(&mut Tokens(outs.split_whitespace()));
    Case {
        line,
        map,
        start,
        mins,
        maxs,
        mask,
        want,
    }
}

fn run(c: &Case, floats: TraceFloats) -> Out {
    let t: ClipTrace = c
        .map
        .trace_as(floats, c.start, c.start, c.mins, c.maxs, c.mask);
    (
        t.fraction.to_bits(),
        t.startsolid,
        t.allsolid,
        t.contents,
        t.surface_flags,
        t.material.map_or(-1, i64::from),
        t.walkable,
    )
}

fn cases() -> Vec<Case> {
    VECTORS
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(case)
        .collect()
}

/// Every case leaves the trace the server's position test leaves at its
/// 64 bits, through its leaves, brushes and triangles.
#[test]
fn the_servers_position_walk_answers_as_cod4_lnxded() {
    let (mut brush, mut tri, mut clear) = (0, 0, 0);
    for c in cases() {
        let got = run(&c, TraceFloats::Cod4Server);
        assert_eq!(got, c.want, "{}", c.line);
        match (got.1, got.5) {
            (false, _) => clear += 1,
            (true, -1) => brush += 1,
            (true, _) => tri += 1,
        }
    }
    assert!(
        brush >= 20 && tri >= 10 && clear >= 20,
        "{brush} in brushes, {tri} in triangles, {clear} clear"
    );
}

/// CoD2's walk in its place parts from some: the vectors tell the two
/// apart.
#[test]
fn cod2s_position_walk_parts_from_the_servers() {
    let parted = cases()
        .iter()
        .filter(|c| run(c, TraceFloats::Cod2) != c.want)
        .count();
    assert!(parted > 0);
}

/// cod4_lnxded's `CM_CullBox` at the head of its trace walk (`tcull`) and
/// its position walk (`pcull`), run likewise on generated nodes.
const CULLS: &str = include_str!("../../../cod4/tests/fixtures/clip/cull-1.7-server.txt");

/// Each node is culled or let through as the server's walk does at its 64
/// bits.
#[test]
fn the_servers_cull_answers_as_cod4_lnxded() {
    // Any map: the cull reads the sweep alone.
    let map = cases().swap_remove(0).map;
    let mut runs = [[0usize; 2]; 2];
    for line in CULLS.lines().filter(|l| !l.starts_with('#')) {
        let (ins, out) = line.split_once(" -> ").unwrap();
        let mut t = Tokens(ins.split_whitespace());
        let still = match t.next() {
            "tcull" => false,
            "pcull" => true,
            k => panic!("kind {k}"),
        };
        let (mid, hd, ha, hb, origin, half) =
            (t.vec(), t.vec(), t.vec(), t.vec(), t.vec(), t.vec());
        let cross = t.next() == "1";
        let want = out.starts_with('1');
        let mut sw =
            super::trace::Sweep::new(mid, mid, Vec3::ZERO, Vec3::ZERO, 0, TraceFloats::Cod4Server);
        sw.mid = mid;
        sw.half_sweep = hd;
        sw.half_sweep_abs = ha;
        sw.half_box = hb;
        sw.cull_by_axes = !cross;
        let mut got = None;
        map.with_cx(sw, |cx, _| {
            got = Some(cx.cull_box_server(origin, half, still));
        });
        assert_eq!(got, Some(want), "{line}");
        runs[usize::from(still)][usize::from(want)] += 1;
    }
    assert!(runs.iter().flatten().all(|&n| n >= 20), "{runs:?}");
}
