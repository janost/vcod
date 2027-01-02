//! Grenade, C4, claymore, flashbang and knife arms the A/B gates never reach
//! (cod4-combat.md 10.2, 10.3, 13; cod4-collision.md 3.4.1.4 to 3.4.1.8): the
//! kill pair's join (`test_harness::ours_hooked`) with the shooter held still,
//! some against retail takes of `cod4_probe` runs (`c4-*`, `knife-sedan-*`, the
//! clone take).

use std::time::{Duration, Instant};

use glam::Vec3;
use vcod_common::net::msg::EsField;
use vcod_common::playerpose::LeafTree;
use vcod_gsc::{EntId, Value};

use super::test_harness::{Probe, side};
use super::test_harness::{RUN_MS, kill, ours_hooked, ours_set_up};
use super::*;
use crate::game::cod4::level::Cod4Level;
use crate::game::cod4::missile::ev;

/// When the act starts, past both spawns and the prematch.
const ACT_MS: i32 = 47_450;

/// Runs the kill pair with the shooter (slot 1) holding still from its
/// spawn and `act` called on every tick from [`ACT_MS`] on, to `until`: the
/// end of the act's log, or [`RUN_MS`] where it kills, over the death scripts.
fn run(until: i32, act: &mut dyn FnMut(&mut Cod4Level, i32)) -> Option<()> {
    run_held(&[1], until, act)
}

