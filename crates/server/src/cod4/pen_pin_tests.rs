//! Pins for the penetration loop, the melee and the damage playerstate on
//! mp_crash: two allies and an axis shooter around the room whose north wall is
//! a metal plate (cod4-combat.md 3.1), rounds and swings fired straight through
//! the level, and what each victim lost.

use std::time::{Duration, Instant};

use glam::Vec3;

use super::test_harness::Probe;
use super::*;
use crate::game::cod4::combat::Damage4;
use crate::game::cod4::level::Cod4Level;

/// Slots: two allies and the axis shooter.
const A: usize = 0;
const B: usize = 1;
const SHOOTER: usize = 2;

struct Trio {
    sv: Cod4Server,
    probes: Vec<Probe>,
    now: Instant,
    /// The yaw each slot's cmds hold once placed.
    yaws: [Option<f32>; 3],
}

impl Trio {
    /// mp_crash `war` under `cvars` with the three joined and spawned, past
    /// the prematch.
    fn new(cvars: &[(&str, &str)]) -> Option<Trio> {
        let install = vcod_cod4::testing::cod4_install()?;
        let mut sv = Cod4Server::new(
            Cod4Config {
                map: "mp_crash".into(),
                gametype: "war".into(),
                hostname: "vcod".into(),
                max_clients: 8,
            },
            7,
        );
        sv.set_cvar("sv_pure", "0");
        sv.set_cvar("sv_cheats", "1");
        for (k, v) in cvars {
            sv.set_cvar(k, v);
        }
        sv.load(Some(&install)).unwrap();
        let class = "mr {sid} 15 assault_mp,0";
        let mut probes = vec![
            Probe::new(
                "a",
                0,
                28981,
                5_600,
                &[(1_000, "mr {sid} 8 allies"), (2_500, class)],
            ),
            Probe::new(
                "b",
                1,
                28982,
                5_700,
                &[(1_000, "mr {sid} 8 allies"), (2_500, class)],
            ),
            Probe::new(
                "shooter",
                2,
                28983,
                5_800,
                &[(1_000, "mr {sid} 8 axis"), (2_500, class)],
            ),
        ];
        // Their cmds start at the placing, well before the walker's spawn
        // that `replay_from` defaults to.
        for p in probes.iter_mut() {
            p.replay_from = 0;
        }
        let mut t = Trio {
            sv,
            probes,
            now: Instant::now(),
            yaws: [None; 3],
        };
        t.run_to(25_000);
        for s in [A, B, SHOOTER] {
            assert_eq!(
                t.level().pm_state(s).map(|p| p.pm_type),
                Some(0),
                "slot {s} plays"
            );
        }
        Some(t)
    }

    fn level(&mut self) -> &mut Cod4Level {
        self.sv.game.level.as_mut().unwrap()
    }

    fn run_to(&mut self, until: i32) {
        while self.sv.core.sv_time_ms < until {
            let svs = self.sv.core.sv_time_ms;
            for (slot, yaw) in self.yaws.into_iter().enumerate() {
                let (Some(yaw), Some(ps)) = (yaw, self.level().pm_state(slot)) else {
                    continue;
                };
                let c = UserCmd {
                    server_time: svs + 10,
                    weapon: ps.weapon as u8,
                    offhand: ps.off_hand_index as u8,
                    angles: vcod_cod4::net::conn::cmd_angles([0.0, yaw, 0.0], ps.delta_angles),
                    ..Default::default()
                };
                let p = &mut self.probes[slot];
                p.replay.clear();
                p.replay.push_back((svs, vec![c]));
            }
            for p in self.probes.iter_mut() {
                if !p.joined && svs >= p.connect_at {
                    p.join(&mut self.sv, self.now);
                }
                if p.joined {
                    let pkt = p.packet(svs);
                    self.sv.handle_packet(p.addr, &pkt, self.now);
                }
            }
            self.now += Duration::from_millis(FRAME_MS as u64);
            self.sv.tick_frames(self.now, 1);
            let svs = self.sv.core.sv_time_ms;
            for (to, pkt) in self.sv.take_outgoing() {
                if let Some(p) = self.probes.iter_mut().find(|p| p.addr == to) {
                    p.receive(svs, &pkt);
                }
            }
        }
    }

