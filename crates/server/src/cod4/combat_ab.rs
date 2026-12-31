//! The kill capture (`play-1.7-kill-target.txt`, `-shooter.txt`,
//! cod4-netfields.md 10) on ours: both clients join in process on retail's
//! level clock as `wire_ab`'s do and send their captures' own cmds. The
//! shooter's weapon playerstate, the target's damage feedback and death, the
//! corpse, the dropped rifle, the obituary and the killcam window are compared
//! snapshot by snapshot (cod4-combat.md 8); [`GAPS`] is what still differs.
//! `COMBAT_REPORT=1` prints every row.

use std::collections::VecDeque;
use std::sync::OnceLock;

use vcod_cod4::net::capture::Line;
use vcod_cod4::net::parse::Snapshot;

use super::test_harness::*;
use super::*;
use vcod_common::text::latin1;

/// Each tolerated row (a prefix of the report line) and why, by
/// cod4-combat.md's section.
const GAPS: &[(&str, &str)] = &[];

/// The two clients against `Cod4Server` to [`RUN_MS`], played once: the run is deterministic.
/// Each probe's lines and the script aborts.
fn kill_run(install: &vcod_cod4::install::Install) -> &'static (Vec<Vec<Line>>, Vec<String>) {
    static RUN: OnceLock<(Vec<Vec<Line>>, Vec<String>)> = OnceLock::new();
    RUN.get_or_init(|| {
        let cs0 = latin1(side(&kill("target")).gs.configstring(0));
        let (probes, aborts) = ours_with(install, &cs0, None, &[]);
        (probes.into_iter().map(|p| p.lines).collect(), aborts)
    })
}

