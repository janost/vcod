//! The whole playerstate of a client that joined a team and spawned, against a
//! retail capture field by field; the fixture's header names the team and
//! weapon the join asks for. Only `[playerstate]` is compared: retail sends a
//! client no entity for itself.

use crate::common;

use common::{Join, Queues, header_value};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;
use vcod_common::net::msg::PlayerState;
use vcod_common::net::protocol::{Cod1Wire, PROTOCOL_V1};

/// Fields the server knowingly does not reproduce, each with the reason. One
/// that starts matching fails.
const GAPS: &[(&str, &str)] = &[];

/// Fields that advance with the frame the capture was taken on. No guard: one
/// matching by luck is no defect.
const VOLATILE: &[(&str, &str)] = &[(
    "commandTime",
    "the serverTime of the last usercmd run, so it counts up with the frame",
)];

/// Fields `check_spawn_shape` covers instead of the literal diff, because
/// `_spawnlogic::getSpawnpoint_DM` picks weighted-random from the top third
/// of its candidates: every capture lands somewhere else.
const SPAWN_SHAPE: &[&str] = &[
    "origin[0]",
    "origin[1]",
    "origin[2]",
    "delta_angles[0]",
    "delta_angles[1]",
    "delta_angles[2]",
    "viewangles[0]",
    "viewangles[1]",
    "viewangles[2]",
];

/// `ANGLE2SHORT` (q_shared.h), as the 16-bit wire word `delta_angles` is.
fn angle2short(deg: f32) -> i32 {
    (deg * 65536.0 / 360.0) as i32 & 0xffff
}

fn cfg(map: &str) -> vcod_server::ServerConfig {
    vcod_server::ServerConfig {
        // The capture was taken at 8, and the fixture header is checked
        // against this below.
        max_clients: 8,
        ..common::cfg(map, "dm")
    }
}

/// One retail capture: the join it was taken with, and the playerstate it
/// ended in.
struct Capture {
    team: String,
    weapon: String,
    /// `Cod1Wire::player_fields` order, raw wire words.
    ps: Vec<i32>,
}

/// The retail capture. The file's name carries the gametype, so it comes from `cfg`.
fn retail(map: &str) -> Capture {
    let path = format!("tests/fixtures/playerstate/{map}-{}.txt", cfg(map).gametype);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {path}: {e}"));
    let head = |k: &str| header_value(&text, k, &path);
    assert_eq!(head("map"), map, "{path}: header names another map");
    assert_eq!(
        head("g_gametype"),
        cfg(map).gametype,
        "{path}: header names another gametype"
    );
    assert_eq!(
        head("sv_maxclients"),
        cfg(map).max_clients.to_string(),
        "{path}: header names another sv_maxclients, which moves script state"
    );

    let mut section = "";
    let mut ps: Vec<(&str, i32)> = Vec::new();
    let mut entity_lines = 0;
    for line in text.lines() {
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            section = line;
            continue;
        }
        match section {
            "[playerstate]" => {
                let (name, v) = line
                    .split_once(' ')
                    .unwrap_or_else(|| panic!("{path}: bad playerstate line: {line}"));
                let v = v
                    .parse()
                    .unwrap_or_else(|e| panic!("{path}: {name} is not an i32: {e}"));
                ps.push((name, v));
            }
            "[entity]" => entity_lines += 1,
            _ => {}
        }
    }

    // Retail sends a client no entity for itself: a fixture with one needs a
    // diff of its own.
    assert_eq!(
        entity_lines, 0,
        "{path}: the capture now carries a self-entity; this gate compares none"
    );

    let p = &PROTOCOL_V1;
    let names: Vec<&str> = ps.iter().map(|(n, _)| *n).collect();
    let expected: Vec<&str> = p.player_fields.iter().map(|f| f.name).collect();
    assert_eq!(
        names, expected,
        "{path}: the capture is not in Protocol::player_fields order"
    );

    let capture = Capture {
        team: head("joined").to_string(),
        weapon: head("weapon").to_string(),
        ps: ps.into_iter().map(|(_, v)| v).collect(),
    };

    // `_teams::restrict` spawns nobody for any other team, and `weapon` is a
    // 1-based index into configstring 7, resolved through retail's own list.
    assert!(
        capture.team == "allies" || capture.team == "axis",
        "{path}: header joined {:?}, which never spawns a player",
        capture.team
    );
    let cs7 = retail_weapon_list(map);
    let want = capture.ps[field_index(p, "weapon")];
    assert!(
        want >= 1,
        "{path}: the capture carries weapon {want}, so it holds none"
    );
    let named = cs7
        .split_whitespace()
        .nth(want as usize - 1)
        .unwrap_or_else(|| panic!("{path}: weapon {want} is past retail's configstring 7"));
    assert_eq!(
        named, capture.weapon,
        "{path}: header says weapon {:?} but the capture spawned with {named:?}",
        capture.weapon
    );

    capture
}

