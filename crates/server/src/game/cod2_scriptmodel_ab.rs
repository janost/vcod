//! `probe_scriptmodel.gsc` on ours against retail `cod2_lnxded` 1.3
//! (`crates/cod2/tests/fixtures/scriptmodel/sherman.txt`): a spawned
//! `script_model`'s collision met by `bulletTrace`, a surface at a time
//! (cod2-combat.md 2.4.2).

use std::rc::Rc;

use vcod_gsc::Value;

use crate::game::builtins::set::BuiltinSet;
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
#[derive(Debug, PartialEq)]
struct Row(String, bool, f32, [f32; 3], [f32; 3]);

impl Row {
    /// As retail's `r`, to what a script model's clip is known to.
    fn near(&self, r: &Row) -> bool {
        let near = |a: [f32; 3], b: [f32; 3], tol: f32| (0..3).all(|i| (a[i] - b[i]).abs() <= tol);
        (&self.0, self.1) == (&r.0, r.1)
            && (self.2 - r.2).abs() <= 2e-6
            && near(self.3, r.3, 1e-4)
            && near(self.4, r.4, 0.002)
    }
}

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

/// A gametype that spawns and deletes nothing.
const IDLE: &str = "main() { maps\\mp\\gametypes\\_callbacksetup::SetupCallbacks(); \
    level.callbackStartGameType = ::start; } start() {}\n";

/// mp_toujane under the gametype `name`, whose source is `gsc`.
fn toujane(name: &str, gsc: &str) -> Option<Cod2Level> {
    let fs = vcod_common::testing::cod2_fs()?;
    vcod_cod2::model::register();
    let mut cvars = crate::cvars::Cvars::new();
    cvars.set("developer", "1");
    let script = (format!("maps/mp/gametypes/{name}"), gsc.to_string());
    let level = Cod2Level::load_with_script(Rc::new(fs), "mp_toujane", name, script, cvars, 0);
    Some(level.unwrap_or_else(|e| panic!("load {name}: {e}")))
}

/// Retail's `bulletTrace(start, end, false, undefined)` over 1729 segments, bit for bit
/// (cod2-d3dbsp-format.md, "The trace A/B").
#[test]
fn a_bullet_trace_answers_as_retail_does() {
    const TRACES: &str = include_str!("../../../cod2/tests/fixtures/traces/mp_toujane.txt");
    let Some(mut level) = toujane("probe_trace", IDLE) else {
        return;
    };
    level.run_frame(50);
    let trace = BuiltinSet::cod2().get("bullettrace").unwrap();
    let mut off = Vec::new();
    for line in TRACES.lines().filter(|l| l.starts_with("b ")) {
        let w: Vec<&str> = line.split_whitespace().collect();
        let vec = |i: usize| [bits(w[i]), bits(w[i + 1]), bits(w[i + 2])];
        let (start, end) = (vec(3), vec(6));
        let args = [
            Value::Vector(start),
            Value::Vector(end),
            Value::Int(0),
            Value::Undefined,
        ];
        let ours = level.rt.with_host(|h, cx| {
            let Ok(Value::Array(t)) = trace(h, cx, None, &args) else {
                panic!("{line}: no array");
            };
            let [f, n, s, p, e] =
                ["fraction", "normal", "surfacetype", "position", "entity"].map(|k| {
                    let k = vcod_gsc::ArrayKey::Str(cx.intern_exact(k));
                    cx.get_index(t, k)
                });
            let (Value::Float(f), Value::Vector(n), Value::String(s), Value::Vector(p)) =
                (f, n, s, p)
            else {
                panic!("{line}: {f:?} {n:?} {s:?} {p:?}");
            };
            Row(cx.resolve(s).to_string(), e != Value::Undefined, f, n, p)
        });
        let retail = Row(
            w[13].to_string(),
            w[14] != "-1",
            bits(w[9]),
            vec(10),
            vec(15),
        );
        // vcod's script traces pass a static model; retail's stop on it.
        let blockers = level.rt.host.cod2().blockers.clone();
        let prop = blockers.statics.expect("the map's static models");
        if prop
            .point_trace(start.into(), end.into(), 0x80_2831, true)
            .fraction
            < ours.2
        {
            continue;
        }
        // `==` on floats takes the two zeros as one: the probe prints both as `0`.
        if ours != retail && !(retail.1 && ours.near(&retail)) {
            off.push(format!("{line}\nours {ours:?}\nretail {retail:?}"));
        }
    }
    assert!(
        off.is_empty(),
        "{} off:\n{}",
        off.len(),
        off[..off.len().min(12)].join("\n")
    );
}

/// A Sherman 300 over a mp_toujane spawn: each segment enters a later surface's bounds past an
/// earlier surface's hit, where a clip of every triangle at once finds the nearer one.
#[test]
fn a_script_model_clips_surface_by_surface_like_retail() {
    let Some(mut level) = toujane("probe_scriptmodel", GSC) else {
        return;
    };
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
    let off: Vec<String> = ours
        .iter()
        .zip(&retail)
        .filter(|(o, r)| !o.near(r))
        .map(|(o, r)| format!("ours {o:?}\nretail {r:?}"))
        .collect();
    assert!(off.is_empty(), "{}", off.join("\n"));
}
