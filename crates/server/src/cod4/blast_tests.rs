//! Grenade arms the A/B gates never reach, pinned on ours: a launcher
//! dud coming to rest (`EV_CHANGE_TO_DUD`), a frag bouncing off a body
//! as off flesh, a smoke grenade whose fuse runs out in the air, a
//! claymore's damage cone, a flashbang's shares, and a frag's blast on
//! mp_backlot's destructible sedans (`CanDamage` on an entity), rounds
//! and a frag meeting a C4 (cod4-collision.md 3.4.1.4), and a blast, a
//! knife and a blast's line meeting one (3.4.1.5), a knife on a sedan
//! (3.4.1.5.2), and a knife and rounds meeting a fresh corpse (3.4.1.8,
//! 3.4.1.8.1), and a respawned idle's
//! phase after a spell as a spectator (3.4.1.8.2.1). The kill pair's join
//! (`test_harness::ours_hooked`) with the shooter held still; needs
//! `COD4_DIR` (docs/research/cod4-combat.md 10.2, 10.3, 13).

use std::time::{Duration, Instant};

use glam::Vec3;
use vcod_common::net::msg::EsField;
use vcod_gsc::{EntId, Value};

use super::test_harness::{Probe, side};
use super::test_harness::{kill, ours_hooked};
use super::*;
use crate::game::cod4::level::Cod4Level;
use crate::game::cod4::missile::ev;

/// When the act starts, past both spawns and the prematch.
const ACT_MS: i32 = 47_450;

/// Runs the kill pair with the shooter (slot 1) holding still from its
/// spawn and `act` called on every tick from [`ACT_MS`] on.
fn run(act: &mut dyn FnMut(&mut Cod4Level, i32)) -> Option<()> {
    run_held(&[1], act)
}

/// [`run`] with each slot in `held` holding still from the shooter's spawn.
fn run_held(held: &[usize], act: &mut dyn FnMut(&mut Cod4Level, i32)) -> Option<()> {
    let install = vcod_cod4::testing::cod4_install()?;
    let rt = side(&kill("target"));
    let cs0 = String::from_utf8_lossy(rt.gs.configstring(0)).into_owned();
    let mut hook = |sv: &mut Cod4Server, probes: &mut [Probe], svs: i32| {
        let level = sv.game.level.as_mut().unwrap();
        for &slot in held {
            if svs >= 46_900
                && let Some(ps) = level.pm_state(slot)
            {
                let c = UserCmd {
                    server_time: svs + 10,
                    weapon: ps.weapon as u8,
                    offhand: ps.off_hand_index as u8,
                    angles: vcod_cod4::net::conn::cmd_angles(ps.view_angles, ps.delta_angles),
                    ..Default::default()
                };
                probes[slot].replay.clear();
                probes[slot].replay.push_back((svs, vec![c]));
            }
        }
        if svs >= ACT_MS {
            act(level, svs);
        }
    };
    let (_, aborts, _) = ours_hooked(&install, &cs0, None, &[], &mut hook);
    assert!(aborts.is_empty(), "{aborts:?}");
    Some(())
}

/// One missile's state on a tick: `(time, eventSequence, events, parms,
/// trType, ground, origin)`.
type Seen = (i32, u32, [u32; 4], [u32; 4], u32, u32, [i32; 3]);

fn seen(level: &Cod4Level, id: EntId, svs: i32) -> Option<Seen> {
    let m = level.rt.host.cod4().missiles.iter().find(|m| m.id == id)?;
    Some((
        svs,
        m.events.seq as u32,
        m.events.events.map(|e| e as u32),
        m.events.parms.map(|p| p as u32),
        m.pos.tr_type,
        m.ground,
        m.origin.to_array().map(|v| (v * 8.0).round() as i32),
    ))
}

/// Fires `weapon` from the shooter at `ACT_MS`, `from` the target's
/// origin moving at `vel`, and logs the missile every tick until it is
/// gone, with the target's health.
fn flight(weapon: &str, from: Vec3, vel: Vec3, fuse_ms: i32) -> Option<(Vec<Seen>, Vec<i32>)> {
    let mut id = None;
    let mut log = Vec::new();
    let mut health = Vec::new();
    run(&mut |level, svs| {
        if svs == ACT_MS {
            let ps = level.pm_state(0).unwrap();
            id = level.fire_grenade_for_test(1, weapon, ps.origin + from, vel, fuse_ms);
            assert!(id.is_some(), "{weapon}");
        }
        if let Some(s) = id.and_then(|id| seen(level, id, svs)) {
            log.push(s);
            health.push(level.rt.client_vitals(0).health);
        }
    })?;
    Some((log, health))
}

/// The distinct event rings a log went through.
fn rings(log: &[Seen]) -> Vec<(u32, [u32; 4], [u32; 4])> {
    let mut out: Vec<(u32, [u32; 4], [u32; 4])> = Vec::new();
    for s in log {
        let r = (s.1, s.2, s.3);
        if out.last() != Some(&r) {
            out.push(r);
        }
    }
    out
}

/// The M16's launcher grenade dropped onto the floor inside its arming
/// distance bounces as a dud, comes to rest and goes as `EV_CHANGE_TO_DUD`
/// (51) with the floor's normal, then is freed 300 ms on.
#[test]
fn a_dud_at_rest_changes_to_a_dud() {
    let Some((log, _)) = flight(
        "gl_m16_mp",
        Vec3::new(80.0, 0.0, 60.0),
        Vec3::new(0.0, 0.0, -300.0),
        0,
    ) else {
        return;
    };
    let rings = rings(&log);
    let last = rings.last().unwrap();
    assert_eq!(
        last.1[(last.0 as usize + 3) % 4],
        ev::CHANGE_TO_DUD,
        "{rings:?}"
    );
    assert_eq!(format!("{rings:?}"), DUD_RINGS, "{log:?}");
}

const DUD_RINGS: &str = "[(0, [0, 0, 0, 0], [0, 0, 0, 0]), (1, [51, 0, 0, 0], [5, 0, 0, 0])]";

/// A frag a script `delete()`s goes with the call's unlink: its row leaves
/// the missile list at once, and its fuse runs out with no burst and no
/// splash (cod4-combat.md 14).
#[test]
fn a_deleted_frag_neither_flies_nor_bursts() {
    let mut id = None;
    let mut rows_after = Vec::new();
    let mut bursts = 0;
    let mut health = 0;
    let done = run(&mut |level, svs| {
        if svs == ACT_MS {
            let ps = level.pm_state(0).unwrap();
            id = level.fire_grenade_for_test(
                1,
                "frag_grenade_mp",
                ps.origin + Vec3::new(0.0, 0.0, 30.0),
                Vec3::ZERO,
                1000,
            );
            assert!(id.is_some());
        }
        let Some(id) = id else { return };
        if svs == ACT_MS + 50 {
            // `delete()` less its `death` notify, which needs a thread's Cx.
            crate::game::builtins::entity::unlink_and_free(&mut level.rt.host, id);
        }
        if svs > ACT_MS + 50 {
            let c4 = level.rt.host.cod4();
            rows_after.extend(c4.missiles.iter().filter(|m| m.id == id).map(|_| svs));
            bursts = bursts.max(c4.bursts.len());
        }
        if svs <= ACT_MS + 2000 {
            health = level.rt.client_vitals(0).health;
        }
    });
    if done.is_none() {
        return;
    }
    assert!(rows_after.is_empty(), "the row stayed at {rows_after:?}");
    assert_eq!(bursts, 0);
    assert_eq!(health, 100);
}

/// A frag thrown into the target's chest bounces off him as off flesh:
/// `EV_GRENADE_BOUNCE` with surface type 7.
#[test]
fn a_frag_bounces_off_a_body_as_off_flesh() {
    let Some((log, health)) = flight(
        "frag_grenade_mp",
        Vec3::new(-60.0, 0.0, 40.0),
        Vec3::new(600.0, 0.0, 0.0),
        3_000,
    ) else {
        return;
    };
    let rings = rings(&log);
    assert!(
        rings
            .iter()
            .any(|r| (0..4).any(|k| r.1[k] == ev::GRENADE_BOUNCE && r.2[k] == 7)),
        "{rings:?}"
    );
    let first: Vec<_> = log.iter().take(12).collect();
    assert_eq!(
        format!("{first:?} {:?}", &health[..12.min(health.len())]),
        FLESH_LOG,
        "{log:?}"
    );
}