    /// Each slot's eye to its spot (`setviewpos`) and its cmds' view to
    /// the yaw, then a second to settle.
    fn place(&mut self, spots: [([f32; 3], f32); 3]) {
        for (s, (o, yaw)) in spots.into_iter().enumerate() {
            self.level().set_view_pos(s, o, [0.0, yaw, 0.0]);
            self.yaws[s] = Some(yaw);
        }
        let t = self.sv.core.sv_time_ms + 1_000;
        self.run_to(t);
        for (s, (_, yaw)) in spots.into_iter().enumerate() {
            let view = self.level().pm_state(s).unwrap().view_angles[1];
            assert!(
                (view - yaw).abs() < 0.01,
                "slot {s} views {view}, not {yaw}"
            );
        }
    }

    fn heal(&mut self) {
        for s in [A, B, SHOOTER] {
            self.level().heal_for_test(s);
        }
    }

    /// What `act` took off each slot's health.
    fn losses(&mut self, act: impl FnOnce(&mut Cod4Level)) -> [i32; 3] {
        self.heal();
        let level = self.level();
        let before = [0, 1, 2].map(|s| level.rt.client_vitals(s).health);
        act(level);
        let lost = [0, 1, 2].map(|s| before[s] - level.rt.client_vitals(s).health);
        let t = self.sv.core.sv_time_ms + 500;
        self.run_to(t);
        lost
    }
}

/// The room's floor at 236, the yard north of the plate at about 232 and
/// 225 (eyes 60 over them).
const IN_ROOM: [f32; 3] = [207.0, 2250.0, 296.0];
const A_SPOT: [f32; 3] = [207.0, 2380.0, 292.0];
const B_SPOT: [f32; 3] = [207.0, 2500.0, 285.0];

/// cod4-combat.md 16: 40 of 100 for a landing of 40, nothing for 0, death (1.1
/// of max health) for 100.
#[test]
fn a_painful_landing_takes_its_share_of_max_health() {
    let Some(mut t) = Trio::new(&[("scr_player_maxhealth", "100")]) else {
        return;
    };
    t.place([(A_SPOT, -90.0), (B_SPOT, -90.0), (IN_ROOM, 90.0)]);
    let level = t.level();
    let health = |l: &Cod4Level| l.rt.client_vitals(B).health;
    assert_eq!(health(level), 100);
    level.land_hurt_for_test(B, 40);
    assert_eq!(health(level), 60);
    level.land_hurt_for_test(B, 0);
    assert_eq!(health(level), 60);
    level.land_hurt_for_test(B, 100);
    assert!(health(level) <= 0, "health {}", health(level));
}

/// cod4-combat.md 16: over open ground, between `bg_fallDamageMinHeight` 128
/// and `MaxHeight` 300. By the plate the drop starts in a playerclip brush.
#[test]
fn a_drop_of_200_takes_its_share_of_max_health() {
    let Some(mut t) = Trio::new(&[("scr_player_maxhealth", "100")]) else {
        return;
    };
    t.place([(A_SPOT, -90.0), (B_SPOT, -90.0), (IN_ROOM, 90.0)]);
    const FLOOR: f32 = 264.125;
    let eye = 200.0 + t.level().pm_state(B).unwrap().view_height_current - 1.0;
    t.level()
        .set_view_pos(B, [-1400.0, 1200.0, FLOOR + eye], [0.0, -90.0, 0.0]);
    let before = t.level().rt.client_vitals(B).health;
    let pain =
        vcod_cod4::pmove::ev::LANDING_PAIN_FIRST..=vcod_cod4::pmove::ev::LANDING_PAIN_FIRST + 28;
    let mut landing = None;
    for _ in 0..40 {
        let seq = t.level().pm_state(B).unwrap().event_sequence;
        let t0 = t.sv.core.sv_time_ms;
        t.run_to(t0 + FRAME_MS);
        let ps = t.level().pm_state(B).unwrap();
        landing = landing.or_else(|| {
            (seq..ps.event_sequence)
                .map(|k| (k & 3) as usize)
                .find(|&k| pain.contains(&ps.events[k]))
                .map(|k| (ps.event_parms[k] as i32, ps.origin.z))
        });
    }
    let (parm, z) = landing.expect("a painful landing");
    assert!((z - FLOOR).abs() < 1.0, "landed at {z}");
    assert!((30..60).contains(&parm), "percent {parm}");
    let lost = before - t.level().rt.client_vitals(B).health;
    assert_eq!(
        Some(lost),
        crate::game::cod4::combat::fall_damage(parm, 100),
        "percent {parm}"
    );
}

