//! Every test has a run that starts it. An `#[ignore]`d one is named in
//! `docs/dev/testing.md`, gives cargo a reason and matches a filter of
//! `tools/gate.sh` or `tools/render_gate.sh`, or its reason says who runs it
//! by hand (`tool:`, `live:`). One that asks for the UO or 1.5 paks matches
//! the gate's UO pass, and an example with tests sets `test = true`.
//!
//! A test counts as named when the doc spells its name, a prefix of it in
//! backticks (`cod2_live_`), or a filter that reaches it: its file's stem
//! or its parent module followed by `::` (`bots::`, `cod4::bots::`).

use std::path::{Path, PathBuf};

/// Every `.rs` file under `crates/`, skipping build output.
fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy();
        if path.is_dir() {
            if name != "target" && !name.starts_with('.') {
                rust_files(&path, out);
            }
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// Each ignored test in `src`: the line of its attribute, its fn name and the
/// reason, empty for a bare attribute.
fn ignored(src: &str) -> Vec<(usize, String, String)> {
    let lines: Vec<&str> = src.lines().map(str::trim).collect();
    let mut out = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        if !l.starts_with("#[ignore") {
            continue;
        }
        let reason = l.strip_prefix("#[ignore = \"").unwrap_or_default();
        let Some(name) = lines[i + 1..]
            .iter()
            .find(|l| !l.starts_with("#[") && !l.starts_with("//"))
            .and_then(|l| l.split("fn ").nth(1))
            .map(|rest| rest.split(['(', '<']).next().unwrap().to_string())
        else {
            continue;
        };
        out.push((i, name, reason.to_string()));
    }
    out
}

/// The module path libtest prints for line `at` of `src`, the file `rel`
/// under `crates/<name>/` (`src/bots/cod4.rs`, `tests/bots.rs`): the file's
/// own path, then each inline `mod` whose body holds the line.
fn module_of(rel: &str, src: &str, at: usize) -> String {
    let file = rel.split_once('/').map_or(rel, |(_, r)| r);
    let file = file.trim_end_matches(".rs");
    let mut path: Vec<&str> = file
        .split('/')
        .filter(|w| !["lib", "main", "mod"].contains(w))
        .collect();
    let lines: Vec<&str> = src.lines().collect();
    for (i, l) in lines[..at].iter().enumerate() {
        let body = l.trim_start();
        let name = body.trim_start_matches("pub ").strip_prefix("mod ");
        let Some(name) = name.and_then(|n| n.strip_suffix(" {")) else {
            continue;
        };
        let close = format!("{}}}", &l[..l.len() - body.len()]);
        if !lines[i..at].contains(&close.as_str()) {
            path.push(name);
        }
    }
    path.join("::") + "::"
}

/// The words of a shell script's array `name=(...)`.
fn array<'a>(script: &'a str, name: &str) -> Vec<&'a str> {
    let open = format!("\n{name}=(");
    let list = script
        .split_once(&open)
        .and_then(|(_, r)| r.split_once(')'));
    let (list, _) = list.unwrap_or_else(|| panic!("no {name}=( in the script"));
    list.split_whitespace().collect()
}

/// Whether `word` reads as a libtest filter, not as shell.
fn is_filter(word: &str) -> bool {
    word.chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "_:".contains(c))
}

/// The filters after each `--ignored` of a gate script.
fn ignored_filters(script: &str) -> Vec<&str> {
    script
        .lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .filter_map(|l| l.split_once("--ignored "))
        .flat_map(|(_, r)| r.split_whitespace().take_while(|w| is_filter(w)))
        .collect()
}

/// Whether `doc` names the test `name` in `file`.
fn named(doc: &str, file: &Path, name: &str) -> bool {
    if doc.contains(name) {
        return true;
    }
    let stem = file.file_stem().unwrap().to_string_lossy();
    let parent = file
        .parent()
        .unwrap()
        .file_name()
        .unwrap()
        .to_string_lossy();
    if doc.contains(&format!("{stem}::")) && stem != "mod" && stem != "tests" {
        return true;
    }
    if (stem == "mod" || stem == "tests") && doc.contains(&format!("{parent}::")) {
        return true;
    }
    doc.split('`')
        .skip(1)
        .step_by(2)
        .any(|code| code.len() > 4 && code.ends_with('_') && name.starts_with(code))
}

/// Every `.rs` file under `crates/` with its path from there and its text,
/// but this one, whose samples are no tests.
fn sources() -> Vec<(PathBuf, String, String)> {
    let crates = Path::new(vcod_common::manifest_dir!()).join("..");
    let mut files = Vec::new();
    rust_files(&crates, &mut files);
    files.sort();
    files.retain(|f| !f.ends_with("ignored_tests_named.rs"));
    files
        .into_iter()
        .map(|f| {
            let src = std::fs::read_to_string(&f).unwrap();
            let rel = f.strip_prefix(&crates).unwrap().display().to_string();
            (f, rel.replace('\\', "/"), src)
        })
        .collect()
}

