//! The crate's integration tests as one binary: linked once, not once per file.

mod area_census;
mod cod2_iwd_iwi;
mod cod2_wavelet;
mod doc_citations;
mod env_vars_documented;
mod evidence_labels;
mod game_protocol;
mod gunskel_ab;
mod ignored_tests_named;
mod manifest_dir;
mod notice_ports;
mod shader_corpus;
mod skel11_ab;
mod slope_seams;
mod sun_census;
mod trbase_census;

/// Every crate's `tests/main.rs` has a `mod` line for each file beside it.
#[test]
fn every_test_file_is_a_module() {
    let crates = vcod_common::manifest_path!("/..");
    let mut mains = 0;
    for krate in std::fs::read_dir(crates).unwrap() {
        let dir = krate.unwrap().path().join("tests");
        let Ok(main) = std::fs::read_to_string(dir.join("main.rs")) else {
            continue;
        };
        mains += 1;
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            if path.extension().is_some_and(|e| e == "rs") && stem != "main" {
                assert!(
                    main.contains(&format!("\nmod {stem};")),
                    "{} is not in main.rs",
                    path.display()
                );
            }
        }
    }
    assert!(mains > 0, "no crates/*/tests/main.rs under {crates}");
}
