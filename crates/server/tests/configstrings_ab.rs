//! The configstring table, slot by slot against retail's: `--save-configstrings`
//! tables `fixtures/configstrings/<map>-<gametype>[-uo].txt` and the 1.5b and
//! UO gamestates (`crates/common/tests/fixtures/net/`; cod15-protocol-diff.md 7,
//! coduo-diff.md 7, 22). Retail assigns the precache blocks in call order, so a
//! match proves the script load order, the bootstrap sequence and the order
//! inside each `main()`. Cvar defaults move slots: a capture with other settings
//! than its header names does not fit.

use crate::common;
use std::collections::BTreeMap;
use vcod_common::net::protocol::{Cod1Wire, PROTOCOL_V1, PROTOCOL_V6, PROTOCOL_V22};
use vcod_common::pk3::Pk3Fs;

/// Where retail's table comes from.
enum Table {
    /// `tests/fixtures/configstrings/<name>.txt`.
    File(&'static str),
    /// A gamestate under `common`'s `fixtures/`.
    Gamestate(&'static str),
}

/// One retail table and the server it was read from.
struct Case {
    fs: fn() -> Option<Pk3Fs>,
    proto: &'static Cod1Wire,
    map: &'static str,
    gametype: &'static str,
    table: Table,
    /// `+set`s ahead of the load; with `replay` they run again after it, as
    /// retail runs a `+set` placed after `+map` (`Engine::set_again`).
    sets: &'static [(&'static str, &'static str)],
    replay: bool,
    /// A worldspawn `message`.
    message: Option<&'static str>,
    /// A console line after the load.
    console: Option<&'static str>,
    frames: u32,
    /// The level clock at the load, ms.
    clock_ms: i32,
    /// Slots left out. Neither is script output: 0 carries the hostname and
    /// `sv_maxclients`, 1 the pak lists (`connect.rs` covers both).
    skip: &'static [usize],
}

fn v11(map: &'static str, gametype: &'static str, table: &'static str) -> Case {
    Case {
        fs: vcod_common::testing::game_fs_11,
        proto: &PROTOCOL_V1,
        map,
        gametype,
        table: Table::File(table),
        sets: &[],
        replay: false,
        message: None,
        console: None,
        frames: 0,
        clock_ms: 0,
        skip: &[0, 1],
    }
}

fn v15() -> Case {
    Case {
        fs: vcod_common::testing::game_fs_15,
        proto: &PROTOCOL_V6,
        table: Table::Gamestate("net/gamestate-1.5.bin"),
        skip: &[],
        ..v11("mp_carentan", "dm", "")
    }
}

fn uo(map: &'static str, gametype: &'static str) -> Case {
    Case {
        fs: vcod_common::testing::uo_fs,
        proto: &PROTOCOL_V22,
        skip: &[],
        ..v11(map, gametype, "")
    }
}

/// The `+set`s and worldspawn key the `-motd` tables were captured under (their
/// headers have the recipe), from `base`. Only 1, the pak lists, stays out: the
/// captures' installs had one more.
fn motd(base: Case, table: &'static str) -> Case {
    Case {
        table: Table::File(table),
        sets: &[
            ("g_motd", "Welcome to vcod"),
            ("scr_motd", "scr motd text"),
            ("sv_hostname", "vcod motd host"),
            ("scr_allow_vote", "0"),
            ("sv_privateClients", "2"),
        ],
        replay: true,
        message: Some("vcod worldspawn message"),
        // One frame rebuilds the mirror.
        frames: 1,
        skip: &[1],
        ..base
    }
}

fn gamestate_of(path: &str, proto: &'static Cod1Wire) -> vcod_common::net::gamestate::Gamestate {
    use vcod_common::net::{gamestate, huffman::Huffman, msg::MsgReader};
    let data = vcod_common::testing::fixture(path);
    let huff = Huffman::new();
    let mut r = MsgReader::new(&data[4..], &huff);
    gamestate::parse(&mut r, proto).expect("the retail gamestate")
}

/// `tests/fixtures/configstrings/<name>.txt`, by slot.
fn table(name: &str) -> BTreeMap<usize, String> {
    let path = format!("tests/fixtures/configstrings/{name}.txt");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {path}: {e}"));
    text.lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| {
            let (i, v) = l.split_once(' ').unwrap_or((l, ""));
            let i = i
                .parse()
                .unwrap_or_else(|_| panic!("{path}: bad index line: {l}"));
            (i, v.to_string())
        })
        .collect()
}

fn retail(case: &Case) -> BTreeMap<usize, String> {
    match case.table {
        Table::File(name) => table(name),
        Table::Gamestate(path) => gamestate_of(path, case.proto)
            .configstrings
            .into_iter()
            .enumerate()
            .filter(|(_, s)| !s.is_empty())
            .collect(),
    }
}

/// The case's server, loaded and run its frames on.
fn server(mut fs: Pk3Fs, case: &Case) -> vcod_server::server::Server {
    if let Some(m) = case.message {
        let path = fs.resolve_map(case.map).expect("map in the mounted paks");
        let bsp = fs.read(&path).unwrap();
        let bsp = vcod_common::testing::bsp_with_worldspawn_key(&bsp, "message", m);
        fs.overlay(&path, bsp);
    }
    let cfg = vcod_server::ServerConfig {
        hostname: "CoDHost".into(),
        ..common::cfg(case.map, case.gametype)
    };
    let clock_ms = case.clock_ms;
    let (mut sv, start) = common::Boot {
        proto: Some(case.proto),
        cvars: case.sets,
        prep: Some(&|sv: &mut vcod_server::Server| {
            sv.start_clock_at(clock_ms);
        }),
        ..common::Boot::on(cfg)
    }
    .start(fs);
    if case.replay {
        sv.set_again(case.sets);
    }
    if let Some(line) = case.console {
        sv.push_console(line);
    }
    sv.drain_console();
    for i in 1..=case.frames {
        sv.tick(start + std::time::Duration::from_millis(50 * u64::from(i)));
    }
    assert_eq!(
        sv.script_aborts(),
        Vec::<String>::new(),
        "{} {}",
        case.map,
        case.gametype
    );
    sv
}

fn check(case: Case) {
    let Some(fs) = (case.fs)() else {
        return;
    };
    let sv = server(fs, &case);
    let retail = retail(&case);
    let ours: BTreeMap<usize, String> = (0..2048)
        .filter(|i| !sv.configstring(*i).is_empty())
        .map(|i| (i, sv.configstring(i).to_string()))
        .collect();
    let mut slots: Vec<usize> = retail.keys().chain(ours.keys()).copied().collect();
    slots.sort_unstable();
    slots.dedup();
    let diffs: Vec<String> = slots
        .into_iter()
        .filter(|i| !case.skip.contains(i) && retail.get(i) != ours.get(i))
        .map(|i| match (retail.get(&i), ours.get(&i)) {
            (Some(a), Some(b)) if a.starts_with('\\') => format!("cs[{i}] {}", info_diff(a, b)),
            (a, b) => format!("cs[{i}] retail {a:?} ours {b:?}"),
        })
        .collect();
    assert!(
        diffs.is_empty(),
        "{} {}: {} configstring(s) differ from retail\n{}",
        case.map,
        case.gametype,
        diffs.len(),
        diffs.join("\n")
    );
}

/// The keys two info strings disagree on.
fn info_diff(a: &str, b: &str) -> String {
    let pairs = |s: &str| -> BTreeMap<String, String> {
        let parts: Vec<&str> = s.split('\\').skip(1).collect();
        parts
            .chunks(2)
            .map(|kv| (kv[0].to_string(), kv.get(1).unwrap_or(&"").to_string()))
            .collect()
    };
    let (a, b) = (pairs(a), pairs(b));
    let mut keys: Vec<&String> = a.keys().chain(b.keys()).collect();
    keys.sort_unstable();
    keys.dedup();
    keys.into_iter()
        .filter(|k| a.get(*k) != b.get(*k))
        .map(|k| format!("{k}: retail {:?} ours {:?}", a.get(k), b.get(k)))
        .collect::<Vec<_>>()
        .join(", ")
}

#[test]
fn the_configstring_table_matches_retail_on_mp_pavlov() {
    check(v11("mp_pavlov", "dm", "mp_pavlov-dm"));
}

/// `mp_carentan` is `team_americangerman`, `mp_pavlov` `team_russiangerman`:
/// the pair catches a bootstrap that hardcodes either.
#[test]
fn the_configstring_table_matches_retail_on_mp_carentan() {
    check(v11("mp_carentan", "dm", "mp_carentan-dm"));
}

/// Precaches another string set, only while `game["gamestarted"]` is unset.
#[test]
fn the_configstring_table_matches_retail_on_mp_carentan_sd() {
    check(v11("mp_carentan", "sd", "mp_carentan-sd"));
}

/// `setExpFog` (configstring 12's exponent form) and two `setHintString` slots
/// behind the engine's own 1212/1213, which sit behind a `wait 0`.
#[test]
fn the_configstring_table_matches_retail_on_mp_chateau_re() {
    check(Case {
        frames: 2,
        ..v11("mp_chateau", "re", "mp_chateau-re")
    });
}

/// `team_germanonly`, and only the `bel` objects of the map.
#[test]
fn the_configstring_table_matches_retail_on_mp_brecourt_bel() {
    check(Case {
        frames: 2,
        ..v11("mp_brecourt", "bel", "mp_brecourt-bel")
    });
}

/// cod11-map-cycle.md 4.5, cod11-hud-protocol.md.
#[test]
fn the_configstring_table_matches_retail_with_a_motd_and_a_message() {
    check(motd(v11("mp_carentan", "dm", ""), "mp_carentan-dm-motd"));
}

#[test]
fn the_configstring_table_matches_15b_on_mp_carentan() {
    check(v15());
}

/// 4 from a worldspawn `message`, 186/250 the mirror's `ui_motd` from `scr_motd`.
#[test]
fn the_configstring_table_matches_15b_with_a_motd_and_a_message() {
    check(motd(v15(), "mp_carentan-dm-motd-15"));
}

#[test]
fn the_configstring_table_matches_uo_on_mp_cassino() {
    check(Case {
        table: Table::Gamestate("net/gamestate-uo.bin"),
        // The clock is the uptime, 1810050 (coduo-diff.md 20), less the three 100 ms settle
        // frames of the `map_restart` that makes `sv_serverid` 17.
        console: Some("map_restart"),
        clock_ms: 1_810_050 - 300,
        ..uo("mp_cassino", "dm")
    });
}

/// Each on the first stock map whose arena lists it; `bas` runs on mp_foy,
/// tanks and all. Retail's table was read at a client's gamestate, seconds in.
#[test]
fn the_configstring_tables_match_uo_s_gametypes() {
    for (map, gametype, table) in [
        ("mp_cassino", "ctf", "mp_cassino-ctf-uo"),
        ("mp_cassino", "dom", "mp_cassino-dom-uo"),
        ("mp_cassino", "hq", "mp_cassino-hq-uo"),
        ("mp_cassino", "re", "mp_cassino-re-uo"),
        ("mp_foy", "bas", "mp_foy-bas-uo"),
    ] {
        check(Case {
            table: Table::File(table),
            frames: 20,
            ..uo(map, gametype)
        });
    }
}

/// 15 is UO's `g_motd` slot, 225/353 the mirror's `ui_motd` from `scr_motd`.
#[test]
fn the_configstring_table_matches_uo_with_a_motd_and_a_message() {
    check(motd(uo("mp_cassino", "dm"), "mp_cassino-dm-motd-uo"));
}

/// UO keeps `BIG_INFO_STRING` where 1.1 cuts at 1023, and references only paks the level read
/// (cod11-server-handshake.md, "The four cvars"). The capture is its server's second map load.
#[test]
fn a_pure_server_s_systeminfo_matches_uo() {
    let Some(fs) = vcod_common::testing::uo_fs() else {
        return;
    };
    let case = Case {
        sets: &[("sv_pure", "1.0")],
        ..uo("mp_foy", "dm")
    };
    let mut sv = server(fs, &case);
    sv.push_console("map mp_cassino");
    // The load runs in the tick, the cvar refresh with it.
    let t = std::time::Instant::now();
    for i in 0..3 {
        sv.tick(t + std::time::Duration::from_millis(50 * i));
    }
    assert_eq!(sv.script_aborts(), Vec::<String>::new());
    let mut retail = table("mp_cassino-dm-uo-pure");
    // The capture's install had one pak a stock tree has not.
    let info = retail.get_mut(&1).unwrap();
    for extra in [" nsf_mp_j5outpost", "-212687374 "] {
        assert_eq!(info.matches(extra).count(), 1, "{extra}");
        *info = info.replace(extra, "");
    }
    assert!(info.len() > 1023, "{}", info.len());
    for i in [0, 1] {
        let (a, b) = (&retail[&i], sv.configstring(i));
        assert_eq!(a, b, "cs[{i}]: {}", info_diff(a, b));
    }
}

/// The map's sound load spec, each `#using_animtree`'s tree and the player's `multiplayer`
/// tree: only the load reads them (cod11-server-handshake.md, "The four cvars").
#[test]
fn a_pak_holding_the_load_spec_or_an_animtree_is_referenced() {
    let Some(stock) = vcod_common::testing::uo_fs() else {
        return;
    };
    let dir = vcod_common::testing::game_dir();
    let tmp = tempfile::tempdir().unwrap();
    let scratch = tmp.path().join("uo");
    std::fs::create_dir_all(&scratch).unwrap();
    let files = [
        ("zzz_spec", "soundloadspecs/mp/mp_foy.csv"),
        ("zzz_tree", "animtrees/flak88.atr"),
        ("zzz_mptree", "animtrees/multiplayer.atr"),
    ];
    for (pak, file) in files {
        let bytes = stock.read(file).expect(file);
        let pk3 = vcod_common::testing::pk3_with(&[(file, &bytes)]);
        std::fs::write(scratch.join(format!("{pak}.pk3")), pk3).unwrap();
    }
    let game = vcod_common::game::Game::Cod1;
    let dirs = vcod_common::game_dir::Home::new(&dir, Some(tmp.path())).search(game, "uo", None);
    let fs = vcod_common::pk3::Pk3Fs::open_dirs(game, dirs, None, false).unwrap();
    let sv = server(fs, &uo("mp_foy", "bas"));
    let names = vcod_common::net::connectionless::info_value_for_key(
        sv.configstring(1),
        "sv_referencedPakNames",
    )
    .unwrap_or_default();
    for (pak, _) in files {
        assert!(
            names.split(' ').any(|n| n == format!("uo/{pak}")),
            "uo/{pak} not in sv_referencedPakNames: {names}"
        );
    }
}

/// coduo-vehicles.md 10: entity numbers, pool slots, brush models, settled
/// height and every other field.
#[test]
fn the_vehicle_baselines_match_uo_on_mp_cassino() {
    let Some(fs) = vcod_common::testing::uo_fs() else {
        return;
    };
    let p = &PROTOCOL_V22;
    let gs = gamestate_of("net/gamestate-uo.bin", p);
    let mut sv = server(fs, &uo("mp_cassino", "dm"));
    let mut ours = sv.all_entities();
    for e in ours.values_mut() {
        vcod_server::game::wire::entity_to_protocol(p, e);
    }
    let mut tanks: Vec<u32> = gs
        .baselines
        .iter()
        .filter(|(_, e)| e.field_i32(p, "eType") == vcod_common::net::flags::ET_VEHICLE_V22)
        .map(|(n, _)| *n)
        .collect();
    tanks.sort_unstable();
    assert_eq!(tanks, [176, 181]);
    for n in tanks {
        let (r, o) = (&gs.baselines[&n], ours.get(&n).expect("our tank"));
        for (f, (a, b)) in p.entity_fields.iter().zip(r.fields.iter().zip(&o.fields)) {
            // Angles go as 16 bits and read back within -180..180: the BSP's
            // 270 is the wire's -90.
            if f.name.starts_with("apos.trBase") {
                let d = (f32::from_bits(*a as u32) - f32::from_bits(*b as u32)).rem_euclid(360.0);
                assert!(d.min(360.0 - d) < 1e-3, "entity {n} {}", f.name);
                continue;
            }
            // An int field travels in the vehicle table's width (`time2`
            // 6 bits).
            let bits = p
                .vehicle_fields
                .iter()
                .find(|v| v.name == f.name)
                .map_or(f.bits, |v| v.bits);
            let mask = match bits {
                1..=31 => ((1i64 << bits) - 1) as i32,
                _ => !0,
            };
            assert_eq!(a & mask, b & mask, "entity {n} {}", f.name);
        }
    }
}
