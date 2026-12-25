//! The retail probes that need this crate: real map entities, the object
//! table, the cvar table, the bootstrap or an engine that ends a level.
//! `crates/gsc/tests/semantics_ab.rs` runs the others and checks that the
//! ones it leaves out are named here. A probe on the stock scripts needs
//! `COD_DIR` and skips without it.

use std::rc::Rc;
use vcod_common::asset_source::{AssetSource, RawFile};

use vcod_gsc::{FuncRef, Loader, ScriptSource, Value, Vm};
use vcod_server::cvars::Cvars;
use vcod_server::game::host::{ClientEvent, GameHost};
use vcod_server::game::script::{Carry, ScriptRuntime};
use vcod_server::game::spawn::spawn_entities_from_string;

/// A probe's file plus a stub for the one script it calls across files.
/// Copy of `semantics_ab.rs`'s `ProbeSource`: a test in `crates/gsc` cannot
/// be imported from `crates/server`.
struct ProbeSource {
    path: String,
    text: String,
}

impl ScriptSource for ProbeSource {
    fn read(&self, canonical: &str) -> Option<String> {
        if canonical == self.path {
            return Some(self.text.clone());
        }
        if canonical == "maps/mp/gametypes/_callbacksetup" {
            return Some("SetupCallbacks() {}\n".to_string());
        }
        None
    }
}

/// The `# <name>` section's `PROBE ` lines of `retail-captures.txt`, as
/// `semantics_ab.rs::captures()` reads them.
fn retail_probe_lines(name: &str) -> Vec<String> {
    let text = std::fs::read_to_string("../gsc/tests/fixtures/semantics/retail-captures.txt")
        .expect("read retail-captures.txt");
    let mut in_section = false;
    let mut lines = Vec::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("# ") {
            in_section = rest.trim() == name;
        } else if in_section && line.starts_with("PROBE ") {
            lines.push(line.to_string());
        }
    }
    lines
}

/// `tools/run_probe.sh`'s `developer 1`, under which retail's captures
/// were taken: a runtime error ends its thread.
fn probe_cvars() -> Cvars {
    let mut c = Cvars::new();
    c.set("developer", "1");
    c
}

/// Loads `name`'s probe fresh, mirroring `semantics_ab.rs::install`; a
/// test in `crates/gsc` cannot be imported from `crates/server`.
fn install(name: &str) -> (Vm, FuncRef) {
    let path = format!("maps/mp/gametypes/{name}");
    let text = std::fs::read_to_string(format!("../gsc/tests/fixtures/semantics/{name}.gsc"))
        .unwrap_or_else(|e| panic!("read {name}.gsc: {e}"));
    let mut vm = Vm::new();
    let mut loader = Loader::new(Box::new(ProbeSource {
        path: path.clone(),
        text,
    }));
    loader
        .load(&mut vm, &path)
        .unwrap_or_else(|e| panic!("{name} does not load: {e:?}"));
    let main = vm.func_ref(&path, "main");
    (vm, main)
}

