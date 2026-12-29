//! Worlds 0 and 1's bodies as `Phys_ObjCreate` and its collision build
//! them (`vcod_cod4::ode::obj`, cod4-gsc.md 3.6.3), and what the stock
//! zones hand that build. `COD4_DIR` unset passes vacuously.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use vcod_cod4::assets::Assets;
use vcod_cod4::ode::geom::Geom;
use vcod_cod4::ode::obj::{Presets, part_models};
use vcod_cod4::ode::phys::{PhysWorld, WorldId};
use vcod_cod4::ode::world::{BodyId, PhysDvars};
use vcod_cod4::testing::{cod4_install, zone};
use vcod_cod4::walk::{Keep, walk};
use vcod_cod4::zone::Zone;

use crate::phys_ab::{New, STARTUP, cases, dynents_of, take};

/// By what 0x5a5710 makes of each: nothing takes 0x5a55f0's cylinder on a type but 1 and 4.
#[test]
fn the_stock_zones_phys_geoms_are_brushes_boxes_and_cylinders() {
    let Some(install) = cod4_install() else {
        return;
    };
    let paths = install.zones("english").unwrap();
    let next = Mutex::new(paths.iter());
    // By model name: one zone's copy stands for every zone's.
    let models: Mutex<BTreeMap<String, Vec<String>>> = Mutex::default();
    let threads = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(4);
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                loop {
                    let Some(path) = next.lock().unwrap().next() else {
                        break;
                    };
                    let z = Zone::open_path(path).unwrap();
                    let a = walk(z, Keep::None).unwrap().assets;
                    for m in a.xmodels.iter().filter(|m| !m.name.starts_with(',')) {
                        let Some(list) = &m.phys_geoms else { continue };
                        let k = list.geoms.iter().map(|g| match g.brush {
                            Some(_) => format!("brush type {}", g.kind),
                            None => format!("type {}", g.kind),
                        });
                        models.lock().unwrap().insert(m.name.clone(), k.collect());
                    }
                }
            });
        }
    });
    let models = models.into_inner().unwrap();
    let (mut kinds, mut lens) = (
        BTreeMap::<&str, usize>::new(),
        BTreeMap::<usize, usize>::new(),
    );
    for k in models.values() {
        *lens.entry(k.len()).or_default() += 1;
        for k in k {
            *kinds.entry(k).or_default() += 1;
        }
    }
    println!(
        "{} zones, {} models with physGeoms: geoms {kinds:?}, lists by length {lens:?}",
        paths.len(),
        models.len()
    );
    let want: BTreeMap<&str, usize> = [("brush type 0", 95), ("type 1", 72), ("type 4", 82)].into();
    assert_eq!(kinds, want);
    assert_eq!(
        lens,
        [(1, 175), (2, 10), (3, 10), (4, 2), (5, 2), (6, 1)].into()
    );
}

fn f(w: u32) -> f32 {
    f32::from_bits(w)
}

/// The words a geom holds from +4 as 0x5a9790 and its class's creator
/// leave them, by byte offset; the pointers (+0x10 the body's, the inner
/// geom's, the brush's) are checked apart.
fn geom_words(g: &Geom, on_body: bool) -> Vec<(usize, u32)> {
    // +4, the geom's class
    let class = match g {
        Geom::Box { .. } => 1,
        Geom::Transform(_) => 6,
        Geom::Brush { .. } => 12,
        Geom::Cylinder { .. } => 13,
        Geom::Capsule { .. } => 14,
    };
    let mut v = vec![(4, class), (8, 0xf), (0x14, 0)];
    v.extend((0x2c..0x44).step_by(4).map(|o| (o, 0)));
    v.extend([(0x44, u32::MAX), (0x48, u32::MAX)]);
    if !on_body {
        v.push((0x10, 0));
    }
    fn fl(o: usize, x: &[f32]) -> impl Iterator<Item = (usize, u32)> + '_ {
        x.iter()
            .enumerate()
            .map(move |(k, x)| (o + 4 * k, x.to_bits()))
    }
    match g {
        Geom::Box { sides } => v.extend(fl(0x4c, sides)),
        Geom::Brush { offset, .. } => v.extend(fl(0x50, offset)),
        Geom::Cylinder {
            direction,
            radius,
            half_height,
        } => {
            v.push((0x4c, *direction as u32));
            v.extend(fl(0x50, &[*radius, *half_height]));
        }
        Geom::Transform(t) => {
            v.extend([(0x50, 1), (0x54, 0)]);
            for (i, row) in t.r.iter().enumerate() {
                v.extend(fl(0x58 + 0x10 * i, row));
                v.push((0x64 + 0x10 * i, 0));
            }
            v.extend(fl(0x88, &t.pos));
            // the final rotation the ctor sets to the identity, its first
            // word cleared by the frame's position written as four words
            let id = [0.0f32, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];
            v.extend(fl(0x94, &id));
        }
        Geom::Capsule { .. } => unreachable!("worlds 0 and 1 make no capsule"),
    }
    v
}

