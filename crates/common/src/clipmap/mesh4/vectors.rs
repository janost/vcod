use glam::Vec3;

use super::super::trace::Sweep;
use super::super::{CollBorder, IndexedMesh, MASK_PLAYERSOLID, TraceFloats};
use super::tests::map;
use super::{EdgeSweep, edge_kernel, edge_near};

/// iw3mp.exe's edge, corner, point, border and border sphere kernels run on
/// each case by tools/re/x87emu.py (doc 3).
const VECTORS: &str = include_str!("../../../../cod4/tests/fixtures/clip/kernels-1.7-client.txt");
/// cod4_lnxded's edge, border sphere and border kernels run likewise at 64
/// bits; a case whose trace differs at 53 bits carries that one too.
const SERVER_VECTORS: &str =
    include_str!("../../../../cod4/tests/fixtures/clip/kernels-1.7-server.txt");
/// Random cases of cod4_lnxded's edge, border sphere, border, point and
/// capsule triangle kernels that the 64-bit and the 53-bit runs answer
/// apart, and point hits whose `v0.x - start.x` is no float (doc 3.2).
const SERVER_RANDOM: &str =
    include_str!("../../../../cod4/tests/fixtures/clip/kernels-1.7-server-random.txt");

const KERNELS: [&str; 6] = ["edge", "vert", "point", "border", "bsph", "tcap"];

/// The edge kernel's code and the trace's fraction, normal (bits),
/// `startsolid` and `walkable`.
type Out = (Option<u32>, u32, [u32; 3], bool, bool);

struct Case<'a> {
    line: &'a str,
    kernel: usize,
    f: Vec<f32>,
    ints: Vec<u32>,
    want: Out,
    /// What the kernel leaves at 53 bits where that differs.
    want53: Option<Out>,
}

