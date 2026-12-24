//! The server's code takes its field tables off the game it runs
//! (`host.defs.proto`, `Server`'s `game.proto`): 1.1's named in place built
//! UO's corpses one field short, and the snapshot of one read past its end.

use std::path::Path;

/// The files that may name a protocol: the per-game tables, 1.1's defaults
/// and the tests on the version.
const ALLOWED: [&str; 8] = [
    "configstrings.rs",
    "cvars.rs",
    "defs.rs",
    "game/host.rs",
    "game/profile.rs",
    "game/turret.rs",
    "server.rs",
    "server/level.rs",
];

/// Whether the file is a test module on its own.
fn is_test_file(name: &str) -> bool {
    name.ends_with("tests.rs") || name.ends_with("_ab.rs")
}

/// `path:line` of each protocol constant named ahead of a file's test module.
fn named(root: &Path, dir: &Path, out: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            named(root, &path, out);
            continue;
        }
        let rel = path.strip_prefix(root).unwrap().to_string_lossy();
        let rel = rel.replace('\\', "/"); // ALLOWED's, on Windows too
        if !rel.ends_with(".rs") || is_test_file(&rel) || ALLOWED.contains(&&*rel) {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        let code = text
            .lines()
            .take_while(|l| !(l.starts_with("mod ") && l.ends_with("tests {")));
        for (i, line) in code.enumerate() {
            if line.contains("PROTOCOL_V") && !line.trim_start().starts_with("//") {
                out.push(format!("{rel}:{}: {}", i + 1, line.trim()));
            }
        }
    }
}

#[test]
fn server_code_takes_its_field_tables_off_the_running_game() {
    let src = Path::new(vcod_common::manifest_dir!()).join("../server/src");
    for file in ALLOWED {
        let text = std::fs::read_to_string(src.join(file)).unwrap();
        assert!(text.contains("PROTOCOL_V"), "{file} needs no exception");
    }
    let mut out = Vec::new();
    named(&src, &src, &mut out);
    assert!(
        out.is_empty(),
        "name no protocol here, use the running game's (host.defs.proto, game.proto): {out:#?}"
    );
}
