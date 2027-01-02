//! The whole playerstate of a client that joined a team and spawned, against a
//! retail capture field by field; the fixture's header names the team and
//! weapon the join asks for (UO: coduo-diff.md 4, 20). Only `[playerstate]` is
//! compared: retail sends a client no entity for itself.

use crate::common;

use common::{Queues, header_value};
use std::cell::RefCell;
use std::rc::Rc;
use vcod_common::net::msg::PlayerState;
use vcod_common::net::protocol::{Cod1Wire, PROTOCOL_V1, PROTOCOL_V22};
use vcod_common::pk3::Pk3Fs;

/// `ANGLE2SHORT` (q_shared.h), as the 16-bit wire word `delta_angles` is.
fn angle2short(deg: f32) -> i32 {
    (deg * 65536.0 / 360.0) as i32 & 0xffff
}

/// `delta_angles[1]`'s values for a spawn at `spawn_yaw`: our client sends `-delta_angles` of
/// the intermission it watched from, and `mp_pavlov` has two of them with different yaws.
fn spawn_yaws(fs: &Pk3Fs, map: &str, spawn_yaw: f32) -> Vec<i32> {
    let path = fs.resolve_map(map).expect("map in the mounted paks");
    let bsp = vcod_common::bsp::parse(&fs.read(&path).unwrap()).unwrap();
    vcod_common::bsp::entity_blocks(&bsp.entities)
        .filter(|b| b.get("classname") == Some("mp_deathmatch_intermission"))
        .map(|b| {
            let angles = b.get("angles").and_then(vcod_common::bsp::parse_vec3);
            let yaw = angles.expect("an intermission's angles")[1];
            (angle2short(spawn_yaw) + angle2short(yaw)) & 0xffff
        })
        .collect()
}

/// Entry, both menu answers and the spawn's settle, then every field but the clock against
/// the capture, with the spawn pinned to the map's point nearest the capture's origin.
fn check(p: &'static Cod1Wire, fs: Pk3Fs, map: &str, fixture: &str) {
    let capture = format!("tests/fixtures/playerstate/{fixture}.txt");
    let text = std::fs::read_to_string(&capture).unwrap_or_else(|e| panic!("read {capture}: {e}"));
    let retail: Vec<(&str, i32)> = text
        .lines()
        .skip_while(|l| *l != "[playerstate]")
        .skip(1)
        .take_while(|l| !l.starts_with('['))
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| {
            let (name, v) = l.split_once(' ').expect("a playerstate line");
            (name, v.parse().expect("an i32"))
        })
        .collect();
    let names: Vec<&str> = retail.iter().map(|(n, _)| *n).collect();
    let expected: Vec<&str> = p.player_fields.iter().map(|f| f.name).collect();
    assert_eq!(
        names, expected,
        "{capture}: the capture is not in Protocol::player_fields order"
    );
    let at = |name: &str| {
        let i = PlayerState::field_index(p, name).expect("a playerstate field");
        f32::from_bits(retail[i].1 as u32)
    };
    let origin = [at("origin[0]"), at("origin[1]")];
    let off = |o: [f32; 3]| (o[0] - origin[0]).hypot(o[1] - origin[1]);
    let path = fs.resolve_map(map).expect("map in the mounted paks");
    let bsp = vcod_common::bsp::parse(&fs.read(&path).unwrap()).unwrap();
    let world = vcod_server::world::World::try_from_bsp(&bsp, Some(&fs), p).unwrap();
    // A pin names the point where `placeSpawnpoint` left it.
    let spawn = common::spawn_points(&fs, map)
        .into_iter()
        .map(|(o, angles)| {
            let placed = vcod_server::game::builtins::entity::placed_origin(&world.collision, o);
            (placed.0, angles)
        })
        .min_by(|a, b| off(a.0).total_cmp(&off(b.0)))
        .expect("a spawn point");
    let yaws = spawn_yaws(&fs, map, spawn.1[1]);

    let (mut sv, mut now) = common::Boot {
        proto: Some(p),
        ..common::Boot::new(map, "dm")
    }
    .start(fs);
    common::pin_spawns_at(&mut sv, &[&[spawn]]);
    let q = Rc::new(RefCell::new(Queues::default()));
    let (team, weapon) = (
        header_value(&text, "joined", &capture),
        header_value(&text, "weapon", &capture),
    );
    let (cl, _) = common::join(&mut sv, &q, &mut now, team, weapon);
    let ours = cl
        .snapshots()
        .newest()
        .map(|s| s.ps.clone())
        .expect("the server sent no snapshot at all");

    let mut diffs = Vec::new();
    for (i, (name, r)) in retail.into_iter().enumerate() {
        // Bit 512 is the anim restart toggle (player-model-anim-system.md, "The restart
        // toggle"); only 16 bits of `delta_angles` travel (`msg::above_width`).
        let mask = match name {
            "commandTime" => 0,
            "legsAnim" | "torsoAnim" => 511,
            _ if name.starts_with("delta_angles") => 0xffff,
            _ => !0,
        };
        let o = ours.fields[i] & mask;
        if r & mask != o && !(name == "delta_angles[1]" && yaws.contains(&o)) {
            diffs.push(format!("{name} retail {r} ours {}", ours.fields[i]));
        }
    }
    assert!(
        diffs.is_empty(),
        "{map}: {} playerstate field(s) differ from retail\n{}",
        diffs.len(),
        diffs.join("\n")
    );

    // Not in the field table. The gametype sets `self.maxhealth = 100;
    // self.health = self.maxhealth`.
    assert_eq!(
        (ours.health(), ours.max_health()),
        (100, 100),
        "{map}: a spawned player's health and max health"
    );
}

#[test]
fn the_playerstate_matches_retail_on_mp_pavlov() {
    let Some(fs) = vcod_common::testing::game_fs_11() else {
        return;
    };
    check(&PROTOCOL_V1, fs, "mp_pavlov", "mp_pavlov-dm");
}

/// Allies are russians on `mp_pavlov` and americans here: a hardcoded weapon
/// set fails one of them.
#[test]
fn the_playerstate_matches_retail_on_mp_carentan() {
    let Some(fs) = vcod_common::testing::game_fs_11() else {
        return;
    };
    check(&PROTOCOL_V1, fs, "mp_carentan", "mp_carentan-dm");
}

#[test]
fn a_spawned_uo_player_matches_retail() {
    let Some(fs) = vcod_common::testing::uo_fs() else {
        return;
    };
    check(&PROTOCOL_V22, fs, "mp_cassino", "mp_cassino-dm-uo");
}
