//! Two clients on one server, each seeing the other: retail sends a client no
//! entity for itself, so the single-client gates say nothing about it.

use crate::common;

use common::{Lobby, Queues};
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;
use std::time::{Duration, Instant};
use vcod_common::net::msg::{EntityState, NULL_USERCMD};
use vcod_common::net::protocol::PROTOCOL_V1;
use vcod_common::net::snapshot::Snapshot;

const MAP: &str = "mp_carentan";

fn cfg() -> vcod_server::ServerConfig {
    common::cfg(MAP, "dm")
}

const CARBINE: (&str, &str) = ("allies", "m1carbine_mp");

/// Two clients joined, each on his pinned spawn.
fn pinned_pair(fs: vcod_common::pk3::Pk3Fs) -> Lobby {
    let boot = common::Boot {
        prep: Some(&common::pin_carentan_pair),
        ..common::Boot::on(cfg())
    };
    Lobby::pair(boot.start(fs), CARBINE, CARBINE)
}

/// Both clients joined, spawned and stepped far enough that each has a
/// snapshot describing the other.
fn two_joined() -> Option<(EntityState, EntityState, [f32; 3], [f32; 3])> {
    let fs = vcod_common::testing::game_fs_11()?;

    let mut l = Lobby::pair(common::Boot::on(cfg()).start(fs), CARBINE, CARBINE);

    // Put them in one place first: two spawns can be in clusters that do not
    // see each other.
    let p = &PROTOCOL_V1;
    let [na, nb] = [0, 1].map(|i| l.peers[i].num());
    l.together(180.0);

    // A few more frames so both spawns have settled and each client has a
    // snapshot built after the other existed.
    l.hold(40, &[NULL_USERCMD; 2]);

    let sa = l.snap(0);
    let sb = l.snap(1);
    let (na, nb) = (na as u32, nb as u32);
    assert_ne!(na, nb, "both clients took the same slot");

    // What each is told about the other, and where the other actually is.
    let of_b = sa
        .entities
        .get(&nb)
        .unwrap_or_else(|| panic!("client A was sent no entity for client B ({nb})"))
        .clone();
    let of_a = sb
        .entities
        .get(&na)
        .unwrap_or_else(|| panic!("client B was sent no entity for client A ({na})"))
        .clone();
    let origin_a = sa.ps.origin(p);
    let origin_b = sb.ps.origin(p);
    assert!(
        !sa.entities.contains_key(&na) && !sb.entities.contains_key(&nb),
        "a client was sent an entity for itself; retail sends none"
    );
    Some((of_a, of_b, origin_a, origin_b))
}

#[test]
fn two_clients_are_sent_each_other_as_players() {
    let Some((of_a, of_b, origin_a, origin_b)) = two_joined() else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };
    let p = &PROTOCOL_V1;
    for (who, e, origin) in [("A", &of_a, origin_a), ("B", &of_b, origin_b)] {
        assert_eq!(e.field_i32(p, "eType"), 1, "{who} is not ET_PLAYER");
        assert_eq!(
            e.field_i32(p, "clientNum") as u32,
            e.number,
            "{who}'s clientNum is not its slot"
        );
        // Where the player is, not where it spawned: the base is truncated to
        // whole units (protocol doc, "A player's `pos.trBase` is whole units").
        let at = e.origin(p);
        for axis in 0..3 {
            assert!(
                at[axis] == origin[axis].trunc(),
                "{who} is at {origin:?} but is shown at {at:?}"
            );
        }
        // A moving player travels as a trajectory, which is what keeps the
        // other client's view of it smooth between snapshots.
        assert_eq!(e.field_i32(p, "pos.trType"), 3, "{who} is sent as a point");
        assert_eq!(e.field_i32(p, "weapon"), 12, "{who} carries no weapon");
    }
}

/// `getentarray("player", "classname")` is how every stock script reaches the
/// players.
#[test]
fn the_scripts_can_find_both_players_by_classname() {
    let Some(fs) = vcod_common::testing::game_fs_11() else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };

    let mut l = pinned_pair(fs);
    l.hold(20, &[NULL_USERCMD; 2]);
    // In the air off his spawn, so that he moves on each frame.
    let p = &PROTOCOL_V1;
    let spawn = l.snap(1).ps.origin(p);
    let nb = l.peers[1].num();
    l.sv.place_client(nb, [spawn[0], spawn[1] + 100.0, spawn[2] + 60.0], 90.0);
    l.hold(2, &[NULL_USERCMD; 2]);

    let found = l.sv.script_players();
    assert_eq!(
        found.len(),
        2,
        "getentarray(\"player\", \"classname\") found {} of 2 clients",
        found.len()
    );
    // And each carries where its sim put it, not where it spawned: with only
    // `spawn` writing the field, `positionWouldTelefrag` tested a stale spot.
    let ps = [0, 1].map(|i| (l.peers[i].num(), l.snap(i).ps.origin(p)));
    assert_eq!(found, ps, "the script's origins and the clients' own");
    assert!(ps[1].1[1] - spawn[1] > 99.0, "B is still at his spawn");
}

/// A field's family: `pos.trDelta[2]` and `pos.trDelta[0]` are one thing, and
/// which axes are nonzero is the player's velocity, not our coverage. The
/// comparison below is about whether we carry the field at all.
fn family(name: &str) -> &str {
    name.split_once('[').map(|(f, _)| f).unwrap_or(name)
}