/// North along x 207, with perks, weapons, penetration off and a leg begun past
/// the plate.
#[test]
fn rounds_through_the_plate_and_two_bodies() {
    let Some(mut t) = Trio::new(&[("scr_player_maxhealth", "100")]) else {
        return;
    };
    t.place([(A_SPOT, -90.0), (B_SPOT, -90.0), (IN_ROOM, 90.0)]);
    let mut got = Vec::new();
    let north = |z: f32| (Vec3::new(207.0, 2250.0, z), Vec3::new(207.0, 3200.0, z));
    for (name, weapon, perks, (start, end)) in [
        ("m16 chest", "m16_mp", 0, north(270.0)),
        ("m16 head", "m16_mp", 0, north(286.0)),
        ("m16 deep", "m16_mp", 0x20, north(270.0)),
        ("m40a3", "m40a3_mp", 0, north(270.0)),
        ("m40a3 deep", "m40a3_mp", 0x20, north(270.0)),
        ("beretta", "beretta_mp", 0, north(270.0)),
        ("mp5", "mp5_mp", 0, north(270.0)),
        (
            "m16 past plate",
            "m16_mp",
            0,
            (
                Vec3::new(207.0, 2340.0, 270.0),
                Vec3::new(207.0, 3200.0, 270.0),
            ),
        ),
        (
            "m16 short",
            "m16_mp",
            0,
            (
                Vec3::new(207.0, 2250.0, 270.0),
                Vec3::new(207.0, 2390.0, 270.0),
            ),
        ),
        (
            "m16 into plate",
            "m16_mp",
            0,
            (
                Vec3::new(207.0, 2250.0, 270.0),
                Vec3::new(207.0, 2334.0, 270.0),
            ),
        ),
        (
            "m16 ceiling",
            "m16_mp",
            0,
            (
                Vec3::new(207.0, 2300.0, 296.0),
                Vec3::new(207.0, 2300.0, 900.0),
            ),
        ),
        (
            "m16 graze",
            "m16_mp",
            0,
            (
                Vec3::new(207.0, 2331.0, 296.0),
                Vec3::new(1207.0, 2431.0, 296.0),
            ),
        ),
        (
            "m16 south",
            "m16_mp",
            0,
            (
                Vec3::new(207.0, 1860.0, 296.0),
                Vec3::new(207.0, 1500.0, 296.0),
            ),
        ),
    ] {
        let lost = t.losses(|l| {
            l.rt.host.cod4_mut().clients[SHOOTER].perks = perks;
            l.fire_round_for_test(SHOOTER, weapon, start, end);
            l.rt.host.cod4_mut().clients[SHOOTER].perks = 0;
        });
        got.push((name, lost));
    }
    t.level()
        .rt
        .host
        .cvars
        .set("bullet_penetrationEnabled", "0");
    for (name, (start, end)) in [
        ("off m16", north(270.0)),
        (
            "off m16 past plate",
            (
                Vec3::new(207.0, 2340.0, 270.0),
                Vec3::new(207.0, 3200.0, 270.0),
            ),
        ),
    ] {
        let lost = t.losses(|l| l.fire_round_for_test(SHOOTER, "m16_mp", start, end));
        got.push((name, lost));
    }
    // A teammate in the way under no friendly fire stops an extended
    // round: B (allies) fires south through A.
    let lost = t.losses(|l| {
        l.fire_round_for_test(
            B,
            "m16_mp",
            Vec3::new(207.0, 2490.0, 270.0),
            Vec3::new(207.0, 2340.0, 270.0),
        );
    });
    got.push(("off team", lost));
    // `_globallogic.gsc`'s `sessionteam` in a mode without teams.
    for s in [A, B, SHOOTER] {
        t.level().rt.set_client_team_for_test(s, "none");
    }
    let lost = t.losses(|l| {
        l.fire_round_for_test(
            SHOOTER,
            "m16_mp",
            Vec3::new(207.0, 2340.0, 270.0),
            Vec3::new(207.0, 3200.0, 270.0),
        );
    });
    got.push(("off no teams", lost));
    // What A and B lost; the shooter never loses.
    let want = [
        ("m16 chest", [31, 17]),
        ("m16 head", [31, 33]),
        ("m16 deep", [35, 28]),
        ("m40a3", [60, 35]),
        ("m40a3 deep", [68, 56]),
        ("beretta", [25, 4]),
        ("mp5", [25, 4]),
        ("m16 past plate", [40, 26]),
        ("m16 short", [31, 0]),
        ("m16 into plate", [0, 0]),
        ("m16 ceiling", [0, 0]),
        ("m16 graze", [0, 0]),
        ("m16 south", [0, 0]),
        ("off m16", [0, 0]),
        ("off m16 past plate", [40, 20]),
        ("off team", [0, 0]),
        ("off no teams", [40, 20]),
    ];
    assert_eq!(got.len(), want.len());
    for ((name, lost), (of, [a, b])) in got.into_iter().zip(want) {
        assert_eq!((name, lost), (of, [a, b, 0]), "{of}");
    }
}