/// mp_pavlov's 117 `light` and `misc_model` blocks consume no entity number: their `SP_` function
/// frees the entity and `G_Spawn` hands the slot out again (cod11-gsc-object-model.md 10, 13, 14).
#[test]
fn probe_ents_matches_retail() {
    let Some(fs) = vcod_common::testing::game_fs_11() else {
        return;
    };

    let path = "maps/mp/gametypes/probe_ents".to_string();
    let text = std::fs::read_to_string("../gsc/tests/fixtures/semantics/probe_ents.gsc")
        .expect("read probe_ents.gsc");
    let mut vm = Vm::new();
    let mut loader = Loader::new(Box::new(ProbeSource {
        path: path.clone(),
        text,
    }));
    loader
        .load(&mut vm, &path)
        .unwrap_or_else(|e| panic!("probe_ents does not load: {e:?}"));

    let mut host = GameHost::new(
        &vcod_server::game::profile::COD1_11,
        vec![String::new(); 2048],
    );
    let bsp_path = fs
        .resolve_map("mp_pavlov")
        .expect("mp_pavlov.bsp in the mounted paks");
    let bsp_bytes = fs.read(&bsp_path).expect("read mp_pavlov.bsp");
    let bsp = vcod_common::bsp::parse(&bsp_bytes).expect("parse mp_pavlov.bsp");
    vm.with_cx(|cx| spawn_entities_from_string(&mut host, cx, &bsp.entities))
        .expect("spawn mp_pavlov's entities");

    // `main` only stores the callbacks; the engine calls
    // `level.callbackStartGameType` itself, so the test does too.
    let main = vm.func_ref(&path, "main");
    vm.call_now(&mut host, main, None, Vec::new())
        .unwrap_or_else(|e| panic!("probe_ents main errored: {e:?}"));

    let level = vm.level_id();
    let callback = vm.with_cx(|cx| {
        let field = cx.intern_folded("callbackstartgametype");
        cx.get_field(level, field)
    });
    let Value::Function(callback) = callback else {
        panic!("level.callbackStartGameType is {callback:?}, not a function");
    };
    vm.call_now(&mut host, callback, None, Vec::new())
        .unwrap_or_else(|e| panic!("Callback_StartGameType errored: {e:?}"));

    assert_eq!(host.script_log, retail_probe_lines("probe_ents"));
}

/// Each frame steps the VM before the think pass, as `ScriptRuntime::run_frame` does. This
/// bounds `DELETE_DEFER_MS`; `a_delete_s_free_runs_after_the_threads_of_its_frame` pins it.
#[test]
fn probe_delete_matches_retail() {
    let Some(fs) = vcod_common::testing::game_fs_11() else {
        return;
    };

    let path = "maps/mp/gametypes/probe_delete".to_string();
    let text = std::fs::read_to_string("../gsc/tests/fixtures/semantics/probe_delete.gsc")
        .expect("read probe_delete.gsc");
    let mut vm = Vm::new();
    let mut loader = Loader::new(Box::new(ProbeSource {
        path: path.clone(),
        text,
    }));
    loader
        .load(&mut vm, &path)
        .unwrap_or_else(|e| panic!("probe_delete does not load: {e:?}"));

    let mut host = GameHost::new(
        &vcod_server::game::profile::COD1_11,
        vec![String::new(); 2048],
    );
    let bsp_path = fs
        .resolve_map("mp_pavlov")
        .expect("mp_pavlov.bsp in the mounted paks");
    let bsp_bytes = fs.read(&bsp_path).expect("read mp_pavlov.bsp");
    let bsp = vcod_common::bsp::parse(&bsp_bytes).expect("parse mp_pavlov.bsp");
    vm.with_cx(|cx| spawn_entities_from_string(&mut host, cx, &bsp.entities))
        .expect("spawn mp_pavlov's entities");

    // `main` only stores the callbacks; the engine calls
    // `level.callbackStartGameType` itself, so the test does too.
    let main = vm.func_ref(&path, "main");
    vm.call_now(&mut host, main, None, Vec::new())
        .unwrap_or_else(|e| panic!("probe_delete main errored: {e:?}"));

    let level = vm.level_id();
    let callback = vm.with_cx(|cx| {
        let field = cx.intern_folded("callbackstartgametype");
        cx.get_field(level, field)
    });
    let Value::Function(callback) = callback else {
        panic!("level.callbackStartGameType is {callback:?}, not a function");
    };

    vm.start_thread(&mut host, callback, None, Vec::new());
    for frame in 1..=12 {
        let now_ms = frame * 50;
        host.level_time_ms = now_ms;
        if let Some(e) = vm.run_frame(&mut host, now_ms).first() {
            panic!("probe_delete Callback_StartGameType errored: {e:?}");
        }
        vm.with_cx(|cx| host.run_entity_thinks(cx, now_ms));
    }

    assert_eq!(host.script_log, retail_probe_lines("probe_delete"));
}