/// Presence, not value: the capture is one probe watching another that walks
/// somewhere else (`--save-entities --capture-tag players`).
#[test]
fn a_player_entity_carries_the_fields_retail_sets() {
    let path = "tests/fixtures/entities/mp_carentan-dm-players.txt";
    let Ok(text) = std::fs::read_to_string(path) else {
        panic!("read {path}");
    };
    let p = &PROTOCOL_V1;
    // The union over the capture's player entities, by whole blocks: `eType`
    // sits in the middle of one.
    let mut retail_sets: BTreeSet<&str> = BTreeSet::new();
    for block in text.split("[ent ").skip(1) {
        let body = block.split_once(']').map(|(_, b)| b).unwrap_or(block);
        let body = body.split("[sample ").next().unwrap_or(body);
        if !body.lines().any(|l| l == "eType 1") {
            continue;
        }
        for line in body.lines() {
            if let Some((name, _)) = line.split_once(' ')
                && EntityState::field_index(p, name).is_some()
            {
                retail_sets.insert(name);
            }
        }
    }
    assert!(
        retail_sets.contains("eType") && retail_sets.len() > 8,
        "{path}: no player entity in the capture ({} fields)",
        retail_sets.len()
    );

    let Some(ours) = a_moving_player() else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };
    // Which families we carry in any sample: any axis set covers the family.
    let ours_has: BTreeSet<&str> = ours
        .iter()
        .flat_map(|e| p.entity_fields.iter().zip(&e.fields))
        .filter(|(_, v)| **v != 0)
        .map(|(f, _)| family(f.name))
        .collect();
    let missing: Vec<&str> = retail_sets
        .iter()
        .map(|n| family(n))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter(|name| !ours_has.contains(name))
        .collect();
    assert!(
        missing.is_empty(),
        "retail sets these on a player entity and we leave them zero: {missing:?}"
    );
}

/// One client, joined, walking, and the entity another client would be sent
/// about it. Walking matters: a standing player's velocity and trajectory
/// fields are legitimately zero and would read as missing.
fn a_moving_player() -> Option<Vec<EntityState>> {
    let fs = vcod_common::testing::game_fs_11()?;

    let mut l = pinned_pair(fs);

    let p = &PROTOCOL_V1;
    let nb = l.peers[1].num();
    l.together(180.0);

    // The strafe makes `angles2[1]` nonzero, and the turn moves the body yaw off the
    // spawn's. Turn an eighth at a time until he moves: the spawn may be against a wall.
    let mut latest = None;
    let mut walking = vcod_common::net::msg::NULL_USERCMD;
    for turn in 0..8 {
        walking = vcod_common::net::msg::UserCmd {
            forward: 127,
            right: 127,
            // Odd multiples of 22.5 degrees, so no turn leaves the body
            // yaw at zero and reads as a field we never set.
            angles: [0, (turn * 2 + 1) * (65536 / 16), 0],
            ..vcod_common::net::msg::NULL_USERCMD
        };
        l.hold(20, &[NULL_USERCMD, walking]);
        let Some(e) = l.snap(0).entities.get(&(nb as u32)).cloned() else {
            continue;
        };
        let speed = (0..2)
            .map(|axis| f32::from_bits(e.field_i32(p, &format!("pos.trDelta[{axis}]")) as u32))
            .map(|v| v * v)
            .sum::<f32>()
            .sqrt();
        latest = Some(e);
        if speed > 10.0 {
            break;
        }
    }
    let mut samples: Vec<EntityState> = latest.into_iter().collect();
    // One jump: a landing is the first event a walking player raises with a parm, and footsteps
    // push it out of the four-slot ring, so the first snapshot that carries it is a second sample.
    let has_parm =
        |e: &EntityState| (0..4).any(|i| e.field_i32(p, &format!("eventParms[{i}]")) != 0);
    for frame in 0..40 {
        let cmd = vcod_common::net::msg::UserCmd {
            up: if frame < 2 { 127 } else { 0 },
            ..walking
        };
        l.echo(&[NULL_USERCMD, cmd]);
        if let Some(e) = l.snap(0).entities.get(&(nb as u32)).cloned()
            && has_parm(&e)
        {
            samples.push(e);
            break;
        }
    }
    assert!(
        !samples.is_empty(),
        "the other client was never sent the walker"
    );
    Some(samples)
}

/// The body rides the roster, not the entity.
#[test]
fn a_joined_client_carries_a_body_model_in_the_roster() {
    let Some((sa, nb)) = a_roster_view() else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };
    let p = &PROTOCOL_V1;
    let cs = sa
        .clients
        .get(&nb)
        .unwrap_or_else(|| panic!("no roster entry for client {nb}"));
    let model = cs.field_i32(p, "modelindex");
    assert!(
        model > 0,
        "client {nb} has no body model, so another client can name it and not draw it"
    );
}

/// A client draws another player off its entityState, not its playerstate.
#[test]
fn a_player_entity_carries_the_animation_it_is_playing() {
    let Some(e) = a_moving_player().map(|s| s[0].clone()) else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };
    let p = &PROTOCOL_V1;
    let legs = e.field_i32(p, "legsAnim");
    assert_ne!(legs & 511, 0, "a moving player is sent the bind pose");
}

#[test]
fn a_spectator_is_sent_to_nobody() {
    let Some(fs) = vcod_common::testing::game_fs_11() else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };

    let mut l = Lobby::pair(common::Boot::on(cfg()).start(fs), CARBINE, CARBINE);

    let nb = l.peers[1].num();
    let spot = l.together(180.0);
    l.hold(20, &[NULL_USERCMD; 2]);
    assert!(
        l.snap(0).entities.contains_key(&(nb as u32)),
        "the players cannot see each other, so this proves nothing about spectators"
    );

    // B goes back to spectating, where every client starts and where a dead
    // one waits.
    l.sv.spectate_client(nb, [spot[0] + 40.0, spot[1], spot[2] + 200.0]);
    l.hold(20, &[NULL_USERCMD; 2]);
    let sa = l.snap(0);
    assert!(
        !sa.entities.contains_key(&(nb as u32)),
        "client A is still sent an entity for spectator {nb}"
    );
}

/// One client's snapshot and the other's slot, both joined and spawned.
fn a_roster_view() -> Option<(Snapshot, u32)> {
    let fs = vcod_common::testing::game_fs_11()?;
    let mut l = Lobby::pair(common::Boot::on(cfg()).start(fs), CARBINE, CARBINE);
    l.hold(20, &[NULL_USERCMD; 2]);
    Some((l.snap(0).clone(), l.peers[1].num() as u32))
}

/// The stock character script attaches them; they are no part of the body
/// model.
#[test]
fn a_joined_client_carries_its_head_and_helmet_as_attachments() {
    let Some((sa, nb)) = a_roster_view() else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };
    let p = &PROTOCOL_V1;
    let cs = sa.clients.get(&nb).expect("no roster entry");
    let attached: Vec<i32> = (0..6)
        .map(|i| cs.field_i32(p, &format!("attachModelIndex[{i}]")))
        .filter(|v| *v != 0)
        .collect();
    assert!(
        attached.len() >= 2,
        "client {nb} carries {} attachments; the stock character script attaches \
         a head and a helmet at least",
        attached.len()
    );
}

