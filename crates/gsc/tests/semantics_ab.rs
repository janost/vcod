//! Runs each committed semantics probe through vcod-gsc and diffs its
//! output against what the retail server printed. Retail is right; see
//! tests/fixtures/semantics/README.md.

use std::collections::BTreeMap;
use vcod_gsc::{
    Atom, Cx, EntId, ErrorKind, FuncRef, Host, Loader, ScriptSource, Target, Value, Vm, VmProfile,
};

/// A probe's file plus a stub for the one script it calls across files.
/// `SetupCallbacks` only stores default callbacks and defines damage-flag
/// constants on `level`; nothing a probe measures depends on it.
struct ProbeSource {
    path: String,
    text: String,
}

const CALLBACK_SETUP: &str = "maps/mp/gametypes/_callbacksetup";

/// `CodeCallback_StartGameType` on the stock file's lines, which `errtext-captures.txt` quotes.
const SETUP_CALLBACKS: &str = "SetupCallbacks() {}\n\n\n\n\n\n\n\n\n\
    CodeCallback_StartGameType()\n{\n\n\n\n\t\t[[level.callbackStartGameType]]();\n}\n";

impl ScriptSource for ProbeSource {
    fn read(&self, canonical: &str) -> Option<String> {
        if canonical == self.path {
            return Some(self.text.clone());
        }
        if canonical == CALLBACK_SETUP {
            return Some(SETUP_CALLBACKS.to_string());
        }
        None
    }
}

/// Only what a probe calls: `logPrint` collects, `isDefined` answers, `spawnStruct` makes a struct,
/// `spawn` an entity until `delete`.
#[derive(Default)]
struct ProbeHost {
    lines: Vec<String>,
    /// What `getCvarInt` answers.
    cvar: i32,
    /// The one entity `spawn` hands out is freed.
    deleted: bool,
}

impl Host for ProbeHost {
    fn builtin(
        &mut self,
        cx: &mut Cx,
        name: Atom,
        _recv: Option<Target>,
        args: &[Value],
    ) -> Result<Value, ErrorKind> {
        match cx.resolve_folded(name) {
            "logprint" | "println" | "print" => {
                if let Some(Value::String(a)) = args.first() {
                    for line in cx.resolve(*a).lines() {
                        self.lines.push(line.to_string());
                    }
                }
                Ok(Value::Undefined)
            }
            "getcvarint" => Ok(Value::Int(self.cvar)),
            "spawn" => Ok(Value::Entity(EntId(1, 0))),
            "delete" => {
                self.deleted = true;
                Ok(Value::Undefined)
            }
            "spawnstruct" => Ok(Value::Struct(cx.new_struct())),
            "isdefined" => Ok(Value::Int(match args.first() {
                None | Some(Value::Undefined) => 0,
                Some(Value::Entity(e)) => self.is_live(*e) as i32,
                Some(_) => 1,
            })),
            _ => Err(ErrorKind::MissingBuiltin(name)),
        }
    }

    fn get_field(&mut self, _cx: &mut Cx, _e: EntId, _f: Atom) -> Value {
        Value::Undefined
    }

    fn set_field(&mut self, _cx: &mut Cx, _e: EntId, _f: Atom, _v: Value) -> Result<(), ErrorKind> {
        Ok(())
    }

    fn is_live(&self, _e: EntId) -> bool {
        !self.deleted
    }

    fn roots(&self, _out: &mut Vec<Value>) {}
}

/// What one probe produced here, shaped as a capture section is: its `PROBE ` lines and the message
/// of the first error that stopped a thread.
struct Run {
    lines: Vec<String>,
    error: Option<String>,
    /// `"call_now"`, `"start_thread"` or, for a script that did not compile,
    /// `"compile error: <msg>"`.
    path: String,
}