const FLESH_LOG: &str = "[(47450, 0, [0, 0, 0, 0], [0, 0, 0, 0], 5, 0, [1176, 18328, 2209]), (47500, 0, [0, 0, 0, 0], [0, 0, 0, 0], 5, 1023, [1416, 18328, 2201]), (47550, 1, [44, 0, 0, 0], [7, 0, 0, 0], 5, 1023, [1574, 18328, 2185]), (47600, 1, [44, 0, 0, 0], [7, 0, 0, 0], 5, 1023, [1545, 18366, 2170]), (47650, 1, [44, 0, 0, 0], [7, 0, 0, 0], 5, 1023, [1516, 18404, 2139]), (47700, 1, [44, 0, 0, 0], [7, 0, 0, 0], 5, 1023, [1487, 18442, 2092]), (47750, 1, [44, 0, 0, 0], [7, 0, 0, 0], 5, 1023, [1458, 18480, 2029]), (47800, 1, [44, 0, 0, 0], [7, 0, 0, 0], 5, 1023, [1428, 18518, 1950]), (47850, 2, [44, 44, 0, 0], [7, 5, 0, 0], 5, 1022, [1410, 18542, 1901]), (47900, 2, [44, 44, 0, 0], [7, 5, 0, 0], 5, 1023, [1401, 18553, 1919]), (47950, 2, [44, 44, 0, 0], [7, 5, 0, 0], 5, 1023, [1393, 18564, 1921]), (48000, 2, [44, 44, 0, 0], [7, 5, 0, 0], 5, 1023, [1384, 18575, 1906])] [100, 100, 85, 85, 85, 85, 85, 85, 85, 85, 85, 85]";

/// A smoke grenade whose fuse runs out in the air waits a frame at a time
/// (`nextthink` 50) and bursts only once it lies on something: its cloud
/// carries `eFlags` 0x90020 and lives 61 s.
#[test]
fn a_smoke_grenade_bursts_only_on_the_ground() {
    let mut id = None;
    let mut grounds = Vec::new();
    let mut clouds = Vec::new();
    let ran = run(&mut |level, svs| {
        if svs == ACT_MS {
            let ps = level.pm_state(0).unwrap();
            id = level.fire_grenade_for_test(
                1,
                "smoke_grenade_mp",
                ps.origin + Vec3::new(-80.0, 0.0, 20.0),
                Vec3::new(-100.0, 0.0, 150.0),
                1,
            );
            assert!(id.is_some());
        }
        if let Some(s) = id.and_then(|id| seen(level, id, svs)) {
            grounds.push((svs, s.5, s.6));
        }
        for b in &level.rt.host.cod4().bursts {
            if !clouds
                .iter()
                .any(|c: &(i32, u32, u32, Option<i32>)| c.0 == b.time)
            {
                clouds.push((b.time, b.event, b.e_flags, b.smoke_until));
            }
        }
    });
    if ran.is_none() {
        return;
    }
    assert_eq!(clouds.len(), 1, "{clouds:?}");
    let cloud = clouds[0];
    assert_eq!(cloud.2, 0x9_0020, "{clouds:?}");
    assert_eq!(cloud.3, Some(cloud.0 + 61_000), "{clouds:?}");
    // In the air (ground 1023) on every tick past the throw's (`G_Spawn`'s
    // 0 until the first step) and before the burst.
    assert!(
        grounds
            .iter()
            .filter(|g| g.0 > ACT_MS && g.0 < cloud.0)
            .all(|g| g.1 == 1023),
        "{grounds:?}"
    );
    assert_eq!(format!("{cloud:?} {grounds:?}"), SMOKE_CLOUD);
}

const SMOKE_CLOUD: &str = "(47950, 49, 589856, Some(108950)) [(47450, 0, [1016, 18328, 2049]), (47500, 1023, [976, 18328, 2101]), (47550, 1023, [936, 18328, 2137]), (47600, 1023, [896, 18328, 2157]), (47650, 1023, [856, 18328, 2161]), (47700, 1023, [816, 18328, 2149]), (47750, 1023, [776, 18328, 2121]), (47800, 1023, [736, 18328, 2077]), (47850, 1023, [696, 18328, 2017]), (47900, 1023, [656, 18328, 1941])]";

/// A burst at x -0.5 goes out at x +0: `G_TempEntity` makes its point
/// whole through an integer (0x80cbdea..0x80cbe05), where `f32::trunc`
/// keeps -0 and the entity carries a word its baseline does not.
///
/// No frame of the run leaves the blast noises (a script `radiusDamage`'s)
/// or the weapon ops (the spawns' `TakeAll`s) the shared builtins queue for
/// CoD1's engine.
#[test]
fn a_burst_point_under_zero_goes_out_at_plus_zero() {
    let mut origin = None;
    let mut left = (0, 0);
    let ran = run(&mut |level, svs| {
        let h = &mut level.rt.host;
        left = (
            left.0.max(h.blast_noises.len()),
            left.1.max(h.client_weapon_ops.len()),
        );
        if svs == ACT_MS {
            h.blast_noises.push(([0.0; 3], Some(1)));
            let ps = level.pm_state(0).unwrap();
            let at = Vec3::new(-0.5, ps.origin.y, ps.origin.z - 0.75);
            assert!(level.burst_for_test(1, "smoke_grenade_mp", at));
            let b = level.rt.host.cod4().bursts.last().unwrap();
            origin = Some((b.origin, at.trunc()));
        }
    });
    if ran.is_none() {
        return;
    }
    assert_eq!(left, (0, 0));
    let (got, want) = origin.unwrap();
    assert_eq!(got.x.to_bits(), 0, "{got}");
    assert_eq!((got.y, got.z), (want.y, want.z));
}

/// The splash a claymore planted at `off` from the target's origin hands
/// each player when it bursts a frame later, `(victim, damage)`, and the
/// target's health after. Planted with no move, it faces straight down
/// (`vectoangles` of a zero vector reads pitch 90). [`run`] asserts no
/// script aborted.
fn claymore(off: Vec3) -> Option<(Vec<(usize, i32)>, i32)> {
    let mut got = Vec::new();
    let mut id = None;
    let mut health = 0;
    run(&mut |level, svs| {
        if svs == ACT_MS {
            let ps = level.pm_state(0).unwrap();
            id = level.rest_grenade_for_test(1, "claymore_mp", ps.origin + off, 0);
            assert!(id.is_some());
        }
        if svs == ACT_MS + 50 {
            let queued = level.combat_splashes().len();
            assert!(level.explode_for_test(id.unwrap()));
            got = level.combat_splashes()[queued..].to_vec();
            health = level.rt.client_vitals(0).health;
        }
    })?;
    Some((got, health))
}

/// A claymore's blast reaches only inside its `damageConeAngle` (60):
/// the target under it takes the falloff times how many of the five
/// points fall inside the cone, one beside it none. One run plants a
/// claymore at every offset, as [`claymore`] does, and sets each off in
/// turn on the next frame, both players healed before each burst so
/// none dies of the one before.
#[test]
fn a_claymore_blasts_only_inside_its_cone() {
    let offsets = [
        Vec3::new(0.0, 0.0, 120.0),
        Vec3::new(0.0, 60.0, 120.0),
        Vec3::new(0.0, 150.0, 100.0),
        Vec3::new(0.0, 30.0, 120.0),
        Vec3::new(0.0, -40.0, 120.0),
        Vec3::new(40.0, 0.0, 120.0),
        Vec3::new(-40.0, 0.0, 120.0),
        Vec3::new(0.0, 0.0, 70.0),
        Vec3::new(20.0, 20.0, 60.0),
        Vec3::new(-225.0, 0.0, 10.0),
    ];
    let mut ids = Vec::new();
    let mut got = Vec::new();
    let ran = run(&mut |level, svs| {
        if svs == ACT_MS {
            let ps = level.pm_state(0).unwrap();
            ids = offsets
                .iter()
                .map(|&off| level.rest_grenade_for_test(1, "claymore_mp", ps.origin + off, 0))
                .collect::<Option<Vec<_>>>()
                .expect("a claymore");
        }
        if svs == ACT_MS + 50 {
            for &id in &ids {
                level.heal_for_test(0);
                level.heal_for_test(1);
                let queued = level.combat_splashes().len();
                assert!(level.explode_for_test(id));
                got.push(level.combat_splashes()[queued..].to_vec());
            }
        }
    });
    if ran.is_none() {
        return;
    }
    assert_eq!(format!("{got:?}"), CLAYMORE);
}

/// Each burst's splashes in the world sector tree's walk, which files the
/// thrower (slot 1) ahead of the target here.
const CLAYMORE: &str = "[[(1, 42), (0, 129)], [], [], [(0, 127)], [(1, 53), (0, 125)], [(0, 125)], [(1, 46), (0, 125)], [(0, 159)], [(0, 161)], []]";