/// `none` 0, `axis` 1, `allies` 2, `spectator` 3 (clientstate-wire-format.md).
/// Must run tdm: dm's `spawnPlayer` sets `.sessionteam` back to `"none"`.
#[test]
fn opposite_teams_carry_different_roster_team_values() {
    use vcod_common::net::flags::{TEAM_ALLIES, TEAM_AXIS};

    let Some(fs) = vcod_common::testing::game_fs_11() else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };

    let mut cfg = cfg();
    cfg.gametype = "tdm".into();
    // The weapon menu is per nationality, so the two answers differ too.
    let mut l = Lobby::pair(
        common::Boot::on(cfg).start(fs),
        CARBINE,
        ("axis", "kar98k_mp"),
    );
    l.hold(20, &[NULL_USERCMD; 2]);

    let p = &PROTOCOL_V1;
    let sa = l.snap(0);
    let sb = l.snap(1);
    let na = sa.ps.field_i32(p, "clientNum") as u32;
    let nb = sb.ps.field_i32(p, "clientNum") as u32;
    assert_ne!(na, nb, "both clients took the same slot");

    for (who, s) in [("A", sa), ("B", sb)] {
        let team = |n: u32| {
            s.clients
                .get(&n)
                .unwrap_or_else(|| panic!("{who}'s roster has no entry for client {n}"))
                .field_i32(p, "team")
        };
        assert_eq!(
            (team(na), team(nb)),
            (TEAM_ALLIES, TEAM_AXIS),
            "{who}'s roster reads allies {na} as {} and axis {nb} as {}",
            team(na),
            team(nb)
        );
    }
}

/// B's post-move origin, which B's own playerstate of the same tick says too.
#[test]
fn a_client_is_told_where_the_other_is_this_frame() {
    let Some(fs) = vcod_common::testing::game_fs_11() else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };
    let mut l = pinned_pair(fs);
    let p = &PROTOCOL_V1;
    let nb = l.peers[1].num();
    l.together(0.0);
    l.hold(20, &[NULL_USERCMD; 2]);
    let from = l.snap(1).ps.origin(p);
    // B runs for twenty ticks; on each, A's copy of B must match B's own ps
    // from the same server frame.
    let run = vcod_common::net::msg::UserCmd {
        forward: 127,
        ..vcod_common::net::msg::NULL_USERCMD
    };
    for _ in 0..20 {
        l.echo(&[NULL_USERCMD, run]);
        let sa = l.snap(0);
        let sb = l.snap(1);
        assert_eq!(sa.server_time, sb.server_time);
        let told = sa.entities[&(nb as u32)].origin(p);
        // Truncated to whole units on the wire.
        let actual = sb.ps.origin(p);
        for axis in 0..3 {
            assert!(
                told[axis] == actual[axis].trunc(),
                "frame {}: A told B is at {told:?}, B is at {actual:?}",
                sa.server_time
            );
        }
    }
    let to = l.snap(1).ps.origin(p);
    let ran = (to[0] - from[0]).hypot(to[1] - from[1]);
    assert!(ran >= 100.0, "B only went {ran}, from {from:?} to {to:?}");
}

/// A switch the weapon machine made is written back to the script host, or the host's copy
/// puts the old weapon back the next frame and the putaway starts again.
#[test]
fn a_weapon_switch_off_the_usercmd_byte_happens_once() {
    const EV_RAISE_WEAPON: i32 = 155;
    const EV_PUTAWAY_WEAPON: i32 = 156;

    let Some(fs) = vcod_common::testing::game_fs_11() else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };
    let (mut sv, mut now) = common::Boot::on(cfg()).start(fs);
    let q = Rc::new(RefCell::new(Queues::default()));
    let (mut cl, _join) = common::join(&mut sv, &q, &mut now, "allies", "m1carbine_mp");

    let p = &PROTOCOL_V1;
    let carbine = vcod_server::defs::V1.weapon_index("m1carbine_mp").unwrap() as i32;
    let colt = vcod_server::defs::V1.weapon_index("colt_mp").unwrap() as u8;
    assert_eq!(
        cl.snapshots().newest().unwrap().ps.field_i32(p, "weapon"),
        carbine,
        "the join did not spawn with the weapon it asked for"
    );

    // The pistol the stock loadout also gave, asked for the way a retail
    // client asks: the byte on every cmd, not a one-frame pulse.
    let cmd = vcod_common::net::msg::UserCmd {
        weapon: colt,
        ..vcod_common::net::msg::NULL_USERCMD
    };
    let mut events: Vec<i32> = Vec::new();
    // Seeded before the first cmd: the putaway starts on the frame the byte
    // arrives.
    let mut seq = Some(
        cl.snapshots()
            .newest()
            .unwrap()
            .ps
            .field_i32(p, "eventSequence"),
    );
    let mut weapons: Vec<i32> = Vec::new();
    for _ in 0..60 {
        now += Duration::from_millis(50);
        cl.send_frame(&crate::common::echo_weapon(&cl, &cmd));
        common::step(&mut sv, &q, &mut cl, now);
        let Some(s) = cl.snapshots().newest() else {
            continue;
        };
        // The ring, read at the slots the events were written to: the
        // counter is bumped after the write.
        let cur = s.ps.field_i32(p, "eventSequence");
        if let Some(prev) = seq.replace(cur) {
            let diff = ((cur - prev) & 0xff).min(4);
            for i in 0..diff {
                let slot = (prev + i) & 3;
                events.push(s.ps.field_i32(p, &format!("events[{slot}]")));
            }
        }
        weapons.push(s.ps.field_i32(p, "weapon"));
    }

    let putaways = events.iter().filter(|e| **e == EV_PUTAWAY_WEAPON).count();
    let raises = events.iter().filter(|e| **e == EV_RAISE_WEAPON).count();
    assert_eq!(
        (putaways, raises),
        (1, 1),
        "a switch is one putaway and one raise; the ring carried {events:?}"
    );
    assert_eq!(
        *weapons.last().unwrap(),
        i32::from(colt),
        "the client did not end up holding what it asked for"
    );
    // And it stayed there: once the raise is over nothing switches back.
    let after_raise = weapons.iter().rposition(|w| *w == carbine).unwrap_or(0);
    assert!(
        weapons[after_raise + 1..]
            .iter()
            .all(|w| *w == i32::from(colt)),
        "the weapon went back and forth: {weapons:?}"
    );
}

