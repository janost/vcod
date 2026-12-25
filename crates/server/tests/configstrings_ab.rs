//! The configstring table, slot by slot against retail captures on four maps.
//! Retail assigns the precache blocks in call order, so a match proves the
//! script load order, the bootstrap sequence and the order inside each
//! `main()`. Cvar defaults move slots: a capture with other settings than its
//! header names does not fit.

use std::collections::BTreeMap;

/// Slots the diff never covers. Neither is script output: 0 carries the
/// hostname and `sv_maxclients` this run was configured with, 1 the pak
/// checksum lists. `crates/server/tests/connect.rs` covers both.
const STRUCTURAL_SKIP: &[usize] = &[0, 1];

/// Slots vcod knowingly does not reproduce, each with the reason. Empty
/// is the goal. A gap that starts matching fails the guard below, so this
/// list cannot rot into a lie.
const GAPS: &[(usize, &str)] = &[];

fn cfg(map: &str, gametype: &str) -> vcod_server::ServerConfig {
    vcod_server::ServerConfig {
        // `sv_maxclients` reaches the script through the cvar table: as in the
        // capture.
        max_clients: 8,
        ..crate::common::cfg(map, gametype)
    }
}

/// The retail capture by slot. The file's name carries the gametype, so it
/// comes from `cfg`.
fn retail(map: &str, gametype: &str) -> BTreeMap<usize, String> {
    let path = format!("tests/fixtures/configstrings/{map}-{gametype}.txt");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {path}: {e}"));
    text.lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| {
            let (i, v) = l.split_once(' ').unwrap_or((l, ""));
            let i: usize = i.parse().unwrap_or_else(|_| panic!("bad index line: {l}"));
            (i, v.to_string())
        })
        .collect()
}

/// Our table once every thread has reached its first wait, then `frames` frames
/// on: `re`'s `setHintString` sits behind a `wait 0`.
fn ours(
    map: &str,
    gametype: &str,
    fs: vcod_common::pk3::Pk3Fs,
    frames: u32,
) -> BTreeMap<usize, String> {
    ours_with(map, gametype, fs, frames, &[], None, false)
}

/// [`ours`] with `+set`s ahead of the load and a worldspawn `message`. With
/// `after_map` the sets run again after the load, as a `--set` placed after the
/// map does (`Engine::set_again`).
fn ours_with(
    map: &str,
    gametype: &str,
    fs: vcod_common::pk3::Pk3Fs,
    frames: u32,
    sets: &[(&str, &str)],
    message: Option<&str>,
    after_map: bool,
) -> BTreeMap<usize, String> {
    let mut fs = fs;
    let bsp_path = fs.resolve_map(map).expect("map in the mounted paks");
    let mut bsp_bytes = fs.read(&bsp_path).expect("read the bsp");
    if let Some(m) = message {
        bsp_bytes = vcod_common::testing::bsp_with_worldspawn_key(&bsp_bytes, "message", m);
        fs.overlay(&bsp_path, bsp_bytes.clone());
    }
    let fs = std::rc::Rc::new(fs);
    let start = std::time::Instant::now();
    let mut sv = vcod_server::server::Server::new(cfg(map, gametype), start);
    for (k, v) in sets {
        sv.set_cvar(k, v);
    }
    let bsp = vcod_common::bsp::parse(&bsp_bytes).expect("parse the bsp");
    sv.load_world(vcod_server::world::World::from_bsp(&bsp, Some(&*fs)));
    sv.load_scripts(fs).expect("load the scripts");
    if after_map {
        sv.set_again(sets);
    }
    sv.drain_console(start);
    for i in 1..=frames {
        sv.tick(start + std::time::Duration::from_millis(50 * u64::from(i)));
    }
    (0..2048)
        .filter(|i| !sv.configstring(*i).is_empty())
        .map(|i| (i, sv.configstring(i).to_string()))
        .collect()
}

fn check(map: &str, gametype: &str) {
    check_after(map, gametype, 0);
}

fn check_after(map: &str, gametype: &str, frames: u32) {
    let Some(fs) = vcod_common::testing::game_fs_11() else {
        return;
    };
    let retail = retail(map, gametype);
    let ours = ours(map, gametype, fs, frames);
    diff(map, gametype, &retail, &ours, STRUCTURAL_SKIP);
}

