//! `placeSpawnpoint` against 1.1d, 1.5b and UO, to the float's last bit, on
//! every stock map: `client-probes/probe_placebits` logs where every spawnpoint
//! lands (cod11-gsc-object-model.md 16.1; recipe in the header of
//! `spawnpoints/placebits-retail.txt`). The low bits matter: a spawn think's
//! fall from rest ties `PmoveSingle`'s velocity clamp, so they pick the
//! velocity a sloped spawn leaves (cod15-movement.md 4). `PLACEBITS_MAP=<map>`
//! runs one map.

use crate::common;

use std::collections::BTreeMap;
use std::rc::Rc;

const BITS_SRC: &str = "../gsc/tests/fixtures/semantics/client-probes/probe_placebits.gsc";
const BITS_FIXTURE: &str = "tests/fixtures/spawnpoints/placebits-retail.txt";

/// The spawnpoints ours places off retail's height: server, map, entity, and
/// ours' sign, whole part and 2^-24ths. A row fails once ours moves at all.
const BITS_GAPS: &[(&str, &str, u32, &str)] = &[];

/// The bit-exact capture's `PROBE` lines, keyed by the map of each
/// `## <server> <map>` heading under `server`.
fn bits_retail(server: &str) -> BTreeMap<String, Vec<String>> {
    let text = std::fs::read_to_string(BITS_FIXTURE)
        .unwrap_or_else(|e| panic!("read {BITS_FIXTURE}: {e}"));
    let mut maps: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut map: Option<String> = None;
    for line in text.lines().map(str::trim_end) {
        if let Some(head) = line.strip_prefix("## ") {
            let (srv, m) = head.split_once(' ').expect("## <server> <map>");
            map = (srv == server).then(|| m.to_string());
        } else if let (Some(m), true) = (&map, line.starts_with("PROBE ")) {
            maps.entry(m.clone()).or_default().push(line.to_string());
        }
    }
    maps
}

/// `map`'s spawnpoints placed as `probe_placebits` prints them, on `fs`'s
/// install.
fn bits_ours(fs: &Rc<vcod_common::pk3::Pk3Fs>, probe: &str, map: &str) -> Vec<String> {
    let proto = vcod_server::server::install_protocol(fs);
    let (sv, _) = common::Boot {
        proto: Some(proto),
        script: Some(probe),
        ..common::Boot::new(map, "probe_placebits")
    }
    .start(fs.clone());
    sv.script_log()
        .iter()
        .filter(|l| l.starts_with("PROBE class ") || l.starts_with("PROBE placebits "))
        .map(|l| l.trim_end().to_string())
        .collect()
}

/// Every spawnpoint of every stock map on `server`, to the last bit but for [`BITS_GAPS`]. Some
/// rest on a terrain edge or a near tie between two partitions, which only the build's own frames
/// and leaf order settle (bsp-ibsp59-format.md, "Patch collision on 1.5 and UO", "The leaf walk").
fn check_bits(fs: Option<vcod_common::pk3::Pk3Fs>, server: &str, maps: usize) {
    let Some(fs) = fs else { return };
    let fs = Rc::new(fs);
    let probe = std::fs::read_to_string(BITS_SRC).unwrap_or_else(|e| panic!("read the probe: {e}"));
    let mut retail = bits_retail(server);
    assert_eq!(retail.len(), maps, "{BITS_FIXTURE}: {server}'s stock maps");
    // `PLACEBITS_MAP=<map>` runs one map, for a diagnosis.
    if let Ok(only) = std::env::var("PLACEBITS_MAP") {
        retail.retain(|m, _| *m == only);
    }
    let mut diffs = Vec::new();
    for (map, retail) in &retail {
        let ours = bits_ours(&fs, &probe, map);
        assert_eq!(ours.len(), retail.len(), "{server} {map}: line count");
        for (o, r) in ours.iter().zip(retail) {
            let tokens = |l: &str| l.split(' ').map(str::to_string).collect::<Vec<_>>();
            let (ot, rt) = (tokens(o), tokens(r));
            let gap = BITS_GAPS
                .iter()
                .find(|g| g.0 == server && g.1 == map && rt[2] == g.2.to_string());
            // A gap keeps the entity, x and y and differs in the height
            // exactly as pinned.
            let fine = match gap {
                None => o == r,
                Some(g) => o != r && ot[..5] == rt[..5] && ot[6..].join(" ") == g.3,
            };
            if !fine {
                diffs.push(format!("{server} {map}: ours {o} / retail {r}"));
            }
        }
    }
    assert!(
        diffs.is_empty(),
        "{} spawnpoints differ:\n{}",
        diffs.len(),
        diffs.join("\n")
    );
}

#[test]
fn placespawnpoint_matches_retail_to_the_bit() {
    check_bits(vcod_common::testing::game_fs_11(), "1.1d", 12);
}

#[test]
fn placespawnpoint_on_15_matches_retail_to_the_bit() {
    check_bits(vcod_common::testing::game_fs_15(), "1.5b", 16);
}

#[test]
fn placespawnpoint_on_uo_matches_retail_to_the_bit() {
    check_bits(vcod_common::testing::uo_fs(), "uo", 20);
}