/// `BG_TakePlayerWeapon` clears the held bit on a `clipOnly` weapon's last round (combat
/// doc 1.5 step 9) and `ps.weapon` goes to 0 (1.8), which must not end `PM_Weapon`.
#[test]
fn a_client_out_of_grenades_gets_its_rifle_back() {
    use vcod_common::net::msg::{BUTTON_ATTACK, NULL_USERCMD, UserCmd};
    const EV_FIRE_WEAPON: i32 = 159;

    let Some(fs) = vcod_common::testing::game_fs_11() else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };
    let (mut sv, mut now) = common::Boot {
        prep: Some(&|sv: &mut vcod_server::Server| {
            common::pin_spawns_at(sv, &[&[common::CARENTAN_EAST]]);
        }),
        ..common::Boot::on(cfg())
    }
    .start(fs);
    let q = Rc::new(RefCell::new(Queues::default()));
    let (mut cl, _join) = common::join(&mut sv, &q, &mut now, "allies", "m1carbine_mp");

    let p = &PROTOCOL_V1;
    let carbine = vcod_server::defs::V1.weapon_index("m1carbine_mp").unwrap() as u8;
    let frag = vcod_server::defs::V1
        .weapon_index("fraggrenade_mp")
        .unwrap() as u8;
    let run = |sv: &mut vcod_server::Server,
               cl: &mut vcod_common::net::NetClient<common::ClientEnd>,
               now: &mut Instant,
               cmd: &UserCmd,
               frames: usize| {
        for _ in 0..frames {
            *now += Duration::from_millis(50);
            cl.send_frame(&crate::common::echo_weapon(cl, cmd));
            common::step(sv, &q, cl, *now);
        }
    };

    // Aimed 45 degrees up so that the blasts land well away.
    const UP45: i32 = -8192;
    let cook = UserCmd {
        weapon: frag,
        buttons: BUTTON_ATTACK,
        angles: [UP45, 0, 0],
        ..NULL_USERCMD
    };
    let hold = UserCmd {
        weapon: frag,
        angles: [UP45, 0, 0],
        ..NULL_USERCMD
    };
    run(&mut sv, &mut cl, &mut now, &hold, 30);
    assert_eq!(
        cl.snapshots().newest().unwrap().ps.field_i32(p, "weapon"),
        i32::from(frag),
        "the switch to the frag never landed"
    );
    for _ in 0..3 {
        run(&mut sv, &mut cl, &mut now, &cook, 20);
        run(&mut sv, &mut cl, &mut now, &hold, 30);
    }
    let held_bits = |cl: &vcod_common::net::NetClient<common::ClientEnd>| {
        let ps = &cl.snapshots().newest().unwrap().ps;
        (ps.field_i32(p, "weapons[0]") as u32 as u64)
            | ((ps.field_i32(p, "weapons[1]") as u32 as u64) << 32)
    };
    assert_eq!(
        held_bits(&cl) & (1 << frag),
        0,
        "the spent frag was never taken away"
    );
    assert_eq!(
        cl.snapshots().newest().unwrap().ps.field_i32(p, "weapon"),
        0,
        "a player who owns no frag must be holding nothing"
    );
    assert_eq!(
        cl.snapshots().newest().unwrap().ps.field_i32(p, "pm_type"),
        0,
        "the thrower blew itself up; the throws have to clear the player"
    );

    // And now the rifle back, the same way a retail client asks for it.
    let rifle = UserCmd {
        weapon: carbine,
        angles: [UP45, 0, 0],
        ..NULL_USERCMD
    };
    run(&mut sv, &mut cl, &mut now, &rifle, 30);
    assert_eq!(
        cl.snapshots().newest().unwrap().ps.field_i32(p, "weapon"),
        i32::from(carbine),
        "the client asked for its rifle and never got it"
    );

    let mut seq = Some(
        cl.snapshots()
            .newest()
            .unwrap()
            .ps
            .field_i32(p, "eventSequence"),
    );
    let mut events: Vec<i32> = Vec::new();
    let shoot = UserCmd {
        weapon: carbine,
        buttons: BUTTON_ATTACK,
        angles: [UP45, 0, 0],
        ..NULL_USERCMD
    };
    for i in 0..10 {
        now += Duration::from_millis(50);
        cl.send_frame(&crate::common::echo_weapon(
            &cl,
            if i % 2 == 0 { &shoot } else { &rifle },
        ));
        common::step(&mut sv, &q, &mut cl, now);
        let Some(s) = cl.snapshots().newest() else {
            continue;
        };
        let cur = s.ps.field_i32(p, "eventSequence");
        if let Some(prev) = seq.replace(cur) {
            let diff = ((cur - prev) & 0xff).min(4);
            for n in 0..diff {
                let slot = (prev + n) & 3;
                events.push(s.ps.field_i32(p, &format!("events[{slot}]")));
            }
        }
    }
    assert!(
        events.contains(&EV_FIRE_WEAPON),
        "the rifle never fired; the ring carried {events:?}"
    );
}

/// The body queue's first slot is entity 64, retail's own number
/// (cod11-combat.md 5.2).
#[test]
fn a_body_reaches_both_the_dead_client_and_the_other_one() {
    let Some(fs) = vcod_common::testing::game_fs_11() else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };

    let mut l = Lobby::pair(common::Boot::on(cfg()).start(fs), CARBINE, CARBINE);

    let p = &PROTOCOL_V1;
    let nb = l.peers[1].num();
    // Both in one spot, so whether the corpse arrives is the queue's answer
    // and not the PVS's.
    l.together(180.0);
    l.hold(20, &[NULL_USERCMD; 2]);

    let body = l.sv.test_push_body(nb).expect("the server has no script");
    assert_eq!(body, 64, "the body queue starts at retail's entity 64");
    l.hold(4, &[NULL_USERCMD; 2]);

    for (who, i) in [("A", 0), ("B", 1)] {
        let snap = l.snap(i);
        let e = snap
            .entities
            .get(&body)
            .unwrap_or_else(|| panic!("client {who} was sent no body entity ({body})"));
        assert_eq!(e.field_i32(p, "eType"), 2, "client {who}: not an ET_CORPSE");
        assert_eq!(
            e.field_i32(p, "clientNum"),
            nb as i32,
            "client {who}: the body names the wrong client"
        );
    }
}