/// The kill pair to [`RUN_MS`], the shooter's cmds `shooter`'s when given.
fn ours_with(
    install: &vcod_cod4::install::Install,
    retail_cs0: &str,
    shooter: Option<VecDeque<(i32, Vec<UserCmd>)>>,
    target_extra: &[(i32, &'static str)],
) -> (Vec<Probe>, Vec<String>) {
    let (probes, aborts, _) = ours_hooked(
        install,
        retail_cs0,
        shooter,
        target_extra,
        &mut |_, _, _| {},
    );
    (probes, aborts)
}

/// The shooter's weapon words, compared from its `setviewpos` on.
const SHOOTER_FIELDS: &[&str] = &[
    "weapon",
    "weaponstate",
    "weaponTime",
    "weaponDelay",
    "weaponShotCount",
    "weapAnim",
    "fWeaponPosFrac",
    "aimSpreadScale",
    "eventSequence",
];

/// The target's damage words up to its death.
const TARGET_FIELDS: &[&str] = &[
    "damageEvent",
    "damageCount",
    "damageYaw",
    "damagePitch",
    "damageTimer",
    "pm_type",
    "pm_time",
    "weapon",
];

fn at(s: &Side, t: i32) -> Option<&Snapshot> {
    s.snaps.iter().find(|f| f.server_time.raw() == t)
}

/// The entities of `t`'s snapshot with `etype`, as (number, the field).
fn of_type(f: &Snapshot, etype: u32, field: &str) -> Vec<(u32, u32)> {
    f.entities
        .iter()
        .filter(|e| e.etype() == etype)
        .map(|e| {
            let w = vcod_cod4::net::delta::EntityState::table(etype)
                .iter()
                .find(|t| t.name == field)
                .map_or(0, |t| e.0[t.word()]);
            (e.number(), w)
        })
        .collect()
}

/// Every compared row that differs, as one line each.
fn diffs(rt: &Side, rs: &Side, ot: &Side, os: &Side) -> Vec<String> {
    let mut out = Vec::new();
    let word = |f: &Snapshot, n: &str| f.ps.get(n).unwrap_or(0);
    // The shooter's weapon half, every snapshot from its teleport.
    for r in rs.snaps.iter().filter(|f| f.server_time.raw() >= 47_550) {
        let Some(o) = at(os, r.server_time.raw()) else {
            out.push(format!(
                "shooter {}: no snapshot of ours",
                r.server_time.raw()
            ));
            continue;
        };
        for n in SHOOTER_FIELDS {
            let (a, b) = (word(o, n), word(r, n));
            if a != b {
                out.push(format!(
                    "shooter {n} {}: ours {a:#x} retail {b:#x}",
                    r.server_time.raw()
                ));
            }
        }
    }
    // The target's damage, health and death, to its respawn.
    for r in rt
        .snaps
        .iter()
        .filter(|f| (47_500..=48_400).contains(&f.server_time.raw()))
    {
        let Some(o) = at(ot, r.server_time.raw()) else {
            out.push(format!(
                "target {}: no snapshot of ours",
                r.server_time.raw()
            ));
            continue;
        };
        for n in TARGET_FIELDS {
            let (a, b) = (word(o, n), word(r, n));
            if a != b {
                out.push(format!(
                    "target {n} {}: ours {a:#x} retail {b:#x}",
                    r.server_time.raw()
                ));
            }
        }
        if o.ps.stats[0] != r.ps.stats[0] {
            out.push(format!(
                "target health {}: ours {} retail {}",
                r.server_time.raw(),
                o.ps.stats[0],
                r.ps.stats[0]
            ));
        }
        // The flesh event (17 + 43), the corpse (2), the item (3) and the
        // obituary (17 + 66) by their fields, numbers aside.
        for (etype, field) in [
            (60, "eventParm"),
            (2, "clientNum"),
            (2, "legsAnim"),
            (2, "torsoAnim"),
            (2, "lerp.eFlags"),
            (2, "lerp.pos.trType"),
            (2, "groundEntityNum"),
            (3, "index"),
            (83, "eventParm"),
        ] {
            let (a, b) = (of_type(o, etype, field), of_type(r, etype, field));
            let vals = |v: &[(u32, u32)]| v.iter().map(|x| x.1).collect::<Vec<_>>();
            if vals(&a) != vals(&b) {
                out.push(format!(
                    "target entity type {etype} {field} {}: ours {a:?} retail {b:?}",
                    r.server_time.raw()
                ));
            } else if a.iter().map(|x| x.0).ne(b.iter().map(|x| x.0)) {
                out.push(format!(
                    "target entity type {etype} number {}: ours {a:?} retail {b:?}",
                    r.server_time.raw()
                ));
            }
        }
    }
    // The shooter's view of the rounds: `EV_BULLET_HIT` (17 + 41).
    for r in rs
        .snaps
        .iter()
        .filter(|f| (47_900..=48_100).contains(&f.server_time.raw()))
    {
        if let Some(o) = at(os, r.server_time.raw()) {
            let (a, b) = (of_type(o, 58, "eventParm"), of_type(r, 58, "eventParm"));
            if a.iter().map(|x| x.1).ne(b.iter().map(|x| x.1)) {
                out.push(format!(
                    "shooter bullet hit {}: ours {a:?} retail {b:?}",
                    r.server_time.raw()
                ));
            }
        }
    }
    // The killcam: the first snapshot that views the shooter, its look
    // back and its `commandTime`, shifted to the frame's (cod4-combat.md 7).
    let killcam = |s: &Side| {
        s.snaps
            .iter()
            .find(|f| f.server_time.raw() > 48_000 && f.ps.get("clientNum") == Some(1))
            .map(|f| {
                (
                    f.server_time.raw(),
                    f.ps.get("deltaTime").unwrap_or(0),
                    f.ps.get("commandTime").unwrap_or(0),
                )
            })
    };
    let (a, b) = (killcam(ot), killcam(rt));
    if a != b {
        out.push(format!("target killcam: ours {a:?} retail {b:?}"));
    }
    // The killcam's world: the players and corpses each killcam frame
    // carries, by number and type (the archive's, not the live one).
    let bodies = |f: &Snapshot| {
        f.entities
            .iter()
            .filter(|e| matches!(e.etype(), 1 | 2))
            .map(|e| (e.number(), e.etype()))
            .collect::<Vec<_>>()
    };
    for r in rt
        .snaps
        .iter()
        .filter(|f| f.server_time.raw() > 48_000 && f.ps.get("clientNum") == Some(1))
    {
        if let Some(o) = at(ot, r.server_time.raw())
            && bodies(o) != bodies(r)
        {
            out.push(format!(
                "target killcam bodies {}: ours {:?} retail {:?}",
                r.server_time.raw(),
                bodies(o),
                bodies(r)
            ));
        }
    }
    out
}

#[test]
fn cod4_combat_ab() {
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    let (rt, rs) = (side(&kill("target")), side(&kill("shooter")));
    let (lines, aborts) = kill_run(&install);
    for a in aborts {
        eprintln!("script error: {a}");
    }
    for l in lines {
        super::join_tests::reencodes(l);
    }
    let (ot, os) = (side(&lines[0]), side(&lines[1]));
    let all = diffs(&rt, &rs, &ot, &os);
    let report = std::env::var_os("COMBAT_REPORT").is_some();
    let gap = |d: &str| GAPS.iter().find(|(g, _)| d.starts_with(g));
    let mut unexplained = Vec::new();
    for d in &all {
        match gap(d) {
            Some((_, why)) if report => eprintln!("  {d} (gap: {why})"),
            Some(_) => {}
            None => {
                if report {
                    eprintln!("  {d}");
                }
                unexplained.push(d.clone());
            }
        }
    }
    eprintln!(
        "cod4_combat_ab: {} rows differ, {} outside GAPS",
        all.len(),
        unexplained.len()
    );
    assert!(
        unexplained.is_empty(),
        "rows outside GAPS:\n{}",
        unexplained.join("\n")
    );
    // A row no difference matches is a gap closed: it goes.
    let unused: Vec<&str> = GAPS
        .iter()
        .filter(|(g, _)| !all.iter().any(|d| d.starts_with(g)))
        .map(|(g, _)| *g)
        .collect();
    assert!(unused.is_empty(), "GAPS rows matching nothing: {unused:?}");
}

/// As `play::cod4_input` sends them: the sight key 0x800, the attack key 1, and
/// the held pistol's weapon byte (cod4-combat.md 2).
#[test]
fn the_sight_the_trigger_and_a_switch_drive_the_weapon() {
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    let rt = side(&kill("target"));
    let cs0 = latin1(rt.gs.configstring(0));
    // `assault_mp,0`: the M16 is 27, the Beretta 11 (cod4-gsc.md 7).
    let phase = |t: i32| {
        if t < 47_500 {
            (0, 27)
        } else if t < 48_500 {
            (0x800, 27)
        } else if t < 49_500 {
            (0x801, 27)
        } else if t < 50_500 {
            (0, 27)
        } else {
            (0, 11)
        }
    };
    let cmds: VecDeque<(i32, Vec<UserCmd>)> = (SHOOTER_SPAWN_MS / FRAME_MS + 1..53_000 / FRAME_MS)
        .map(|k| {
            let t = k * FRAME_MS;
            let (buttons, weapon) = phase(t);
            let c = UserCmd {
                server_time: t - 40,
                buttons,
                weapon,
                offhand: 40,
                ..Default::default()
            };
            (t - FRAME_MS, vec![c])
        })
        .collect();
    let (probes, _) = ours_with(&install, &cs0, Some(cmds), &[]);
    let os = side(&probes[1].lines);
    let w = |t: i32, n: &str| at(&os, t).and_then(|f| f.ps.get(n));
    let clip = |t: i32| at(&os, t).map(|f| f.ps.ammoclip[27]);
    assert_eq!(
        w(48_400, "fWeaponPosFrac"),
        Some(1.0f32.to_bits()),
        "sighted"
    );
    assert_ne!(w(48_400, "pm_flags").unwrap() & 0x10, 0, "PMF_SIGHT");
    let fired = os
        .snaps
        .iter()
        .filter(|f| (48_500..49_600).contains(&f.server_time.raw()))
        .any(|f| (0..4).any(|k| f.ps.get(&format!("events[{k}]")) == Some(26)));
    assert!(fired, "EV_FIRE_WEAPON");
    assert!(
        clip(49_600) < clip(48_400),
        "rounds left the clip: {:?} {:?}",
        clip(48_400),
        clip(49_600)
    );
    assert_eq!(w(52_900, "weapon"), Some(11), "the pistol came up");
    eprintln!(
        "sight {:?}, clip {:?} -> {:?}, weapon at 52900 {:?}",
        w(48_400, "fWeaponPosFrac").map(f32::from_bits),
        clip(48_400),
        clip(49_600),
        w(52_900, "weapon")
    );
}

/// Against `play-1.7-score-target.txt`'s twelve replies (cod4-hud.md 7), word
/// for word but the pings.
#[test]
fn the_score_command_answers_as_retail() {
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    let rt = side(&kill("target"));
    let cs0 = latin1(rt.gs.configstring(0));
    // The capture's requests, by the server time of the snapshot before
    // each, past its first snapshot.
    let score = retail("score-target");
    let mut s = vcod_cod4::net::capture::Session::new();
    let (mut first, mut last, mut asks, mut replies) = (None, 0, Vec::new(), Vec::new());
    for l in score.iter().filter(|l| l.dir != "auth") {
        match s.feed(l) {
            Ok(Some(vcod_cod4::net::capture::Item::Client { msg, .. })) => {
                for op in &msg.ops {
                    if let vcod_cod4::net::clmsg::ClOp::Command { text, .. } = op
                        && text.as_slice() == b"score"
                        && !asks.contains(&(last - first.unwrap_or(last)))
                    {
                        asks.push(last - first.unwrap_or(last));
                    }
                }
            }
            Ok(Some(vcod_cod4::net::capture::Item::Server { parsed, .. })) => {
                for op in &parsed.ops {
                    match op {
                        vcod_cod4::net::parse::Op::Snapshot(i) => {
                            last = s.client.snapshots[*i].server_time.raw();
                            first.get_or_insert(last);
                        }
                        vcod_cod4::net::parse::Op::ServerCommand { text, .. }
                            if text.starts_with(b"b ") =>
                        {
                            let t = latin1(text);
                            if !replies.contains(&t) {
                                replies.push(t);
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    assert_eq!(asks.len(), 12, "the capture's requests");
    let extra: Vec<(i32, &'static str)> = asks.iter().map(|&t| (t + 50, "score")).collect();
    let (probes, _) = ours_with(&install, &cs0, None, &extra);
    let ot = side(&probes[0].lines);
    let ours: Vec<&String> = ot
        .commands
        .iter()
        .map(|(_, c)| c)
        .filter(|c| c.starts_with("b "))
        .collect();
    // Every word but each row's third (the ping).
    let masked = |t: &str| {
        t.split(' ')
            .enumerate()
            .map(|(i, w)| if i >= 5 && (i - 5) % 7 == 2 { "*" } else { w })
            .collect::<Vec<_>>()
            .join(" ")
    };
    // Reply 1 came before the score run's kill; the kill capture's shooter
    // killed 50 ms later into his run, so ours answers after it.
    const TIMING: &[usize] = &[1];
    let mut wrong = Vec::new();
    for (k, r) in replies.iter().enumerate() {
        let o = ours.get(k).map(|o| masked(o));
        if o.as_deref() != Some(masked(r).as_str()) && !TIMING.contains(&k) {
            wrong.push(format!("reply {k}: ours {o:?} retail {:?}", masked(r)));
        }
    }
    eprintln!(
        "score replies: ours {} retail {}, {} differ",
        ours.len(),
        replies.len(),
        wrong.len()
    );
    for w in &wrong {
        eprintln!("  {w}");
    }
    assert_eq!(ours.len(), replies.len(), "one reply a request");
    assert!(wrong.is_empty(), "replies differ:\n{}", wrong.join("\n"));
}

/// The shooter's cmd views the centre of the target's posed head box with the
/// sight up, then taps the trigger once.
#[test]
fn a_shot_at_the_head_scores_the_head() {
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    let rt = side(&kill("target"));
    let cs0 = latin1(rt.gs.configstring(0));
    let mut hook = |sv: &mut Cod4Server, probes: &mut [Probe], svs: i32| {
        if !(47_450..48_200).contains(&svs) {
            return;
        }
        let level = sv.game.level.as_mut().unwrap();
        let (Some(head), Some(ps)) = (level.hit_box_center(0, 2), level.pm_state(1)) else {
            return;
        };
        let eye = crate::game::cod4::combat::view_origin(&ps, &level.rules.bob, ps.command_time);
        let d = head - eye;
        let flat = (d.x * d.x + d.y * d.y).sqrt();
        let view = [-d.z.atan2(flat).to_degrees(), d.y.atan2(d.x).to_degrees()];
        let angles = vcod_cod4::net::conn::cmd_angles([view[0], view[1], 0.0], ps.delta_angles);
        let attack = if (47_800..47_850).contains(&svs) {
            1
        } else {
            0
        };
        let c = UserCmd {
            server_time: svs + 10,
            buttons: 0x800 | attack,
            weapon: 27,
            offhand: 40,
            angles,
            ..Default::default()
        };
        probes[1].replay.clear();
        probes[1].replay.push_back((svs, vec![c]));
    };
    let (_, _, sv) = ours_hooked(&install, &cs0, None, &[], &mut hook);
    let hits = &sv.game.level.as_ref().unwrap().combat_hits();
    eprintln!("hits: {hits:?}");
    let first = hits.iter().find(|h| h.0 == 1 && h.1 == 0).copied();
    assert_eq!(first.map(|h| h.2), Some(2), "{hits:?}");
}

/// `EV_MELEE_SWIPE`, then `EV_FIRE_MELEE` at `meleeDelay`, on a target 40 ahead
/// (cod4-combat.md 10.4).
#[test]
fn the_melee_key_swings_and_hits() {
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    let rt = side(&kill("target"));
    let cs0 = latin1(rt.gs.configstring(0));
    let mut events = Vec::new();
    let mut hook = |sv: &mut Cod4Server, probes: &mut [Probe], svs: i32| {
        if !(47_450..48_200).contains(&svs) {
            return;
        }
        let level = sv.game.level.as_mut().unwrap();
        let (Some(target), Some(ps)) = (level.pm_state(0), level.pm_state(1)) else {
            return;
        };
        events.extend((0..4).map(|k| ps.events[k]));
        let eye = crate::game::cod4::combat::view_origin(&ps, &level.rules.bob, ps.command_time);
        let d = target.origin + glam::Vec3::Z * 45.0 - eye;
        let flat = (d.x * d.x + d.y * d.y).sqrt();
        let view = [-d.z.atan2(flat).to_degrees(), d.y.atan2(d.x).to_degrees()];
        let angles = vcod_cod4::net::conn::cmd_angles([view[0], view[1], 0.0], ps.delta_angles);
        let melee = if (47_800..47_850).contains(&svs) {
            4
        } else {
            0
        };
        let c = UserCmd {
            server_time: svs + 10,
            buttons: melee,
            weapon: 27,
            offhand: 40,
            angles,
            ..Default::default()
        };
        probes[1].replay.clear();
        probes[1].replay.push_back((svs, vec![c]));
    };
    let (_, _, sv) = ours_hooked(
        &install,
        &cs0,
        None,
        &[(3600, "setviewpos 140 2146 296")],
        &mut hook,
    );
    let hits = sv.game.level.as_ref().unwrap().combat_hits();
    assert!(events.contains(&30), "EV_MELEE_SWIPE: {events:?}");
    assert!(events.contains(&31), "EV_FIRE_MELEE: {events:?}");
    assert!(hits.iter().any(|h| h.0 == 1 && h.1 == 0), "{hits:?}");
}

/// Under `sv_cheats`, before the shooter's first round. The corpse is
/// `ET_PLAYER_CORPSE`, the body queue from 64.
#[test]
fn the_kill_command_kills_its_sender() {
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    let rt = side(&kill("target"));
    let cs0 = latin1(rt.gs.configstring(0));
    let (probes, aborts) = ours_with(&install, &cs0, None, &[(3600, "kill")]);
    let ot = side(&probes[0].lines);
    let dead = ot
        .snaps
        .iter()
        .find(|f| f.server_time.raw() < 47_900 && f.ps.get("pm_type") == Some(7));
    assert!(dead.is_some(), "aborts {aborts:?}");
    let corpse = ot
        .snaps
        .iter()
        .flat_map(|f| f.entities.iter())
        .find(|e| e.etype() == 2)
        .copied();
    let legs = corpse.and_then(|e| {
        EntityState::table(2)
            .iter()
            .find(|f| f.name == "legsAnim")
            .map(|f| e.0[f.word()])
    });
    assert!(legs.is_some_and(|l| l & 0x1ff != 0), "{legs:?}");
}

/// `EV_ITEM_PICKUP` (9) with the stock and clip `dropWeaponForDeath` set
/// (cod4-combat.md 6).
#[test]
fn a_dropped_rifle_hands_its_ammo_over() {
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    let rt = side(&kill("target"));
    let cs0 = latin1(rt.gs.configstring(0));
    let mut before = None;
    let mut hook = |sv: &mut Cod4Server, _: &mut [Probe], svs: i32| {
        let level = sv.game.level.as_mut().unwrap();
        if svs == 49_000 {
            let at = level.items_at_rest().first().copied();
            let ps = level.pm_state(1).unwrap();
            before = Some(ps.ammo);
            // 10 units off the item, its box still over it: the rifle
            // lies against a wall, and a body on top of it starts in solid.
            if let Some(o) = at {
                level.set_view_pos(1, [o.x, o.y - 10.0, o.z + 61.0], [0.0; 3]);
            }
        }
    };
    let (probes, _, sv) = ours_hooked(&install, &cs0, None, &[], &mut hook);
    let level = sv.game.level.as_ref().unwrap();
    assert!(level.items_at_rest().is_empty(), "the item is still there");
    let os = side(&probes[1].lines);
    let got = os
        .snaps
        .iter()
        .filter(|f| (49_000..49_500).contains(&f.server_time.raw()))
        .any(|f| (0..4).any(|k| f.ps.get(&format!("events[{k}]")) == Some(9)));
    assert!(got, "EV_ITEM_PICKUP");
    let after = level.pm_state(1).unwrap().ammo;
    assert!(after.iter().sum::<i32>() > before.unwrap().iter().sum::<i32>());
}

/// `gl_m16_mp`, the M16's alt (cod4-combat.md 10.3), and where a script finds its grenade ahead of
/// the first move (10.2).
#[test]
fn the_grenade_launcher_fires_its_grenade() {
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    let rt = side(&kill("target"));
    let cs0 = latin1(rt.gs.configstring(0));
    let mut seen = Vec::new();
    let mut eye = glam::Vec3::ZERO;
    let mut hook = |sv: &mut Cod4Server, probes: &mut [Probe], svs: i32| {
        if !(47_450..49_000).contains(&svs) {
            return;
        }
        let level = sv.game.level.as_mut().unwrap();
        if svs == 47_450 {
            level.rt.install_for_test(
                "watch() {\n\
                     while (getEntArray(\"grenade\", \"classname\").size == 0) wait 0.05;\n\
                     level.thrown_at = getEntArray(\"grenade\", \"classname\")[0].origin;\n\
                 }\n",
            );
            let ent = level.rt.client_entity(1).unwrap();
            level.rt.start_thread_for_test(ent, "watch");
        }
        let Some(ps) = level.pm_state(1) else {
            return;
        };
        eye = ps.origin + glam::Vec3::Z * ps.view_height_current;
        let alt = level.rt.host.cod4().table.defs[27].alt as u8;
        for m in &level.rt.host.cod4().missiles {
            seen.push((m.weapon, m.pos.delta.length()));
        }
        let c = UserCmd {
            server_time: svs + 10,
            buttons: if (48_400..48_450).contains(&svs) {
                1
            } else {
                0
            },
            weapon: alt,
            offhand: 40,
            angles: vcod_cod4::net::conn::cmd_angles(
                [0.0, ps.view_angles[1], 0.0],
                ps.delta_angles,
            ),
            ..Default::default()
        };
        probes[1].replay.clear();
        probes[1].replay.push_back((svs, vec![c]));
    };
    let (_, _, mut sv) = ours_hooked(&install, &cs0, None, &[], &mut hook);
    let read = sv.game.level.as_mut().unwrap().rt.level_field("thrown_at");
    assert_eq!(read, vcod_gsc::Value::Vector(eye.to_array()));
    let alt = sv.game.level.as_ref().unwrap().rt.host.cod4().table.defs[27].alt as u32;
    assert!(alt != 0);
    // It strikes inside its 375-unit arming distance and bounces on as a
    // dud, slower.
    assert!(seen.iter().any(|m| m.0 == alt), "no launcher grenade");
}

/// cod4-combat.md 5.1: `pos` and `apos` types 1 and 0 turn 11 and 9 at the stock
/// `delayStartRagdoll`'s 0.2 s and `start_ragdoll`, live and in the killcam.
#[test]
fn the_corpse_turns_ragdoll_when_retails_did() {
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    let (rt, rs) = (side(&kill("target")), side(&kill("shooter")));
    let (lines, _) = kill_run(&install);
    let (ot, os) = (side(&lines[0]), side(&lines[1]));
    let changes = |s: &Side| {
        let mut out: Vec<(i32, Vec<u32>, Vec<u32>)> = Vec::new();
        for f in &s.snaps {
            let types = |n: &str| of_type(f, 2, n).iter().map(|x| x.1).collect::<Vec<_>>();
            let v = (types("lerp.pos.trType"), types("lerp.apos.trType"));
            if out.last().is_none_or(|l| (&l.1, &l.2) != (&v.0, &v.1)) {
                out.push((f.server_time.raw(), v.0, v.1));
            }
        }
        out
    };
    let ragdoll = (49_550, vec![11], vec![9]);
    assert!(changes(&rt).contains(&ragdoll), "{:?}", changes(&rt));
    assert_eq!(changes(&ot), changes(&rt), "target");
    assert_eq!(changes(&os), changes(&rs), "shooter");
}

/// cod4-combat.md 5.2: launched under gravity, landed by the corpse pass, then dragged by
/// its death anim's root motion until the move falls to a unit a frame.
#[test]
fn the_corpse_drifts_on_its_death_anim_as_on_retail() {
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    let rt = side(&kill("target"));
    let (lines, _) = kill_run(&install);
    let ot = side(&lines[0]);
    let path = |s: &Side| {
        let mut out: Vec<(i32, Vec<[i32; 3]>)> = Vec::new();
        for f in &s.snaps {
            let at = |k: usize| {
                of_type(f, 2, &format!("lerp.pos.trBase[{k}]"))
                    .iter()
                    .map(|x| f32::from_bits(x.1).round() as i32)
                    .collect::<Vec<_>>()
            };
            let (x, y, z) = (at(0), at(1), at(2));
            let v: Vec<[i32; 3]> = (0..x.len()).map(|i| [x[i], y[i], z[i]]).collect();
            if out.last().is_none_or(|l| l.1 != v) {
                out.push((f.server_time.raw(), v));
            }
        }
        out
    };
    let want = path(&rt);
    assert!(
        want.iter().any(|r| r.1 == vec![[214, 2310, 236]]),
        "{want:?}"
    );
    assert_eq!(path(&ot), want);
}

/// `killCamEntity`, 1023 for the stock -1 of a rifle kill (0x80a4a9b,
/// cod4-combat.md 7). The followed shooter's death sends the watcher the scoreboard (0x80b1cc0).
#[test]
fn a_killcam_entity_rides_the_killcam_playerstate() {
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    let rt = side(&kill("target"));
    let cs0 = latin1(rt.gs.configstring(0));
    let boards = |probe: &Probe| {
        let sent = side(&probe.lines).commands;
        sent.iter().filter(|(_, c)| c.starts_with("b ")).count()
    };
    let mut before = None;
    let mut hook = |sv: &mut Cod4Server, probes: &mut [Probe], svs: i32| {
        if svs >= 50_700 && before.is_none() {
            before = Some(boards(&probes[0]));
            probes[1].command("mr {sid} 8 spectator");
        }
        if svs >= 50_500 {
            let level = sv.game.level.as_mut().unwrap();
            level
                .rt
                .set_client_field_for_test(0, "killcamentity", vcod_gsc::Value::Int(70));
        }
    };
    let (probes, aborts, _) = ours_hooked(&install, &cs0, None, &[], &mut hook);
    assert!(aborts.is_empty(), "{aborts:?}");
    let ot = side(&probes[0].lines);
    let cam: Vec<(i32, u32)> = ot
        .snaps
        .iter()
        .filter(|f| f.server_time.raw() > 48_000 && f.ps.get("clientNum") == Some(1))
        .map(|f| (f.server_time.raw(), f.ps.get("killCamEntity").unwrap_or(0)))
        .collect();
    assert!(cam.iter().any(|c| c.0 < 50_500 && c.1 == 1023), "{cam:?}");
    assert!(cam.iter().any(|c| c.0 > 50_600 && c.1 == 70), "{cam:?}");
    // Retail's rifle killcam reads none.
    assert!(
        rt.snaps
            .iter()
            .filter(|f| f.server_time.raw() > 48_000 && f.ps.get("clientNum") == Some(1))
            .all(|f| f.ps.get("killCamEntity") == Some(1023))
    );
    assert_eq!(boards(&probes[0]), before.unwrap() + 1);
}