/// cod4-combat.md 10.4: 1.7's arithmetic keeps the ends and the point until one
/// store.
#[test]
fn melee_swings_hit_miss_and_pass_behind() {
    let Some(mut t) = Trio::new(&[]) else {
        return;
    };
    let far = ([207.0, 2100.0, 296.0], 0.0);
    for (name, a, shooter, want) in [
        (
            "ahead",
            ([207.0, 2290.0, 296.0], -90.0),
            (IN_ROOM, 90.0),
            Some((35, 0)),
        ),
        (
            "side",
            ([222.0, 2300.0, 296.0], -90.0),
            (IN_ROOM, 90.0),
            Some((35, 0)),
        ),
        (
            "edge",
            ([229.0, 2305.0, 296.0], -90.0),
            (IN_ROOM, 90.0),
            None,
        ),
        (
            "edge near",
            ([226.0, 2290.0, 296.0], -90.0),
            (IN_ROOM, 90.0),
            None,
        ),
        (
            "far right",
            ([233.0, 2300.0, 296.0], -90.0),
            (IN_ROOM, 90.0),
            None,
        ),
        (
            "far ahead",
            ([207.0, 2318.0, 296.0], -90.0),
            (IN_ROOM, 90.0),
            Some((35, 0)),
        ),
        (
            "reach 2322",
            ([207.0, 2322.0, 296.0], -90.0),
            (IN_ROOM, 90.0),
            Some((35, 0)),
        ),
        (
            "reach 2326",
            ([207.0, 2326.0, 296.0], -90.0),
            (IN_ROOM, 90.0),
            None,
        ),
        (
            "reach right",
            ([219.0, 2316.0, 296.0], -90.0),
            (IN_ROOM, 90.0),
            None,
        ),
        // Only the lower cross trace, corner 3 to 4, meets the arm.
        (
            "cross",
            ([217.0, 2324.0, 296.0], -90.0),
            (IN_ROOM, 90.0),
            None,
        ),
        (
            "turned",
            ([207.0, 2290.0, 296.0], 0.0),
            (IN_ROOM, 90.0),
            Some((35, 0)),
        ),
        (
            "behind",
            ([207.0, 2240.0, 296.0], 90.0),
            ([207.0, 2280.0, 296.0], 90.0),
            Some((36, 1022)),
        ),
        (
            "plate",
            far,
            ([207.0, 2280.0, 296.0], 90.0),
            Some((36, 1022)),
        ),
        ("nothing", far, (IN_ROOM, 90.0), None),
    ] {
        t.place([a, ([150.0, 2150.0, 296.0], 0.0), shooter]);
        let temps_before: Vec<u32> = t.level().rt.temp_entities().map(|(n, _)| n).collect();
        let mut temps = Vec::new();
        let lost = t.losses(|l| {
            l.fire_melee_for_test(SHOOTER);
            temps = (l.rt.temp_entities())
                .filter(|(n, te)| !temps_before.contains(n) && matches!(te.event, 35 | 36))
                .map(|(_, te)| (te.event, te.other))
                .collect();
        });
        assert_eq!(temps, Vec::from_iter(want), "{name}: the melee event");
        let hit = matches!(want, Some((35, _)));
        let dead = if hit { lost[A] >= 100 } else { lost[A] == 0 };
        assert!(dead, "{name}: lost {lost:?}");
        assert_eq!((lost[B], lost[SHOOTER]), (0, 0), "{name}");
    }
}