fn cases(text: &'static str) -> Vec<Case<'static>> {
    let float = |h: &str| f32::from_bits(u32::from_str_radix(h, 16).unwrap());
    let flag = |s: &str| match s {
        "0" => false,
        "1" => true,
        _ => panic!("flag {s}"),
    };
    let mut out = Vec::new();
    for line in text.lines().filter(|l| !l.starts_with('#')) {
        let (ins, outs) = line.split_once(" -> ").unwrap();
        let ins: Vec<&str> = ins.split(' ').collect();
        let kernel = KERNELS.iter().position(|&k| k == ins[0]).unwrap();
        let n_ints = if matches!(ins[0], "vert" | "tcap") {
            2
        } else {
            1
        };
        let (fs, is) = ins[1..].split_at(ins.len() - 1 - n_ints);
        let left = |outs: &str| -> Out {
            let o: Vec<&str> = outs.split(' ').collect();
            let code = (o[0] != "-").then(|| o[0].parse().unwrap());
            let b = |i: usize| u32::from_str_radix(o[i], 16).unwrap();
            (code, b(1), [b(2), b(3), b(4)], flag(o[5]), flag(o[6]))
        };
        let (outs, at53) = match outs.split_once(" | ") {
            Some((o, a)) => (o, Some(left(a))),
            None => (outs, None),
        };
        out.push(Case {
            line,
            kernel,
            f: fs.iter().map(|h| float(h)).collect(),
            ints: is.iter().map(|s| s.parse().unwrap()).collect(),
            want: left(outs),
            want53: at53,
        });
    }
    out
}

/// Runs one case through the client's kernel, or the server's in its
/// place, on the trace work and trace the case names.
fn run(c: &Case, client: bool) -> Out {
    let f = &c.f;
    let v = |i: usize| Vec3::new(f[i], f[i + 1], f[i + 2]);
    let border = || CollBorder {
        dist_eq: [f[0], f[1], f[2]],
        z_base: f[3],
        z_slope: f[4],
        start: f[5],
        length: f[6],
    };
    // start, sweep, |sweep|, |sweep|^2, radius, sphere_z, fraction
    let (start, sweep, len, len2, radius, sphere_z, fraction) = match KERNELS[c.kernel] {
        "edge" => (Vec3::ZERO, v(9), 0.0, 0.0, f[12], 0.0, f[13]),
        "vert" => (Vec3::ZERO, v(6), 0.0, f[9], f[10], 0.0, f[11]),
        "point" => (v(9), v(12), 0.0, 0.0, 0.0, 0.0, f[15]),
        "border" => (v(7), v(10), f[13], f[14], f[15], f[16], f[17]),
        "bsph" => (v(7), v(10), 0.0, f[13], f[14], f[15].abs(), f[16]),
        "tcap" => (v(9), v(12), f[15], f[16], f[17], f[18], f[19]),
        k => panic!("kernel {k}"),
    };
    let floats = if client {
        TraceFloats::Cod4Client
    } else {
        TraceFloats::Cod4Server
    };
    let mut sw = Sweep::new(
        start,
        start + sweep,
        Vec3::ZERO,
        Vec3::ZERO,
        MASK_PLAYERSOLID,
        floats,
    );
    sw.start = start;
    sw.sweep = sweep;
    sw.sweep_len = len;
    sw.sweep_len2 = len2;
    sw.radius = radius;
    sw.sphere_z = sphere_z;
    let mut code = None;
    let tr = map().with_cx(sw, |cx, tr| {
        tr.fraction = fraction;
        tr.walkable = *c.ints.last().unwrap() != 0;
        match KERNELS[c.kernel] {
            "edge" => {
                let r = if client {
                    cx.sweep_edge_client(v(0), v(3), v(6), tr)
                } else {
                    cx.sweep_edge(v(0), v(3), v(6), tr)
                };
                code = Some(match r {
                    EdgeSweep::Struck => 0,
                    EdgeSweep::Clear => 1,
                    EdgeSweep::Beyond(end) => 2 + end as u32,
                });
            }
            "vert" if client => cx.vertex_client(v(0), v(3), c.ints[0] != 0, tr),
            "vert" => cx.vertex4(v(0), v(3), c.ints[0] != 0, tr),
            "point" => {
                let mesh = IndexedMesh {
                    verts: vec![v(0), v(3), v(6)],
                    tris: vec![[0, 1, 2]],
                    walkable: vec![0; 4],
                };
                if client {
                    cx.point_tri_client(&mesh, 0, tr);
                } else {
                    cx.point_tri4(&mesh, 0, tr);
                }
            }
            "tcap" => {
                let mesh = IndexedMesh {
                    verts: vec![v(0), v(3), v(6)],
                    tris: vec![[0, 1, 2]],
                    walkable: vec![c.ints[0] as u8, 0, 0, 0],
                };
                if client {
                    cx.capsule_tri_client(&mesh, 0, tr);
                } else {
                    cx.capsule_tri4(&mesh, 0, tr);
                }
            }
            "border" if client => cx.capsule_border_client(&border(), tr),
            "border" => cx.capsule_border4(&border(), tr),
            "bsph" if client => cx.border_sphere_client(&border(), f[15], tr),
            "bsph" => cx.border_sphere(&border(), f[15], tr),
            _ => unreachable!(),
        }
    });
    let n = tr.normal.to_array().map(f32::to_bits);
    (code, tr.fraction.to_bits(), n, tr.startsolid, tr.walkable)
}

/// Every case leaves the trace retail's instructions leave, to the bit.
#[test]
fn the_client_kernels_answer_as_iw3mps() {
    let mut runs = [0usize; 5];
    for c in cases(VECTORS) {
        assert_eq!(run(&c, true), c.want, "{}", c.line);
        runs[c.kernel] += 1;
    }
    assert!(runs.iter().all(|&n| n >= 40), "{runs:?}");
}

/// The server's kernel in a client kernel's place parts from some of its
/// cases: the vectors tell the two float models apart.
#[test]
fn the_servers_kernels_part_from_iw3mps() {
    let mut parted = [0usize; 5];
    for c in cases(VECTORS) {
        if run(&c, false) != c.want {
            parted[c.kernel] += 1;
        }
    }
    assert!(parted.iter().all(|&n| n > 0), "{parted:?}");
}

/// The server's edge, border sphere and border kernels leave the trace
/// cod4_lnxded's leave at its 64 bits, to the bit.
#[test]
fn the_server_kernels_answer_as_cod4_lnxded() {
    let mut runs = [0usize; 6];
    for c in cases(SERVER_VECTORS) {
        assert_eq!(run(&c, false), c.want, "{}", c.line);
        runs[c.kernel] += 1;
    }
    assert!(runs[0] >= 40 && runs[3] >= 40 && runs[4] >= 40, "{runs:?}");
}

/// So do they on each random case the two precisions answer apart, and the
/// point sweep and the capsule's triangle arm on theirs.
#[test]
fn the_server_kernels_answer_as_cod4_lnxded_where_doubles_part() {
    let (mut runs, mut parted) = ([0usize; 6], [0usize; 6]);
    for c in cases(SERVER_RANDOM) {
        assert_eq!(run(&c, false), c.want, "{}", c.line);
        runs[c.kernel] += 1;
        parted[c.kernel] += usize::from(c.want53.is_some());
    }
    // edge, point, border, border sphere and the triangle arm
    for k in [0, 2, 3, 4, 5] {
        assert!(runs[k] > 0, "{runs:?}");
    }
    assert!(
        parted[0] >= 100 && parted[4] >= 40 && parted[5] >= 20,
        "{parted:?}"
    );
}

/// The edge kernel in doubles leaves the 53-bit run's trace on each case
/// where that parts from the 64-bit one: what the redo in `F80` is for.
#[test]
fn the_server_edge_kernel_in_doubles_answers_as_53_bits() {
    let mut parted = 0;
    for c in cases(SERVER_VECTORS) {
        let Some(want53) = c.want53.filter(|_| KERNELS[c.kernel] == "edge") else {
            continue;
        };
        let f = &c.f;
        let v = |i: usize| Vec3::new(f[i], f[i + 1], f[i + 2]);
        let (code, strike) = edge_kernel::<f64>(v(0), v(3), v(6), v(9), f[12], f[13]);
        let code = match code {
            EdgeSweep::Struck => 0,
            EdgeSweep::Clear => 1,
            EdgeSweep::Beyond(end) => 2 + end as u32,
        };
        let (fraction, normal, solid) = strike.map_or((f[13], Vec3::ZERO, false), |s| {
            (s.fraction, s.normal, s.startsolid.unwrap_or(false))
        });
        let n = normal.to_array().map(f32::to_bits);
        let got = (Some(code), fraction.to_bits(), n, solid, c.ints[0] != 0);
        assert_eq!(got, want53, "{}", c.line);
        parted += 1;
    }
    assert!(parted > 0);
}

struct Draw(u64);

impl Draw {
    /// Uniform in [0, 1).
    fn u(&mut self) -> f64 {
        (crate::rng::xorshift(&mut self.0) >> 11) as f64 / (1u64 << 53) as f64
    }
    /// Mostly floats in -k..k, some whole numbers for the ties.
    fn coord(&mut self, k: f64) -> f32 {
        let x = (self.u() * 2.0 - 1.0) * k;
        if self.u() < 0.2 {
            x.round() as f32
        } else {
            x as f32
        }
    }
    fn vec(&mut self, k: f64) -> Vec3 {
        Vec3::new(self.coord(k), self.coord(k), self.coord(k))
    }
    /// `v` with one axis kept, two, or all three.
    fn axial(&mut self, v: Vec3) -> Vec3 {
        let (p, keep) = (self.u(), (self.u() * 3.0) as usize);
        let mut a = v.to_array();
        for (i, c) in a.iter_mut().enumerate() {
            if (p < 0.35 && i != keep) || ((0.35..0.55).contains(&p) && i == keep) {
                *c = 0.0;
            }
        }
        if a == [0.0; 3] {
            v
        } else {
            Vec3::from_array(a)
        }
    }
}

/// Random edge sweeps, many of them near a boundary: axial edges and
/// sweeps, whole coordinates, a sphere at the reach or a hair off it, past
/// an end or entering at the trace's fraction, and each case again a few
/// float ulps off. Returns the kernel's inputs.
fn edge_cases(n: usize, seed: u64) -> Vec<(Vec3, Vec3, Vec3, Vec3, f32, f32)> {
    let mut g = Draw(seed);
    let mut out = Vec::with_capacity(n);
    while out.len() < n {
        let r = if g.u() < 0.3 {
            (1.0 + (g.u() * 15.0).floor()) as f32
        } else {
            (0.5 + g.u() * 15.5) as f32
        };
        let from = g.vec(40.0);
        let v = g.vec(40.0);
        let along = g.axial(v);
        let v = g.vec(60.0);
        let mut sweep = g.axial(v);
        if sweep == Vec3::ZERO {
            sweep = Vec3::new(5.0, -3.0, 2.0);
        }
        let reach = f64::from(r) + 0.125;
        let at = match (g.u() * 3.0) as u32 {
            0 => g.u() * 1.4 - 0.3,
            1 => g.u() * 0.1 - 0.05,
            _ => 0.95 + g.u() * 0.1,
        };
        let on = from.as_dvec3() - at * along.as_dvec3();
        let perp = along
            .as_dvec3()
            .cross(g.vec(10.0).as_dvec3())
            .normalize_or_zero();
        let d = match (g.u() * 4.0) as u32 {
            0 => g.u() * reach,
            1 => reach * (0.9 + 0.2 * g.u()),
            2 => reach * (1.0 + (g.u() - 0.5) * 1e-5),
            _ => g.u() * 2.0 * reach,
        };
        let target = on + d * perp;
        let t = match (g.u() * 4.0) as u32 {
            0 => g.u() * 0.45 - 0.4,
            1 => g.u(),
            2 => 0.9 + g.u() * 0.5,
            _ => (g.u() - 0.5) * 1e-4,
        };
        let sphere = (target - t * sweep.as_dvec3()).as_vec3();
        let limit = if g.u() < 0.6 { 1.0 } else { g.u() as f32 };
        for k in 0..4 {
            let mut sp = sphere;
            for _ in 0..k * k {
                sp.x = sp.x.next_up();
                sp.z = sp.z.next_down();
            }
            out.push((sp, from, along, sweep, r, limit));
        }
    }
    out.truncate(n);
    out
}

type EdgeBits = (EdgeSweep, Option<(u32, [u32; 3], Option<bool>)>);

fn edge_bits((code, strike): (EdgeSweep, Option<super::EdgeStrike>)) -> EdgeBits {
    let strike = strike.map(|s| {
        (
            s.fraction.to_bits(),
            s.normal.to_array().map(f32::to_bits),
            s.startsolid,
        )
    });
    (code, strike)
}

/// The edge kernel in doubles answers each random case as the kernel in
/// `F80` where its bounds hold, as the kernel in doubles does, and leaves
/// the rest to `F80`; doubles alone part from `F80` on some.
#[test]
fn the_edge_kernels_bounds_answer_as_f80() {
    use crate::x87::F80;
    let (mut parted, mut redone) = (0, 0);
    let cases = edge_cases(200_000, 0x9e37_79b9_7f4a_7c15);
    for &(sp, from, along, sweep, r, limit) in &cases {
        let want = edge_bits(edge_kernel::<F80>(sp, from, along, sweep, r, limit));
        let doubles = edge_bits(edge_kernel::<f64>(sp, from, along, sweep, r, limit));
        parted += usize::from(doubles != want);
        let Some(near) = edge_near(sp, from, along, sweep, r, limit) else {
            redone += 1;
            continue;
        };
        let got = edge_bits(near);
        assert_eq!(got, want, "{sp:?} {from:?} {along:?} {sweep:?} {r} {limit}");
        assert_eq!(got, doubles);
    }
    println!(
        "{} cases, {parted} part in doubles, {redone} redone",
        cases.len()
    );
    assert!(parted > 0);
}

/// The border sphere's ends and its corner answer each random case as in
/// `F80` where their bounds hold: axial borders, whole numbers, a corner
/// at the reach or a hair off it.
#[test]
fn the_border_kernels_bounds_answer_as_f80() {
    use super::super::CollBorder;
    use super::super::kept::{self, Bounded};
    use super::{border_ends, corner_kernel};
    use crate::x87::F80;
    let mut g = Draw(0x2545_f491_4f6c_dd1d);
    let (mut parted, mut cases) = (0, 0);
    let cos = |a: f64| a.cos() as f32;
    for (sp, v, _, sweep, r, limit) in edge_cases(100_000, 0x51_7cc1_b727_220a) {
        let len2 = (sweep.as_dvec3().length_squared()) as f32;
        let x_stored = g.u() < 0.5;
        let args = (sp, v, x_stored, sweep, len2, r, limit);
        let want = corner_kernel::<F80>(args.0, args.1, args.2, args.3, args.4, args.5, args.6);
        let got = kept::exact(
            || corner_kernel::<Bounded>(args.0, args.1, args.2, args.3, args.4, args.5, args.6),
            || want,
        );
        let bits = |h: Option<(f32, Vec3, bool)>| {
            h.map(|(f, n, s)| (f.to_bits(), n.to_array().map(f32::to_bits), s))
        };
        assert_eq!(bits(got), bits(want), "{args:?}");
        let doubles = corner_kernel::<f64>(args.0, args.1, args.2, args.3, args.4, args.5, args.6);
        parted += usize::from(bits(doubles) != bits(want));
        let a = match (g.u() * 3.0) as u32 {
            0 => (g.u() * 4.0).floor() * std::f64::consts::FRAC_PI_2,
            _ => g.u() * std::f64::consts::TAU,
        };
        let b = CollBorder {
            dist_eq: [cos(a), cos(a - std::f64::consts::FRAC_PI_2), g.coord(40.0)],
            z_base: g.coord(30.0),
            z_slope: if g.u() < 0.3 {
                0.0
            } else {
                (g.u() * 1.6 - 0.8) as f32
            },
            start: g.coord(40.0),
            length: if g.u() < 0.2 {
                (1.0 + (g.u() * 59.0).floor()) as f32
            } else {
                (1.0 + g.u() * 59.0) as f32
            },
        };
        let (dz, z) = (g.coord(30.0), g.coord(60.0));
        let want = border_ends::<F80>(&b, dz, z);
        let got = kept::exact(|| border_ends::<Bounded>(&b, dz, z), || want);
        let bits = |(e, a, z): ([Vec3; 2], Vec3, f32)| {
            (
                e.map(|v| v.to_array().map(f32::to_bits)),
                a.to_array().map(f32::to_bits),
                z.to_bits(),
            )
        };
        assert_eq!(bits(got), bits(want), "{b:?} {dz} {z}");
        parted += usize::from(bits(border_ends::<f64>(&b, dz, z)) != bits(want));
        cases += 2;
    }
    println!("{cases} cases, {parted} part in doubles");
    assert!(parted > 0);
}