fn read(rel: &str) -> String {
    std::fs::read_to_string(Path::new(vcod_common::manifest_dir!()).join(rel)).unwrap()
}

#[test]
fn every_ignored_test_is_named_in_testing_md_and_has_a_run() {
    let doc = read("../../docs/dev/testing.md");
    let gates = read("../../tools/gate.sh") + &read("../../tools/render_gate.sh");
    let filters = ignored_filters(&gates);
    let mut seen = 0;
    let mut wrong = Vec::new();
    for (file, rel, src) in sources() {
        for (at, name, reason) in ignored(&src) {
            seen += 1;
            if reason.is_empty() {
                wrong.push(format!("{rel}: {name} has a bare #[ignore]"));
            }
            if !named(&doc, &file, &name) {
                wrong.push(format!("{rel}: {name} is not in docs/dev/testing.md"));
            }
            let (_, in_crate) = rel.split_once('/').unwrap();
            let path = module_of(in_crate, &src, at) + &name;
            let by_hand = reason.starts_with("tool:") || reason.starts_with("live:");
            if !by_hand && !filters.iter().any(|f| path.contains(f)) {
                wrong.push(format!(
                    "{rel}: no gate runs {path}: add its filter to tools/gate.sh, \
                     or start the reason with `tool:` or `live:`"
                ));
            }
        }
    }
    assert!(seen > 20, "found only {seen} ignored tests");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The server's whole suite runs at the UO tree, the other crates' only
/// where the gate's `uo_tests` reach.
#[test]
fn every_test_on_the_uo_or_15_paks_is_in_the_gates_uo_pass() {
    let gate = read("../../tools/gate.sh");
    let filters = array(&gate, "uo_tests");
    let (mut seen, mut wrong) = (0, Vec::new());
    for (_, rel, src) in sources() {
        let Some(("client" | "common" | "gsc", in_crate)) = rel.split_once('/') else {
            continue;
        };
        if in_crate == "src/testing.rs" || in_crate.starts_with("examples/") {
            continue;
        }
        for (at, line) in src.lines().enumerate() {
            if !["uo_fs()", "game_fs_15()"].iter().any(|f| line.contains(f)) {
                continue;
            }
            seen += 1;
            let path = module_of(in_crate, &src, at);
            if !filters.iter().any(|f| path.contains(f)) {
                wrong.push(format!(
                    "{rel}:{}: put the test into a `mod uo`, no gate runs it at a UO tree",
                    at + 1
                ));
            }
        }
    }
    assert!(seen > 20, "found only {seen} calls");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// `cargo test --tests` builds an example's tests only when the manifest
/// says `test = true`.
#[test]
fn every_example_with_tests_runs_them() {
    let mut wrong = Vec::new();
    for (file, rel, src) in sources() {
        let Some((krate, name)) = rel.split_once("/examples/") else {
            continue;
        };
        if !src.lines().any(|l| l.trim() == "#[test]") {
            continue;
        }
        let name = name.trim_end_matches(".rs");
        let manifest = file.parent().unwrap().join("../Cargo.toml");
        let manifest = std::fs::read_to_string(manifest).unwrap();
        let own = manifest
            .split("[[example]]")
            .skip(1)
            .map(|t| t.split("\n[").next().unwrap())
            .any(|t| t.contains(&format!("name = \"{name}\"")) && t.contains("test = true"));
        if !own {
            wrong.push(format!(
                "crates/{krate}: example {name} needs `test = true`"
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn the_check_reads_names_reasons_and_filters() {
    let src = "#[test]\n#[ignore]\nfn bare() {}\n#[test]\n#[ignore = \"why\"]\n\
               #[cfg(unix)]\npub fn given<T>() {}\n";
    let got: Vec<(String, bool)> = ignored(src)
        .into_iter()
        .map(|(_, name, reason)| (name, reason.starts_with("why")))
        .collect();
    assert_eq!(got, [("bare".into(), false), ("given".into(), true)]);
    let src = "mod a {\n    fn f() {}\n}\nmod tests {\n    mod uo {\n        here\n    }\n}\n";
    assert_eq!(module_of("src/fx/efx.rs", src, 5), "fx::efx::tests::uo::");
    assert_eq!(module_of("src/play/mod.rs", src, 3), "play::");
    let gate = "\nuo_tests=(uo:: a::)\n# x --ignored no::\n\tcheck -- --ignored b:: c --skip d\nx.sh --ignored >> log\n";
    assert_eq!(array(gate, "uo_tests"), ["uo::", "a::"]);
    assert_eq!(ignored_filters(gate), ["b::", "c"]);
    let doc = "run `bots::`, `cod2_live_` and `cod4::bots::`";
    assert!(named(doc, Path::new("server/tests/bots.rs"), "a_bot"));
    assert!(named(
        doc,
        Path::new("client/play/cod2_soak.rs"),
        "cod2_live_x"
    ));
    assert!(named(doc, Path::new("server/src/cod4/bots.rs"), "join"));
    assert!(!named(doc, Path::new("server/src/game/x.rs"), "other"));
}