/// Configstring 7 out of the retail capture `configstrings_ab` diffs, which is
/// the list `playerState.weapon` indexes.
fn retail_weapon_list(map: &str) -> String {
    let path = format!(
        "tests/fixtures/configstrings/{map}-{}.txt",
        cfg(map).gametype
    );
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {path}: {e}"));
    text.lines()
        .find_map(|l| l.strip_prefix("7 "))
        .unwrap_or_else(|| panic!("{path}: no configstring 7"))
        .to_string()
}

/// Our playerstate at the same moment retail's was read: entry, both menu
/// answers, then `SPAWN_SETTLE` of simulated time.
fn ours(
    map: &str,
    capture: &Capture,
    fs: vcod_common::pk3::Pk3Fs,
    bsp: &vcod_common::mapworld::MapWorld,
) -> (PlayerState, Join) {
    let fs = std::rc::Rc::new(fs);
    let mut now = Instant::now();
    let mut sv = vcod_server::Server::new(cfg(map), now);
    sv.load_world(vcod_server::world::World::from_bsp(bsp, Some(&*fs)));
    sv.load_scripts(fs).expect("load the scripts");

    let q = Rc::new(RefCell::new(Queues::default()));
    let (cl, join) = common::join(&mut sv, &q, &mut now, &capture.team, &capture.weapon);

    let ps = cl
        .snapshots()
        .newest()
        .map(|s| s.ps.clone())
        .expect("the server sent no snapshot at all");
    (ps, join)
}

/// `origin` must be one of the map's DM spawn points, and `delta_angles` its yaw: the
/// server sets `ANGLE2SHORT(spawn yaw) - cmd.angles`, and our client sends `-delta_angles`
/// of the frame it last saw, the intermission's while it spectates.
fn check_spawn_shape(entities: &str, ps: &PlayerState, who: &str, out: &mut Vec<String>) {
    let p = &PROTOCOL_V1;
    let blocks = vcod_common::bsp::entity_blocks(entities);
    // Both classes carry `origin` and an `angles` triple on the stock maps; a
    // default for a missing one would make every expectation below wrong.
    let of_class = |class: &str| -> Vec<([f32; 3], f32)> {
        blocks
            .iter()
            .filter(|b| b.get("classname").map(String::as_str) == Some(class))
            .map(|b| {
                let origin = b
                    .get("origin")
                    .and_then(|o| vcod_common::bsp::parse_vec3(o))
                    .unwrap_or_else(|| panic!("{class} with no readable origin: {b:?}"));
                let yaw = b
                    .get("angles")
                    .and_then(|a| a.split_whitespace().nth(1))
                    .and_then(|t| t.parse::<f32>().ok())
                    .unwrap_or_else(|| panic!("{class} with no readable angles yaw: {b:?}"));
                (origin, yaw)
            })
            .collect()
    };

    // Whether or not the origin lands on a spawn point. Zero because the join enters with
    // `NULL_USERCMD`: retail sets `delta_angles[0] = -cmd.angles[0]` like every axis.
    for f in ["delta_angles[0]", "delta_angles[2]"] {
        let v = ps.field_i32(p, f);
        if v != 0 {
            out.push(format!(
                "{f} {who} {v}, expected 0: only the yaw is set at spawn"
            ));
        }
    }
    for (i, v) in ps.viewangles(p).iter().enumerate() {
        if *v != 0.0 {
            out.push(format!(
                "viewangles[{i}] {who} {v}, expected 0: the client subtracts delta_angles"
            ));
        }
    }

    let origin = ps.origin(p);
    let spawns = of_class("mp_deathmatch_spawn");
    let Some((spawn_origin, spawn_yaw)) = spawns
        .iter()
        .find(|(o, _)| o[0] == origin[0] && o[1] == origin[1])
        .copied()
    else {
        out.push(format!(
            "origin {who} {origin:?} is at none of the {} mp_deathmatch_spawn points",
            spawns.len()
        ));
        return;
    };

    // The player settles onto the floor under the spawn point before the capture and never
    // rises above it. The band is picked: the captures drop 8.875 and 7.875.
    const MAX_DROP: f32 = 64.0;
    const MAX_RISE: f32 = 1.0;
    if origin[2] > spawn_origin[2] + MAX_RISE || origin[2] < spawn_origin[2] - MAX_DROP {
        out.push(format!(
            "origin[2] {who} {} is not within {MAX_DROP} below the spawn point's {}",
            origin[2], spawn_origin[2]
        ));
    }

    // Both maps park a spectator at a `mp_deathmatch_intermission`; pavlov
    // has two, with different yaws, so any of them may be the one.
    let wanted: Vec<i32> = of_class("mp_deathmatch_intermission")
        .iter()
        .map(|(_, iyaw)| (angle2short(spawn_yaw) + angle2short(*iyaw)) & 0xffff)
        .collect();
    // Only 16 bits travel; the reader keeps a change past them above the
    // width (`msg::above_width`).
    let got = ps.field_i32(p, "delta_angles[1]") & 0xffff;
    if !wanted.contains(&got) {
        out.push(format!(
            "delta_angles[1] {who} {got} is not the yaw of the spawn point at {spawn_origin:?} \
             ({spawn_yaw} deg) from any intermission; expected one of {wanted:?}"
        ));
    }
}