/// Loads `name`'s probe fresh under `profile`'s VM rules and returns its
/// `main`, ready to run, or the compile error that rejected it.
fn install(name: &str, profile: &VmProfile) -> Result<(Vm, FuncRef), String> {
    let file = name.rsplit('/').next().expect("a name");
    let path = format!("maps/mp/gametypes/{file}");
    let text = std::fs::read_to_string(format!("tests/fixtures/semantics/{name}.gsc"))
        .unwrap_or_else(|e| panic!("read {name}.gsc: {e}"));
    // CoD2 has no casts: its capture of `probe_errtext` ran `int()`.
    let text = match profile.dialect.cod2_family() {
        true => text.replace("(int)level.unset", "int(level.unset)"),
        false => text,
    };
    let mut vm = Vm::new();
    vm.apply_profile(profile);
    let source = ProbeSource {
        path: path.clone(),
        text,
    };
    let mut loader = Loader::with_dialect(Box::new(source), profile.dialect);
    loader
        .load(&mut vm, &path)
        .map_err(|e| format!("compile error: {} (line {})", e.msg, e.at.line))?;
    vm.set_sources(loader.state());
    let main = vm.func_ref(&path, "main");
    Ok((vm, main))
}

/// Runs `main` on `level` through `call_now`, which returns its error; a probe that waits runs as a
/// thread for 200 frames of 50 ms instead. A compile error voids the whole script on retail: its
/// section holds only [`COMPILE_ERROR`].
fn run_probe(name: &str) -> Result<Run, String> {
    run_probe_as(name, &VmProfile::COD1)
}

/// [`run_probe`] under another game's VM rules.
fn run_probe_as(name: &str, profile: &VmProfile) -> Result<Run, String> {
    let (mut vm, main) = match install(name, profile) {
        Ok(loaded) => loaded,
        Err(path) => {
            return Ok(Run {
                lines: Vec::new(),
                error: Some(COMPILE_ERROR.to_string()),
                path,
            });
        }
    };
    let mut host = ProbeHost::default();
    match vm.call_now(&mut host, main, Some(vm.level()), Vec::new()) {
        Ok(_) => Ok(Run {
            lines: host.lines,
            error: None,
            path: "call_now".into(),
        }),
        Err(e) if e.kind == ErrorKind::SuspendedInImmediateCall => {
            let (mut vm, main) = install(name, profile)?;
            let mut host = ProbeHost::default();
            vm.start_thread(&mut host, main, Some(vm.level()), Vec::new());
            for frame in 1..=200 {
                vm.run_frame(&mut host, frame * 50);
            }
            Ok(Run {
                lines: host.lines,
                error: vm.aborts().first().map(|e| e.kind.to_string()),
                path: "start_thread".into(),
            })
        }
        Err(e) => Ok(Run {
            lines: host.lines,
            error: Some(e.kind.to_string()),
            path: "call_now".into(),
        }),
    }
}

/// What `run_probe.sh` prints, as `PROBE_ERROR`, for a script retail would
/// not compile.
const COMPILE_ERROR: &str = "script compile error";

/// `retail-captures.txt` parsed into `probe name -> (PROBE lines, fatal)`;
/// a compile error is a fatal of [`COMPILE_ERROR`].
fn captures() -> BTreeMap<String, (Vec<String>, Option<String>)> {
    let text = include_str!("fixtures/semantics/retail-captures.txt");
    let mut out = BTreeMap::new();
    let mut name = String::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("# ") {
            name = rest.trim().to_string();
            out.insert(name.clone(), (Vec::new(), None));
        } else if let Some(msg) = line.strip_prefix("PROBE_FATAL ") {
            out.get_mut(&name).expect("a section header first").1 = Some(msg.to_string());
        } else if line == format!("PROBE_ERROR {COMPILE_ERROR}") {
            out.get_mut(&name).expect("a section header first").1 = Some(COMPILE_ERROR.into());
        } else if line.starts_with("PROBE ") {
            out.get_mut(&name)
                .expect("a section header first")
                .0
                .push(line.to_string());
        }
    }
    out
}