/// At one origin out of everyone's PVS a broadcast reaches all and a scoped one
/// nobody; an all-but-one at a visible origin skips the client it names.
#[test]
fn a_broadcast_temp_entity_skips_the_cull_and_a_scoped_one_does_not() {
    use vcod_server::game::temp_entity::{Scope, TempEntity};

    let Some(fs) = vcod_common::testing::game_fs_11() else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };

    let mut l = Lobby::pair(common::Boot::on(cfg()).start(fs), CARBINE, CARBINE);

    let p = &PROTOCOL_V1;
    let na = l.peers[0].num();
    let nb = l.peers[1].num();
    let spot = l.together(180.0);
    l.hold(20, &[NULL_USERCMD; 2]);

    // Far outside the map, so the PVS cull drops anything standing there.
    let outside = [30_000.0, 30_000.0, 30_000.0];
    let te = |parm: i32, origin: [f32; 3], scope: Scope| TempEntity {
        event: 201,
        parm,
        surf_type: 0,
        other: nb as u32,
        attacker: na as i32,
        weapon: 0,
        origin,
        client_num: 0,
        scale: 0,
        scope,
        quake: None,
        origin2: None,
    };
    l.sv.test_push_temp_entity(te(1, outside, Scope::Broadcast));
    l.sv.test_push_temp_entity(te(2, outside, Scope::Only(na)));
    l.sv.test_push_temp_entity(te(3, spot, Scope::AllBut(na)));

    // Two frames: the queue is drained by the first snapshot build, whichever
    // of the two ticks makes it.
    let mut seen_a = BTreeSet::new();
    let mut seen_b = BTreeSet::new();
    for _ in 0..2 {
        l.echo(&[NULL_USERCMD; 2]);
        for (seen, i) in [(&mut seen_a, 0), (&mut seen_b, 1)] {
            for e in l.snap(i).entities.values() {
                if e.field_i32(p, "eType") >= 12 {
                    seen.insert(e.field_i32(p, "eventParm"));
                }
            }
        }
    }

    assert!(
        seen_a.contains(&1) && seen_b.contains(&1),
        "a broadcast temp entity did not skip the cull: A {seen_a:?}, B {seen_b:?}"
    );
    assert!(
        !seen_a.contains(&2) && !seen_b.contains(&2),
        "a scoped temp entity outside every PVS was still sent: A {seen_a:?}, B {seen_b:?}"
    );
    assert!(
        seen_b.contains(&3),
        "an all-but-A temp entity did not reach B: {seen_b:?}"
    );
    assert!(
        !seen_a.contains(&3),
        "an all-but-A temp entity still reached A: {seen_a:?}"
    );
}

/// Nobody is dropped and neither reliable ring restarts (cod11-map-cycle.md 3).
#[test]
fn a_map_command_reloads_the_level_on_the_live_netchan() {
    const NEXT: &str = "mp_brecourt";
    let Some(fs) = vcod_common::testing::game_fs_11() else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };

    let (mut sv, mut now) = common::Boot::on(cfg()).start(fs);

    let qa = Rc::new(RefCell::new(Queues::default()));
    let qb = Rc::new(RefCell::new(Queues::default()));
    let (mut ca, mut cb, mut ja, mut jb) = common::join_pair(
        &mut sv,
        &qa,
        &qb,
        &mut now,
        common::PairJoin::new(("allies", "m1carbine_mp"), ("allies", "m1carbine_mp")),
    );

    let p = &PROTOCOL_V1;
    let first = ca.snapshots().newest().expect("A got no snapshot");
    assert_eq!(
        first.ps.field_i32(p, "pm_type"),
        0,
        "A never spawned on the first map, so the map change proves nothing"
    );
    let snap_flags_before = first.snap_flags;
    let seq_before = ca.incoming_sequence();
    let cmd_seq_before = ca.command_sequence();
    let id_before = sv.server_id();

    // A map nobody has: the console logs it and the level keeps serving.
    sv.push_console("map mp_nosuchmap");
    now += Duration::from_millis(50);
    ca.send_frame(&common::holding(&ca));
    cb.send_frame(&common::holding(&cb));
    common::step_pair(&mut sv, (&qa, &mut ca), (&qb, &mut cb), now);
    assert_eq!(
        sv.server_id(),
        id_before,
        "a map that failed to load changed the level"
    );
    assert!(
        ca.configstring(0).contains(&format!("mapname\\{MAP}")),
        "a map that failed to load moved the level off {MAP}"
    );

    // Both joins read settled from the first map; forget that, so the loop
    // below cannot break before the change has even gone out.
    ja.reset_menus();
    jb.reset_menus();
    sv.push_console(&format!("map {NEXT}"));
    let mut gamestates = [0usize; 2];
    // What left while the command still blocked the loop, a sleep as `None`.
    let ahead = Rc::new(RefCell::new(Vec::new()));
    let (sent, slept) = (ahead.clone(), ahead.clone());
    sv.core.net_now = Some(vcod_server::engine::NetNow {
        send: Box::new(move |to, pkt| {
            if let Some((word, rest)) = vcod_common::net::connectionless::parse_oob(pkt) {
                let line = format!("{word}\n{}", vcod_common::text::latin1(rest));
                sent.borrow_mut().push(Some((to, line)));
            }
        }),
        sleep: Box::new(move |_| slept.borrow_mut().push(None)),
    });
    for frame in 0..600 {
        now += Duration::from_millis(50);
        // The level is new by now, and 200 of A's messages are lost.
        if frame == 1 {
            let sent = |q: &Rc<RefCell<Queues>>| q.borrow().to_server.len();
            while sent(&qa) < 200 {
                ca.send_frame(&vcod_common::net::msg::NULL_USERCMD);
            }
            qa.borrow_mut().to_server.clear();
        }
        ca.send_frame(&common::holding(&ca));
        cb.send_frame(&common::holding(&cb));
        let (ea, eb, _) = common::step_pair_joining(&mut sv, (&qa, &mut ca), (&qb, &mut cb), now);
        for (i, (events, join, cl)) in [(ea, &mut ja, &mut ca), (eb, &mut jb, &mut cb)]
            .into_iter()
            .enumerate()
        {
            for e in events {
                match e {
                    vcod_common::net::NetEvent::GamestateReady => {
                        gamestates[i] += 1;
                        join.reset_menus();
                    }
                    vcod_common::net::NetEvent::ServerCommand(tokens) => {
                        join.on_server_command(&tokens, cl, now)
                    }
                    vcod_common::net::NetEvent::Dropped(r) => {
                        panic!("client {i} dropped across the map change: {r}")
                    }
                    _ => {}
                }
            }
        }
        if ja.settled(now) && jb.settled(now) {
            break;
        }
    }

    assert_eq!(gamestates, [1, 1], "one new gamestate per client");
    // The only thing a map change puts on the wire itself, ahead of the load: one out-of-band
    // line to each client past `CS_CONNECTED`, and nothing reliable.
    let line = format!("loadingnewmap\n{NEXT}\ndm");
    let told = [common::ADDR, common::ADDR_B].map(|to| Some((to, line.clone())));
    let ahead = ahead.borrow();
    assert_eq!(ahead[..], [told.as_slice(), &[None]].concat());
    assert_eq!(
        sv.server_id(),
        vcod_server::engine::conn::spawn_server_id(id_before),
        "the serverId high nibble did not climb"
    );
    assert_eq!(
        ca.server_id(),
        i32::from(sv.server_id()),
        "A is not on the new serverId"
    );
    assert!(
        ca.configstring(0).contains(&format!("mapname\\{NEXT}")),
        "configstring 0 still names another map: {:?}",
        ca.configstring(0)
    );
    assert!(
        ca.incoming_sequence() > seq_before,
        "the netchan sequence restarted; the map change did not stay on the live one"
    );
    assert!(
        ca.command_sequence() >= cmd_seq_before,
        "the reliable command sequence went backwards"
    );
    let snap = ca.snapshots().newest().expect("A got no snapshot after");
    assert_eq!(
        snap.ps.field_i32(p, "pm_type"),
        0,
        "A never spawned on the second map: {}",
        ja.summary()
    );
    assert_ne!(
        snap.snap_flags & 4,
        snap_flags_before & 4,
        "SNAPFLAG_SERVERCOUNT did not toggle"
    );
}

