//! `probe_scriptmodel.gsc` on ours against retail `cod2_lnxded` 1.3
//! (`crates/cod2/tests/fixtures/scriptmodel/sherman.txt`): a spawned
//! `script_model`'s collision met by `bulletTrace`, a surface at a time
//! (cod2-combat.md 2.4.2). And the script traces on the maps.

use std::rc::Rc;

use vcod_common::clipmap;
use vcod_common::contents::cod2::MASK_SHOT;
use vcod_gsc::Value;

use crate::game::builtins::set::BuiltinSet;
use crate::game::cod2::Cod2Level;
use crate::game::cod2_combat::entity_hit;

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

impl Row {
    /// As retail's `r`, to what a model's clip is known to.
    fn near(&self, r: &Row) -> bool {
        (&self.0, self.1) == (&r.0, r.1)
            && (self.2 - r.2).abs() <= 2e-6
            && near(self.3, r.3, 1e-4)
            && near(self.4, r.4, 0.002)
    }
}

fn near(a: [f32; 3], b: [f32; 3], tol: f32) -> bool {
    (0..3).all(|i| (a[i] - b[i]).abs() <= tol)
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

/// `map` under the gametype `name`, whose source is `gsc`.
pub(super) fn level(map: &str, name: &str, gsc: &str) -> Option<Cod2Level> {
    let fs = vcod_common::testing::cod2_fs()?;
    vcod_cod2::model::register();
    let mut cvars = crate::cvars::Cvars::new();
    cvars.set("developer", "1");
    let script = (format!("maps/mp/gametypes/{name}"), gsc.to_string());
    let level = Cod2Level::load_with_script(Rc::new(fs), map, name, script, cvars, 0);
    Some(level.unwrap_or_else(|e| panic!("load {name}: {e}")))
}

/// Retail's script traces, `hitCharacters` false, over 1729 and 1688 segments
/// (cod2-d3dbsp-format.md 8), and 102 about two moved brush models (cod2-combat.md 9.3).
/// `trace_ab` holds the world's bits.
#[test]
fn the_script_traces_answer_as_retail_does() {
    let mut off = Vec::new();
    for (map, script, ms, tol, traces) in [
        (
            "mp_toujane",
            IDLE,
            50,
            0.0,
            include_str!("../../../cod2/tests/fixtures/traces/mp_toujane.txt"),
        ),
        (
            "mp_carentan",
            IDLE,
            50,
            0.0,
            include_str!("../../../cod2/tests/fixtures/traces/mp_carentan.txt"),
        ),
        (
            "mp_leningrad",
            include_str!("../../../cod2/tests/fixtures/scriptmodel/probe_pallets.gsc"),
            1000,
            1e-4,
            include_str!("../../../cod2/tests/fixtures/scriptmodel/pallets.txt"),
        ),
    ] {
        let Some(mut level) = level(map, "probe_trace", script) else {
            return;
        };
        for now in (50..=ms).step_by(50) {
            level.run_frame(now);
        }
        assert!(level.rt.aborts().is_empty(), "{:?}", level.rt.aborts());
        compare_traces(&mut level, traces, tol, &mut off);
    }
    assert!(
        off.is_empty(),
        "{} off:\n{}",
        off.len(),
        off[..off.len().min(12)].join("\n")
    );
}

/// Each record of `traces` that `level` answers otherwise, into `off`: a `physicsTrace` end within
/// `tol`.
fn compare_traces(level: &mut Cod2Level, traces: &str, tol: f32, off: &mut Vec<String>) {
    let mut lines = traces.lines().filter(|l| l.starts_with(['b', 'p']));
    while let (Some(line), Some(then)) = (lines.next(), lines.next()) {
        let w: Vec<&str> = line.split_whitespace().collect();
        let p: Vec<&str> = then.split_whitespace().collect();
        let vec = |i: usize| [bits(w[i]), bits(w[i + 1]), bits(w[i + 2])];
        let args = [
            Value::Vector(vec(3)),
            Value::Vector(vec(6)),
            Value::Int(0),
            Value::Undefined,
        ];
        let mut ask = |name: &str, args: &[Value]| {
            let f = BuiltinSet::cod2().get(name).unwrap();
            level.rt.with_host(|h, cx| f(h, cx, None, args).unwrap())
        };
        let (trace, end) = (ask("bullettrace", &args), ask("physicstrace", &args[..2]));
        let passed = ["bullettracepassed", "sighttracepassed"].map(|n| ask(n, &args));
        let Value::Array(t) = trace else {
            panic!("{line}: no array");
        };
        let ours = level.rt.with_host(|_, cx| {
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
        if !ours.near(&retail) {
            off.push(format!("{line}\nours {ours:?}\nretail {retail:?}"));
        }
        // A round names the surface `bulletTrace` does.
        let (from, to) = (vec(3).into(), vec(6).into());
        let round =
            (level.rt).with_host(|h, cx| entity_hit(h, cx, (from, to), MASK_SHOT, 1.0, &[]));
        if let Some((.., flags)) = round.filter(|_| retail.1) {
            let i = (flags & clipmap::SURF_MATERIAL_MASK) >> 20;
            let name = clipmap::SURFACE_NAMES[i as usize];
            if name != retail.0 {
                off.push(format!("{line}\nour round names {name}"));
            }
        }
        let Value::Vector(end) = end else {
            panic!("{then}: {end:?}");
        };
        let stop = [bits(p[3]), bits(p[4]), bits(p[5])];
        let retail = [p[6], p[7]].map(|n| Value::Int(n.parse().unwrap()));
        if !near(end, stop, tol) || passed != retail {
            off.push(format!(
                "{then}\nours {end:?} {passed:?}\nretail {stop:?} {retail:?}"
            ));
        }
    }
}

/// A Sherman 300 over a mp_toujane spawn: each segment enters a later surface's bounds past an
/// earlier surface's hit, where a clip of every triangle at once finds the nearer one.
#[test]
fn a_script_model_clips_surface_by_surface_like_retail() {
    let Some(mut level) = level("mp_toujane", "probe_scriptmodel", GSC) else {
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