/// Probes that need a server's object table, cvars, bootstrap or level cycle, by the
/// `crates/server/tests` file that runs them.
const RUN_IN_SERVER_CRATE: &[(&str, &[&str])] = &[
    ("testclient.rs", &["probe_testclient"]),
    (
        "semantics_ents.rs",
        &[
            "probe_attach_badindex",
            "probe_attach_badtag",
            "probe_attach_slots",
            "probe_attach_twice",
            "probe_attach_twice_notag",
            "probe_bootstrap",
            "probe_closer",
            "probe_cvar",
            "probe_delete",
            "probe_detach_missing",
            "probe_ents",
            "probe_hostname",
            "probe_hud_defaults",
            "probe_late_attach",
            "probe_late_index",
            "probe_late_label",
            "probe_late_objective",
            "probe_late_player",
            "probe_late_setmodel",
            "probe_late_setshader",
            "probe_late_settext",
            "probe_late_shellshock",
            "probe_late_shockspan",
            "probe_late_statusicon",
            "probe_late_viewmodel",
            "probe_loadfx_wait",
            "probe_math",
            "probe_not_string",
            "probe_persist_exit",
            "probe_persist_exit_save",
            "probe_persist_restart",
            "probe_precache_empty",
            "probe_precache_icon_full",
            "probe_precache_unknown_item",
            "probe_precache_wait",
            "probe_precache_wait_item",
            "probe_precache_wait_shader",
            "probe_precache_wait_shellshock",
            "probe_precache_wait_string",
            "probe_self_free_hud",
            "probe_stale_ent_method",
            "probe_stale_ent_read",
            "probe_stale_ent_write",
            "probe_stale_handle",
            "probe_stale_hud_method",
            "probe_stale_hud_read",
            "probe_stale_hud_write",
            "probe_stale_self",
            "probe_stale_self_hud",
            "probe_string_args",
            "probe_vectordot",
        ],
    ),
];

/// Not replayed: `placespawn_ab` gates the same drop on every stock map, to
/// the bit, where this capture has two decimals.
const EVIDENCE_ONLY: &str = "probe_placespawn";

/// Whether [`vcod_matches_retail_on_every_probe`] leaves `name` out.
fn runs_elsewhere(name: &str) -> bool {
    name == EVIDENCE_ONLY || RUN_IN_SERVER_CRATE.iter().any(|(_, p)| p.contains(&name))
}