/// `d 3`, `n`, `d 1`, and the serverId's low nibble up one (cod11-map-cycle.md
/// 4). `map <the map already serving>` is the same path (4.2).
#[test]
fn map_restart_re_inits_the_level_without_a_gamestate() {
    let Some(fs) = vcod_common::testing::game_fs_11() else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };

    let (mut sv, mut now) = common::Boot::on(cfg()).start(fs);

    let qa = Rc::new(RefCell::new(Queues::default()));
    let qb = Rc::new(RefCell::new(Queues::default()));
    let (mut ca, mut cb, mut ja, mut jb) = common::join_pair(
        &mut sv,
        &qa,
        &qb,
        &mut now,
        common::PairJoin::new(("allies", "m1carbine_mp"), ("allies", "m1carbine_mp")),
    );

    let p = &PROTOCOL_V1;
    let first = ca.snapshots().newest().expect("A got no snapshot");
    assert_eq!(
        first.ps.field_i32(p, "pm_type"),
        0,
        "A never spawned before the restart, so the restart proves nothing"
    );
    let seq_before = ca.incoming_sequence();
    let cmd_seq_before = ca.command_sequence();
    let id_before = sv.server_id();

    // The restart, then the same-map `map`, each asserted the same way.
    for (line, expected) in [
        (
            "map_restart".to_string(),
            vcod_server::engine::conn::restart_server_id(id_before),
        ),
        (
            format!("map {MAP}"),
            vcod_server::engine::conn::restart_server_id(
                vcod_server::engine::conn::restart_server_id(id_before),
            ),
        ),
    ] {
        // Read before each push: the bit toggles per restart, so a value
        // taken once would read unchanged after the second one.
        let snap_flags_before = ca
            .snapshots()
            .newest()
            .expect("a snapshot before the restart")
            .snap_flags;
        ja.reset_menus();
        jb.reset_menus();
        sv.push_console(&line);
        let mut gamestates = [0usize; 2];
        // What each client saw on the reliable stream, in order, of the
        // three commands the restart writes.
        let mut wire: [Vec<String>; 2] = Default::default();
        for _ in 0..600 {
            now += Duration::from_millis(50);
            ca.send_frame(&common::holding(&ca));
            cb.send_frame(&common::holding(&cb));
            let (ea, eb, _) =
                common::step_pair_joining(&mut sv, (&qa, &mut ca), (&qb, &mut cb), now);
            for (i, (events, join, cl)) in [(ea, &mut ja, &mut ca), (eb, &mut jb, &mut cb)]
                .into_iter()
                .enumerate()
            {
                for e in events {
                    match e {
                        vcod_common::net::NetEvent::GamestateReady => gamestates[i] += 1,
                        vcod_common::net::NetEvent::ConfigstringChanged(idx)
                            if matches!(idx, 1 | 3) =>
                        {
                            wire[i].push(format!("d {idx}"))
                        }
                        vcod_common::net::NetEvent::ServerCommand(tokens) => {
                            // Retail reopens the menus under the indices the
                            // last level used: `n` forgets them.
                            if tokens.first().map(String::as_str) == Some("n") {
                                wire[i].push("n".to_string());
                                join.reset_menus();
                            }
                            join.on_server_command(&tokens, cl, now)
                        }
                        vcod_common::net::NetEvent::Dropped(r) => {
                            panic!("client {i} dropped across {line}: {r}")
                        }
                        _ => {}
                    }
                }
            }
            if ja.settled(now) && jb.settled(now) {
                break;
            }
        }

        assert_eq!(gamestates, [0, 0], "{line} pushed a gamestate");
        // The retail order, from the dm map-change capture's seq 42-44.
        for (i, seen) in wire.iter().enumerate() {
            assert_eq!(seen, &["d 3", "n", "d 1"], "{line}: client {i}'s wire");
        }
        assert_eq!(
            sv.server_id(),
            expected,
            "{line}: the serverId low nibble did not climb, or the high one moved"
        );
        for (i, cl) in [&ca, &cb].into_iter().enumerate() {
            assert_eq!(
                cl.server_id(),
                i32::from(sv.server_id()),
                "client {i} never read the new serverId back off `d 1` after {line}"
            );
        }
        assert!(
            ca.configstring(0).contains(&format!("mapname\\{MAP}")),
            "{line} moved the level off {MAP}: {:?}",
            ca.configstring(0)
        );
        assert!(
            ca.incoming_sequence() > seq_before,
            "{line} restarted the netchan"
        );
        assert!(
            ca.command_sequence() >= cmd_seq_before,
            "{line}: the reliable command sequence went backwards"
        );
        for (i, (cl, join)) in [(&ca, &ja), (&cb, &jb)].into_iter().enumerate() {
            let snap = cl
                .snapshots()
                .newest()
                .expect("a snapshot after the restart");
            assert_eq!(
                snap.ps.field_i32(p, "pm_type"),
                0,
                "client {i} never spawned again after {line}: {}",
                join.summary()
            );
        }
        let snap = ca.snapshots().newest().expect("A got no snapshot after");
        assert_ne!(
            snap.snap_flags & 4,
            snap_flags_before & 4,
            "{line}: SNAPFLAG_SERVERCOUNT did not toggle"
        );
    }
}

