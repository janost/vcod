//! What AGENTS.md, README.md, `docs/*.md`, `docs/dev` and `docs/features` name in backticks and
//! code blocks exists: a file of the repo, the last part of an `a::b` path as a word of the code, a
//! `--flag`, a `NAME=` variable. The `a::b` paths of the code's own `//` comments too. A name that
//! left may stand beside its commit (`` `x.rs` at commit `abc` ``). It cannot tell whether what the
//! docs say of a name is true.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use vcod_common::testing::rust_files;
use vcod_common::text::utf8_or_latin1;

/// What the runs write, not the repo.
const OUTPUT_FILES: [&str; 2] = ["soak.md", "summary.md"];
/// The first part of a path into retail's own code (the Mac builds' symbols) or ODE's.
const RETAIL_TYPES: [&str; 10] = [
    "CParticle",
    "FxScheduler",
    "GPGroup",
    "GfxWorld",
    "MaterialTextureDef",
    "Particle",
    "PrimitiveTemplate",
    "UiContext",
    "XModel",
    "dxJoint",
];
/// The first part of a path into std or a crate vcod uses.
const LIBRARIES: [&str; 2] = ["String", "kira"];
/// Flags and variables of other programs: cargo, git, gh, jemalloc and Mesa.
const FOREIGN: [&str; 5] = [
    "--commit",
    "--no-ff",
    "--workflow",
    "MALLOC_CONF",
    "RADV_DEBUG",
];
/// The table of the probe modes that left, each with its commit.
const CLOSED_PROBES: &str = "crates/gsc/tests/fixtures/semantics/client-probes/README.md";

const FILE_ENDINGS: [&str; 8] = ["rs", "sh", "py", "md", "toml", "yml", "wgsl", "java"];

pub(crate) fn root() -> PathBuf {
    Path::new(vcod_common::manifest_dir!()).join("../..")
}

fn read(path: &Path) -> String {
    utf8_or_latin1(std::fs::read(path).unwrap())
}

/// The repo's files. Links and the ignored folders are left out: a local note would vouch for a
/// name.
fn repo_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let (path, kind) = (entry.path(), entry.file_type().unwrap());
        let name = entry.file_name().to_string_lossy().into_owned();
        let skip = ["target", "tmp", "private"].contains(&name.as_str())
            || name.starts_with('.') && name != ".github";
        if kind.is_dir() && !skip {
            repo_files(&path, out);
        } else if kind.is_file() {
            out.push(path);
        }
    }
}

/// `path` from the repo's root, with `/` on Windows too.
pub(crate) fn from_root(path: &Path) -> String {
    let rel = path.strip_prefix(root()).unwrap().to_string_lossy();
    rel.replace('\\', "/")
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c| !is_word(c)).filter(|w| !w.is_empty())
}

/// Where `line`'s comment starts, if it has one.
fn comment_at(line: &str) -> Option<usize> {
    let mut slashes = line.match_indices("//").map(|(i, _)| i);
    slashes.find(|&i| line[..i].ends_with(char::is_whitespace) || i == 0)
}

/// What the code has: the text and words of the `.rs` files without comments, and of the scripts.
struct Code {
    rust: String,
    words: HashSet<String>,
    scripts: String,
}

impl Code {
    fn read(files: &[PathBuf]) -> Code {
        let (mut rust, mut scripts) = (String::new(), String::new());
        for path in rust_files(&root().join("crates")) {
            // This file's own lists would vouch for what they hold.
            if path.file_name().is_some_and(|n| n == "doc_names.rs") {
                continue;
            }
            for line in read(&path).lines() {
                rust.push_str(&line[..comment_at(line).unwrap_or(line.len())]);
                rust.push('\n');
            }
        }
        for path in files {
            let of = |d: &str| path.starts_with(root().join(d));
            let is_doc = path.extension().is_some_and(|e| e == "md");
            if !is_doc && (of("tools") || of(".github") || of("examples")) {
                scripts.push_str(&read(path));
            }
        }
        let words = words(&rust).map(str::to_string).collect();
        Code {
            rust,
            words,
            scripts,
        }
    }