/// The `flashbang` notifies a flashbang bursting at each offset from the
/// target's origin raises, `(player entity, distance share, view share,
/// thrower)`: inside `explosionRadiusMin` (200) the share is 1, past it
/// it falls toward the outer 800, and the view share is how much the eye
/// faces the burst.
#[test]
fn a_flashbang_shares_out_by_distance_and_view() {
    let offsets = [
        Vec3::new(-100.0, 0.0, 50.0),
        Vec3::new(-350.0, 0.0, 50.0),
        Vec3::new(-600.0, 20.0, 60.0),
        Vec3::new(0.0, -120.0, 40.0),
        Vec3::new(60.0, 0.0, 20.0),
    ];
    let mut got = Vec::new();
    let ran = run(&mut |level, svs| {
        let k = (svs - ACT_MS) / 1_000;
        if (svs - ACT_MS) % 1_000 != 0 || k as usize >= offsets.len() {
            return;
        }
        let ps = level.pm_state(0).unwrap();
        let queued = level.rt.host.engine_notifies.len();
        assert!(level.burst_for_test(1, "flash_grenade_mp", ps.origin + offsets[k as usize]));
        for (id, name, args) in &level.rt.host.engine_notifies[queued..] {
            if *name != "flashbang" {
                continue;
            }
            let f = |v: &Value| match v {
                Value::Float(f) => format!("{f}"),
                Value::Entity(e) => format!("e{}", e.0),
                other => format!("{other:?}"),
            };
            got.push((k, id.0, f(&args[0]), f(&args[1]), f(&args[2])));
        }
    });
    if ran.is_none() {
        return;
    }
    assert_eq!(format!("{got:?}"), FLASH);
}

const FLASH: &str = "[(0, 0, \"1\", \"0.5\", \"e1\"), (0, 1, \"1\", \"0.45604098\", \"e1\"), (1, 0, \"0.7441071\", \"0.5\", \"e1\"), (2, 0, \"0.3278138\", \"0.5166574\", \"e1\"), (3, 0, \"1\", \"0.4999054\", \"e1\"), (3, 1, \"1\", \"0.8971817\", \"e1\")]";

/// mp_backlot's sedans: (entity, origin).
fn sedans(level: &mut Cod4Level) -> Vec<(EntId, Vec3)> {
    level.rt.with_host(|h, cx| {
        let ids: Vec<EntId> = h.ents.iter_inuse().map(|(id, _)| id).collect();
        let (m, o) = (cx.intern_folded("model"), cx.intern_folded("origin"));
        ids.into_iter()
            .filter_map(|id| {
                let Value::String(s) = vcod_gsc::Host::get_field(h, cx, id, m) else {
                    return None;
                };
                let name = cx.resolve(s);
                if !(name.contains("sedan1") && name.ends_with("_destructible_mp")) {
                    return None;
                }
                match vcod_gsc::Host::get_field(h, cx, id, o) {
                    Value::Vector(o) => Some((id, Vec3::from(o))),
                    _ => None,
                }
            })
            .collect()
    })
}

/// Frags bursting around one of mp_backlot's sedans, one a second: the
/// `damage` each raises on a script entity, `(burst, entity, damage)`.
/// `CanDamage` on the car's bounds scales each by the share of its five
/// traces through.
#[test]
fn frags_blast_a_sedan_by_its_bounds() {
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    let mut sv = Cod4Server::new(
        Cod4Config {
            map: "mp_backlot".into(),
            gametype: "war".into(),
            hostname: "vcod".into(),
            max_clients: 4,
        },
        7,
    );
    sv.set_cvar("sv_pure", "0");
    sv.load(Some(&install)).unwrap();
    let mut probe = Probe::new(
        "bomber",
        0,
        28971,
        5_600,
        &[
            (1_000, "mr {sid} 8 allies"),
            (2_500, "mr {sid} 15 assault_mp,0"),
        ],
    );
    let (_, car) = sedans(sv.game.level.as_mut().unwrap())[0];
    let offsets = [
        Vec3::new(-120.0, 0.0, 30.0),
        Vec3::new(0.0, 130.0, 20.0),
        Vec3::new(70.0, -70.0, 90.0),
        Vec3::new(0.0, 0.0, 160.0),
        Vec3::new(30.0, 220.0, 10.0),
    ];
    let mut hits = Vec::new();
    let mut now = Instant::now();
    const FROM: i32 = 15_000;
    while sv.core.sv_time_ms < FROM + 1_000 * offsets.len() as i32 + 500 {
        let svs = sv.core.sv_time_ms;
        if !probe.joined && svs >= probe.connect_at {
            probe.join(&mut sv, now);
        }
        if probe.joined {
            let pkt = probe.packet(svs);
            sv.handle_packet(probe.addr, &pkt, now);
        }
        if svs >= FROM && (svs - FROM) % 1_000 == 0 {
            let k = ((svs - FROM) / 1_000) as usize;
            if let Some(&off) = offsets.get(k) {
                let level = sv.game.level.as_mut().unwrap();
                let queued = level.rt.host.engine_notifies.len();
                assert!(level.burst_for_test(0, "frag_grenade_mp", car + off));
                for (id, name, args) in &level.rt.host.engine_notifies[queued..] {
                    if *name == "damage"
                        && let Some(Value::Int(n)) = args.first()
                    {
                        hits.push((k, id.0, *n));
                    }
                }
            }
        }
        now += Duration::from_millis(FRAME_MS as u64);
        sv.tick_frames(now, 1);
        let svs = sv.core.sv_time_ms;
        for (to, pkt) in sv.take_outgoing() {
            if to == probe.addr {
                probe.receive(svs, &pkt);
            }
        }
    }
    assert!(!hits.is_empty());
    assert_eq!(format!("{hits:?}"), SEDAN_HITS);
}

const SEDAN_HITS: &str = "[(0, 125, 191), (1, 125, 184), (2, 125, 182)]";

/// A claymore kill at full health runs `Callback_PlayerKilled` clean: the
/// planted claymore's `owner` (`_weapons.gsc` `watchClaymores`) lets
/// `Callback_PlayerDamage` fill `explosiveInfo["bulletPenetrationKill"]`,
/// which `_missions.gsc` `ch_kills` reads (cod4-combat.md 13).
#[test]
fn a_claymore_kill_runs_the_kill_scripts_clean() {
    let Some((splash, health)) = claymore(Vec3::new(0.0, 0.0, 70.0)) else {
        return;
    };
    assert!(
        splash.iter().any(|&(v, d)| v == 0 && d >= 100),
        "{splash:?}"
    );
    assert!(health <= 0, "{health}");
}

/// `damageConeTrace` runs a blast's lines, which a car stops;
/// `sightConeTrace`'s mask meets no script model (cod4-gsc.md 3.1).
#[test]
fn a_car_hides_a_player_from_a_claymores_cone_trace() {
    // Open ground west of the town, the claymore too high to see under a car.
    let feet = Vec3::new(-1400.0, 1200.0, 264.125);
    let at = feet + Vec3::new(180.0, 0.0, 20.0);
    let mut mine = None;
    let mut shares = Vec::new();
    let ran = run_held(&[0, 1], &mut |level, svs| {
        if svs == ACT_MS {
            stand_at(level, 0, feet);
            mine = level.rest_grenade_for_test(1, "claymore_mp", at, 0);
            level.rt.install_for_test(
                "cone(mine)\n{\n\tlevel.damage_cone = self damageConeTrace(mine.origin, mine);\n\tlevel.sight_cone = self sightConeTrace(mine.origin, mine);\n}\n",
            );
        }
        if svs != ACT_MS + 200 {
            return;
        }
        let mine = mine.expect("a claymore");
        let player = level.rt.client_entity(0).unwrap();
        let cone = |level: &mut Cod4Level| {
            let rt = &mut level.rt;
            let entry = rt.entry_for_test().to_string();
            let args = |_: &mut vcod_gsc::Cx| vec![Value::Entity(mine)];
            rt.start_script_thread_for_test(&entry, "cone", Some(player), args);
            ["damage_cone", "sight_cone"].map(|n| rt.level_field(n))
        };
        shares.push(cone(level));
        level.script_model_for_test(
            feet + Vec3::new(90.0, 0.0, 0.0),
            Vec3::new(0.0, 90.0, 0.0),
            "vehicle_80s_sedan1_red_destructible_mp",
        );
        shares.push(cone(level));
    });
    if ran.is_none() {
        return;
    }
    let (all, none) = (Value::Float(1.0), Value::Float(0.0));
    assert_eq!(shares[0], [all, all], "nothing between");
    assert_eq!(shares[1], [none, all], "a sedan between");
}