#[test]
fn probe_cvar_matches_retail() {
    let (mut vm, main) = install("probe_cvar");
    let mut host = GameHost::new(
        &vcod_server::game::profile::COD1_11,
        vec![String::new(); 2048],
    );
    vm.call_now(&mut host, main, None, Vec::new())
        .unwrap_or_else(|e| panic!("probe_cvar main errored: {e:?}"));

    assert_eq!(host.script_log, retail_probe_lines("probe_cvar"));
}

/// `dot_one_round` is 2: the sum rounds once. 1.1d, 1.5b and UO log the same.
#[test]
fn probe_vectordot_matches_retail() {
    let (mut vm, main) = install("probe_vectordot");
    let mut host = GameHost::new(
        &vcod_server::game::profile::COD1_11,
        vec![String::new(); 2048],
    );
    vm.call_now(&mut host, main, None, Vec::new())
        .unwrap_or_else(|e| panic!("probe_vectordot main errored: {e:?}"));

    assert_eq!(host.script_log, retail_probe_lines("probe_vectordot"));
}

/// 1.1d's `closer` keeps the second distance and the differences unrounded.
#[test]
fn probe_closer_matches_retail() {
    let (mut vm, main) = install("probe_closer");
    let mut host = GameHost::new(
        &vcod_server::game::profile::COD1_11,
        vec![String::new(); 2048],
    );
    vm.call_now(&mut host, main, None, Vec::new())
        .unwrap_or_else(|e| panic!("probe_closer main errored: {e:?}"));

    assert_eq!(host.script_log, retail_probe_lines("probe_closer"));
}

/// 1.5b and UO: each difference and distance is a float
/// (cod11-gsc-object-model.md 9.2).
#[test]
fn probe_closer_matches_retail_uo() {
    let (mut vm, main) = install("probe_closer");
    let mut host = GameHost::new(
        &vcod_server::game::profile::COD1_UO,
        vec![String::new(); 2048],
    );
    vm.call_now(&mut host, main, None, Vec::new())
        .unwrap_or_else(|e| panic!("probe_closer main errored: {e:?}"));

    let uo: Vec<String> = retail_probe_lines("probe_closer")
        .into_iter()
        .map(|l| match l.as_str() {
            "PROBE closer_second_unrounded 1" => "PROBE closer_second_unrounded 0".into(),
            "PROBE closer_first_rounds 1" => "PROBE closer_first_rounds 0".into(),
            "PROBE closer_diff_rounds 0" => "PROBE closer_diff_rounds 1".into(),
            _ => l,
        })
        .collect();
    assert_eq!(host.script_log, uo);
}

/// 1.1d keeps differences and roots on the x87 stack, and `fsin` and `fcos`
/// reduce by the FPU's own pi (cod11-gsc-object-model.md 9.3).
#[test]
fn probe_math_matches_retail() {
    let (mut vm, main) = install("probe_math");
    let mut host = GameHost::new(
        &vcod_server::game::profile::COD1_11,
        vec![String::new(); 2048],
    );
    vm.call_now(&mut host, main, None, Vec::new())
        .unwrap_or_else(|e| panic!("probe_math main errored: {e:?}"));

    assert_eq!(host.script_log, retail_probe_lines("probe_math"));
}

/// The lines that differ from 1.1d's, on 1.5b and UO: float differences, the
/// normalize's reciprocal stored, libm's `sin` and `cos`.
#[test]
fn probe_math_matches_retail_uo() {
    const UO: &[(&str, &str)] = &[
        ("dist_diff_kept", "8388608p1"),
        ("dsq_diff_kept", "8388608p25"),
        ("norm_a", "0 0 16777215p-24"),
        ("norm_b", "0 8389632p-35 8388608p-23"),
        ("norm_c", "15486662p-26 -10324441p-25 15486662p-24"),
        ("sin_180", "9253170p-76"),
        ("sin_36000", "9276554p-71"),
        ("cos_90", "9253170p-77"),
        ("sin_1e24", "-12107095p-24"),
    ];
    let (mut vm, main) = install("probe_math");
    let mut host = GameHost::new(
        &vcod_server::game::profile::COD1_UO,
        vec![String::new(); 2048],
    );
    vm.call_now(&mut host, main, None, Vec::new())
        .unwrap_or_else(|e| panic!("probe_math main errored: {e:?}"));

    let uo: Vec<String> = retail_probe_lines("probe_math")
        .into_iter()
        .map(|l| {
            let name = l.split(' ').nth(1).unwrap_or_default();
            match UO.iter().find(|(n, _)| *n == name) {
                Some((n, v)) => format!("PROBE {n} {v}"),
                None => l,
            }
        })
        .collect();
    assert_eq!(host.script_log, uo);
}

