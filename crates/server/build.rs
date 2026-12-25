// `VCOD_VERSION` (`../version.rs`), and `VCOD_NAV_SOURCES`,
// `VCOD_NAV_SOURCES_COD2` and `VCOD_NAV_SOURCES_COD4`: a hash of the code each
// game's nav graph is built by (`nav_sources.rs`), which `nav::disk` keys the
// graphs on that are to outlive the binary.

#[path = "../version.rs"]
mod version;

include!("nav_sources.rs");

fn main() {
    version::main();
    println!("cargo:rerun-if-changed=build.rs");
    // The compiler, the target and the profile too: each makes the walks' code.
    let env = |k| std::env::var(k).unwrap_or_default();
    let rustc = std::process::Command::new(env("RUSTC")).arg("-vV").output();
    let rustc = String::from_utf8(rustc.expect("rustc -vV").stdout).expect("rustc -vV");
    let build = format!("{rustc} {} {}", env("TARGET"), env("PROFILE"));
    let mut read = std::collections::BTreeMap::new();
    for (var, own) in NAV_GAMES {
        let files = nav_files(NAV_SOURCES.iter().chain(own));
        let names: Vec<String> = (files.iter())
            .map(|f| {
                let name = f.to_string_lossy().replace('\\', "/");
                read.entry(name.clone()).or_insert_with(|| {
                    // By file: a directory's own time is newer in every fresh
                    // checkout, and a rerun rebuilds this crate and the
                    // client's tests. A new source counts once a `mod` line in
                    // one of these names it.
                    println!("cargo:rerun-if-changed={name}");
                    std::fs::read_to_string(f).unwrap_or_else(|e| panic!("{name}: {e}"))
                });
                name
            })
            .collect();
        let texts = names.iter().map(|n| (n.as_str(), read[n].as_str()));
        println!("cargo:rustc-env={var}={:016x}", nav_hash(texts, &build));
    }
}