/// Map-cycle doc 6 and 2: the stock `endMap` puts both at the intermission
/// camera. `mapchange_ab` plays the rotation after it.
#[test]
fn the_score_limit_sends_both_clients_to_intermission() {
    use vcod_common::net::NetEvent;
    use vcod_common::net::msg::{BUTTON_ADS, BUTTON_ATTACK, UserCmd};

    let Some(fs) = vcod_common::testing::game_fs_11() else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };

    let boot = common::Boot {
        cvars: &[("scr_dm_scorelimit", "1")],
        prep: Some(&|sv: &mut vcod_server::Server| {
            common::pin_spawns_at(sv, &[&[common::CARENTAN_NORTH], &[common::CARENTAN_SOUTH]]);
        }),
        ..common::Boot::on(cfg())
    };
    let mut l = Lobby::pair(boot.start(fs), CARBINE, CARBINE);

    let p = &PROTOCOL_V1;
    let [na, nb] = [0, 1].map(|i| l.peers[i].num());
    let spot = l.together(180.0);
    assert!(
        l.sv.test_clear_line(spot, 0.0, 40.0),
        "no clear 40 units along +x from the spawn"
    );
    let facing_a = UserCmd {
        angles: [0, 32768, 0],
        ..NULL_USERCMD
    };
    let ads = UserCmd {
        buttons: BUTTON_ADS,
        ..NULL_USERCMD
    };
    let fire = UserCmd {
        buttons: BUTTON_ADS | BUTTON_ATTACK,
        ..NULL_USERCMD
    };

    // Settle, then two taps: the carbine is semi-automatic, so the trigger
    // is released in between (combat doc, 1.4).
    l.hold(40, &[NULL_USERCMD, facing_a]);
    // From the kill onward, so that the scoreboard and the objective text are
    // not the join's.
    let mut wire: [Vec<String>; 2] = Default::default();
    let mut record = |l: &mut Lobby, frames: usize, cmds: [UserCmd; 2]| {
        for _ in 0..frames {
            for (i, events) in l.echo(&cmds).into_iter().enumerate() {
                for e in events {
                    match e {
                        NetEvent::ServerCommand(tokens) => wire[i].push(tokens.join(" ")),
                        NetEvent::Dropped(r) => panic!("client {i} dropped: {r}"),
                        _ => {}
                    }
                }
            }
        }
    };
    record(&mut l, 1, [fire, facing_a]);
    record(&mut l, 30, [ads, facing_a]);
    record(&mut l, 1, [fire, facing_a]);
    assert_eq!(
        l.sv.client_field(na, "score").as_deref(),
        Some("1"),
        "A did not score the kill"
    );

    // The intermission itself: both frozen at `pm_type` 5 within a frame or
    // two of the kill.
    record(&mut l, 30, [NULL_USERCMD; 2]);
    let (na, nb) = (na as u32, nb as u32);
    for i in 0..2 {
        let snap = l.snap(i);
        assert_eq!(
            snap.ps.field_i32(p, "pm_type"),
            5,
            "client {i} is not at the intermission camera"
        );
        // Neither camera is linked, so neither is in the other's list.
        assert!(
            !snap.entities.contains_key(&na) && !snap.entities.contains_key(&nb),
            "client {i} is still sent a player entity at intermission: {:?}",
            snap.entities.keys().collect::<Vec<_>>()
        );
    }
    for (i, seen) in wire.iter().enumerate() {
        // One push per dirtying and no more: the kill's `attacker.score++`
        // is the only score this level moved after the join.
        let pushed = seen.iter().filter(|c| c.starts_with("b ")).count();
        assert_eq!(
            pushed, 1,
            "client {i}'s scoreboards after the intermission began: {seen:?}"
        );
        assert!(
            seen.iter().any(|c| c.starts_with("v cg_objectiveText")),
            "client {i} got no objective text after the intermission began: {seen:?}"
        );
    }
}