/// The `damage` notifies queued on `id` since `queued`: (damage, means of
/// death, part).
fn c4_damage(level: &mut Cod4Level, id: EntId, queued: usize) -> Vec<(i32, String, String)> {
    level.rt.with_host(|host, cx| {
        host.engine_notifies[queued..]
            .iter()
            .filter(|(e, name, _)| *e == id && *name == "damage")
            .map(|(_, _, a)| {
                let s = |v: &Value| match v {
                    Value::String(s) => cx.resolve(*s).to_string(),
                    _ => String::new(),
                };
                let n = match a[0] {
                    Value::Int(n) => n,
                    _ => 0,
                };
                (n, s(&a[4]), s(&a[7]))
            })
            .collect()
    })
}

/// Entity `id`'s script `health`.
fn health_of(level: &mut Cod4Level, id: EntId) -> Value {
    level.rt.with_host(|host, cx| {
        let f = cx.intern_folded("health");
        vcod_gsc::Host::get_field(host, cx, id, f)
    })
}

/// Rounds meet a C4 by its model's collision as the retail take's did
/// (`c4-shot-mp_crash-1.7.txt`: 40, `MOD_RIFLE_BULLET`, `tag_origin`),
/// the shooter's own as well as the target's, and `_weapons.gsc`'s
/// `c4Damage` sets each off (cod4-collision.md 3.4.1.4).
#[test]
fn rounds_meet_a_c4_and_set_it_off() {
    let mut c4s = Vec::new();
    let mut hits = Vec::new();
    let mut gone = Vec::new();
    let ran = run(&mut |level, svs| {
        let floor = level.pm_state(0).map(|ps| ps.origin);
        if svs == ACT_MS {
            let at = floor.unwrap();
            for (owner, off) in [(1, -60.0), (0, -120.0)] {
                let id =
                    level.rest_grenade_for_test(owner, "c4_mp", at + Vec3::new(0.0, off, 0.0), 0);
                c4s.push((id.unwrap(), at + Vec3::new(0.0, off, 0.0)));
            }
        }
        for (k, &(id, at)) in c4s.iter().enumerate() {
            if svs == ACT_MS + 200 + 100 * k as i32 {
                let queued = level.rt.host.engine_notifies.len();
                let top = at + Vec3::new(0.0, 0.0, 50.0);
                level.fire_round_for_test(1, "m16_mp", top, at - Vec3::new(0.0, 0.0, 30.0));
                hits.push(c4_damage(level, id, queued));
            }
        }
        if svs == ACT_MS + 1_000 {
            gone = c4s
                .iter()
                .map(|(id, _)| !level.rt.host.cod4().missiles.iter().any(|m| m.id == *id))
                .collect();
        }
    });
    if ran.is_none() {
        return;
    }
    let one = vec![(40, "MOD_RIFLE_BULLET".to_string(), "tag_origin".to_string())];
    assert_eq!(hits, vec![one.clone(), one]);
    assert_eq!(gone, vec![true, true]);
}

/// A flying grenade passes through its own thrower's C4 to the floor (the
/// record's owned-by test) and meets another player's, bouncing off it,
/// the C4 taking the frag's `damage` (the take's 15, `MOD_IMPACT`;
/// cod4-collision.md 3.4.1.4).
#[test]
fn a_frag_meets_another_players_c4_but_not_its_throwers() {
    let mut c4s = Vec::new();
    let mut frags = Vec::new();
    // Where each frag first turned back up, over the C4's origin.
    let mut bounce = [None; 2];
    let mut health = vec![Value::Undefined, Value::Undefined];
    let ran = run(&mut |level, svs| {
        if svs == ACT_MS {
            let at = level.pm_state(0).unwrap().origin;
            // The shooter's own C4, then the target's.
            for (owner, off) in [(1, -120.0), (0, -60.0)] {
                let p = at + Vec3::new(0.0, off, 0.0);
                c4s.push((
                    level.rest_grenade_for_test(owner, "c4_mp", p, 0).unwrap(),
                    p,
                ));
            }
        }
        for (k, &(id, at)) in c4s.iter().enumerate() {
            if svs == ACT_MS + 200 + 600 * k as i32 {
                let start = at + Vec3::new(0.0, 0.0, 40.0);
                let vel = Vec3::new(0.0, 0.0, -500.0);
                let frag = level.fire_grenade_for_test(1, "frag_grenade_mp", start, vel, 3_000);
                frags.push(frag.unwrap());
            }
            if let Some(&frag) = frags.get(k) {
                if let Some(m) = level.rt.host.cod4().missiles.iter().find(|m| m.id == frag)
                    && m.pos.delta.z > 0.0
                    && bounce[k].is_none()
                {
                    bounce[k] = Some(m.origin.z - at.z);
                }
                // The last read before a struck C4 goes off, and before the
                // next frag's: the target's C4 going off reaches the
                // shooter's 60 units away (3.4.1.5).
                if svs < ACT_MS + 800 + 600 * k as i32
                    && let v @ Value::Int(_) = health_of(level, id)
                {
                    health[k] = v;
                }
            }
        }
    });
    if ran.is_none() {
        return;
    }
    // `c4Damage` gives each 100000.
    assert_eq!(health, vec![Value::Int(100_000), Value::Int(100_000 - 15)]);
    // Through the thrower's C4 to the floor; off the other's top, 3 over it.
    let [Some(own), Some(other)] = bounce else {
        panic!("{bounce:?}");
    };
    assert!(own < 2.0 && other > 2.5, "{bounce:?}");
}

/// The `damage` notifies queued on `id` since `queued`: (damage, means of
/// death, point, iDFlags).
fn damage_notifies(
    level: &mut Cod4Level,
    id: EntId,
    queued: usize,
) -> Vec<(i32, String, Vec3, i32)> {
    level.rt.with_host(|host, cx| {
        host.engine_notifies[queued..]
            .iter()
            .filter(|(e, name, _)| *e == id && *name == "damage")
            .map(|(_, _, a)| {
                let int = |v: &Value| match v {
                    Value::Int(n) => *n,
                    _ => i32::MIN,
                };
                let means = match &a[4] {
                    Value::String(s) => cx.resolve(*s).to_string(),
                    _ => String::new(),
                };
                let point = match a[3] {
                    Value::Vector(v) => Vec3::from(v),
                    _ => Vec3::NAN,
                };
                (int(&a[0]), means, point, int(&a[8]))
            })
            .collect()
    })
}

/// Whether grenade `id` is still about.
fn live(level: &Cod4Level, id: EntId) -> bool {
    level.rt.host.cod4().missiles.iter().any(|m| m.id == id)
}

/// A burst's damage on an entity `dist` from it, whole (`G_RadiusDamage`
/// 0x80b3250..0x80b3286).
fn splash(inner: i32, outer: i32, dist: f32) -> i32 {
    ((inner - outer) as f32 * (1.0 - dist / 256.0) + outer as f32) as i32
}

/// A frag bursting 150 off another player's C4 sets it off as the retail
/// take's did (`c4-blast-mp_crash-1.7.txt`, run frag: 120 at 204 units,
/// `MOD_GRENADE_SPLASH`, flags 5): the blast reaches the C4 by its link
/// box, at the frag's point made whole, and `c4Damage` detonates it
/// (cod4-collision.md 3.4.1.5).
#[test]
fn a_frag_beside_a_c4_sets_it_off() {
    let mut c4 = None;
    let mut hits = Vec::new();
    let mut gone = None;
    let ran = run(&mut |level, svs| {
        let floor = level.pm_state(0).map(|ps| ps.origin);
        if svs == ACT_MS {
            let at = floor.unwrap() + Vec3::new(0.0, -60.0, 1.5);
            c4 = Some((level.rest_grenade_for_test(0, "c4_mp", at, 0).unwrap(), at));
        }
        let Some((id, at)) = c4 else { return };
        if svs == ACT_MS + 200 {
            let queued = level.rt.host.engine_notifies.len();
            let frag = at + Vec3::new(0.7, -150.6, 1.1);
            assert!(level.burst_for_test(1, "frag_grenade_mp", frag));
            let point = Vec3::from(frag.to_array().map(|v| v as i32 as f32));
            hits = damage_notifies(level, id, queued);
            let want = (
                splash(300, 75, at.distance(point)),
                "MOD_GRENADE_SPLASH".to_string(),
                point,
                5,
            );
            assert_eq!(hits, vec![want]);
        }
        if svs == ACT_MS + 600 {
            gone = Some(!live(level, id));
        }
    });
    if ran.is_none() {
        return;
    }
    assert_eq!(hits.len(), 1);
    assert_eq!(gone, Some(true));
}