/// Float sums under the roots, libm's trig on radians times the double `M_PI /
/// 180`, `int()`'s `fistp` (cod2-gsc-diff.md 7).
#[test]
fn probe_math_matches_retail_cod2() {
    use vcod_server::game::profile::COD2;
    let path = "maps/mp/gametypes/probe_math".to_string();
    let text = std::fs::read_to_string("tests/fixtures/cod2/probe_math.gsc")
        .expect("read cod2/probe_math.gsc");
    let mut vm = Vm::new();
    vm.apply_profile(&COD2.vm);
    let mut loader = Loader::with_dialect(
        Box::new(ProbeSource {
            path: path.clone(),
            text,
        }),
        COD2.vm.dialect,
    );
    loader
        .load(&mut vm, &path)
        .unwrap_or_else(|e| panic!("cod2/probe_math does not load: {e:?}"));
    let main = vm.func_ref(&path, "main");
    let mut host = GameHost::new(&COD2, vec![String::new(); 2048]);
    vm.call_now(&mut host, main, None, Vec::new())
        .unwrap_or_else(|e| panic!("cod2/probe_math main errored: {e:?}"));

    let retail = std::fs::read_to_string("tests/fixtures/cod2/probe_math.txt")
        .expect("read cod2/probe_math.txt");
    let retail: Vec<&str> = retail.lines().filter(|l| l.starts_with("PROBE ")).collect();
    assert_eq!(host.script_log, retail);
}

/// `default_mp.cfg` sets `scr_allow_fg42 0`, and `makeCvarServerInfo` never overwrites a
/// value (cod11-gsc-object-model.md 18). The probe mounts no paks, so the test seeds it.
#[test]
fn probe_not_string_matches_retail() {
    let (mut vm, main) = install("probe_not_string");
    let mut host = GameHost::new(
        &vcod_server::game::profile::COD1_11,
        vec![String::new(); 2048],
    );
    host.cvars.set("scr_allow_fg42", "0");
    vm.call_now(&mut host, main, None, Vec::new())
        .unwrap_or_else(|e| panic!("probe_not_string main errored: {e:?}"));

    assert_eq!(host.script_log, retail_probe_lines("probe_not_string"));
}

/// Runs `name`'s `main` and `Callback_StartGameType` on a bare `GameHost`, the think pass
/// after each 50 ms frame: through `call_now`, and again through `start_thread` if it
/// suspends. Returns the log and the error a thread died of.
fn run_stale_probe(name: &str, frames: i32) -> (Vec<String>, Option<String>) {
    let run = |threaded: bool| {
        let (mut vm, main) = install(name);
        let mut host = GameHost::new(
            &vcod_server::game::profile::COD1_11,
            vec![String::new(); 2048],
        );
        vm.call_now(&mut host, main, None, Vec::new())
            .unwrap_or_else(|e| panic!("{name} main errored: {e:?}"));
        let level = vm.level_id();
        let callback = vm.with_cx(|cx| {
            let field = cx.intern_folded("callbackstartgametype");
            cx.get_field(level, field)
        });
        let Value::Function(callback) = callback else {
            panic!("level.callbackStartGameType is {callback:?}, not a function");
        };
        if !threaded {
            let r = vm.call_now(&mut host, callback, None, Vec::new());
            return (host.script_log, r.err().map(|e| e.kind));
        }
        let mut died = None;
        vm.start_thread(&mut host, callback, None, Vec::new());
        for frame in 1..=frames {
            let now_ms = frame * 50;
            host.level_time_ms = now_ms;
            if let Some(e) = vm.run_frame(&mut host, now_ms).first() {
                died.get_or_insert_with(|| e.kind.clone());
            }
            vm.with_cx(|cx| host.run_entity_thinks(cx, now_ms));
        }
        (host.script_log, died)
    };
    let (log, err) = match run(false) {
        (_, Some(vcod_gsc::ErrorKind::SuspendedInImmediateCall)) => run(true),
        r => r,
    };
    (log, err.map(|e| e.to_string()))
}