/// Where `got` differs from the capture, as readable lines.
fn diffs(c: &New, pw: &PhysWorld, id: BodyId) -> Vec<String> {
    let mut out = Vec::new();
    let mut cmp = |what: &str, k: usize, want: u32, got: u32| {
        if want != got {
            out.push(format!(
                "{what}[{k:#x}] retail {want:08x} ({}) port {got:08x} ({})",
                f(want),
                f(got)
            ));
        }
    };
    let b = pw.world.body(id);
    // dMass: mass, c[4], I[12], the pads 0
    let mut mass = [0u32; 17];
    mass[0] = b.mass.mass.to_bits();
    for k in 0..3 {
        mass[1 + k] = b.mass.c[k].to_bits();
        for j in 0..3 {
            mass[5 + 4 * k + j] = b.mass.i[k][j].to_bits();
        }
    }
    for (k, (&want, got)) in c.parts["mass"].iter().zip(mass).enumerate() {
        cmp("mass", k, want, got);
    }
    let mut inv: Vec<u32> = Vec::new();
    for row in &b.inv_i {
        inv.extend(row.iter().map(|x| x.to_bits()));
        inv.push(0);
    }
    inv.push(b.inv_mass.to_bits());
    for (k, (&want, got)) in c.parts["inv"].iter().zip(inv).enumerate() {
        cmp("inv", k, want, got);
    }
    let o = pw.obj(id).unwrap();
    for k in 0..3 {
        cmp("user", 4 * k, c.user[k], o.offset[k].to_bits());
    }
    cmp("user", 0x40, c.user[16], o.sound as u32);
    cmp("user", 0x44, c.user[17], o.obj.friction.to_bits());
    cmp("user", 0x48, c.user[18], o.obj.bounce.to_bits());
    cmp("user", 0x4c, c.user[19], o.obj.state as u32);
    cmp("geoms", 0, 1, o.geoms.len() as u32);
    let Some(g) = o.geom() else { return out };
    // a class the capture has no inner or brush line for reads as zeros
    let word = |v: &[u32], k: usize| v.get(k).copied().unwrap_or(0);
    for (off, want) in geom_words(g, true) {
        cmp("geom", off, c.geom[off / 4], want);
    }
    let no_body = c.geom[4] == 0;
    match g {
        Geom::Transform(t) => {
            for (off, want) in geom_words(&t.inner, false) {
                cmp("inner", off, word(&c.inner, off / 4), want);
            }
            for off in [0x18, 0x1c] {
                cmp("inner", off, c.geom[off / 4], word(&c.inner, off / 4));
            }
        }
        Geom::Brush { brush, .. } => {
            for k in 0..3 {
                cmp("brush", 4 * k, word(&c.brush, k), brush.mins[k].to_bits());
                cmp(
                    "brush",
                    0x10 + 4 * k,
                    word(&c.brush, 4 + k),
                    brush.maxs[k].to_bits(),
                );
            }
        }
        _ => {}
    }
    if no_body {
        out.push("geom +0x10: no body".into());
    }
    out
}

/// cod4-gsc.md 3.6.3.
#[test]
fn fixture_bodies_build_word_for_word() {
    if cod4_install().is_none() {
        return;
    }
    // the last zone loaded has the highest priority
    let startup: Vec<Arc<Assets>> = STARTUP.iter().rev().map(|n| zone(n).unwrap()).collect();
    let refs: Vec<&Assets> = startup.iter().map(|a| &**a).collect();
    // the takes left out put the frag's bodies off their dynamic entities
    let placed = ["shards", "edges", "threshold"];
    for case in cases() {
        if placed.iter().any(|p| case.file.starts_with(p)) {
            continue;
        }
        let map = zone(case.map).unwrap();
        let zones: Vec<&Assets> = std::iter::once(&*map).chain(refs.iter().copied()).collect();
        let parts = part_models(&zones, &Presets::of(&zones));
        let defs = vcod_cod4::dynent::defs(&map, &refs);
        let t = take(case.file);
        let dynent = t.world == 0;
        let dynents = if dynent {
            dynents_of(&t, &defs)
        } else {
            Vec::new()
        };
        for (i, (n, pin)) in t.news.iter().zip(&case.models).enumerate() {
            let m = if dynent {
                assert_eq!(&dynents[i].model, pin, "{} body {}", case.file, n.id);
                dynents[i].body.as_ref().unwrap()
            } else {
                &parts[pin]
            };
            let mut pw = PhysWorld::new(if dynent { WorldId::Dynent } else { WorldId::Fx });
            let (pos, axes) = n.pose();
            let id = pw
                .create_from(m, pos, &axes, dynent, &PhysDvars::default())
                .unwrap();
            let d = diffs(n, &pw, id);
            assert!(d.is_empty(), "{} body {}: {d:#?}", case.file, n.id);
        }
    }
}