/// With a knockback-proof `eFlags`, a running `pm_time`, no knockback, a kill,
/// no direction, and `g_knockback` off its default.
#[test]
fn damage_playerstate_by_stance_and_flags() {
    let Some(mut t) = Trio::new(&[]) else {
        return;
    };
    t.place([(A_SPOT, -90.0), (B_SPOT, -90.0), (IN_ROOM, 90.0)]);
    let mut got = Vec::new();
    let dir = Some([0.6f32, 0.8, 0.0]);
    use vcod_cod4::pmove::pmf;
    for (name, damage, dflags, flags, e_flags, pm_time, fatal, dir, knock) in [
        ("stand", 40, 0, 0, 0, 0, false, dir, ""),
        ("stand big", 300, 0, 0, 0, 0, false, dir, ""),
        ("stand small", 3, 0, 0, 0, 0, false, dir, ""),
        ("crouch", 40, 0, pmf::DUCKED, 0, 0, false, dir, ""),
        ("prone", 40, 0, pmf::PRONE, 0, 0, false, dir, ""),
        ("prone big", 300, 0, pmf::PRONE, 0, 0, false, dir, ""),
        ("eflags 0x100", 40, 0, 0, 0x100, 0, false, dir, ""),
        ("eflags 0x200", 40, 0, 0, 0x200, 0, false, dir, ""),
        ("pm_time", 40, 0, 0, 0, 77, false, dir, ""),
        ("no knockback", 40, 4, 0, 0, 0, false, dir, ""),
        ("no dir", 40, 0, 0, 0, 0, false, None, ""),
        ("g_knockback 500", 40, 0, 0, 0, 0, false, dir, "500"),
        (
            "down dir",
            25,
            0,
            0,
            0,
            0,
            false,
            Some([0.0, -0.6, -0.8]),
            "",
        ),
        ("fatal", 40, 0, 0, 0, 0, true, dir, ""),
    ] {
        let l = t.level();
        l.heal_for_test(A);
        match knock {
            "" => l.rt.host.cvars.set("g_knockback", "1000"),
            k => l.rt.host.cvars.set("g_knockback", k),
        }
        {
            let p = l.players[A].as_mut().unwrap();
            set(&mut p.ps, "velocity[0]", 0);
            set(&mut p.ps, "velocity[1]", 0);
            set(&mut p.ps, "velocity[2]", 0);
            set(&mut p.ps, "pm_flags", flags);
            set(&mut p.ps, "eFlags", e_flags);
            set(&mut p.ps, "pm_time", pm_time);
            set(&mut p.ps, "damageTimer", 0);
            // The cmds' pmove widens it between rows.
            set(&mut p.ps, "aimSpreadScale", 0);
        }
        l.rt.host.cod4_mut().damage_ops.push(Damage4 {
            slot: A,
            damage,
            dflags,
            dir,
            fatal,
            attacker: Some(SHOOTER),
            death: None,
            dead_yaw: None,
        });
        l.apply_damage_ops_for_test();
        let ps = &l.players[A].as_ref().unwrap().ps;
        let push =
            ["velocity[0]", "velocity[1]", "velocity[2]"].map(|n| f32::from_bits(word(ps, n)));
        let [pm_time, pm_flags, timer, pm_type] =
            ["pm_time", "pm_flags", "damageTimer", "pm_type"].map(|n| word(ps, n));
        assert_eq!(pm_type, if fatal { 7 } else { 0 }, "{name}: pm_type");
        // A dead one keeps its pm_type for the end frame, the feedback skips it.
        l.damage_feedback_for_test(A);
        let ps = &l.players[A].as_ref().unwrap().ps;
        let feedback = ["damageCount", "damagePitch", "damageYaw"].map(|n| word(ps, n));
        let spread = f32::from_bits(word(ps, "aimSpreadScale"));
        assert_eq!(spread, feedback[0] as f32, "{name}: aimSpreadScale");
        got.push((name, push, pm_time, pm_flags, timer, feedback));
        // Back to playing for the next row.
        let p = l.players[A].as_mut().unwrap();
        set(&mut p.ps, "pm_type", 0);
        set(&mut p.ps, "pm_flags", 0);
        set(&mut p.ps, "eFlags", 0);
        let t2 = t.sv.core.sv_time_ms + 600;
        t.run_to(t2);
    }
    t.level().rt.host.cvars.set("g_knockback", "1000");
    // Push, `pm_time`, `pm_flags`, `damageTimer`, and the feedback's
    // `damageCount`, `damagePitch`, `damageYaw`.
    #[rustfmt::skip]
    let want = [
        ("stand", [28.8, 38.4, 0.0], 50, 0x100, 750, [3, 0, 37]),
        ("stand big", [144.0, 192.0, 0.0], 120, 0x100, 750, [27, 0, 37]),
        ("stand small", [0.0; 3], 0, 0x0, 300, [0, 0, 37]),
        ("crouch", [14.4, 19.2, 0.0], 50, 0x102, 750, [3, 0, 37]),
        ("prone", [0.0; 3], 0, 0x1, 750, [3, 0, 37]),
        ("prone big", [14.4, 19.2, 0.0], 50, 0x101, 750, [27, 0, 37]),
        ("eflags 0x100", [0.0; 3], 0, 0x0, 750, [3, 0, 37]),
        ("eflags 0x200", [0.0; 3], 0, 0x0, 750, [3, 0, 37]),
        ("pm_time", [28.8, 38.4, 0.0], 77, 0x0, 750, [3, 0, 37]),
        ("no knockback", [0.0; 3], 0, 0x0, 750, [3, 0, 37]),
        ("no dir", [0.0; 3], 50, 0x100, 750, [3, 255, 255]),
        ("g_knockback 500", [14.4, 19.2, 0.0], 50, 0x100, 750, [3, 0, 37]),
        ("down dir", [0.0, -16.8, -22.4], 50, 0x100, 750, [2, 37, 192]),
        ("fatal", [28.8, 38.4, 0.0], 50, 0x100, 750, [0, 37, 192]),
    ];
    assert_eq!(got.len(), want.len());
    for ((name, push, pm_time, flags, timer, feedback), want) in got.into_iter().zip(want) {
        let (of, to, time, flag, ms, shown) = want;
        assert!(
            Vec3::from(push).distance(Vec3::from(to)) < 0.001,
            "{of}: push {push:?}, not {to:?}"
        );
        assert_eq!(
            (name, pm_time, flags, timer, feedback),
            (of, time, flag, ms, shown),
            "{of}"
        );
    }
}