    /// `a::b::c` by its last part; one that ends in `_` is a prefix (`FL_*`, a test filter).
    fn has_item(&self, last: &str) -> bool {
        match last.ends_with('_') {
            true => self.words.iter().any(|w| w.starts_with(last)),
            false => self.words.contains(last),
        }
    }

    /// `--some-flag` as a field `some_flag:`, a string or a script's text.
    fn has_flag(&self, flag: &str) -> bool {
        let name = flag.trim_start_matches('-');
        let field = format!("{}:", name.replace('-', "_"));
        let is_field = |(i, _): (usize, &str)| !self.rust[..i].ends_with(is_word);
        self.rust.match_indices(&field).any(is_field)
            || self.rust.contains(&format!("\"{name}\""))
            || self.rust.contains(flag)
            || self.scripts.contains(flag)
    }

    fn has_variable(&self, name: &str) -> bool {
        self.words.contains(name) || words(&self.scripts).any(|w| w == name)
    }
}

/// The backticked spans and code block lines of a doc, each with its line. A span may wrap.
fn spans(text: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let (mut fence, mut open) = (false, None::<(usize, String)>);
    for (n, line) in text.lines().enumerate().map(|(i, l)| (i + 1, l)) {
        if line.trim_start().starts_with("```") {
            fence = !fence;
            open = None;
        } else if fence {
            out.push((n, line.to_string()));
        } else if line.trim().is_empty() {
            open = None;
        } else {
            let mut parts = line.split('`');
            let first = parts.next().unwrap_or("");
            if let Some((_, s)) = &mut open {
                s.push(' ');
                s.push_str(first);
            }
            for part in parts {
                match open.take() {
                    // Its end, with what follows for "at commit".
                    Some((at, s)) => {
                        let left = part.trim_start().starts_with("at commit");
                        if !left {
                            out.push((at, s));
                        }
                    }
                    None => open = Some((n, part.to_string())),
                }
            }
        }
    }
    out
}

/// `text`'s runs of path characters that end in a source file's ending.
fn file_names(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c| !(is_word(c) || "./-+*<>${}~".contains(c)))
        .map(|t| t.trim_matches('.').trim_start_matches('/'))
        .filter(|t| !t.contains(['*', '<', '>', '$', '{', '}', '~']))
        .filter(|t| {
            t.rsplit_once('.').is_some_and(|(stem, end)| {
                FILE_ENDINGS.contains(&end) && stem.ends_with(|c| is_word(c) || c == '-')
            })
        })
}

/// `text`'s `a::b::c` paths.
fn item_paths(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c| !(is_word(c) || c == ':'))
        .map(|t| t.trim_matches(':'))
        .filter(|t| t.contains("::") && !t.replace("::", "").contains(':'))
}

fn is_ours(path: &str) -> bool {
    let first = path.split("::").next().unwrap_or("");
    // A gsc file's name starts with `_` (`_teams::CountPlayers`).
    !first.starts_with('_') && !RETAIL_TYPES.contains(&first) && !LIBRARIES.contains(&first)
}

fn flags(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c| !(is_word(c) || c == '-'))
        .filter(|t| t.starts_with("--") && t[2..].starts_with(|c: char| c.is_ascii_lowercase()))
}

/// `NAME` of each `NAME=`.
fn variables(text: &str) -> impl Iterator<Item = &str> {
    text.match_indices('=').filter_map(|(i, _)| {
        let name = text[..i].rsplit(|c| !is_word(c)).next()?;
        let shouts = |c: char| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_';
        let before = text[..i - name.len()].chars().next_back();
        (name.len() > 2
            && name.starts_with(|c: char| c.is_ascii_uppercase())
            && name.chars().all(shouts)
            && before != Some('$'))
        .then_some(name)
    })
}

fn listed(bad: &BTreeMap<String, Vec<String>>) -> String {
    let line = |(name, at): (&String, &Vec<String>)| format!("{name}: {}", at.join(", "));
    bad.iter().map(line).collect::<Vec<_>>().join("\n")
}

