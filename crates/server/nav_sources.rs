// What a 1.1 or United Offensive nav graph is built by: files, and directories
// for every `.rs` under them, from this package. `build.rs` hashes them and
// `nav::disk`'s tests hold the graph code to them; both include this file.
const NAV_SOURCES: [&str; 9] = [
    "src/nav",
    "src/nav.rs",
    "src/world.rs",
    "src/game/hulls.rs",
    "../common/src",
    // The dependencies and the features they are built with.
    "../../Cargo.lock",
    "../../Cargo.toml",
    "../common/Cargo.toml",
    "../workspace-hack/Cargo.toml",
];