/// A C4 between a C4's blast and a script model shields the model as the
/// retail take's did (`c4-blast-mp_crash-1.7.txt`, run shield): the blast
/// 40 off the shooter's C4 damages that C4 and a model-less script model
/// 20 to its side, not the one 20 past it on the line, which takes the
/// shielding C4's own blast once `c4Damage` sets it off (cod4-collision.md
/// 3.4.1.5).
#[test]
fn a_c4_between_a_blast_and_its_target_shields_it() {
    let mut set = None;
    let mut at_blast = Vec::new();
    let mut later = Vec::new();
    let ran = run(&mut |level, svs| {
        if svs == ACT_MS {
            let b_at = level.pm_state(0).unwrap().origin + Vec3::new(0.0, -60.0, 1.5);
            let a_at = b_at + Vec3::new(0.0, -40.0, 0.0);
            let b = level.rest_grenade_for_test(0, "c4_mp", b_at, 0).unwrap();
            let a = level.rest_grenade_for_test(1, "c4_mp", a_at, 0).unwrap();
            let targets = [Vec3::new(0.0, 20.0, 0.0), Vec3::new(20.0, 0.0, 0.0)].map(|off| {
                level.rt.with_host(|h, cx| {
                    let name = Value::String(cx.intern_exact("script_model"));
                    let at = Value::Vector((b_at + off).to_array());
                    let Ok(Value::Entity(id)) =
                        crate::game::builtins::entity::spawn(h, cx, None, &[name, at])
                    else {
                        panic!("no script model");
                    };
                    h.script_takedamage.insert(id);
                    let health = cx.intern_folded("health");
                    vcod_gsc::Host::set_field(h, cx, id, health, Value::Int(100_000)).unwrap();
                    (id, b_at + off)
                })
            });
            set = Some((a, a_at, b, b_at, targets));
        }
        let Some((a, a_at, b, b_at, [on_line, aside])) = set else {
            return;
        };
        let left = |level: &mut Cod4Level, id| match health_of(level, id) {
            Value::Int(n) => 100_000 - n,
            v => panic!("{v:?}"),
        };
        if svs == ACT_MS + 200 {
            assert!(level.explode_for_test(a));
            let point = Vec3::from(a_at.to_array().map(|v| v as i32 as f32));
            at_blast = vec![left(level, on_line.0), left(level, aside.0), left(level, b)];
            let want = [on_line.1, aside.1, b_at].map(|t| splash(200, 50, t.distance(point)));
            assert_eq!(at_blast, vec![0, want[1], want[2]]);
        }
        if svs == ACT_MS + 600 {
            later = vec![left(level, on_line.0), i32::from(live(level, b))];
        }
    });
    if ran.is_none() {
        return;
    }
    assert_eq!(at_blast.len(), 3);
    // The shielding C4 went off and its blast reached the model behind it.
    assert_eq!(later.len(), 2);
    assert!(later[0] > 0 && later[1] == 0, "{later:?}");
}

/// The shield run of the retail take (`c4-blast-mp_crash-1.7.txt`) at its
/// own points, the shielding C4 and the targets spawned in its order: all
/// three share one node of 1.7's world sector tree, so the blast's walk
/// meets the C4 (315) before `aside` (323). The take prints them the other
/// way round, its `waittill` threads resuming newest first
/// (cod4-collision.md 3.4.1.5.1).
#[test]
fn the_c4_shield_blast_meets_its_victims_in_retails_order() {
    let mut set = None;
    let mut met = Vec::new();
    let ran = run(&mut |level, svs| {
        let at = |x: f32, y: f32| Vec3::new(x, y, 280.329);
        if svs == ACT_MS {
            let shield = level.rest_grenade_for_test(0, "c4_mp", at(-208.0, 2324.72), 0);
            let blast = level.rest_grenade_for_test(1, "c4_mp", at(-248.0, 2324.72), 0);
            let targets = [at(-188.0, 2324.72), at(-208.0, 2344.72)].map(|p| {
                level.rt.with_host(|h, cx| {
                    let name = Value::String(cx.intern_exact("script_model"));
                    let Ok(Value::Entity(id)) = crate::game::builtins::entity::spawn(
                        h,
                        cx,
                        None,
                        &[name, Value::Vector(p.to_array())],
                    ) else {
                        panic!("no script model");
                    };
                    h.script_takedamage.insert(id);
                    let health = cx.intern_folded("health");
                    vcod_gsc::Host::set_field(h, cx, id, health, Value::Int(100_000)).unwrap();
                    id
                })
            });
            set = Some((shield.unwrap(), blast.unwrap(), targets));
        }
        let Some((shield, blast, [on_line, aside])) = set else {
            return;
        };
        if svs == ACT_MS + 200 {
            let queued = level.rt.host.engine_notifies.len();
            assert!(level.explode_for_test(blast));
            let name = |id| match id {
                id if id == shield => "c4",
                id if id == on_line => "onLine",
                id if id == aside => "aside",
                _ => "",
            };
            met = level.rt.host.engine_notifies[queued..]
                .iter()
                .filter(|(e, n, _)| *n == "damage" && !name(*e).is_empty())
                .map(|(e, _, a)| (name(*e), a[0]))
                .collect();
        }
    });
    if ran.is_none() {
        return;
    }
    assert_eq!(
        met,
        vec![("c4", Value::Int(176)), ("aside", Value::Int(173))]
    );
}

/// A knife swing meets another player's C4 by its model's collision and
/// sets it off as the retail take's did (`c4-blast-mp_crash-1.7.txt`, run
/// knife: 139, `MOD_MELEE`, flags 0), the miss event naming the C4; the
/// swinger's own C4 in the same place is passed (cod4-collision.md
/// 3.4.1.5).
#[test]
fn a_knife_sets_off_another_players_c4_but_passes_its_own() {
    let mut c4s = Vec::new();
    let mut hits = Vec::new();
    let mut others = Vec::new();
    let mut gone = Vec::new();
    let ran = run(&mut |level, svs| {
        let ps = level.pm_state(1).unwrap();
        let eye = crate::game::cod4::combat::view_origin(&ps, svs);
        let [forward, _, _] = vcod_common::x87::angle_vectors_libm(Vec3::from(ps.view_angles));
        let spot = eye + forward * 40.0 - Vec3::Z;
        // The swinger's own C4, then the target's in the same place.
        for (k, owner) in [1usize, 0].into_iter().enumerate() {
            let t = ACT_MS + 1_000 * k as i32;
            if svs == t {
                c4s.push(
                    level
                        .rest_grenade_for_test(owner, "c4_mp", spot, 0)
                        .unwrap(),
                );
            }
            if svs == t + 200 {
                let id = c4s[k];
                let queued = level.rt.host.engine_notifies.len();
                level.fire_melee_for_test(1);
                hits.push(damage_notifies(level, id, queued));
                others.push(
                    level
                        .rt
                        .temp_entities()
                        .any(|(_, te)| te.other == id.0 && te.event == 36),
                );
            }
            if svs == t + 600 {
                gone.push(!live(level, c4s[k]));
            }
        }
    });
    if ran.is_none() {
        return;
    }
    assert_eq!(hits[0], vec![]);
    let [(damage, means, _, flags)] = hits[1].as_slice() else {
        panic!("{hits:?}");
    };
    assert!((135..140).contains(damage), "{damage}");
    assert_eq!((means.as_str(), *flags), ("MOD_MELEE", 0));
    assert_eq!(others, vec![false, true]);
    assert_eq!(gone, vec![false, true]);
}

/// The knife take on a sedan (`knife-sedan-mp_crash-1.7.txt`): the car's
/// origin and angles, the gunner's origin and view, the miss events'
/// `(otherEntityNum, parm, origin)` and the open car's `damage` lines
/// `(amount, means, point, dir, [model, tag, part], iDFlags)`.
struct KnifeTake {
    car: (u32, Vec3, Vec3),
    gunner: (Vec3, Vec3),
    misses: Vec<(u32, i32, Vec3)>,
    damage: Vec<(i32, String, Vec3, Vec3, [String; 3], i32)>,
}