/// The error retail's section for `name` ends on (`PROBE_FATAL`).
fn retail_probe_fatal(name: &str) -> Option<String> {
    let text = std::fs::read_to_string("../gsc/tests/fixtures/semantics/retail-captures.txt")
        .expect("read retail-captures.txt");
    text.lines()
        .skip_while(|l| l.strip_prefix("# ") != Some(name))
        .skip(1)
        .take_while(|l| !l.starts_with("# "))
        .find_map(|l| l.strip_prefix("PROBE_FATAL ").map(str::to_string))
}

/// A handle lives through `delete()`'s 100 ms window, a destroyed hudelem is
/// dead at once. One probe a fatal case: each kills the retail server.
#[test]
fn probe_stale_handles_match_retail() {
    for name in [
        "probe_stale_handle",
        "probe_stale_ent_method",
        "probe_stale_ent_read",
        "probe_stale_ent_write",
        "probe_stale_hud_method",
        "probe_stale_hud_read",
        "probe_stale_hud_write",
        "probe_stale_self",
        "probe_stale_self_hud",
    ] {
        let (ours, died) = run_stale_probe(name, 12);
        assert_eq!(ours, retail_probe_lines(name), "{name}");
        assert_eq!(died, retail_probe_fatal(name), "{name}");
    }
}

/// One whose own call frees its `self` runs on to its next return or wait
/// (cod11-gsc-language.md 9).
#[test]
fn a_thread_ends_resuming_into_a_freed_self_as_on_retail() {
    let name = "probe_self_free_hud";
    let (ours, died) = run_stale_probe(name, 40);
    assert_eq!(ours, retail_probe_lines(name));
    assert_eq!(died, None);
}

/// The paks with one probe overlaid on its gametype path, beside the real map
/// script. `PakScripts` in `game/script/load.rs` is private.
struct PakWithProbe {
    fs: Rc<dyn AssetSource>,
    path: String,
    text: String,
}

impl ScriptSource for PakWithProbe {
    fn read(&self, canonical: &str) -> Option<String> {
        if canonical == self.path {
            return Some(self.text.clone());
        }
        let raw = self.fs.load::<RawFile>(&format!("{canonical}.gsc")).ok()?;
        Some(raw.text().into_owned())
    }
}

/// Only `mp_pavlov.gsc`'s `main` sets `game["allies"]`, so the probe's two reads order the
/// two `main()`s. It loads as the gametype through `ScriptRuntime::load_from`.
#[test]
fn probe_bootstrap_matches_retail() {
    let Some(fs) = vcod_common::testing::game_fs_11() else {
        return;
    };
    let fs = Rc::new(fs);

    let path = "maps/mp/gametypes/probe_bootstrap".to_string();
    let text = std::fs::read_to_string("../gsc/tests/fixtures/semantics/probe_bootstrap.gsc")
        .expect("read probe_bootstrap.gsc");
    let rt = ScriptRuntime::load_from(
        Box::new(PakWithProbe {
            fs: fs.clone(),
            path,
            text,
        }),
        fs,
        "mp_pavlov",
        "probe_bootstrap",
        vec![String::new(); 2048],
        probe_cvars(),
        None,
        Rc::new(vcod_server::weapons::WeaponTable::empty()),
        0,
        Carry::default(),
    )
    .expect("load mp_pavlov on probe_bootstrap");

    assert_eq!(rt.script_log(), retail_probe_lines("probe_bootstrap"));
}

