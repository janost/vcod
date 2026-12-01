//! `probe_scriptmodel.gsc` on ours against retail `cod2_lnxded` 1.3
//! (`crates/cod2/tests/fixtures/scriptmodel/sherman.txt`): a spawned
//! `script_model`'s collision met by `bulletTrace`, a surface at a time
//! (cod2-combat.md 2.4.2).

use std::rc::Rc;

use crate::game::cod2::Cod2Level;

const GSC: &str = include_str!("../../../cod2/tests/fixtures/scriptmodel/probe_scriptmodel.gsc");
const RETAIL: &str = include_str!("../../../cod2/tests/fixtures/scriptmodel/sherman.txt");

/// A probe float as the probe logs it: its IEEE bits, `-` for the sign.
fn bits(w: &str) -> f32 {
    let (neg, b) = match w.strip_prefix('-') {
        Some(b) => (true, b),
        None => (false, w),
    };
    let v = f32::from_bits(b.parse().expect("a float's bits"));
    if neg { -v } else { v }
}

/// One `PROBE strace` line: its phase and index, whether the model was hit,
/// the fraction, normal and position.
#[derive(Debug)]
struct Row(String, bool, f32, [f32; 3], [f32; 3]);

/// The `PROBE strace` lines; `smodel` names the model's entity.
fn traces(lines: &[&str]) -> Vec<Row> {
    let mut model = String::new();
    let mut out = Vec::new();
    for l in lines {
        let w: Vec<&str> = l.split_whitespace().collect();
        match w.get(1) {
            Some(&"smodel") => model = w[3].to_string(),
            Some(&"strace") => {
                let v = |i: usize| [bits(w[i]), bits(w[i + 1]), bits(w[i + 2])];
                let hit = w[4] != "-1";
                if hit {
                    assert_eq!(w[4], model, "{l}: the hit names the model");
                }
                out.push(Row(
                    format!("{} {}", w[2], w[3]),
                    hit,
                    bits(w[5]),
                    v(6),
                    v(9),
                ));
            }
            _ => {}
        }
    }
    out
}

/// A Sherman (24 surfaces) 300 over a mp_toujane spawn at yaw 0 and 90:
/// each segment that enters a later surface's bounds past an earlier
/// surface's hit stops where retail's walk stops it, not on the nearer
/// triangle a clip of every triangle at once finds; the two controls and
/// the world alone agree. Fractions within 2e-6, normals within 1e-4,
/// positions within 0.002.
#[test]
fn a_script_model_clips_surface_by_surface_like_retail() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    vcod_cod2::model::register();
    let mut cvars = crate::cvars::Cvars::new();
    cvars.set("developer", "1");
    let mut level = Cod2Level::load_with_script(
        Rc::new(fs),
        "mp_toujane",
        "probe_scriptmodel",
        (
            "maps/mp/gametypes/probe_scriptmodel".to_string(),
            GSC.to_string(),
        ),
        cvars,
        0,
    )
    .expect("load probe_scriptmodel");
    let mut now = 0;
    while now < 10_000
        && !level
            .rt
            .script_log()
            .iter()
            .any(|l| l.contains("PROBE sdone"))
    {
        now += 50;
        level.run_frame(now);
    }
    assert!(level.rt.aborts().is_empty(), "{:?}", level.rt.aborts());
    let ours: Vec<&str> = level
        .rt
        .script_log()
        .iter()
        .map(|l| l.trim())
        .filter(|l| l.starts_with("PROBE"))
        .collect();
    let retail: Vec<&str> = RETAIL.lines().filter(|l| !l.starts_with('#')).collect();
    let (ours, retail) = (traces(&ours), traces(&retail));
    assert_eq!(ours.len(), retail.len(), "the probe's traces");
    let near = |a: [f32; 3], b: [f32; 3], tol: f32| (0..3).all(|i| (a[i] - b[i]).abs() <= tol);
    let off: Vec<String> = ours
        .iter()
        .zip(&retail)
        .filter(|(o, r)| {
            o.0 != r.0
                || o.1 != r.1
                || (o.2 - r.2).abs() > 2e-6
                || !near(o.3, r.3, 1e-4)
                || !near(o.4, r.4, 0.002)
        })
        .map(|(o, r)| format!("ours {o:?}\nretail {r:?}"))
        .collect();
    assert!(off.is_empty(), "{}", off.join("\n"));
}