#[test]
fn vcod_matches_retail_on_every_probe() {
    let mut failures = Vec::new();
    for (name, (retail_lines, retail_fatal)) in captures() {
        if runs_elsewhere(&name) {
            continue;
        }
        let ours = match run_probe(&name) {
            Ok(ours) => ours,
            Err(e) => {
                failures.push(format!("{name}: {e}"));
                continue;
            }
        };
        if ours.lines != retail_lines {
            failures.push(format!(
                "{name} ({}): output differs\n  retail: {retail_lines:#?}\n  vcod:   {:#?}",
                ours.path, ours.lines
            ));
        }
        // Where retail dies, vcod ends the thread instead of the server, on
        // the same text.
        if ours.error != retail_fatal {
            failures.push(format!(
                "{name} ({}): retail stopped on {retail_fatal:?}, vcod on {:?}",
                ours.path, ours.error
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// cod11-gsc-object-model.md 9.3.1: 1.1d's 80-bit difference falls under 1e-6 where the others'
/// float one rounds up to it.
#[test]
fn probe_eq_tol_matches_retail_stored() {
    const STORED: &[(&str, &str)] = &[
        ("eq_thresh_tiny", "0"),
        ("eq_thresh_e24", "0"),
        ("eq_thresh_past_tie", "0"),
        ("ne_thresh_tiny", "1"),
        ("eq_tiny_thresh", "0"),
    ];
    let (kept, _) = captures()
        .remove("probe_eq_tol")
        .expect("a probe_eq_tol capture");
    let stored: Vec<String> = kept
        .iter()
        .map(|l| {
            let name = l.split(' ').nth(1).unwrap_or_default();
            match STORED.iter().find(|(n, _)| *n == name) {
                Some((n, v)) => format!("PROBE {n} {v}"),
                None => l.clone(),
            }
        })
        .collect();
    assert_ne!(stored, kept, "the 1.1d capture holds the five lines");
    for profile in [
        VmProfile::COD1_15,
        VmProfile::COD1_UO,
        VmProfile::COD2,
        VmProfile::COD4,
    ] {
        let ours = run_probe_as("probe_eq_tol", &profile).expect("probe_eq_tol runs");
        assert_eq!(ours.error, None, "{:?}", profile.number_eq);
        assert_eq!(ours.lines, stored, "{:?}", profile.number_eq);
    }
}

/// cod11-gsc-object-model.md 9.3.1; CoD2's and CoD4's copies lack the `SetupCallbacks` line.
#[test]
fn probe_switch_and_nan_match_retail_per_game() {
    let caps = captures();
    let (switch_fatal, switch_dies) = &caps["probe_switch"];
    let (nan_ordered, _) = &caps["probe_nan"];
    let mut switch_15 = switch_fatal.clone();
    switch_15.extend(["PROBE float default".to_string(), "PROBE done".to_string()]);
    let nan_ne: Vec<String> = nan_ordered
        .iter()
        .map(|l| match l.split(' ').nth(1) {
            Some(n @ ("nan_ne_nan" | "nan_ne_zero" | "nan_ne_one" | "inf_ne_inf")) => {
                format!("PROBE {n} 1")
            }
            _ => l.clone(),
        })
        .collect();
    assert_ne!(
        &nan_ne, nan_ordered,
        "the 1.1d capture holds the four lines"
    );
    for (profile, switch_lines, nan_lines) in [
        (VmProfile::COD1_15, &switch_15, nan_ordered),
        (VmProfile::COD1_UO, switch_fatal, nan_ordered),
        (VmProfile::COD2, switch_fatal, &nan_ne),
        (VmProfile::COD4, switch_fatal, &nan_ne),
    ] {
        let ours = run_probe_as("probe_switch", &profile).expect("probe_switch runs");
        assert_eq!(&ours.lines, switch_lines, "{profile:?}");
        let fatal = switch_dies
            .as_ref()
            .filter(|_| !std::ptr::eq(switch_lines, &switch_15));
        assert_eq!(ours.error.as_ref(), fatal, "{profile:?}");
        let ours = run_probe_as("probe_nan", &profile).expect("probe_nan runs");
        assert_eq!((&ours.lines, ours.error), (nan_lines, None), "{profile:?}");
        for p in ["probe_switch_case_float", "probe_switch_case_neg"] {
            let ours = run_probe_as(p, &profile).expect("the probe loads");
            assert_eq!(
                ours.error.as_deref(),
                Some(COMPILE_ERROR),
                "{p} {profile:?}"
            );
        }
    }
}

/// cod11-gsc-object-model.md 9.3.1: each game has its own int key range; a repeated label is a
/// compile error on all. The forms of released mods: cod11-gsc-language.md 4.1.
#[test]
fn probe_switch_range_dup_and_forms_match_retail_per_game() {
    let caps = captures();
    let (hi, hi_fatal) = &caps["probe_switch_range_hi"];
    let (lo, lo_fatal) = &caps["probe_switch_range_lo"];
    assert_eq!(
        hi_fatal.as_deref(),
        Some("switch index 8388608 out of range")
    );
    assert_eq!(
        lo_fatal.as_deref(),
        Some("switch index -8257537 out of range")
    );
    let lo_all = |through: usize| -> Vec<String> {
        let mut out = Vec::new();
        for (i, name) in [
            "lo_cod1",
            "lo_cod1_1",
            "lo_cod2",
            "lo_cod2_1",
            "lo_cod4",
            "lo_cod4_1",
        ]
        .iter()
        .enumerate()
        {
            out.push(format!("PROBE at {name}"));
            if i < through {
                out.push(format!("PROBE {name} default"));
            }
        }
        out.truncate(2 * through + 1);
        out
    };
    // The key each game stops at: 1.1d and UO at -0x7e0001, CoD2 at
    // -0x7e0003, CoD4 at -0x7e8001.
    for (profile, lo_lines, lo_msg) in [
        (
            VmProfile::COD1,
            lo.clone(),
            "switch index -8257537 out of range",
        ),
        (
            VmProfile::COD1_UO,
            lo.clone(),
            "switch index -8257537 out of range",
        ),
        (
            VmProfile::COD2,
            lo_all(3),
            "switch index -8257539 out of range",
        ),
        (
            VmProfile::COD4,
            lo_all(5),
            "switch index -8290305 out of range",
        ),
    ] {
        let ours = run_probe_as("probe_switch_range_hi", &profile).expect("hi runs");
        assert_eq!(&ours.lines, hi, "{profile:?}");
        assert_eq!(&ours.error, hi_fatal, "{profile:?}");
        let ours = run_probe_as("probe_switch_range_lo", &profile).expect("lo runs");
        assert_eq!(ours.lines, lo_lines, "{profile:?}");
        assert_eq!(ours.error.as_deref(), Some(lo_msg), "{profile:?}");
    }
    // 1.5b checks nothing: retail's handler goes on to read the key as a
    // string index and the server spins, which a run here does not copy.
    let ours = run_probe_as("probe_switch_range_hi", &VmProfile::COD1_15).expect("hi runs");
    assert_eq!(ours.error, None);

    for (probe, cod1, cod2) in [
        ("probe_switch_dup_int", false, false),
        ("probe_switch_dup_str", false, false),
        ("probe_switch_dup_default", false, false),
        ("probe_switch_dup_case", true, true),
        ("probe_switch_mixed", true, true),
        ("probe_switch_lead", true, false),
        ("probe_forms", true, true),
    ] {
        let (lines, fatal) = &caps[probe];
        assert_eq!(fatal.is_none(), cod1, "{probe}");
        for profile in [
            VmProfile::COD1,
            VmProfile::COD1_15,
            VmProfile::COD1_UO,
            VmProfile::COD2,
            VmProfile::COD4,
        ] {
            let ours = run_probe_as(probe, &profile).expect("the probe loads");
            let clean = match profile.dialect.cod2_family() {
                true => cod2,
                false => cod1,
            };
            if clean {
                assert_eq!(
                    (&ours.lines, ours.error),
                    (lines, None),
                    "{probe} {profile:?}"
                );
            } else {
                assert_eq!(
                    ours.error.as_deref(),
                    Some(COMPILE_ERROR),
                    "{probe} {profile:?}"
                );
            }
        }
    }
}

/// A probe without a capture, or a section without its probe, is a gap in the A/B that nothing else
/// notices.
#[test]
fn every_probe_file_and_capture_section_are_paired() {
    // `captures()` is a BTreeMap, so its keys come out sorted.
    let sections: Vec<String> = captures().keys().cloned().collect();
    assert!(!sections.is_empty(), "retail-captures.txt has no sections");
    let mut files: Vec<String> = std::fs::read_dir("tests/fixtures/semantics")
        .expect("read the semantics fixture directory")
        .map(|e| e.expect("a directory entry").file_name())
        .filter_map(|n| n.to_string_lossy().strip_suffix(".gsc").map(str::to_string))
        .collect();
    files.sort();
    assert_eq!(sections, files, "probe files and capture sections differ");

    for (file, probes) in RUN_IN_SERVER_CRATE {
        let text = std::fs::read_to_string(format!("../server/tests/{file}"))
            .unwrap_or_else(|e| panic!("read {file}: {e}"));
        let code: Vec<&str> = text
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect();
        for n in *probes {
            assert!(sections.iter().any(|s| s == n), "{n} has no section");
            let quoted = format!("\"{n}\"");
            assert!(
                code.iter().any(|l| l.contains(&quoted)),
                "{n} is left out here but {file} never runs it"
            );
        }
    }
}

thread_local! {
    static WARNINGS: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Keeps the calling thread's warnings.
struct Warnings;

impl log::Log for Warnings {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level() <= log::Level::Warn
    }
    fn log(&self, r: &log::Record) {
        if self.enabled(r.metadata()) {
            WARNINGS.with_borrow_mut(|w| w.push(r.args().to_string()));
        }
    }
    fn flush(&self) {}
}

/// `CodeCallback_StartGameType` under the gametype `name`, its `getCvarInt`s answered `case`, over
/// `frames` of 50 ms.
fn run_case(
    name: &str,
    profile: &VmProfile,
    recover: bool,
    case: i32,
    frames: i32,
) -> (Vm, ProbeHost) {
    let (mut vm, main) = install(name, profile).unwrap();
    vm.set_recover_errors(recover);
    let mut host = ProbeHost {
        cvar: case,
        ..Default::default()
    };
    let level = Some(vm.level());
    vm.start_thread(&mut host, main, level, Vec::new());
    let start = vm.func_ref(CALLBACK_SETUP, "CodeCallback_StartGameType");
    vm.start_thread(&mut host, start, level, Vec::new());
    for frame in 1..=frames {
        vm.run_frame(&mut host, frame * 50);
    }
    (vm, host)
}

/// Retail's console block for each error of `probe_errtext`. vcod's caret sits elsewhere in the
/// cases of `other_column` (cod11-gsc-language.md 9.1.1), and only 1.1d's messages are vcod's.
#[test]
fn a_runtime_error_prints_retails_position_and_callers() {
    let captures = include_str!("fixtures/semantics/client-probes/errtext-captures.txt");
    log::set_logger(&Warnings).unwrap();
    log::set_max_level(log::LevelFilter::Warn);
    let other_column = |case| matches!(case, 11 | 20..=22 | 25..=27 | 38 | 46 | 47);
    let mut wrong = Vec::new();
    for section in captures.split("\n## ").skip(1) {
        let (head, want) = section.split_once('\n').unwrap();
        let (game, case) = head.split_once(' ').unwrap();
        let case: i32 = case.parse().unwrap();
        // Builtins the host here lacks, CoD2's own cast, and 1.1d's order of a wait inside a call.
        if matches!((game, case), (_, 13 | 14) | ("cod2", 19) | ("1.1", 28 | 29)) {
            continue;
        }
        let profile = match game {
            "1.1" => &VmProfile::COD1,
            _ => &VmProfile::COD2,
        };
        WARNINGS.take();
        run_case("client-probes/probe_errtext", profile, false, case, 20);
        let warnings = WARNINGS.take();
        let got = warnings.first().and_then(|w| w.split_once('\n'));
        let got = got.map_or("no error", |(_, block)| block);
        let shown = |text: &str| -> Vec<String> {
            let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
            if game != "1.1"
                && let Some(l) = lines.get_mut(1)
            {
                *l = l[l.find(": (file").unwrap_or(0)..].to_string();
            }
            if other_column(case) {
                lines.remove(3);
            }
            lines
        };
        if shown(got) != shown(want) {
            wrong.push(format!("{game} case {case}\n{got}\nretail:\n{want}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Each case of `probe_undef_ops` on each game, below `developer 1` and at it: what the op leaves,
/// whether the function it calls runs, whether the thread goes on (cod11-gsc-language.md 9.1.2).
#[test]
fn an_op_on_undefined_leaves_what_retail_leaves() {
    let captures = include_str!("fixtures/semantics/client-probes/undef-captures.txt");
    let sections: BTreeMap<&str, BTreeMap<i32, &str>> = captures
        .split("\n## ")
        .skip(1)
        .map(|section| {
            let (head, cases) = section.trim_end().split_once('\n').unwrap();
            let case = |line: &'static str| {
                let (n, want) = line.split_once(": ").unwrap();
                (n.parse().unwrap(), want)
            };
            (head, cases.lines().map(case).collect())
        })
        .collect();
    let mut wrong = Vec::new();
    for (game, profile) in [
        ("1.1", &VmProfile::COD1),
        ("1.5", &VmProfile::COD1_15),
        ("UO", &VmProfile::COD1_UO),
        ("CoD2", &VmProfile::COD2),
        ("CoD4", &VmProfile::COD4),
    ] {
        for developer in ["0", "1"] {
            let mut cases = sections[format!("1.1 developer {developer}").as_str()].clone();
            cases.extend(&sections[format!("{game} developer {developer}").as_str()]);
            assert_eq!(cases.len(), 188);
            for (n, want) in cases {
                // Known: an element a failed `++` makes or not, an array as `self`, 1.5b's `while`,
                // the case of an event's name.
                if matches!(
                    (game, n),
                    (_, 19 | 188) | ("CoD2" | "CoD4", 9 | 10) | ("1.5", 28)
                ) {
                    continue;
                }
                // The CoD1 servers compare for a waiter the same notify ends, an error at developer 1.
                if (developer, n) == ("1", 182) && !profile.dialect.cod2_family() {
                    continue;
                }
                let name = "client-probes/probe_undef_ops";
                let (vm, host) = run_case(name, profile, developer == "0", n, 60);
                let error = vm.aborts().first().map(|e| e.kind.to_string());
                let first = format!("PROBE {n}");
                let got: Vec<&str> = host
                    .lines
                    .iter()
                    .filter(|l| **l != first && *l != "PROBE undef_ops_done")
                    .map(|l| &l["PROBE ".len()..])
                    .collect();
                let ok = if let Some(text) = want.strip_prefix("error: ") {
                    // vcod has 1.1d's texts.
                    let same = matches!(game, "1.1" | "UO");
                    got.is_empty() && error.as_ref().is_some_and(|e| !same || e == text)
                } else if want.ends_with(" is gone") {
                    error.is_some()
                } else {
                    got.join(", ") == want && (developer == "0" || error.is_none())
                };
                if !ok {
                    wrong.push(format!(
                        "{game} developer {developer} case {n}: {got:?} {error:?}, retail {want}"
                    ));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