/// What a level boundary leaves of `game[]`, `level` and an entity handle. `rotation` is
/// `sv_mapRotation`: one to the same map restarts it (cod11-map-cycle.md 4.2). A new level
/// starts a new log, so the collector flushes when the serverId moves.
fn run_persist_probe(name: &str, rotation: Option<&str>) -> Vec<String> {
    let fs = vcod_common::testing::game_fs_11().expect("game_fs_11, checked by the caller");
    let text = std::fs::read_to_string(format!("../gsc/tests/fixtures/semantics/{name}.gsc"))
        .unwrap_or_else(|e| panic!("read {name}.gsc: {e}"));

    let mut now = std::time::Instant::now();
    let cfg = vcod_server::ServerConfig {
        hostname: "vcod probe".into(),
        ..crate::common::cfg("mp_pavlov", name)
    };
    let mut sv = vcod_server::Server::new(cfg, now);
    sv.overlay_script(&format!("maps/mp/gametypes/{name}"), &text);
    if let Some(r) = rotation {
        sv.set_cvar("sv_mapRotation", r);
    }
    sv.load_scripts(Rc::new(fs))
        .unwrap_or_else(|e| panic!("load mp_pavlov on {name}: {e:#}"));

    // The retail side is `run_probe.sh`'s grep for `PROBE ` lines; `ExitLevel`
    // writes one of its own (map-cycle doc 2).
    let probe_lines = |log: &[String]| -> Vec<String> {
        log.iter()
            .filter(|l| l.starts_with("PROBE "))
            .cloned()
            .collect()
    };
    let mut out: Vec<String> = probe_lines(sv.script_log());
    let mut seen = sv.script_log().len();
    let mut id = sv.server_id();
    for _ in 0..300 {
        now += std::time::Duration::from_millis(50);
        sv.tick(now);
        if sv.server_id() != id {
            id = sv.server_id();
            seen = 0;
        }
        let log = sv.script_log();
        out.extend(probe_lines(&log[seen.min(log.len())..]));
        seen = log.len();
        if out.iter().any(|l| l.starts_with("PROBE after_pass")) {
            break;
        }
    }
    out
}

#[test]
fn probe_persist_restart_matches_retail() {
    if vcod_common::testing::game_fs_11().is_none() {
        return;
    }
    let ours = run_persist_probe("probe_persist_restart", None);
    assert_eq!(ours, retail_probe_lines("probe_persist_restart"));
}

/// `exitLevel(false)`: `game[]` is freed with everything else.
#[test]
fn probe_persist_exit_matches_retail() {
    if vcod_common::testing::game_fs_11().is_none() {
        return;
    }
    let ours = run_persist_probe(
        "probe_persist_exit",
        Some("gametype probe_persist_exit map mp_pavlov map mp_pavlov"),
    );
    assert_eq!(ours, retail_probe_lines("probe_persist_exit"));
}

/// Nothing stamps the startup value again at a load (map-cycle doc 4.5).
#[test]
fn probe_hostname_matches_retail() {
    if vcod_common::testing::game_fs_11().is_none() {
        return;
    }
    let ours = run_persist_probe(
        "probe_hostname",
        Some("gametype probe_hostname map mp_brecourt"),
    );
    assert_eq!(ours, retail_probe_lines("probe_hostname"));
}

/// `exitLevel(true)`: the same end of level, keeping `game[]`.
#[test]
fn probe_persist_exit_save_matches_retail() {
    if vcod_common::testing::game_fs_11().is_none() {
        return;
    }
    let ours = run_persist_probe(
        "probe_persist_exit_save",
        Some("gametype probe_persist_exit_save map mp_pavlov map mp_pavlov"),
    );
    assert_eq!(ours, retail_probe_lines("probe_persist_exit_save"));
}