/// `player_dmgtimer_timePerPoint` and `_maxTime`: each product truncated, the sum capped; a
/// kill on a linked body (`pm_type` 1) leaves 8 (cod4-combat.md 4).
#[test]
fn damage_reads_the_dmgtimer_dvars_and_links_the_dead() {
    let Some(mut t) = Trio::new(&[]) else {
        return;
    };
    t.place([(A_SPOT, -90.0), (B_SPOT, -90.0), (IN_ROOM, 90.0)]);
    let mut log = Vec::new();
    for (per_point, max_time, damage, before, pm_type, fatal) in [
        ("100", "750", 3, 0, 0, false),
        ("7.5", "400.9", 3, 0, 0, false),
        ("7.5", "400.9", 3, 390, 0, false),
        ("7.5", "400.9", 40, 100, 0, false),
        ("100", "750", 40, 0, 1, true),
        ("100", "750", 40, 0, 0, true),
    ] {
        let l = t.level();
        l.heal_for_test(A);
        l.rt.host
            .cvars
            .set("player_dmgtimer_timePerPoint", per_point);
        l.rt.host.cvars.set("player_dmgtimer_maxTime", max_time);
        {
            let p = l.players[A].as_mut().unwrap();
            set(&mut p.ps, "damageTimer", before);
            set(&mut p.ps, "pm_type", pm_type);
        }
        l.rt.host.cod4_mut().damage_ops.push(Damage4 {
            slot: A,
            damage,
            dflags: 4,
            dir: None,
            fatal,
            attacker: Some(SHOOTER),
            death: None,
            dead_yaw: None,
        });
        l.apply_damage_ops_for_test();
        let ps = &l.players[A].as_ref().unwrap().ps;
        log.push((
            word(ps, "damageTimer"),
            word(ps, "damageDuration"),
            word(ps, "pm_type"),
        ));
        let p = l.players[A].as_mut().unwrap();
        set(&mut p.ps, "pm_type", 0);
        let t2 = t.sv.core.sv_time_ms + 600;
        t.run_to(t2);
    }
    let l = t.level();
    l.rt.host.cvars.set("player_dmgtimer_timePerPoint", "100");
    l.rt.host.cvars.set("player_dmgtimer_maxTime", "750");
    assert_eq!(
        log,
        [
            (300, 300, 0),
            (22, 22, 0),
            (400, 400, 0),
            (400, 400, 0),
            (750, 750, 8),
            (750, 750, 7),
        ]
    );
}