fn field_index(p: &Cod1Wire, name: &str) -> usize {
    PlayerState::field_index(p, name).unwrap_or_else(|| panic!("no playerstate field {name:?}"))
}

fn check(map: &str) {
    let Some(fs) = vcod_common::testing::game_fs_11() else {
        return;
    };
    let bsp_path = fs.resolve_map(map).expect("map in the mounted paks");
    let bsp_bytes = fs.read(&bsp_path).expect("read the bsp");
    let bsp = vcod_common::bsp::parse(&bsp_bytes).expect("parse the bsp");

    let capture = retail(map);
    let (ours, join) = ours(map, &capture, fs, &bsp);

    let p = &PROTOCOL_V1;
    let retail_ps = PlayerState {
        fields: capture.ps.clone(),
        arrays: Default::default(),
    };
    let path = join.findings();
    let mut shape = Vec::new();
    check_spawn_shape(&bsp.entities, &retail_ps, "retail", &mut shape);
    check_spawn_shape(&bsp.entities, &ours, "ours", &mut shape);

    // A misspelt name in any of the three lists would silently cover nothing.
    for name in SPAWN_SHAPE
        .iter()
        .chain(VOLATILE.iter().map(|(n, _)| n))
        .chain(GAPS.iter().map(|(n, _)| n))
    {
        field_index(p, name);
    }
    let skip = |name: &str| {
        SPAWN_SHAPE.contains(&name)
            || VOLATILE.iter().any(|(v, _)| *v == name)
            || GAPS.iter().any(|(g, _)| *g == name)
    };
    let mut diffs = Vec::new();
    for (i, f) in p.player_fields.iter().enumerate() {
        if skip(f.name) {
            continue;
        }
        // Bit 512 is the restart toggle, no fact about the pose
        // (player-model-anim-system.md, "The restart toggle").
        let mask = match f.name {
            "legsAnim" | "torsoAnim" => 511,
            _ => !0,
        };
        let (r, o) = (capture.ps[i] & mask, ours.fields[i] & mask);
        if r != o {
            diffs.push(format!("{} retail {r} ours {o}", f.name));
        }
    }

    assert!(
        diffs.is_empty() && shape.is_empty() && path.is_empty(),
        "{map}: {} playerstate field(s) differ from retail, {} join-path and {} spawn-shape \
         finding(s)\n{}\n{}",
        diffs.len(),
        path.len(),
        shape.len(),
        join.summary(),
        path.iter()
            .map(|s| format!("[join] {s}"))
            .chain(shape.iter().map(|s| format!("[shape] {s}")))
            .chain(diffs.iter().cloned())
            .collect::<Vec<_>>()
            .join("\n")
    );

    // Not in the field table. The gametype sets `self.maxhealth = 100;
    // self.health = self.maxhealth`.
    assert_eq!(
        (ours.health(), ours.max_health()),
        (100, 100),
        "{map}: a spawned player's health and max health"
    );

    // A gap that starts matching is a gap that should have been deleted.
    for (name, why) in GAPS {
        let i = field_index(p, name);
        assert_ne!(
            capture.ps[i], ours.fields[i],
            "{name} now matches retail; drop it from GAPS ({why})"
        );
    }
}

#[test]
fn the_playerstate_matches_retail_on_mp_pavlov() {
    check("mp_pavlov");
}

/// Allies are russians on `mp_pavlov` and americans here: a hardcoded weapon
/// set fails one of them.
#[test]
fn the_playerstate_matches_retail_on_mp_carentan() {
    check("mp_carentan");
}
