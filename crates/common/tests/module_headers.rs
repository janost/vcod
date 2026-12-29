//! Every source file says in a `//!` header what it owns, which is what `tools/layout.sh` lists.

use vcod_common::testing::rust_files;

use crate::doc_names::{from_root, root};

/// Still without a header.
const UNHEADED: [&str; 3] = [
    "crates/client/src/cod4_hud/weapon_info.rs",
    "crates/client/src/fx/mod.rs",
    "crates/common/src/collision/tests.rs",
];

/// Whether the file's `//!` header says more than where it was ported from.
fn has_header(source: &str) -> bool {
    let mut port = false;
    source
        .lines()
        .skip_while(|l| !l.starts_with("//!"))
        .map_while(|l| l.strip_prefix("//!"))
        .any(|l| {
            let text = l.trim();
            port |= text.starts_with("Contains routines ported");
            let says = !port && !text.is_empty();
            port &= !text.contains("See NOTICE.");
            says
        })
}

#[test]
fn every_source_file_has_a_header() {
    let mut seen = 0;
    let mut bare = Vec::new();
    for path in rust_files(&root().join("crates")) {
        let rel = from_root(&path);
        if !rel.contains("/src/") || UNHEADED.contains(&rel.as_str()) {
            continue;
        }
        seen += 1;
        if !has_header(&std::fs::read_to_string(&path).unwrap()) {
            bare.push(rel);
        }
    }
    assert!(seen > 500, "found only {seen} source files");
    assert!(bare.is_empty(), "no `//!` header: {bare:#?}");
}