/// `ClientConnect` gives a survivor's weapons back out of `pers[]` and a dead client his menu
/// weapon (map-cycle doc 4, steps 10 and 11). The re-entry is a new life, so `eFlags` 0x8 flips.
#[test]
fn a_round_restart_leaves_both_clients_armed_and_flips_the_teleport_bit() {
    use vcod_common::net::NetEvent;

    let Some(fs) = vcod_common::testing::game_fs_11() else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };

    let (mut sv, mut now) = common::Boot::new(MAP, "sd").start(fs);

    let qa = Rc::new(RefCell::new(Queues::default()));
    let qb = Rc::new(RefCell::new(Queues::default()));
    // No delay on the answers: `sd`'s connect callback waits on `menuresponse`
    // before the `t 0` leaves the server.
    let (mut ca, mut cb, mut ja, mut jb) = common::join_pair(
        &mut sv,
        &qa,
        &qb,
        &mut now,
        common::PairJoin::new(("allies", "m1carbine_mp"), ("axis", "kar98k_mp")),
    );

    let p = &PROTOCOL_V1;
    let watched = |cl: &vcod_common::net::NetClient<common::ClientEnd>| -> (i32, i32, i32) {
        let s = cl.snapshots().newest().expect("a snapshot");
        (
            s.ps.field_i32(p, "pm_type"),
            s.ps.field_i32(p, "eFlags"),
            s.ps.field_i32(p, "weapon"),
        )
    };

    // B kills itself, which eliminates the axis team and ends the round;
    // `endRound` is what runs `map_restart(true)`. A is alive when it lands.
    let mut before = None;
    let mut restarted = None;
    let mut killed = false;
    for frame in 0..400 {
        now += Duration::from_millis(50);
        // The kill goes out once both are playing and A has a settled trace
        // to compare against.
        if !killed && frame >= 40 && watched(&ca).0 == 0 && watched(&cb).0 == 0 {
            before = Some((watched(&ca), watched(&cb)));
            cb.send_reliable("kill");
            killed = true;
        }
        ca.send_frame(&common::holding(&ca));
        cb.send_frame(&common::holding(&cb));
        let (ea, eb) = common::step_pair(&mut sv, (&qa, &mut ca), (&qb, &mut cb), now);
        for (i, (events, join, cl)) in [(ea, &mut ja, &mut ca), (eb, &mut jb, &mut cb)]
            .into_iter()
            .enumerate()
        {
            for e in &events {
                match e {
                    NetEvent::ServerCommand(t) => {
                        // Retail reopens the menus under the indices the last
                        // level used.
                        if t.first().map(String::as_str) == Some("n") {
                            join.reset_menus();
                            // Only the restart the kill caused: `startGame`
                            // opens the match with one of its own.
                            if killed && restarted.is_none() {
                                restarted = Some(frame);
                            }
                        }
                        join.on_server_command(t, cl, now);
                    }
                    NetEvent::Dropped(r) => panic!("client {i} dropped: {r}"),
                    _ => {}
                }
            }
        }
        // A few frames past the restart: the respawn lands on the restart's
        // own frame and the weapon mirror runs a frame behind it.
        if restarted.is_some_and(|f| frame >= f + 5) {
            break;
        }
    }
    assert!(
        restarted.is_some(),
        "no round restarted; the kill never ended the round"
    );
    let (a_before, b_before) = before.expect("both clients played before the kill");
    let (a_after, b_after) = (watched(&ca), watched(&cb));

    assert_eq!(
        a_after.2, a_before.2,
        "the client that was alive came back holding {} where it held {} \
         (`pers[\"weapon1\"]`/`weapon2`, one of which is \"none\")",
        a_after.2, a_before.2
    );
    assert_eq!(
        b_after.2, b_before.2,
        "the client that was dead came back holding {} where it held {}",
        b_after.2, b_before.2
    );
    assert_ne!(
        a_after.1, a_before.1,
        "the restart's respawn left `eFlags` at {}, so the per-life teleport \
         bit never flipped and a retail client interpolates through it",
        a_after.1
    );
}

/// A tag `attach` names takes its configstring in `ClientEndFrame` (cod11-gsc-object-model.md 24):
/// a frame late, a client grafts the attachment by its root bone's name.
#[test]
fn an_attachments_tag_reaches_the_client_before_its_snapshot() {
    use vcod_common::net::protocol::PROTOCOL_V22;
    let (fs, p, map, model) = if let Some(fs) = vcod_common::testing::uo_fs() {
        (
            fs,
            &PROTOCOL_V22,
            "mp_uo_carentan",
            "xmodel/o_ctf_flagicon_us",
        )
    } else if let Some(fs) = vcod_common::testing::game_fs_11() {
        (fs, &PROTOCOL_V1, MAP, "xmodel/helmet_british_airborne")
    } else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };
    let probe = format!(
        "main() {{ maps\\mp\\gametypes\\_callbacksetup::SetupCallbacks(); \
         level.callbackStartGameType = ::start; \
         level.callbackPlayerConnect = ::connect; \
         level.callbackPlayerDisconnect = ::nop; \
         level.callbackPlayerDamage = ::nop; level.callbackPlayerKilled = ::nop; }}\n\
         start() {{ precacheModel(\"{model}\"); }}\n\
         connect() {{ self.sessionstate = \"playing\"; \
         self spawn((0, 0, 0), (0, 0, 0)); \
         wait 2; self attach(\"{model}\", \"TAG_HELMETSIDE\", true); }}\n\
         nop() {{}}\n"
    );
    let (mut sv, mut now) = common::Boot {
        proto: Some(p),
        script: Some(&probe),
        ..common::Boot::new(map, "probe_tagattach")
    }
    .start(fs);
    let q = Rc::new(RefCell::new(Queues::default()));
    let mut cl = common::connect(&mut sv, &q, &mut now);
    let tags = p.cs.tags();
    let mut named = 0;
    for _ in 0..80 {
        now += Duration::from_millis(50);
        cl.send_frame(&vcod_common::net::msg::NULL_USERCMD);
        common::step(&mut sv, &q, &mut cl, now);
        let Some(snap) = cl.snapshots().newest() else {
            continue;
        };
        for (n, cs) in &snap.clients {
            for i in 0..6 {
                let at = cs.field_i32(p, &format!("attachTagIndex[{i}]"));
                if at <= 0 {
                    continue;
                }
                let tag = cl.configstrings()[tags + at as usize].as_str();
                assert!(
                    !tag.is_empty(),
                    "client {n}'s attachment {i} names tag {at}, not yet in the table"
                );
                named += usize::from(tag == "tag_helmetside");
            }
        }
    }
    assert!(named > 0, "no snapshot carried the tag");
    assert!(sv.script_aborts().is_empty(), "{:?}", sv.script_aborts());
}