/// [`run`] with each slot in `held` holding still from the shooter's spawn.
fn run_held(held: &[usize], until: i32, act: &mut dyn FnMut(&mut Cod4Level, i32)) -> Option<()> {
    let install = vcod_cod4::testing::cod4_install()?;
    let rt = side(&kill("target"));
    let cs0 = vcod_common::text::latin1(rt.gs.configstring(0));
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
    let classes = ["mr {sid} 15 assault_mp,0"; 2];
    let (_, aborts, _) = ours_set_up(&install, &cs0, &[], classes, None, &[], until, &mut hook);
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
/// gone, with the target's health, to `until`.
fn flight(
    weapon: &str,
    from: Vec3,
    vel: Vec3,
    fuse_ms: i32,
    until: i32,
) -> Option<(Vec<Seen>, Vec<i32>)> {
    let mut id = None;
    let mut log = Vec::new();
    let mut health = Vec::new();
    run(until, &mut |level, svs| {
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

/// Dropped inside its arming distance: `EV_CHANGE_TO_DUD` (51) with the floor's
/// normal, freed 300 ms on.
#[test]
fn a_dud_at_rest_changes_to_a_dud() {
    let Some((log, _)) = flight(
        "gl_m16_mp",
        Vec3::new(80.0, 0.0, 60.0),
        Vec3::new(0.0, 0.0, -300.0),
        0,
        ACT_MS + 1_000,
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
    assert_eq!(last.2[(last.0 as usize + 3) % 4], 5, "the floor: {rings:?}");
}

/// The call unlinks it: its row leaves the missile list at once (cod4-combat.md
/// 14).
#[test]
fn a_deleted_frag_neither_flies_nor_bursts() {
    let mut id = None;
    let mut rows_after = Vec::new();
    let mut bursts = 0;
    let mut health = 0;
    let done = run(ACT_MS + 2_050, &mut |level, svs| {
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

/// `EV_GRENADE_BOUNCE` with surface type 7.
#[test]
fn a_frag_bounces_off_a_body_as_off_flesh() {
    let Some((log, health)) = flight(
        "frag_grenade_mp",
        Vec3::new(-60.0, 0.0, 40.0),
        Vec3::new(600.0, 0.0, 0.0),
        3_000,
        RUN_MS,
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
    assert_eq!(health.get(11), Some(&85), "the hit on flesh: {health:?}");
}

/// In the air it waits a frame at a time (`nextthink` 50); its cloud carries
/// `eFlags` 0x90020 and lives 61 s.
#[test]
fn a_smoke_grenade_bursts_only_on_the_ground() {
    let mut id = None;
    let mut grounds = Vec::new();
    let mut clouds = Vec::new();
    let ran = run(ACT_MS + 2_000, &mut |level, svs| {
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
    assert_eq!(cloud.1, ev::CUSTOM_EXPLODE, "{clouds:?}");
}

/// `G_TempEntity` makes its point whole through an integer (0x80cbdea..0x80cbe05), where
/// `f32::trunc` keeps -0 and sends a word its baseline does not have.
#[test]
fn a_burst_point_under_zero_goes_out_at_plus_zero() {
    let mut origin = None;
    let mut left = (0, 0);
    let ran = run(ACT_MS + 1_000, &mut |level, svs| {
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

/// The splash a claymore planted at `off` from the target's origin hands each
/// player when it bursts a frame later, `(victim, damage)`, and the target's
/// health after. Planted with no move it faces straight down.
fn claymore(off: Vec3) -> Option<(Vec<(usize, i32)>, i32)> {
    let mut got = Vec::new();
    let mut id = None;
    let mut health = 0;
    run(RUN_MS, &mut |level, svs| {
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

/// `damageConeAngle` 60: the falloff times how many of the target's five points
/// fall inside. Both players are healed before each burst.
#[test]
fn a_claymore_blasts_only_inside_its_cone() {
    // Each burst's `(victim, damage)`, in the world sector tree's walk, which
    // files the thrower (slot 1) ahead of the target here.
    type Case = ([f32; 3], &'static [(usize, i32)]);
    #[rustfmt::skip]
    let cases: [Case; 10] = [
        ([0.0, 0.0, 120.0], &[(1, 42), (0, 129)]),
        ([0.0, 60.0, 120.0], &[]),
        ([0.0, 150.0, 100.0], &[]),
        ([0.0, 30.0, 120.0], &[(0, 127)]),
        ([0.0, -40.0, 120.0], &[(1, 53), (0, 125)]),
        ([40.0, 0.0, 120.0], &[(0, 125)]),
        ([-40.0, 0.0, 120.0], &[(1, 46), (0, 125)]),
        ([0.0, 0.0, 70.0], &[(0, 159)]),
        ([20.0, 20.0, 60.0], &[(0, 161)]),
        ([-225.0, 0.0, 10.0], &[]),
    ];
    let mut ids = Vec::new();
    let mut got = Vec::new();
    let ran = run(ACT_MS + 500, &mut |level, svs| {
        if svs == ACT_MS {
            let ps = level.pm_state(0).unwrap();
            ids = cases
                .iter()
                .map(|&(off, _)| {
                    let at = ps.origin + Vec3::from(off);
                    level.rest_grenade_for_test(1, "claymore_mp", at, 0)
                })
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
    assert_eq!(got.len(), cases.len());
    for (got, (off, want)) in got.iter().zip(cases) {
        assert_eq!(got, want, "planted at {off:?} off the target");
    }
}

/// The distance share is 1 inside `explosionRadiusMin` (200), falling to 0 at the outer 800; the
/// view share is how much the eye faces the burst.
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
    let ran = run(ACT_MS + 5_000, &mut |level, svs| {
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
            let [
                Value::Float(near),
                Value::Float(view),
                Value::Entity(by),
                ..,
            ] = args[..]
            else {
                panic!("{args:?}");
            };
            got.push((k, id.0, near, view, by.0));
        }
    });
    if ran.is_none() {
        return;
    }
    // From the target's origin, so its own distance is the offset's length.
    let share = |k: usize| 1.0 - (offsets[k].length() - 200.0) / 600.0;
    // `(burst, player, distance share, view share)`.
    let want = [
        (0, 0, 1.0, 0.5),
        (0, 1, 1.0, 0.45604),
        (1, 0, share(1), 0.5),
        (2, 0, share(2), 0.51666),
        (3, 0, 1.0, 0.49991),
        (3, 1, 1.0, 0.89718),
    ];
    assert_eq!(got.len(), want.len(), "{got:?}");
    for (got, (burst, player, near, view)) in got.iter().zip(want) {
        assert_eq!((got.0, got.1, got.4), (burst, player, 1), "{got:?}");
        assert!(
            (got.2 - near).abs() < 1e-4,
            "burst {burst} {player}: {got:?}"
        );
        assert!(
            (got.3 - view).abs() < 1e-4,
            "burst {burst} {player}: {got:?}"
        );
    }
}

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

/// `CanDamage` on the car's bounds scales each by the share of its five traces
/// through.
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
    // Each frag's offset from the car and the damage the car takes of it.
    let cases = [
        ([-120.0, 0.0, 30.0], Some(191)),
        ([0.0, 130.0, 20.0], Some(184)),
        ([70.0, -70.0, 90.0], Some(182)),
        ([0.0, 0.0, 160.0], None),
        ([30.0, 220.0, 10.0], None),
    ];
    let mut hits = Vec::new();
    let mut now = Instant::now();
    const FROM: i32 = 15_000;
    while sv.core.sv_time_ms < FROM + 1_000 * cases.len() as i32 + 500 {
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
            if let Some(&(off, _)) = cases.get(k) {
                let level = sv.game.level.as_mut().unwrap();
                let queued = level.rt.host.engine_notifies.len();
                assert!(level.burst_for_test(0, "frag_grenade_mp", car + Vec3::from(off)));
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
    for (k, (off, want)) in cases.iter().enumerate() {
        let got: Vec<i32> = (hits.iter().filter(|h| h.0 == k)).map(|h| h.2).collect();
        assert_eq!(got, Vec::from_iter(*want), "a frag at {off:?} off the car");
    }
}

/// The claymore's `owner` fills `explosiveInfo["bulletPenetrationKill"]`, which
/// `_missions.gsc` `ch_kills` reads (cod4-combat.md 13).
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

/// `sightConeTrace`'s mask meets no script model (cod4-gsc.md 3.1).
#[test]
fn a_car_hides_a_player_from_a_claymores_cone_trace() {
    // Open ground west of the town, the claymore too high to see under a car.
    let feet = Vec3::new(-1400.0, 1200.0, 264.125);
    let at = feet + Vec3::new(180.0, 0.0, 20.0);
    let mut mine = None;
    let mut shares = Vec::new();
    let ran = run_held(&[0, 1], ACT_MS + 250, &mut |level, svs| {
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

/// `c4-shot-mp_crash-1.7.txt` (cod4-collision.md 3.4.1.4): the shooter's own
/// too.
#[test]
fn rounds_meet_a_c4_and_set_it_off() {
    let mut c4s = Vec::new();
    let mut hits = Vec::new();
    let mut gone = Vec::new();
    let ran = run(RUN_MS, &mut |level, svs| {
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

/// The record's owned-by test; the other's C4 takes the frag's `damage` (15,
/// `MOD_IMPACT`; cod4-collision.md 3.4.1.4).
#[test]
fn a_frag_meets_another_players_c4_but_not_its_throwers() {
    let mut c4s = Vec::new();
    let mut frags = Vec::new();
    // Where each frag first turned back up, over the C4's origin.
    let mut bounce = [None; 2];
    let mut health = vec![Value::Undefined, Value::Undefined];
    let ran = run(RUN_MS, &mut |level, svs| {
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
                // Ahead of the struck C4's burst and of the next frag's: the
                // target's C4 reaches the shooter's 60 units away (3.4.1.5).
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

/// `c4-blast-mp_crash-1.7.txt`, run frag (cod4-collision.md 3.4.1.5): the blast
/// reaches the C4 by its link box, at the frag's point made whole.
#[test]
fn a_frag_beside_a_c4_sets_it_off() {
    let mut c4 = None;
    let mut hits = Vec::new();
    let mut gone = None;
    let ran = run(RUN_MS, &mut |level, svs| {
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

/// The take's run shield (cod4-collision.md 3.4.1.5): a model 20 past the C4 on
/// the line takes only that C4's own blast.
#[test]
fn a_c4_between_a_blast_and_its_target_shields_it() {
    let mut set = None;
    let mut at_blast = Vec::new();
    let mut later = Vec::new();
    let ran = run(RUN_MS, &mut |level, svs| {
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

/// All three share one node of 1.7's world sector tree. The take prints them the other way
/// round: its `waittill` threads resume newest first (cod4-collision.md 3.4.1.5.1).
#[test]
fn the_c4_shield_blast_meets_its_victims_in_retails_order() {
    let mut set = None;
    let mut met = Vec::new();
    let ran = run(ACT_MS + 1_000, &mut |level, svs| {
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

/// Specops' C4 off usercmds: each press of the attack key is one `EV_DETONATE` 230 ms on and one
/// `detonate` for the stock `watchC4Detonation`, with none thrown too; the thrown one goes off.
#[test]
fn the_attack_key_sets_off_the_thrown_c4() {
    use clmsg::buttons::{ATTACK, DETONATE};
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    let cs0 = vcod_common::text::latin1(side(&kill("target")).gs.configstring(0));
    // Pressed on nothing, thrown, set off.
    let [empty, throw, press] = [1_500, 4_000, 7_000].map(|t| ACT_MS + t);
    let (mut lies, mut raised, mut states) = (Vec::new(), Vec::new(), Vec::new());
    let mut hook = |sv: &mut Cod4Server, probes: &mut [Probe], svs: i32| {
        let level = sv.game.level.as_mut().unwrap();
        let Some(ps) = level.pm_state(1).filter(|_| svs >= 46_900) else {
            return;
        };
        let defs = &level.rt.host.cod4().table.defs;
        let c4 = defs.iter().position(|d| d.name == "c4_mp").expect("c4_mp");
        let down = |at: i32| (at..at + 200).contains(&svs);
        let cmd = UserCmd {
            server_time: svs + 10,
            weapon: if svs < ACT_MS {
                ps.weapon as u8
            } else {
                c4 as u8
            },
            offhand: ps.off_hand_index as u8,
            // Away from the wall by him.
            angles: vcod_cod4::net::conn::cmd_angles([-15.0, 180.0, 0.0], ps.delta_angles),
            buttons: match () {
                _ if down(throw) => DETONATE,
                _ if down(empty) || down(press) => ATTACK,
                _ => 0,
            },
            ..Default::default()
        };
        probes[1].replay.clear();
        probes[1].replay.push_back((svs, vec![cmd]));
        let (c4s, seq) = (level.rt.host.cod4().missiles.len(), ps.event_sequence);
        if lies.last() != Some(&c4s) {
            lies.push(c4s);
        }
        states.push((svs, ps.weapon_state));
        let ring = (seq - 4).max(0)..seq;
        for k in ring.filter(|k| ps.events[(k & 3) as usize] == 63) {
            if !raised.iter().any(|&(_, at)| at == k) {
                raised.push((svs, k));
            }
        }
    };
    let classes = ["mr {sid} 15 specops_mp,0"; 2];
    let until = press + 2_000;
    let (_, aborts, _) = ours_set_up(&install, &cs0, &[], classes, None, &[], until, &mut hook);
    assert!(aborts.is_empty(), "{aborts:?}");
    let at: Vec<i32> = raised.iter().map(|&(t, _)| t).collect();
    for (t, pressed) in at.iter().zip([empty, press]) {
        assert!((200..=400).contains(&(t - pressed)), "{at:?}, {pressed}");
    }
    assert_eq!(at.len(), 2, "{at:?}");
    for pressed in [empty, press] {
        let held = |(t, s): &&(i32, i32)| *s == 21 && (0..1_500).contains(&(t - pressed));
        let n = states.iter().filter(held).count();
        assert!((15..=18).contains(&n), "{n} frames of 50 ms in state 21");
    }
    assert_eq!(lies, [0, 1, 0], "thrown, then gone");
}

/// The take's run knife (139, `MOD_MELEE`; cod4-collision.md 3.4.1.5): the miss
/// event names the C4.
#[test]
fn a_knife_sets_off_another_players_c4_but_passes_its_own() {
    let mut c4s = Vec::new();
    let mut hits = Vec::new();
    let mut others = Vec::new();
    let mut gone = Vec::new();
    let ran = run(RUN_MS, &mut |level, svs| {
        let ps = level.pm_state(1).unwrap();
        let eye = crate::game::cod4::combat::view_origin(&ps, &level.rules.bob, svs);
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

/// The knife take on a sedan (`knife-sedan-mp_crash-1.7.txt`): the car's and the gunner's
/// pose, the miss events' `(otherEntityNum, parm, origin)` and the open car's `damage`
/// lines `(amount, means, point, dir, [model, tag, part], iDFlags)`.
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

/// cod4-collision.md 3.4.1.5.2. A car not open to damage is named by the same
/// miss event, and no `damage` follows.
#[test]
fn a_knife_meets_a_sedan_as_retails_did() {
    let take = knife_take();
    let (_, car_at, car_angles) = take.car;
    let (origin, view) = take.gunner;
    let mut car = None;
    let mut swings = Vec::new();
    let ran = run(ACT_MS + 1_000, &mut |level, svs| {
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

/// `G_LocationalTrace` under 0x2806891 meets the clone's 0x4004000 by its hit
/// boxes; `BodyEnd` clears the bit (cod4-collision.md 3.4.1.8).
#[test]
fn a_knife_meets_a_fresh_corpse_until_its_fresh_bit_goes() {
    let mut met = Vec::new();
    let ran = run(RUN_MS, &mut |level, svs| {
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

fn stand_at_view(level: &mut Cod4Level, slot: usize, origin: Vec3, angles: Vec3) {
    let h = level.pm_state(slot).unwrap().view_height_current;
    let z = (-8..8)
        .map(|k| f32::from_bits((origin.z + h - 1.0).to_bits().wrapping_add_signed(k)))
        .find(|z| z - h + 1.0 == origin.z)
        .unwrap();
    level.set_view_pos(slot, [origin.x, origin.y, z], angles.to_array());
}

/// The clone take (cod4-collision.md 3.4.1.8.1, 3.4.1.8.2): the clone's drag and tree
/// leaves to the bit, its entry and exit within 0.01, the third client's damage exact.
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
        let ran = run_held(&[0, 1], RUN_MS, &mut |level, svs| {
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
                // Clear of the victim until he falls, or `StuckInClient` moves both.
                stand_at(
                    level,
                    1,
                    take.rounds[0].third.unwrap() + Vec3::new(40.0, 0.0, 10.0),
                );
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
                let host = &mut level.rt.host;
                let choices = crate::game::builtins::cod4_combat::death_choices(host, 0);
                let drawn: Vec<_> = (0..choices.len())
                    .filter(|&k| choices[k].duration == take.duration)
                    .collect();
                assert_eq!(drawn.len(), 1, "{choices:?}");
                let anim = choices[drawn[0]];
                assert_eq!((anim.legs_anim, anim.torso_anim), take.anims);
                // The level's `rand()` runs on until the kill's draw is that one.
                let rand = &mut host.cod4_mut().rand;
                while rand.clone().next_u31() as usize % choices.len() != drawn[0] {
                    rand.next_u31();
                }
                stand_at(level, 0, ground);
                assert_eq!(level.kill_command(0), None);
                stand_at(level, 1, take.rounds[0].third.unwrap());
                // Retail's `suicide` ran in the script pass of the frame its
                // clone first moved in, ours between frames.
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
            let origin = b.moving.unwrap().origin.to_array().map(f32::to_bits);
            let angles = crate::game::corpse::field_vec(&b.state, p, EsField::APOS_TR_BASE);
            let (want, turned) = round.clone.unwrap();
            if origin != want.to_array().map(f32::to_bits) || !angles.abs_diff_eq(turned, 1e-4) {
                bad.push(format!(
                    "take {} round {r}: clone at {origin:x?} {angles}",
                    k + 1
                ));
            }
            // Off the line here too where no retail leg met the third: the
            // earlier rounds' knockback had moved it.
            let third = take.rounds[0].third.unwrap() + Vec3::new(0.0, 0.0, 200.0);
            stand_at(level, 1, round.third.unwrap_or(third));
            if let Some(want) = &round.leaves {
                let [(legs, ours), (torso, none)] = level.corpse_leaves_for_test(corpse).unwrap();
                assert_eq!((legs, torso, none.len()), (1.0, 0.0, 0));
                let ours: Vec<_> = ours
                    .iter()
                    .flat_map(LeafTree::leaves)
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

/// cod4-collision.md 3.4.1.8.2.1: a client dead 500 ms and then a spectator holds his death anim;
/// one made a spectator in the frame he dies never takes it, and his last idle runs on.
#[test]
fn a_spectators_end_frame_leaves_his_tree_to_the_respawn() {
    let ground = Vec3::new(429.0, 126.0, f32::from_bits(0x4306_a455));
    let above = ground + Vec3::new(0.0, 0.0, 64.0);
    let mut first = None;
    let mut idle = Vec::new();
    let ran = run_held(&[0], RUN_MS, &mut |level, svs| {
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
                    .flat_map(LeafTree::leaves)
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

/// `bots::flight` through the bots' own world: off the wall and back.
#[test]
fn a_frag_off_a_wall_goes_off_where_the_lob_probe_flies_it() {
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    let rt = side(&kill("target"));
    let cs0 = vcod_common::text::latin1(rt.gs.configstring(0));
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
            let trace = crate::bots::cod4::frag_trace(&world);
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
