//! The configstring table of a protocol 6 server, slot by slot against a 1.5b
//! server's gamestate (`crates/common/tests/fixtures/net/gamestate-1.5.bin`;
//! cod15-protocol-diff.md 7 and "Server side").

use std::collections::BTreeMap;
use vcod_common::net::protocol::PROTOCOL_V6;

fn retail() -> BTreeMap<usize, String> {
    use vcod_common::net::{gamestate, huffman::Huffman, msg::MsgReader};
    let data = vcod_common::testing::fixture("net/gamestate-1.5.bin");
    let huff = Huffman::new();
    let mut r = MsgReader::new(&data[4..], &huff);
    let gs = gamestate::parse(&mut r, &PROTOCOL_V6).expect("the 1.5b gamestate");
    gs.configstrings
        .into_iter()
        .enumerate()
        .filter(|(_, s)| !s.is_empty())
        .collect()
}

fn ours(fs: vcod_common::pk3::Pk3Fs) -> BTreeMap<usize, String> {
    ours_with(fs, &[], None, false)
}

/// The `+set`s and worldspawn key `mp_carentan-dm-motd-15.txt` was
/// captured under (its header has the recipe; configstrings_ab.rs has the
/// 1.1 pair).
const MOTD_SETS: &[(&str, &str)] = &[
    ("g_motd", "Welcome to vcod"),
    ("scr_motd", "scr motd text"),
    ("sv_hostname", "vcod motd host"),
    ("scr_allow_vote", "0"),
    ("sv_privateClients", "2"),
];
const MOTD_MESSAGE: &str = "vcod worldspawn message";

/// `sets` go ahead of the load, `message` into the worldspawn; with `replay`
/// the sets run again after the load and one frame on, as retail runs a `+set`
/// placed after `+map`.
fn ours_with(
    mut fs: vcod_common::pk3::Pk3Fs,
    sets: &[(&str, &str)],
    message: Option<&str>,
    replay: bool,
) -> BTreeMap<usize, String> {
    let bsp_path = fs
        .resolve_map("mp_carentan")
        .expect("map in the mounted paks");
    let mut bsp_bytes = fs.read(&bsp_path).unwrap();
    if let Some(m) = message {
        bsp_bytes = vcod_common::testing::bsp_with_worldspawn_key(&bsp_bytes, "message", m);
        fs.overlay(&bsp_path, bsp_bytes.clone());
    }
    let fs = std::rc::Rc::new(fs);
    let start = std::time::Instant::now();
    let cfg = vcod_server::ServerConfig {
        hostname: "CoDHost".into(),
        ..crate::common::cfg("mp_carentan", "dm")
    };
    let mut sv = vcod_server::server::Server::new(cfg, start);
    sv.set_protocol(&PROTOCOL_V6);
    for (k, v) in sets {
        sv.set_cvar(k, v);
    }
    let bsp = vcod_common::bsp::parse(&bsp_bytes).unwrap();
    sv.load_world(vcod_server::world::World::try_from_bsp(&bsp, Some(&*fs), &PROTOCOL_V6).unwrap());
    sv.load_scripts(fs).expect("load the scripts");
    if replay {
        sv.set_again(sets);
        sv.drain_console();
        sv.tick(start + std::time::Duration::from_millis(50));
    }
    (0..2048)
        .filter(|i| !sv.configstring(*i).is_empty())
        .map(|i| (i, sv.configstring(i).to_string()))
        .collect()
}

/// The slots of `retail` and `ours` that differ, `skip` left out.
fn diff(retail: &BTreeMap<usize, String>, ours: &BTreeMap<usize, String>, skip: &[usize]) {
    let mut slots: Vec<usize> = retail.keys().chain(ours.keys()).copied().collect();
    slots.sort_unstable();
    slots.dedup();
    let diffs: Vec<String> = slots
        .into_iter()
        .filter(|i| !skip.contains(i) && retail.get(i) != ours.get(i))
        .map(|i| {
            format!(
                "cs[{i}] retail {:?} ours {:?}",
                retail.get(&i),
                ours.get(&i)
            )
        })
        .collect();
    assert!(
        diffs.is_empty(),
        "{} configstring(s) differ from 1.5b\n{}",
        diffs.len(),
        diffs.join("\n")
    );
}

#[test]
fn the_configstring_table_matches_15b_on_mp_carentan() {
    let Some(fs) = vcod_common::testing::game_fs_15() else {
        return;
    };
    diff(&retail(), &ours(fs), &[]);
}

/// 4 from a worldspawn `message`, 186/250 the mirror's `ui_motd` from `scr_motd`
/// (cod11-map-cycle.md 4.5). 1, which lists the capture's extra pak, stays out.
#[test]
fn the_configstring_table_matches_15b_with_a_motd_and_a_message() {
    let Some(fs) = vcod_common::testing::game_fs_15() else {
        return;
    };
    let path = "tests/fixtures/configstrings/mp_carentan-dm-motd-15.txt";
    let retail: BTreeMap<usize, String> = std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| {
            let (i, v) = l.split_once(' ').unwrap_or((l, ""));
            (i.parse().unwrap(), v.to_string())
        })
        .collect();
    for (i, v) in [(4, MOTD_MESSAGE), (14, "Welcome to vcod")] {
        assert_eq!(
            retail.get(&i).map(String::as_str),
            Some(v),
            "fixture cs[{i}]"
        );
    }
    diff(
        &retail,
        &ours_with(fs, MOTD_SETS, Some(MOTD_MESSAGE), true),
        &[1],
    );
}
