//! `cod4_load_profile`: the CoD4 map change's zone load, timed.

use crate::tools::cod4_sweep::{heap_mb, rss_mb};

/// Times the zone load of a CoD4 map change as `cod4_loading`'s
/// `Loader::start_map` runs it (the `_load` zone, then
/// `cod4_fly::load_with_hud` with no stock zones walked ahead), each map of
/// `VCOD_PROFILE_MAPS` (default `mp_crash mp_crossfire`) in turn, the list
/// twice: round 1 loads each map a second time. After each load, with the
/// level dropped, prints the heap's live bytes and the resident set.
/// Stage lines log at info. `COD4_DIR`; no window or adapter.
pub fn cod4_load_profile() {
    let _ = env_logger::builder()
        .is_test(true)
        .filter_level(log::LevelFilter::Info)
        .try_init();
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    let root = install.root();
    let maps =
        std::env::var("VCOD_PROFILE_MAPS").unwrap_or_else(|_| "mp_crash mp_crossfire".into());
    let ents = crate::cod4_fly::EntityAssets::default();
    for round in 0..2 {
        for map in maps.split_whitespace() {
            let t = std::time::Instant::now();
            let load = crate::cod4_fly::walk_load_zone(root, None, map);
            let loaded =
                crate::cod4_fly::load_with_hud(root, &Default::default(), map, &ents, None, load)
                    .unwrap_or_else(|e| panic!("{map}: {e:#}"));
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            drop(loaded);
            eprintln!(
                "PROFILE round {round} {map}: {ms:.0} ms, heap {} MB, RSS {} MB",
                heap_mb(),
                rss_mb()
            );
        }
    }
}