#[test]
fn every_name_in_the_docs_is_in_the_code() {
    let root = root();
    let mut files = Vec::new();
    repo_files(&root, &mut files);
    let code = Code::read(&files);
    let names: Vec<String> = (files.iter())
        .map(|f| format!("/{}", from_root(f)))
        .collect();
    let closed = read(&root.join(CLOSED_PROBES));
    let closed: BTreeSet<&str> = flags(&closed).collect();

    let (mut seen, mut bad) = ([0; 4], BTreeMap::<String, Vec<String>>::new());
    for path in &files {
        let rel = from_root(path);
        let folder = rel.rsplit_once('/').map_or("", |(d, _)| d);
        let read_here = ["AGENTS.md", "README.md"].contains(&&*rel)
            || rel.ends_with(".md") && ["docs", "docs/dev", "docs/features"].contains(&folder);
        if !read_here {
            continue;
        }
        for (line, span) in spans(&read(path)) {
            let mut check = |kind: usize, name: &str, there: bool| {
                seen[kind] += 1;
                if !there {
                    let at = bad.entry(name.to_string()).or_default();
                    at.push(format!("{rel}:{line}"));
                }
            };
            for f in file_names(&span) {
                let base = f.rsplit('/').next().unwrap_or(f);
                let end = format!("/{f}");
                let there = names.iter().any(|n| n.ends_with(&end));
                check(0, f, there || OUTPUT_FILES.contains(&base));
            }
            for p in item_paths(&span).filter(|p| is_ours(p)) {
                check(1, p, code.has_item(p.rsplit("::").next().unwrap()));
            }
            for f in flags(&span) {
                let there = closed.contains(f) || FOREIGN.contains(&f) || code.has_flag(f);
                check(2, f, there);
            }
            for v in variables(&span) {
                check(3, v, FOREIGN.contains(&v) || code.has_variable(v));
            }
        }
    }
    assert!(seen.iter().all(|&n| n > 50), "the scan found only {seen:?}");
    assert!(bad.is_empty(), "names not in the code:\n{}", listed(&bad));
}

#[test]
fn every_path_in_a_comment_is_in_the_code() {
    let root = root();
    let code = Code::read(&[]);
    let (mut seen, mut bad) = (0, BTreeMap::<String, Vec<String>>::new());
    for path in rust_files(&root.join("crates")) {
        for (i, line) in read(&path).lines().enumerate() {
            let comment = comment_at(line).map_or("", |at| &line[at..]);
            for p in item_paths(comment).filter(|p| is_ours(p)) {
                seen += 1;
                if !code.has_item(p.rsplit("::").next().unwrap()) {
                    let rel = from_root(&path);
                    let at = bad.entry(p.to_string()).or_default();
                    at.push(format!("{rel}:{}", i + 1));
                }
            }
        }
    }
    assert!(seen > 1000, "the scan found only {seen} paths");
    assert!(bad.is_empty(), "names not in the code:\n{}", listed(&bad));
}

/// `--locked` aside, which only CI needs.
#[test]
fn ci_runs_the_cargo_lines_of_agents_md() {
    let root = root();
    let plain = |s: &str| {
        let s = s.replace("\"$RUNNER_TEMP/cargo-deny\"", "cargo deny");
        let words = s.split_whitespace().filter(|w| *w != "--locked");
        words.collect::<Vec<_>>().join(" ")
    };
    let ci = plain(&read(&root.join(".github/workflows/ci.yml")));
    let agents = read(&root.join("AGENTS.md"));
    let (_, block) = agents.split_once("### What CI runs").unwrap();
    let block = block.split("```").nth(1).unwrap();
    let lines: Vec<String> = (block.lines())
        .filter(|l| l.starts_with("cargo "))
        .map(|l| plain(l.split(" #").next().unwrap()))
        .collect();
    assert!(lines.len() > 3, "{lines:?}");
    for line in lines {
        assert!(ci.contains(&line), "ci.yml does not run `{line}`");
    }
}