/// `level.initializing` ends at `Callback_StartGameType`'s first wait: past it
/// a loaded effect is still found, in any case, and a new one ends the thread.
#[test]
fn probe_loadfx_wait_matches_retail() {
    assert_probe_dies_as_on_retail("probe_loadfx_wait", false);
}

/// cod11-gsc-language.md, "Precache builtins". One probe a fatal case: each
/// kills the retail server, where ours ends the thread.
#[test]
fn probe_precache_wait_matches_retail() {
    for name in [
        "probe_precache_empty",
        "probe_precache_icon_full",
        "probe_precache_unknown_item",
        "probe_precache_wait",
        "probe_precache_wait_item",
        "probe_precache_wait_shader",
        "probe_precache_wait_shellshock",
        "probe_precache_wait_string",
    ] {
        assert_probe_dies_as_on_retail(name, false);
    }
}

/// cod11-gsc-language.md 9, "Indexing past the first wait": a precached name is found in
/// any case and reads back as precached. The player-scoped ones run in a connect callback.
#[test]
fn probe_late_index_matches_retail() {
    for (name, player) in [
        ("probe_late_index", false),
        ("probe_late_attach", false),
        ("probe_late_label", false),
        ("probe_late_objective", false),
        ("probe_late_setmodel", false),
        ("probe_late_setshader", false),
        ("probe_late_settext", false),
        ("probe_late_player", true),
        ("probe_late_shellshock", true),
        ("probe_late_shockspan", true),
        ("probe_late_statusicon", true),
        ("probe_late_viewmodel", true),
    ] {
        assert_probe_dies_as_on_retail(name, player);
    }
}

/// cod11-gsc-object-model.md 24.
#[test]
fn probe_attach_matches_retail() {
    for name in [
        "probe_attach_badindex",
        "probe_attach_badtag",
        "probe_attach_slots",
        "probe_attach_twice",
        "probe_attach_twice_notag",
        "probe_detach_missing",
    ] {
        assert_probe_dies_as_on_retail(name, false);
    }
}

/// Runs `name` as mp_pavlov's gametype through the real bootstrap for four
/// frames, a client connecting on the second when `player` is set, and
/// compares its lines and the error it dies of with retail's.
fn assert_probe_dies_as_on_retail(name: &str, player: bool) {
    let Some(fs) = vcod_common::testing::game_fs_11() else {
        return;
    };
    let fs = Rc::new(fs);
    let path = format!("maps/mp/gametypes/{name}");
    let text = std::fs::read_to_string(format!("../gsc/tests/fixtures/semantics/{name}.gsc"))
        .unwrap_or_else(|e| panic!("read {name}.gsc: {e}"));
    let mut rt = ScriptRuntime::load_from(
        Box::new(PakWithProbe {
            fs: fs.clone(),
            path,
            text,
        }),
        fs,
        "mp_pavlov",
        name,
        vec![String::new(); 2048],
        probe_cvars(),
        None,
        Rc::new(vcod_server::weapons::WeaponTable::empty()),
        0,
        Carry::default(),
    )
    .unwrap_or_else(|e| panic!("load mp_pavlov on {name}: {e:?}"));
    for frame in 1..=4 {
        if player && frame == 2 {
            rt.push_client_event(ClientEvent::Connect {
                slot: 0,
                name: "probe".into(),
            });
        }
        rt.run_frame(frame * 50);
    }
    let ours: Vec<&String> = rt
        .script_log()
        .iter()
        .filter(|l| l.starts_with("PROBE "))
        .collect();
    assert_eq!(
        ours,
        retail_probe_lines(name).iter().collect::<Vec<_>>(),
        "{name}"
    );
    let died: Vec<String> = rt
        .aborts()
        .iter()
        .map(|e| {
            e.split_once(": ")
                .map_or(e.as_str(), |(_, t)| t)
                .to_string()
        })
        .collect();
    assert_eq!(died, Vec::from_iter(retail_probe_fatal(name)), "{name}");
}