/// Yaw -1.2 from 0.7 degrees below packs as 255 both; the bots still read it.
#[test]
fn a_direction_that_packs_as_none_keeps_its_direction() {
    let Some(mut t) = Trio::new(&[]) else {
        return;
    };
    t.level().rt.host.cvars.set("bg_viewKickMin", "7");
    let next = t.sv.core.sv_time_ms + 50;
    t.run_to(next);
    let l = t.level();
    let dir = [0.9997134f32, -0.02088902, 0.01170162];
    for (from, want) in [(Some(dir), Some(Vec3::from(dir))), (None, None)] {
        l.heal_for_test(A);
        l.rt.host.cod4_mut().damage_ops.push(Damage4 {
            slot: A,
            damage: 40,
            dflags: 0,
            dir: from,
            fatal: false,
            attacker: Some(SHOOTER),
            death: None,
            dead_yaw: None,
        });
        l.apply_damage_ops_for_test();
        let kick = l.damage_feedback_for_test(A);
        assert!((kick.pitch.hypot(kick.roll) - 7.0).abs() < 1e-3, "{kick:?}");
        let ps = &l.players[A].as_ref().unwrap().ps;
        assert_eq!((word(ps, "damagePitch"), word(ps, "damageYaw")), (255, 255));
        let got = l.hit_dir(A);
        assert_eq!(got.is_some(), want.is_some());
        if let (Some(got), Some(want)) = (got, want) {
            assert!(got.dot(want) > 0.9999, "{got} against {want}");
        }
    }
}

/// A playerstate word by its field name, and its write.
fn word(ps: &vcod_cod4::net::delta::PlayerState, name: &str) -> u32 {
    ps.get(name).unwrap_or_else(|| panic!("no field {name}"))
}

fn set(ps: &mut vcod_cod4::net::delta::PlayerState, name: &str, v: u32) {
    let f = vcod_cod4::net::fields::PLAYER_STATE
        .iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("no field {name}"));
    ps.words[f.word()] = v;
}