fn knife_take() -> KnifeTake {
    const TAKE: &str =
        include_str!("../../../cod4/tests/fixtures/clip/knife-sedan-mp_crash-1.7.txt");
    let mut car = None;
    let mut gunner = None;
    let mut misses = Vec::new();
    let mut damage = Vec::new();
    for l in TAKE.lines() {
        let w: Vec<&str> = l.split_whitespace().collect();
        let f = |i: usize| w[i].trim_matches(|c| c == '[' || c == ']' || c == ',');
        let v = |i: usize| {
            Vec3::new(
                f(i).parse().unwrap(),
                f(i + 1).parse().unwrap(),
                f(i + 2).parse().unwrap(),
            )
        };
        match w.get(..3) {
            Some(["PROBE", "knifesedan", "placed"]) => {
                car = Some((w[15].parse().unwrap(), v(16), v(19)));
            }
            Some(["PROBE", "knifesedan", "press"]) if gunner.is_none() => {
                gunner = Some((v(5), v(9)));
            }
            Some(["PROBE", "knifesedan", "damage"]) => {
                let names: Vec<String> = w[16].split('|').map(String::from).collect();
                damage.push((
                    w[5].parse().unwrap(),
                    w[7].to_string(),
                    v(8),
                    v(12),
                    names.try_into().unwrap(),
                    w[18].parse().unwrap(),
                ));
            }
            Some(["EVENT", _, _]) if w.get(7) == Some(&"EV_MELEE_MISS") => {
                misses.push((w[11].parse().unwrap(), w[9].parse().unwrap(), v(19)));
            }
            _ => {}
        }
    }
    KnifeTake {
        car: car.unwrap(),
        gunner: gunner.unwrap(),
        misses,
        damage,
    }
}

/// The knife take on a sedan on ours (cod4-collision.md 3.4.1.5.2): the
/// car at retail's origin and angles, the swinger at the gunner's origin
/// and view. Not open to damage, the swing stops on the car: the miss
/// event names it at retail's point and no `damage` follows. Open, the
/// same event, and the car takes `meleeDamage` plus `G_rand() % 5`,
/// `MOD_MELEE` at retail's point along the view, the base model's empty
/// model and tag and the struck surface's bone, flags 0.
#[test]
fn a_knife_meets_a_sedan_as_retails_did() {
    let take = knife_take();
    let (_, car_at, car_angles) = take.car;
    let (origin, view) = take.gunner;
    let mut car = None;
    let mut swings = Vec::new();
    let ran = run(&mut |level, svs| {
        if svs == ACT_MS {
            stand_at_view(level, 1, origin, view);
            let model = "vehicle_80s_sedan1_red_destructible_mp";
            car = Some(level.script_model_for_test(car_at, car_angles, model));
        }
        let Some(id) = car else {
            return;
        };
        if svs == ACT_MS + 400 {
            level.open_to_damage_for_test(id, 100_000);
        }
        if svs == ACT_MS + 200 || svs == ACT_MS + 600 {
            let queued = level.rt.host.engine_notifies.len();
            let before: Vec<u32> = level.rt.temp_entities().map(|(n, _)| n).collect();
            level.fire_melee_for_test(1);
            let misses: Vec<(u32, i32, Vec3)> = level
                .rt
                .temp_entities()
                .filter(|(n, te)| !before.contains(n) && te.event == 36)
                .map(|(_, te)| (te.other, te.parm, Vec3::from(te.origin).trunc()))
                .collect();
            let hits: Vec<_> = level.rt.with_host(|h, cx| {
                h.engine_notifies[queued..]
                    .iter()
                    .filter(|(e, name, _)| *e == id && *name == "damage")
                    .map(|(_, _, a)| {
                        let s = |v: &Value| match v {
                            Value::String(s) => cx.resolve(*s).to_string(),
                            _ => String::new(),
                        };
                        let v = |v: &Value| match v {
                            Value::Vector(v) => Vec3::from(*v),
                            _ => Vec3::NAN,
                        };
                        let int = |v: &Value| match v {
                            Value::Int(n) => *n,
                            _ => i32::MIN,
                        };
                        let names = [s(&a[5]), s(&a[6]), s(&a[7])];
                        (int(&a[0]), s(&a[4]), v(&a[3]), v(&a[2]), names, int(&a[8]))
                    })
                    .collect()
            });
            swings.push((misses, hits));
        }
    });
    if ran.is_none() {
        return;
    }
    println!("ours {swings:?}");
    let id = car.unwrap().0;
    // Retail's miss events name its car, 315; ours name ours.
    let retail_miss = take.misses[0];
    assert!(
        take.misses.iter().all(|m| *m == retail_miss),
        "{:?}",
        take.misses
    );
    assert_eq!(retail_miss.0, take.car.0);
    let want_miss = (id, retail_miss.1, retail_miss.2);
    let [(shut, shut_hits), (open, hits)] = swings.as_slice() else {
        panic!("{swings:?}");
    };
    assert_eq!(shut.as_slice(), [want_miss], "{swings:?}");
    assert!(shut_hits.is_empty(), "{swings:?}");
    assert_eq!(open.as_slice(), [want_miss], "{swings:?}");
    let [(damage, means, point, dir, names, flags)] = hits.as_slice() else {
        panic!("{swings:?}");
    };
    let retail = &take.damage[0];
    assert!(take.damage.iter().all(|d| (135..140).contains(&d.0)));
    assert!((135..140).contains(damage), "{damage}");
    assert_eq!((means, names, *flags), (&retail.1, &retail.4, retail.5));
    assert!(point.abs_diff_eq(retail.2, 0.01), "{point} {}", retail.2);
    assert!(dir.abs_diff_eq(retail.3, 1e-5), "{dir} {}", retail.3);
}

/// A knife swing meets a fresh corpse (`G_LocationalTrace` under
/// 0x2806891 meets the clone's 0x4004000 by its hit boxes): the miss event
/// names the corpse, which takes no damage; once `BodyEnd` clears the
/// fresh bit the same swing meets nothing (cod4-collision.md 3.4.1.8).
#[test]
fn a_knife_meets_a_fresh_corpse_until_its_fresh_bit_goes() {
    let mut met = Vec::new();
    let ran = run(&mut |level, svs| {
        if svs == ACT_MS {
            let o = level.pm_state(0).unwrap().origin;
            level.set_view_pos(1, [o.x - 40.0, o.y, o.z + 60.0], [20.0, 0.0, 0.0]);
        }
        if svs == ACT_MS + 100 {
            assert_eq!(level.kill_command(0), None);
        }
        if svs == ACT_MS + 300 || svs == ACT_MS + 6_000 {
            let corpses: Vec<u32> = level.rt.host.bodies.corpses().map(|(n, _)| n).collect();
            level.fire_melee_for_test(1);
            let misses: Vec<u32> = level
                .rt
                .temp_entities()
                .filter(|(_, te)| te.event == 36)
                .map(|(_, te)| te.other)
                .collect();
            met.push((corpses, misses));
        }
    });
    if ran.is_none() {
        return;
    }
    let [(corpses, fresh), (_, stale)] = met.as_slice() else {
        panic!("{met:?}");
    };
    assert_eq!(corpses.len(), 1, "{met:?}");
    assert_eq!(fresh, corpses, "{met:?}");
    assert!(stale.is_empty(), "{met:?}");
}

/// A retail round leg off the clone take: its start, end and fraction,
/// and the number of what it met (1022 the world, `None` nothing).
#[derive(Clone, Copy, Debug)]
struct Leg {
    start: Vec3,
    end: Vec3,
    fraction: f32,
    met: Option<u32>,
}

/// One round of a take: its level time, its legs, the clone's
/// `r.currentOrigin` and angles and the third client's `r.currentOrigin`
/// as the legs met them.
#[derive(Debug, Default)]
struct Round {
    at: i32,
    legs: Vec<Leg>,
    clone: Option<(Vec3, Vec3)>,
    third: Option<Vec3>,
    /// The clone's leaves at the round, where the take dumped its tree:
    /// each clip's name, node time and weight bits.
    leaves: Option<Vec<(String, u32, u32)>>,
}

/// One take's round row (`clone-rounds-mp_crash-1.7.txt`): the kill's
/// level time and `deathAnimDuration`, the clone's anims, the rounds, and
/// the third client's damage.
#[derive(Debug, Default)]
struct CloneTake {
    killed_at: i32,
    duration: i32,
    anims: (u32, u32),
    rounds: Vec<Round>,
    damage: Vec<i32>,
}