fn diff(
    map: &str,
    gametype: &str,
    retail: &BTreeMap<usize, String>,
    ours: &BTreeMap<usize, String>,
    structural: &[usize],
) {
    let skip = |i: usize| structural.contains(&i) || GAPS.iter().any(|(g, _)| *g == i);

    let mut diffs = Vec::new();
    let mut slots: Vec<usize> = retail.keys().chain(ours.keys()).copied().collect();
    slots.sort_unstable();
    slots.dedup();
    for i in slots {
        if skip(i) {
            continue;
        }
        match (retail.get(&i), ours.get(&i)) {
            (Some(r), Some(o)) if r == o => {}
            (Some(r), Some(o)) => diffs.push(format!("cs[{i}] retail {r:?} ours {o:?}")),
            (Some(r), None) => diffs.push(format!("cs[{i}] retail {r:?} ours unset")),
            (None, Some(o)) => diffs.push(format!("cs[{i}] retail unset ours {o:?}")),
            (None, None) => unreachable!("slot came from one of the two maps"),
        }
    }
    assert!(
        diffs.is_empty(),
        "{map} {gametype}: {} configstring(s) differ from retail\n{}",
        diffs.len(),
        diffs.join("\n")
    );

    // A gap that starts matching is a gap that should have been deleted.
    for (i, why) in GAPS {
        assert_ne!(
            retail.get(i),
            ours.get(i),
            "cs[{i}] now matches retail; drop it from GAPS ({why})"
        );
    }
}

#[test]
fn the_configstring_table_matches_retail_on_mp_pavlov() {
    check("mp_pavlov", "dm");
}

/// `mp_carentan` is `team_americangerman`, `mp_pavlov` `team_russiangerman`:
/// the pair catches a bootstrap that hardcodes either.
#[test]
fn the_configstring_table_matches_retail_on_mp_carentan() {
    check("mp_carentan", "dm");
}

/// Precaches another string set, only while `game["gamestarted"]` is unset.
#[test]
fn the_configstring_table_matches_retail_on_mp_carentan_sd() {
    check("mp_carentan", "sd");
}

/// `setExpFog` (configstring 12's exponent form) and two `setHintString` slots
/// behind the engine's own 1212/1213.
#[test]
fn the_configstring_table_matches_retail_on_mp_chateau_re() {
    check_after("mp_chateau", "re", 2);
}

/// `team_germanonly`, and only the `bel` objects of the map.
#[test]
fn the_configstring_table_matches_retail_on_mp_brecourt_bel() {
    check_after("mp_brecourt", "bel", 2);
}

/// The `+set`s and worldspawn key `mp_carentan-dm-motd.txt` was captured
/// under (its header has the recipe). The 1.5 and UO gates repeat them.
const MOTD_SETS: &[(&str, &str)] = &[
    ("g_motd", "Welcome to vcod"),
    ("scr_motd", "scr motd text"),
    ("sv_hostname", "vcod motd host"),
    ("scr_allow_vote", "0"),
    ("sv_privateClients", "2"),
];
const MOTD_MESSAGE: &str = "vcod worldspawn message";

/// cod11-map-cycle.md 4.5, cod11-hud-protocol.md. Only 1, the pak lists, stays
/// out.
#[test]
fn the_configstring_table_matches_retail_with_a_motd_and_a_message() {
    let Some(fs) = vcod_common::testing::game_fs_11() else {
        return;
    };
    let retail = retail("mp_carentan", "dm-motd");
    for (i, v) in [(4, MOTD_MESSAGE), (14, "Welcome to vcod")] {
        assert_eq!(
            retail.get(&i).map(String::as_str),
            Some(v),
            "fixture cs[{i}]"
        );
    }
    // The `+set`s run before the load (14 holds the motd) and again after `+map`, over
    // `dm.gsc`'s own `setCvar("scr_allow_vote", ..)`. One frame rebuilds the mirror.
    let ours = ours_with(
        "mp_carentan",
        "dm",
        fs,
        1,
        MOTD_SETS,
        Some(MOTD_MESSAGE),
        true,
    );
    diff("mp_carentan", "dm-motd", &retail, &ours, &[1]);
}
