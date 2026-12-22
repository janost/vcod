// `VCOD_VERSION` (`../version.rs`), and `VCOD_NAV_SOURCES`: a hash of the
// code a nav graph is built by (`nav_sources.rs`), which `nav::disk` keys the
// graphs on that are to outlive the binary.

use std::path::{Path, PathBuf};

#[path = "../version.rs"]
mod version;

include!("nav_sources.rs");

fn main() {
    version::main();
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=nav_sources.rs");
    let mut files = Vec::new();
    for s in NAV_SOURCES {
        collect(Path::new(s), &mut files);
    }
    files.sort();
    // FNV-1a 64 over each file's name and bytes.
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    let mut eat = |bytes: &[u8]| {
        for &b in bytes.iter().chain(&[0]) {
            hash = (hash ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
        }
    };
    for f in &files {
        // By file: a directory's own time is newer in every fresh checkout,
        // and a rerun rebuilds this crate and the client's tests. A new
        // source counts once a `mod` line in one of these names it.
        println!("cargo:rerun-if-changed={}", f.display());
        eat(f.to_string_lossy().replace('\\', "/").as_bytes());
        eat(&std::fs::read(f).unwrap_or_else(|e| panic!("{}: {e}", f.display())));
    }
    // The compiler and the profile too: both make the walks' code.
    let rustc = std::env::var("RUSTC").expect("cargo sets RUSTC");
    let version = std::process::Command::new(rustc).arg("-vV").output();
    eat(&version.expect("rustc -vV").stdout);
    eat(std::env::var("PROFILE").unwrap_or_default().as_bytes());
    println!("cargo:rustc-env=VCOD_NAV_SOURCES={hash:016x}");
}

fn collect(p: &Path, files: &mut Vec<PathBuf>) {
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