fn clone_takes(text: &str) -> Vec<CloneTake> {
    let mut takes: Vec<CloneTake> = Vec::new();
    let mut in_row = false;
    let mut tree = false;
    for l in text.lines().filter(|l| !l.starts_with('#')) {
        let w: Vec<&str> = l.split(' ').collect();
        let f = |i: usize| w[i].parse::<f32>().unwrap();
        let v = |i: usize| Vec3::new(f(i), f(i + 1), f(i + 2));
        let bits = |i: usize| {
            Vec3::from(std::array::from_fn(|k| {
                f32::from_bits(u32::from_str_radix(w[i + k], 16).unwrap())
            }))
        };
        if w[0] == "take" {
            takes.push(CloneTake::default());
            in_row = false;
            continue;
        }
        if w[0] != "info" {
            tree = false;
        }
        let t = takes.last_mut().unwrap();
        let hex = |s: &str| u32::from_str_radix(s, 16).unwrap();
        match w.as_slice() {
            ["tree", where_, ..] => tree = *where_ == "round" && in_row,
            ["info", _, _, _, name, time, _, _, _, _, weight, ..] if tree && *name != "-" => {
                let round = t.rounds.last_mut().unwrap();
                let leaves = round.leaves.get_or_insert_default();
                // A round's later legs dump the same tree again.
                if !leaves.iter().any(|l| l.0 == *name) {
                    leaves.push((name.to_string(), hex(time), hex(weight)));
                }
            }
            ["log", at, "PROBE", "clone", "killed", "victim", _, d] => {
                t.killed_at = at.parse().unwrap();
                t.duration = d.parse().unwrap();
            }
            ["log", _, "PROBE", "clone", "row", row] => in_row = *row == "round",
            [
                "log",
                _,
                "PROBE",
                "clone",
                "damage",
                "round",
                "behind",
                n,
                ..,
            ] => t.damage.push(n.parse().unwrap()),
            ["round", "ent", n, rest @ ..] if in_row => {
                let round = t.rounds.last_mut().unwrap();
                round.legs.last_mut().unwrap().met = Some(n.parse().unwrap());
                match rest {
                    ["clone", legs, torso, ..] => {
                        t.anims = (legs.parse().unwrap(), torso.parse().unwrap());
                        round.clone = Some((bits(7), v(10)));
                    }
                    ["client", ..] => round.third = Some(bits(6)),
                    _ => {}
                }
            }
            ["round", .., "at", at] if in_row => {
                let at: i32 = at.parse().unwrap();
                if t.rounds.last().is_none_or(|r| r.at != at) {
                    t.rounds.push(Round {
                        at,
                        ..Default::default()
                    });
                }
                let leg = Leg {
                    start: v(1),
                    end: v(4),
                    fraction: f(7),
                    met: None,
                };
                t.rounds.last_mut().unwrap().legs.push(leg);
            }
            _ => {}
        }
    }
    takes
}

/// The probes' `spawnBot` and `spectate`: `slot`'s `sessionstate` set to
/// `state`, then `spawn` at `at` with yaw 180 and health 100.
fn spawn_as(level: &mut Cod4Level, slot: usize, state: &str, at: Vec3) {
    let id = level.rt.client_entity(slot).unwrap();
    level.rt.with_host(|h, cx| {
        let field = cx.intern_folded("sessionstate");
        let value = Value::String(cx.intern_exact(state));
        h.write_field(cx, id, field, value).unwrap();
        let args = [
            Value::Vector(at.to_array()),
            Value::Vector([0.0, 180.0, 0.0]),
        ];
        let me = Some(vcod_gsc::Target::Entity(id));
        crate::game::builtins::entity::spawn(h, cx, me, &args).unwrap();
        let health = cx.intern_folded("health");
        h.write_field(cx, id, health, Value::Int(100)).unwrap();
    });
}

/// Puts `slot` at `origin` with the probe's yaw 180, `set_view_pos`'s eye
/// height taken back off so the origin's bits land as given.
fn stand_at(level: &mut Cod4Level, slot: usize, origin: Vec3) {
    stand_at_view(level, slot, origin, Vec3::new(0.0, 180.0, 0.0));
}

/// [`stand_at`] with the view `angles`.
fn stand_at_view(level: &mut Cod4Level, slot: usize, origin: Vec3, angles: Vec3) {
    let h = level.pm_state(slot).unwrap().view_height_current;
    let z = (-8..8)
        .map(|k| f32::from_bits((origin.z + h - 1.0).to_bits().wrapping_add_signed(k)))
        .find(|z| z - h + 1.0 == origin.z)
        .unwrap();
    level.set_view_pos(slot, [origin.x, origin.y, z], angles.to_array());
}

/// The clone take's round rows on ours (cod4-collision.md 3.4.1.8.1,
/// 3.4.1.8.2, 3.4.1.8.2.2): the victim dies once, respawns 500 ms before
/// the kill as the probe's does, and dies on retail's ground point with the
/// death anim its clone played; the third client stands where retail's
/// stood, and each round's legs are traced on the same frames past the
/// kill. The clone lands and drags onto retail's origin bits, its tree holds the leaves take 4 dumped at
/// each round bit for bit, every leg meets what retail's met, the clone's
/// entry and exit lie within 0.01 of retail's along the leg and the third
/// client takes retail's damage, from the first round (50 ms past the
/// kill) on.
#[test]
fn rounds_through_a_fresh_clone_meet_it_as_retails() {
    const TAKE: &str =
        include_str!("../../../cod4/tests/fixtures/clip/clone-rounds-mp_crash-1.7.txt");
    // The shooter's eye, the start of every round.
    let eye = Vec3::new(389.021, 125.97, 195.229);
    let ground = Vec3::new(429.0, 126.0, f32::from_bits(0x4306_a455));
    let p = &crate::game::cod4::COD4_HOST_PROTO;
    let takes = clone_takes(TAKE);
    assert_eq!(takes.len(), 4);
    for (k, take) in takes.iter().enumerate() {
        assert_eq!(take.rounds.len(), 3);
        let spawn_ms = ACT_MS + 500;
        let kill_ms = spawn_ms + 500;
        let mut killed = None;
        let mut bad = Vec::new();
        let mut damage = Vec::new();
        let ran = run_held(&[0, 1], &mut |level, svs| {
            if svs == ACT_MS {
                // The probe's test clients wear the body alone, no head.
                for s in 0..2 {
                    let id = level.rt.client_entity(s).unwrap();
                    level.rt.with_host(|h, cx| {
                        let me = Some(vcod_gsc::Target::Entity(id));
                        crate::game::builtins::attach::detach_all(h, cx, me, &[]).unwrap();
                        let body = Value::String(cx.intern_exact("body_mp_usmc_assault"));
                        crate::game::builtins::entity::set_model(h, cx, me, &[body]).unwrap();
                    });
                }
                stand_at(level, 0, ground);
                stand_at(level, 1, take.rounds[0].third.unwrap());
                // The probe's victim dies once and respawns 500 ms before
                // the kill, so its idle starts then.
                assert_eq!(level.kill_command(0), None);
            }
            if svs == spawn_ms {
                spawn_as(level, 0, "playing", ground);
            }
            if svs == kill_ms {
                for s in 0..2 {
                    level.rt.host.cod4_mut().clients[s].perks = 0;
                }
                // The standing death clause's one anim of the take's
                // duration is the one retail's clone played.
                let choices = &mut level.rt.host.cod4_mut().death_anims[0];
                let drawn: Vec<_> = choices
                    .iter()
                    .filter(|c| c.duration == take.duration)
                    .copied()
                    .collect();
                assert_eq!(drawn.len(), 1, "{choices:?}");
                assert_eq!((drawn[0].legs_anim, drawn[0].torso_anim), take.anims);
                *choices = drawn;
                stand_at(level, 0, ground);
                assert_eq!(level.kill_command(0), None);
                // Retail's `suicide` ran in the script pass of the frame
                // its clone first moved in, `trTime` that frame's; ours ran
                // between frames.
                let next = level.level_time() + 50;
                let n = level
                    .rt
                    .host
                    .bodies
                    .corpses()
                    .map(|(n, _)| n)
                    .last()
                    .unwrap();
                let b = level.rt.host.bodies.body_mut(n).unwrap();
                b.state.set(p, EsField::PosTrTime, next);
                killed = Some((n, next));
            }
            let Some((corpse, born)) = killed else {
                return;
            };
            let Some((r, round)) = take
                .rounds
                .iter()
                .enumerate()
                .find(|(_, r)| level.level_time() == born + (r.at - take.killed_at))
            else {
                return;
            };
            let b = level.rt.host.bodies.body_mut(corpse).unwrap();
            let origin = b.cod2.unwrap().origin.to_array().map(f32::to_bits);
            let angles = crate::game::corpse::field_vec(&b.state, p, EsField::APOS_TR_BASE);
            let (want, turned) = round.clone.unwrap();
            if origin != want.to_array().map(f32::to_bits) || !angles.abs_diff_eq(turned, 1e-4) {
                bad.push(format!(
                    "take {} round {r}: clone at {origin:x?} {angles}",
                    k + 1
                ));
            }
            // A round no retail leg met the third on finds it off the line
            // here too: the knockback the earlier rounds gave it took
            // retail's aside.
            let third = take.rounds[0].third.unwrap() + Vec3::new(0.0, 0.0, 200.0);
            stand_at(level, 1, round.third.unwrap_or(third));
            if let Some(want) = &round.leaves {
                let [(legs, ours), (torso, none)] = level.corpse_leaves_for_test(corpse).unwrap();
                assert_eq!((legs, torso, none.len()), (1.0, 0.0, 0));
                let ours: Vec<_> = ours
                    .iter()
                    .map(|l| (l.clip.clone(), l.time.to_bits(), l.weight.to_bits()))
                    .collect();
                if &ours != want {
                    bad.push(format!(
                        "take {} round {r}: {ours:x?}, retail {want:x?}",
                        k + 1
                    ));
                }
            }
            let ours = |n: u32| match n {
                1022 => None,
                2 => Some(1),
                n if n >= 64 => Some(corpse),
                n => Some(n),
            };
            // A forward leg passes what the last forward leg met; the trace
            // back after one, what that leg met.
            let mut pass = Some(0);
            for (i, leg) in round.legs.iter().enumerate() {
                let back = leg.end != round.legs[0].end;
                let ignore = if back {
                    round.legs[i - 1].met.and_then(ours)
                } else {
                    pass
                };
                let got = level
                    .round_leg_for_test("m16_mp", (leg.start, leg.end), ignore, i == 0)
                    .filter(|g| g.0 < 1.0);
                let want = leg.met.filter(|_| leg.fraction < 1.0).map(ours);
                let off = got.map_or(0.0, |g| (g.0 - leg.fraction) * leg.end.distance(leg.start));
                let tolerance = match leg.met {
                    Some(1022) => 0.01,
                    Some(n) if n >= 64 => 0.01,
                    _ => f32::INFINITY,
                };
                if got.map(|g| g.1) != want || off.abs() > tolerance {
                    bad.push(format!(
                        "take {} round {r} leg {i}: {leg:?}, ours {got:?}, {off}",
                        k + 1
                    ));
                }
                if !back {
                    pass = leg.met.and_then(ours);
                }
            }
            level.heal_for_test(1);
            let before = level.rt.client_vitals(1).health;
            level.fire_round_for_test(0, "m16_mp", eye, round.legs[0].end);
            level.apply_damage_ops_for_test();
            damage.push(before - level.rt.client_vitals(1).health);
        });
        if ran.is_none() {
            return;
        }
        // Retail's damage lines by round: none where no leg met the third.
        let mut lines = take.damage.iter();
        let retail: Vec<i32> = take
            .rounds
            .iter()
            .map(|r| match r.legs.iter().any(|l| l.met == Some(2)) {
                true => *lines.next().unwrap(),
                false => 0,
            })
            .collect();
        println!("take {}: retail {retail:?}, ours {damage:?}", k + 1);
        assert_eq!(damage.len(), 3);
        assert_eq!(damage, retail);
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }
}

