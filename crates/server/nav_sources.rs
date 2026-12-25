// What a nav graph is built by: files, and directories for every `.rs`
// under them, from this package. `build.rs` hashes them, `nav::disk` keys the
// graphs on that which are to outlive the binary, and its tests hold the
// graph code to these lists; both include this file.

/// Every game's.
const NAV_SOURCES: [&str; 18] = [
    "src/nav/build.rs",
    "src/nav/cache.rs",
    "src/nav/consts.rs",
    "src/nav/disk.rs",
    "src/nav/graph.rs",
    "src/nav/memo.rs",
    "src/nav/probe.rs",
    "src/nav/spawns.rs",
    "src/nav/walk.rs",
    "src/world.rs",
    "src/game/hulls.rs",
    "../common/src",
    // The dependencies and the features they are built with.
    "../../Cargo.lock",
    "../../Cargo.toml",
    "../common/Cargo.toml",
    "../workspace-hack/Cargo.toml",
    "Cargo.toml",
    "nav_sources.rs",
];

/// The environment variable each game's hash is built in under, and its
/// files beside [`NAV_SOURCES`]. 1.1, 1.5 and United Offensive have none.
const NAV_GAMES: [(&str, &[&str]); 3] = [
    ("VCOD_NAV_SOURCES", &[]),
    (
        "VCOD_NAV_SOURCES_COD2",
        &[
            "src/nav/cod2.rs",
            "src/bots/bridge.rs",
            "../cod2/src",
            "../cod2/Cargo.toml",
        ],
    ),
    (
        "VCOD_NAV_SOURCES_COD4",
        &[
            "src/nav/cod4.rs",
            "src/bots/bridge.rs",
            "src/game/cod4/clip.rs",
            "../cod4/src",
            "../cod4/Cargo.toml",
        ],
    ),
];

/// The files under `lists`, sorted.
fn nav_files<'a>(lists: impl IntoIterator<Item = &'a &'a str>) -> Vec<std::path::PathBuf> {
    fn collect(p: &std::path::Path, files: &mut Vec<std::path::PathBuf>) {
        if !p.is_dir() {
            files.push(p.into());
            return;
        }
        for e in std::fs::read_dir(p).unwrap_or_else(|e| panic!("{}: {e}", p.display())) {
            let p = e.expect("a directory entry").path();
            if p.is_dir() || p.extension().is_some_and(|x| x == "rs") {
                collect(&p, files);
            }
        }
    }
    let mut files = Vec::new();
    for s in lists {
        collect(std::path::Path::new(s), &mut files);
    }
    files.sort();
    files
}

/// What of the file `path` a graph can depend on: a test file nothing
/// (`None`), a `.rs` file its lines without the blank ones, the line
/// comments and each `#[cfg(test)] mod x { .. }` at column 0, any other file
/// all of it.
fn nav_code(path: &str, text: &str) -> Option<String> {
    if !path.ends_with(".rs") {
        return Some(text.into());
    }
    let test = |part: &str| matches!(part, "tests" | "tests.rs") || part.ends_with("_tests.rs");
    if path.split('/').any(test) {
        return None;
    }
    let mut out = String::new();
    let mut lines = text.lines().peekable();
    while let Some(l) = lines.next() {
        let is_mod = |n: &&str| {
            let vis = ["pub(crate) ", "pub(super) ", "pub ", ""];
            let n = vis.iter().find_map(|v| n.strip_prefix(v)).unwrap_or(n);
            n.starts_with("mod ") && n.ends_with(" {")
        };
        if l == "#[cfg(test)]" && lines.next_if(is_mod).is_some() {
            // To its closing brace; what a raw string ends early on counts.
            lines.by_ref().find(|l| *l == "}");
            continue;
        }
        let code = l.trim_start();
        if !code.is_empty() && !code.starts_with("//") {
            out.push_str(l);
            out.push('\n');
        }
    }
    Some(out)
}

/// FNV-1a 64 over each file's name and [`nav_code`], then `build`.
fn nav_hash<'a>(files: impl IntoIterator<Item = (&'a str, &'a str)>, build: &str) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    let mut eat = |s: &str| {
        for &b in s.as_bytes().iter().chain(&[0]) {
            hash = (hash ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
        }
    };
    for (path, text) in files {
        if let Some(code) = nav_code(path, text) {
            eat(path);
            eat(&code);
        }
    }
    eat(build);
    hash
}