/// The spectator end frame probe on ours (cod4-collision.md 3.4.1.8.2.1):
/// a spectator's end frame runs no anim. A client dead 500 ms and then a
/// spectator holds his death anim and restarts the idle at the respawn, as
/// a dead one does; one made a spectator in the frame he dies never takes
/// the death anim, and his last life's idle runs on into the next. A second
/// past each respawn the idle's node time is retail's.
#[test]
fn a_spectators_end_frame_leaves_his_tree_to_the_respawn() {
    let ground = Vec3::new(429.0, 126.0, f32::from_bits(0x4306_a455));
    let above = ground + Vec3::new(0.0, 0.0, 64.0);
    let mut first = None;
    let mut idle = Vec::new();
    let ran = run_held(&[0], &mut |level, svs| {
        if svs == ACT_MS {
            assert_eq!(level.kill_command(0), None);
            first = Some(level.level_time() + 500);
        }
        let Some(at) = first else {
            return;
        };
        // The probe's times past its first spawn (2750): late from 4750,
        // early from 7250.
        match level.level_time() - at {
            0 | 3500 | 5500 => spawn_as(level, 0, "playing", ground),
            2000 => assert_eq!(level.kill_command(0), None),
            2500 => spawn_as(level, 0, "spectator", above),
            t @ (4500 | 6500) => {
                let [(_, legs), _] = level.player_leaves_for_test(0).unwrap();
                let leaves: Vec<_> = legs
                    .iter()
                    .map(|l| (l.clip.clone(), l.time.to_bits(), l.weight.to_bits()))
                    .collect();
                idle.push((t, leaves));
                if t == 4500 {
                    assert_eq!(level.kill_command(0), None);
                    spawn_as(level, 0, "spectator", above);
                }
            }
            _ => {}
        }
    });
    if ran.is_none() {
        return;
    }
    let alert = |time: u32| vec![("pb_stand_alert".to_string(), time, 1f32.to_bits())];
    // Retail's `late after` and `early after` trees.
    assert_eq!(
        idle,
        [(4500, alert(0x3d5c_ac46)), (6500, alert(0x3e2b_4fe0))]
    );
}

/// A frag thrown at a wall a short way off goes off where the bots' lob
/// probe flies it (`bots::flight`) through the bots' own world: off the
/// wall and back, not where it first met the wall.
#[test]
fn a_frag_off_a_wall_goes_off_where_the_lob_probe_flies_it() {
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    let rt = side(&kill("target"));
    let cs0 = String::from_utf8_lossy(rt.gs.configstring(0)).into_owned();
    // (wall, probe's burst) once thrown, then the frag's burst.
    let mut thrown: Option<(Vec3, Vec3)> = None;
    let mut burst = None;
    let mut hook = |sv: &mut Cod4Server, probes: &mut [Probe], svs: i32| {
        let zones = sv.game.zones4.clone();
        let level = sv.game.level.as_mut().unwrap();
        if svs >= 46_900
            && let Some(ps) = level.pm_state(1)
        {
            let c = UserCmd {
                server_time: svs + 10,
                weapon: ps.weapon as u8,
                offhand: ps.off_hand_index as u8,
                angles: vcod_cod4::net::conn::cmd_angles(ps.view_angles, ps.delta_angles),
                ..Default::default()
            };
            probes[1].replay.clear();
            probes[1].replay.push_back((svs, vec![c]));
        }
        if svs == ACT_MS {
            let zones = zones.unwrap();
            let world = crate::nav::cod4::bot_world(
                zones.clip.clone().unwrap(),
                &zones.map.entities,
                level.brushes().to_vec(),
            );
            let ps = level.pm_state(1).unwrap();
            let from = ps.origin + Vec3::Z * 40.0;
            let clip = zones.clip.clone().unwrap();
            let trace = crate::bots::cod4::frag_trace(&world, &clip);
            // A wall 100 to 250 off, square across the throw.
            let (dir, wall) = (0..72)
                .find_map(|k| {
                    let (s, c) = (k as f32 * 5.0).to_radians().sin_cos();
                    let d = Vec3::new(c, s, 0.0);
                    let tr = trace(from, from + d * 250.0);
                    let up = Vec3::Z * 60.0;
                    let high = trace(from + up, from + up + d * 250.0);
                    (tr.fraction < 1.0
                        && tr.fraction > 0.4
                        && tr.normal.dot(d) < -0.9
                        && (high.fraction - tr.fraction).abs() < 0.05)
                        .then(|| (d, from + d * 250.0 * tr.fraction))
                })
                .expect("a wall near the spawn");
            let def = (level.weapon_defs().iter())
                .find(|d| d.name == "frag_grenade_mp")
                .cloned()
                .unwrap();
            let velocity = (dir * def.projectile_speed as f32
                + Vec3::Z * def.projectile_speed_up as f32)
                .trunc();
            let mut throw = crate::bots::cod4::frag_lob(&ps, &def, Vec::new());
            throw.fuse_ms = def.fuse_time;
            let path = crate::bots::flight(&trace, &throw, from, velocity, None, None)
                .expect("a flight")
                .path;
            let id =
                level.fire_grenade_for_test(1, "frag_grenade_mp", from, velocity, def.fuse_time);
            assert!(id.is_some());
            thrown = Some((wall, *path.last().unwrap()));
        }
        if thrown.is_some() && burst.is_none() {
            burst = (level.rt.host.cod4().bursts.iter())
                .find(|b| b.time > ACT_MS)
                .map(|b| b.origin);
        }
    };
    let (_, aborts, _) = ours_hooked(&install, &cs0, None, &[], &mut hook);
    assert!(aborts.is_empty(), "{aborts:?}");
    let (wall, probe) = thrown.expect("thrown");
    let burst = burst.expect("the frag went off");
    assert!(
        burst.distance(wall) > 48.0,
        "the frag came back off the wall at {wall}: {burst}"
    );
    assert!(
        probe.distance(burst) < 8.0,
        "probe {probe}, frag {burst}, wall {wall}"
    );
}
