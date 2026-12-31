//! Every CoD4 1.7 perk on ours (docs/research/cod4-gsc.md 7.4):
//! the kill pair's two clients (`test_harness::ours_set_up`), a perk set on
//! one side or a custom class built off its stats, an act, and the effect
//! asserted. Needs `COD4_DIR`.

use glam::Vec3;

use super::test_harness::{Probe, side};
use super::test_harness::{RUN_MS, kill, ours_set_up};
use super::*;

fn cs0() -> String {
    let rt = side(&kill("target"));
    vcod_common::text::latin1(rt.gs.configstring(0))
}

/// The view from `ps`'s eye toward `at` as a cmd's angles.
fn aim(ps: &vcod_cod4::pmove::PlayerState, at: Vec3) -> [u16; 3] {
    let eye = crate::game::cod4::combat::view_origin(ps, &Default::default(), ps.command_time);
    let d = at - eye;
    let flat = (d.x * d.x + d.y * d.y).sqrt();
    let view = [-d.z.atan2(flat).to_degrees(), d.y.atan2(d.x).to_degrees()];
    vcod_cod4::net::conn::cmd_angles([view[0], view[1], 0.0], ps.delta_angles)
}

/// `slot`'s cmd this tick: viewing `at` (or holding its view), `buttons`,
/// its own weapon and offhand.
fn hold(
    probes: &mut [Probe],
    slot: usize,
    ps: &vcod_cod4::pmove::PlayerState,
    at: Option<Vec3>,
    buttons: u32,
    svs: i32,
) {
    let angles = match at {
        Some(at) => aim(ps, at),
        None => aim(
            ps,
            crate::game::cod4::combat::view_origin(ps, &Default::default(), ps.command_time)
                + Vec3::X,
        ),
    };
    let c = UserCmd {
        server_time: svs + 10,
        buttons,
        weapon: ps.weapon as u8,
        offhand: ps.off_hand_index as u8,
        angles,
        ..Default::default()
    };
    probes[slot].replay.clear();
    probes[slot].replay.push_back((svs, vec![c]));
}

/// A perk's bit (`builtins::cod4_client::PERKS`).
fn bit(name: &str) -> u32 {
    let i = crate::game::builtins::cod4_client::PERKS
        .iter()
        .position(|p| *p == name)
        .unwrap();
    1 << i
}

/// The kill pair under `cvars`, both on the assault class, their perks replaced
/// by `perks` (target, shooter) from 47000 on, `act` run each tick from then
/// on to `until`. The server comes back.
fn with_perks(
    cvars: &[(&str, &str)],
    perks: [u32; 2],
    extra: &[(i32, &'static str)],
    until: i32,
    act: &mut dyn FnMut(&mut crate::game::cod4::level::Cod4Level, &mut [Probe], i32),
) -> Option<(Vec<Probe>, Vec<String>, Cod4Server)> {
    let install = vcod_cod4::testing::cod4_install()?;
    let mut hook = |sv: &mut Cod4Server, probes: &mut [Probe], svs: i32| {
        if svs < 47_000 {
            return;
        }
        let level = sv.game.level.as_mut().unwrap();
        for (s, p) in perks.iter().enumerate() {
            level.rt.host.cod4_mut().clients[s].perks = *p;
        }
        if let Some(ps) = level.pm_state(1) {
            hold(probes, 1, &ps, None, 0, svs);
        }
        act(level, probes, svs);
    };
    let classes = ["mr {sid} 15 assault_mp,0"; 2];
    Some(ours_set_up(
        &install,
        &cs0(),
        cvars,
        classes,
        None,
        extra,
        until,
        &mut hook,
    ))
}

/// The first drop of a health trace: what the first round (the M16 fires
/// a three-round burst, one round a frame) took.
fn first_drop(trace: &[i32]) -> i32 {
    let start = trace[0];
    trace.iter().find(|&&h| h != start).map_or(0, |h| start - h)
}

/// `perk_bulletDamage` adds 40 per cent, `perk_armorVest` takes 75 per cent of it, and both
/// together leave it (`_class.gsc`'s `cac_modified_damage`).
#[test]
fn stopping_power_and_juggernaut_scale_a_round() {
    let sp = bit("specialty_bulletdamage");
    let jugg = bit("specialty_armorvest");
    let cases = [[0, 0], [0, sp], [jugg, 0], [jugg, sp]];
    let mut traces = [const { Vec::new() }; 4];
    let mut hits = [0; 4];
    let mut act =
        |level: &mut crate::game::cod4::level::Cod4Level, probes: &mut [Probe], svs: i32| {
            let Some(k) = (0..cases.len()).find(|k| {
                let from = 47_450 + 1_000 * *k as i32;
                (from..from + 850).contains(&svs)
            }) else {
                return;
            };
            let t = svs - 1_000 * k as i32;
            for (s, p) in cases[k].iter().enumerate() {
                level.rt.host.cod4_mut().clients[s].perks = *p;
            }
            if t == 47_450 {
                hits[k] = level.combat_hits().len();
            }
            if t == 47_700 {
                level.heal_for_test(0);
            }
            let (Some(at), Some(ps)) = (level.hit_box_center(0, 4), level.pm_state(1)) else {
                return;
            };
            let fire = u32::from((47_800..47_850).contains(&t));
            hold(probes, 1, &ps, Some(at), 0x800 | fire, svs);
            if t >= 47_700 {
                traces[k].push(level.rt.client_vitals(0).health);
            }
        };
    let Some((_, aborts, sv)) = with_perks(&[], [0, 0], &[], 51_300, &mut act) else {
        return;
    };
    assert!(aborts.is_empty(), "{aborts:?}");
    let all = sv.game.level.as_ref().unwrap().combat_hits();
    for (k, &from) in hits.iter().enumerate() {
        let hit = all[from..].iter().any(|h| h.0 == 1 && h.1 == 0);
        assert!(hit, "burst {k}: {all:?}");
    }
    let [base, strong, vest, both] = traces.map(|t| first_drop(&t));
    assert!(base > 0 && base < 100, "plain: {base}");
    assert_eq!(strong, base * 140 / 100, "Stopping Power");
    assert_eq!(vest, (base as f32 * 0.75) as i32, "Juggernaut");
    assert_eq!(both, base, "Juggernaut against Stopping Power");
}

/// `perk_explosiveDamage`'s 25 per cent; Juggernaut cancels it. `gl_m16_mp` (155 inner, 25
/// outer over 300) bursts about 215 off the target's feet.
#[test]
fn sonic_boom_scales_a_blast() {
    let boom = bit("specialty_explosivedamage");
    let jugg = bit("specialty_armorvest");
    let cases = [[0, 0], [0, boom], [jugg, boom]];
    let mut feet = None;
    let mut health = [[0; 2]; 3];
    let mut act = |level: &mut crate::game::cod4::level::Cod4Level, _: &mut [Probe], svs: i32| {
        let Some(k) = (0..cases.len()).find(|k| {
            let from = 47_400 + 1_000 * *k as i32;
            (from..=from + 100).contains(&svs)
        }) else {
            return;
        };
        let t = svs - 1_000 * k as i32;
        for (s, p) in cases[k].iter().enumerate() {
            level.rt.host.cod4_mut().clients[s].perks = *p;
        }
        let Some(ps) = level.pm_state(0) else {
            return;
        };
        // Each blast knocks the target off its spot.
        let feet = *feet.get_or_insert(ps.origin);
        if t == 47_400 {
            let eye = feet + Vec3::Z * ps.view_height_current;
            level.set_view_pos(0, eye.to_array(), [0.0; 3]);
            level.heal_for_test(0);
            health[k][0] = level.rt.client_vitals(0).health;
        }
        if t == 47_450 {
            assert!(level.burst_for_test(1, "gl_m16_mp", feet + Vec3::new(-200.0, -80.0, 10.0)));
        }
        if t == 47_500 {
            health[k][1] = level.rt.client_vitals(0).health;
        }
    };
    let Some((_, aborts, _)) = with_perks(&[], [0, 0], &[], 49_550, &mut act) else {
        return;
    };
    assert!(aborts.is_empty(), "{aborts:?}");
    let [base, loud, vest] = health.map(|[before, after]| before - after);
    assert!(base > 0 && base * 125 / 100 < 100, "plain: {base}");
    assert_eq!(loud, base * 125 / 100, "Sonic Boom");
    assert_eq!(vest, base, "Juggernaut against Sonic Boom");
}

/// The kill pair's one round at 47800 into the target's chest (health 30,
/// one round kills), the target's perks given; each tick's level after
/// it goes to `watch`.
fn shot_dead(
    target_perks: u32,
    watch: &mut dyn FnMut(&mut crate::game::cod4::level::Cod4Level, &mut [Probe], i32),
) -> Option<(Vec<Probe>, Vec<String>)> {
    let mut act =
        |level: &mut crate::game::cod4::level::Cod4Level, probes: &mut [Probe], svs: i32| {
            if (47_450..48_300).contains(&svs)
                && let (Some(at), Some(ps)) = (level.hit_box_center(0, 4), level.pm_state(1))
            {
                let fire = u32::from((47_800..47_850).contains(&svs));
                hold(probes, 1, &ps, Some(at), 0x800 | fire, svs);
            }
            if svs >= 47_800 {
                watch(level, probes, svs);
            }
        };
    let (probes, aborts, _) = with_perks(&[], [target_perks, 0x4400], &[], RUN_MS, &mut act)?;
    Some((probes, aborts))
}

/// `player_die` drops a `perk_grenadeDeath` (`frag_grenade_short_mp`) at the
/// body.
#[test]
fn martyrdom_drops_a_live_grenade() {
    let martyr = bit("specialty_grenadepulldeath");
    let seen = |perks: u32| {
        let mut found = Vec::new();
        let mut watch =
            |level: &mut crate::game::cod4::level::Cod4Level, _: &mut [Probe], _: i32| {
                let c4 = level.rt.host.cod4();
                for m in &c4.missiles {
                    let name = c4.table.defs.get(m.weapon as usize).map(|d| d.name.clone());
                    if m.owner == Some(crate::game::combat::Attacker::Client(0))
                        && !found.contains(&name)
                    {
                        found.push(name);
                    }
                }
            };
        let (_, aborts) = shot_dead(perks, &mut watch)?;
        assert!(aborts.is_empty(), "{aborts:?}");
        Some(found)
    };
    let Some(with) = seen(martyr) else {
        return;
    };
    assert_eq!(with, vec![Some("frag_grenade_short_mp".to_string())]);
    assert_eq!(seen(0), Some(vec![]));
}

/// `PM_LASTSTAND` (6) with a pistol, and `PM_DEAD` (7) after `lastStandTimer`'s
/// 10 s.
#[test]
fn last_stand_goes_down_then_bleeds_out() {
    let mut rows = Vec::new();
    let mut watch =
        |level: &mut crate::game::cod4::level::Cod4Level, probes: &mut [Probe], svs: i32| {
            if let Some(ps) = level.pm_state(0) {
                // Down, the client follows the script's `switchToWeapon`
                // (`a <weapon>`) to the pistol.
                if ps.pm_type == 6 {
                    let pistol = level.rt.host.cod4().table.index("beretta_mp").unwrap();
                    let mut cmd_ps = ps.clone();
                    cmd_ps.weapon = pistol as u32;
                    hold(probes, 0, &cmd_ps, None, 0, svs);
                }
                let name = level
                    .rt
                    .host
                    .cod4()
                    .table
                    .defs
                    .get(ps.weapon as usize)
                    .map(|d| d.name.clone())
                    .unwrap_or_default();
                rows.push((svs, ps.pm_type, level.rt.client_vitals(0).health, name));
            }
        };
    let Some((_, aborts)) = shot_dead(bit("specialty_pistoldeath"), &mut watch) else {
        return;
    };
    assert!(aborts.is_empty(), "{aborts:?}");
    let down = rows.iter().find(|r| r.1 == 6).cloned();
    let (t, _, health, _) = down.clone().unwrap_or_else(|| panic!("{rows:?}"));
    assert!(health > 0, "{down:?}");
    // The pistol is in hand once its raise is over.
    let armed = rows.iter().find(|r| r.0 > t + 1000 && r.1 == 6).unwrap();
    assert_eq!(armed.3, "beretta_mp", "{armed:?}");
    let dead = rows
        .iter()
        .find(|r| r.1 == 7)
        .unwrap_or_else(|| panic!("{rows:?}"));
    assert!(
        (10_000..11_500).contains(&(dead.0 - t)),
        "{} after {t}",
        dead.0
    );
}

/// A weapon's name, ammo slot and clip slot.
type WeaponSlots = (String, usize, usize);

/// The shooter's M16 reload in frames (its `weaponstate` reloading) from
/// a reload key at 48500 after a burst at 47800, its perks given.
fn reload_frames(perks: u32) -> Option<usize> {
    let mut states = Vec::new();
    let mut act =
        |level: &mut crate::game::cod4::level::Cod4Level, probes: &mut [Probe], svs: i32| {
            let Some(ps) = level.pm_state(1) else {
                return;
            };
            // A burst first, so the magazine is not full.
            let buttons = if (47_800..47_850).contains(&svs) {
                1
            } else if (48_500..48_550).contains(&svs) {
                vcod_cod4::pmove::weapon::RELOAD_BUTTON
            } else {
                0
            };
            hold(probes, 1, &ps, None, buttons, svs);
            if svs >= 48_500 {
                states.push(ps.weapon_state);
            }
        };
    let (_, aborts, _) = with_perks(&[], [0, perks], &[], 53_000, &mut act)?;
    assert!(aborts.is_empty(), "{aborts:?}");
    let reloading = vcod_cod4::pmove::weapon::state::RELOAD;
    Some(states.iter().filter(|&&s| s == reloading).count())
}

/// `perk_weapReloadMultiplier` 0.5 on `PM_Weapon`'s timers.
#[test]
fn sleight_of_hand_halves_the_reload() {
    let Some(plain) = reload_frames(0) else {
        return;
    };
    let fast = reload_frames(bit("specialty_fastreload")).unwrap();
    assert!(plain > 10, "{plain}");
    assert!(fast.abs_diff(plain / 2) <= 1, "{fast} of {plain}");
}

/// `mp/statsTable.csv`'s number (column 0) of the row whose column `col`
/// reads `value`.
pub(super) fn stat_row(
    level: &crate::game::cod4::level::Cod4Level,
    col: usize,
    value: &str,
) -> u32 {
    let t = &level.rt.host.cod4().string_tables["mp/statstable.csv"];
    t.rows()
        .find(|row| row[col].as_deref() == Some(value))
        .and_then(|row| row[0].as_deref()?.parse().ok())
        .unwrap_or_else(|| panic!("no statsTable row {value}"))
}

/// A custom class: its secondary, three perks and special grenade, the primary
/// the M16 or what the second perk makes of the secondary.
type Class = (&'static str, [&'static str; 3], &'static str);

const BANDOLIER: Class = (
    "beretta",
    [
        "specialty_extraammo",
        "specialty_bulletdamage",
        "specialty_longersprint",
    ],
    "flash_grenade",
);
const FRAGS: Class = (
    "beretta",
    [
        "specialty_fraggrenade",
        "specialty_bulletdamage",
        "specialty_longersprint",
    ],
    "flash_grenade",
);
const SPECIALS: Class = (
    "beretta",
    [
        "specialty_specialgrenade",
        "specialty_bulletdamage",
        "specialty_longersprint",
    ],
    "concussion_grenade",
);
const OVERKILL: Class = (
    "ak47",
    [
        "specialty_fraggrenade",
        "specialty_twoprimaries",
        "specialty_longersprint",
    ],
    "flash_grenade",
);
const NO_OVERKILL: Class = (
    "ak47",
    [
        "specialty_fraggrenade",
        "specialty_bulletdamage",
        "specialty_longersprint",
    ],
    "flash_grenade",
);
const fn inventory(perk: &'static str) -> Class {
    (
        "beretta",
        [perk, "specialty_armorvest", "specialty_bulletpenetration"],
        "flash_grenade",
    )
}

/// How long a life has from its `kill` to the respawned playerstate being read.
const LIFE_MS: i32 = 6_000;

/// Each row's playerstate once spawned, and the level's weapon names by number. Row `k` is slot
/// `k % 2`'s custom class `k / 2 + 1` (stats 201.., ten a class), all set before the first class
/// answer: `_class.gsc`'s `cac_getdata` reads them once.
fn custom_classes<const N: usize>(
    classes: [Class; N],
) -> Option<([vcod_cod4::pmove::PlayerState; N], Vec<WeaponSlots>)> {
    let install = vcod_cod4::testing::cod4_install()?;
    let mut out = [const { None }; N];
    let mut defs = Vec::new();
    let answers = [1, 2, 3, 4].map(|c| format!("mr {{sid}} 15 custom{c},0"));
    let lives = N.div_ceil(2) as i32;
    let mut hook = |sv: &mut Cod4Server, probes: &mut [Probe], svs: i32| {
        let level = sv.game.level.as_mut().unwrap();
        if (44_000..45_850).contains(&svs) {
            for (k, (secondary, perks, special)) in classes.into_iter().enumerate() {
                let vals = [
                    (201, stat_row(level, 4, "m16")),
                    (202, 0),
                    (203, stat_row(level, 4, secondary)),
                    (204, 0),
                    (205, stat_row(level, 6, perks[0])),
                    (206, stat_row(level, 6, perks[1])),
                    (207, stat_row(level, 6, perks[2])),
                    (208, stat_row(level, 4, special)),
                    (209, 0),
                ];
                let st = &mut level.rt.host.cod4_mut().stats[k % 2];
                for (stat, v) in vals {
                    st.set(stat + 10 * (k / 2) as u16, v);
                }
            }
        }
        if svs < 47_500 || (svs - 47_500) % LIFE_MS != 0 {
            return;
        }
        let life = (svs - 47_500) / LIFE_MS;
        for slot in 0..2 {
            let k = 2 * life as usize + slot;
            if k < N {
                out[k] = level.pm_state(slot).filter(|ps| ps.pm_type == 0);
            }
            if life + 1 < lives {
                assert!(probes[slot].command(&answers[life as usize + 1]));
                assert!(probes[slot].command("kill"));
            }
        }
        defs = level
            .rt
            .host
            .cod4()
            .table
            .defs
            .iter()
            .map(|d| (d.name.clone(), d.ammo_slot, d.clip_slot))
            .collect();
    };
    let first = ["mr {sid} 15 custom1,0"; 2];
    let until = 47_500 + LIFE_MS * (lives - 1) + FRAME_MS;
    let (_, aborts, _) = ours_set_up(&install, &cs0(), &[], first, None, &[], until, &mut hook);
    assert!(aborts.is_empty(), "{aborts:?}");
    let mut row = 0;
    let out = out.map(|ps| {
        row += 1;
        ps.unwrap_or_else(|| panic!("row {} never spawned", row - 1))
    });
    Some((out, defs))
}

/// A weapon's number, its clip and its reserve on `ps`, `None` when it
/// does not hold it.
fn holds(
    ps: &vcod_cod4::pmove::PlayerState,
    defs: &[WeaponSlots],
    weapon: &str,
) -> Option<(i32, i32)> {
    let w = defs.iter().position(|d| d.0 == weapon)?;
    (ps.weapons[w / 32] & (1 << (w % 32)) != 0)
        .then(|| (ps.ammoclip[defs[w].2], ps.ammo[defs[w].1]))
}

/// Bandolier fills the reserves (`giveMaxAmmo`), Overkill's second primary else falls back to
/// the pistol, and a class's perks reach the playerstate's bits (`setPerk`).
#[test]
fn custom_classes_hold_what_their_perks_give() {
    let inventories = [
        ("specialty_weapon_c4", "c4_mp"),
        ("specialty_weapon_claymore", "claymore_mp"),
        ("specialty_weapon_rpg", "rpg_mp"),
    ];
    let [c4, claymore, rpg] = inventories.map(|(perk, _)| inventory(perk));
    let classes = [
        BANDOLIER,
        FRAGS,
        SPECIALS,
        OVERKILL,
        NO_OVERKILL,
        c4,
        claymore,
        rpg,
    ];
    let Some(([bandolier, frags, specials, overkill, plain, inv @ ..], defs)) =
        custom_classes(classes)
    else {
        return;
    };

    let full = holds(&bandolier, &defs, "m16_mp").expect("Bandolier's M16");
    let start = holds(&frags, &defs, "m16_mp").expect("Frag x3's M16");
    assert!(full.1 > start.1, "Bandolier: {full:?} {start:?}");
    // The frag perk's three frags, the special grenade's one.
    let count = |ps, weapon| holds(ps, &defs, weapon).map(|h| h.0);
    assert_eq!(count(&frags, "frag_grenade_mp"), Some(3), "Frag x3");
    assert_eq!(
        count(&frags, "flash_grenade_mp"),
        Some(1),
        "Frag x3's flash"
    );
    assert_eq!(
        count(&bandolier, "frag_grenade_mp"),
        Some(1),
        "Bandolier's frag"
    );

    let stuns = count(&specials, "concussion_grenade_mp");
    assert_eq!(stuns, Some(3), "Special Grenades x3");

    assert!(
        holds(&overkill, &defs, "ak47_mp").is_some(),
        "Overkill's AK-47"
    );
    assert!(
        holds(&overkill, &defs, "m16_mp").is_some(),
        "Overkill's M16"
    );
    assert!(
        holds(&plain, &defs, "ak47_mp").is_none(),
        "no Overkill, no AK-47"
    );

    for ((perk, weapon), ps) in inventories.iter().zip(&inv) {
        let (clip, reserve) =
            holds(ps, &defs, weapon).unwrap_or_else(|| panic!("{perk}: {weapon}"));
        assert_eq!(clip + reserve, 2, "{perk}: {weapon} {clip} {reserve}");
        let want = bit("specialty_armorvest") | bit("specialty_bulletpenetration");
        assert_eq!(ps.perks & want, want, "{perk}: {:#x}", ps.perks);
    }
}

/// What the first M16 round through the room's north wall (a metal plate 4.25
/// thick) takes of the target's 100 health: the shooter inside at (207, 2250),
/// the target outside at (207, 2380).
fn through_the_wall(cvars: &[(&str, &str)], shooter_perks: u32) -> Option<i32> {
    let mut trace = Vec::new();
    let mut act =
        |level: &mut crate::game::cod4::level::Cod4Level, probes: &mut [Probe], svs: i32| {
            if svs == 47_100 || svs == 47_600 {
                level.set_view_pos(0, [207.0, 2380.0, 296.0], [0.0, -90.0, 0.0]);
                level.set_view_pos(1, [207.0, 2250.0, 296.0], [0.0, 90.0, 0.0]);
            }
            let (Some(at), Some(ps)) = (level.hit_box_center(0, 4), level.pm_state(1)) else {
                return;
            };
            if (47_650..48_300).contains(&svs) {
                let fire = u32::from((47_800..47_850).contains(&svs));
                hold(probes, 1, &ps, Some(at), 0x800 | fire, svs);
            }
            if (47_700..48_300).contains(&svs) {
                trace.push(level.rt.client_vitals(0).health);
            }
        };
    let mut cv = vec![("scr_player_maxhealth", "100")];
    cv.extend_from_slice(cvars);
    let (_, aborts, _) = with_perks(&cv, [0, shooter_perks], &[], 48_300, &mut act)?;
    assert!(aborts.is_empty(), "{aborts:?}");
    Some(first_drop(&trace))
}

/// `penetrateType` medium, 20 into metal, 4.27 along the round: `1 - 4.27 / 20` of 40 is 31
/// (`pen_pin_tests`); `perk_bulletPenetrationMultiplier` 0 stops Deep Impact's round.
#[test]
fn a_round_goes_through_a_wall_by_the_perks() {
    let none = [("perk_bulletPenetrationMultiplier", "0")];
    let Some(stopped) = through_the_wall(&none, bit("specialty_bulletpenetration")) else {
        return;
    };
    assert_eq!(stopped, 0, "`perk_bulletPenetrationMultiplier 0`");
    // Stopping Power on top, `int(31 * 140 / 100)`: what retail's first two
    // rounds took through the same plate (cod4-combat.md 3.1).
    let assault = bit("specialty_bulletdamage") | bit("specialty_longersprint");
    assert_eq!(through_the_wall(&[], assault), Some(43), "Stopping Power");
}

/// How far the shooter's first M16 round fired from the hip at 47800
/// strays off its aim (the spread's disc at the round's range), its perks
/// and the server's dvars given.
fn hip_stray(cvars: &[(&'static str, &'static str)], perks: u32) -> Option<f32> {
    let mut act =
        |level: &mut crate::game::cod4::level::Cod4Level, probes: &mut [Probe], svs: i32| {
            let (Some(at), Some(ps)) = (level.hit_box_center(0, 4), level.pm_state(1)) else {
                return;
            };
            if (47_450..48_300).contains(&svs) {
                let fire = u32::from((47_800..47_850).contains(&svs));
                hold(probes, 1, &ps, Some(at), fire, svs);
            }
        };
    let (_, aborts, sv) = with_perks(cvars, [0, perks], &[], 48_300, &mut act)?;
    assert!(aborts.is_empty(), "{aborts:?}");
    let level = sv.game.level.as_ref().unwrap();
    let &(_, _, _, aimed, end) = level
        .combat_shots()
        .iter()
        .find(|s| s.0 == 1)
        .expect("the shooter fired");
    Some(aimed.distance(end))
}

/// `perk_weapSpreadMultiplier`, 0.65 unset (`BG_GetSpreadForWeapon`), off the same
/// disc point.
#[test]
fn steady_aim_narrows_the_hip_spread() {
    let Some(plain) = hip_stray(&[], 0) else {
        return;
    };
    assert!(plain > 1.0, "{plain}");
    for (cvars, share) in [
        (&[][..], 0.65),
        (&[("perk_weapSpreadMultiplier", "0.2")], 0.2),
    ] {
        let steady = hip_stray(cvars, bit("specialty_bulletaccuracy")).unwrap();
        assert!((steady / plain - share).abs() < 1e-3, "{steady} of {plain}");
    }
}

/// A custom class (`custom1`, as [`custom_classes`]) with `primary` and `perks` on the
/// target, `act` each tick from 47000 to `until` with the level, the probes and the time.
fn custom_run(
    primary: &str,
    perks: [&str; 3],
    until: i32,
    act: &mut dyn FnMut(&mut crate::game::cod4::level::Cod4Level, &mut [Probe], i32),
) -> Option<Vec<String>> {
    let install = vcod_cod4::testing::cod4_install()?;
    let primary = primary.to_string();
    let mut hook = |sv: &mut Cod4Server, probes: &mut [Probe], svs: i32| {
        let level = sv.game.level.as_mut().unwrap();
        if (44_000..45_850).contains(&svs) {
            let vals = [
                (201, stat_row(level, 4, &primary)),
                (202, 0),
                (203, stat_row(level, 4, "beretta")),
                (204, 0),
                (205, stat_row(level, 6, perks[0])),
                (206, stat_row(level, 6, perks[1])),
                (207, stat_row(level, 6, perks[2])),
                (208, stat_row(level, 4, "flash_grenade")),
                (209, 0),
            ];
            let st = &mut level.rt.host.cod4_mut().stats[0];
            for (k, v) in vals {
                st.set(k, v);
            }
        }
        if svs >= 47_000 {
            if let Some(ps) = level.pm_state(1) {
                hold(probes, 1, &ps, None, 0, svs);
            }
            act(level, probes, svs);
        }
    };
    let classes = ["mr {sid} 15 custom1,0", "mr {sid} 15 assault_mp,0"];
    let (_, aborts, _) = ours_set_up(&install, &cs0(), &[], classes, None, &[], until, &mut hook);
    Some(aborts)
}

/// The target's AK-47 rounds fired holding the trigger from 47500 to
/// 49000 (short of the 30-round magazine either way), its second perk given (the others Frag x3 and Extreme
/// Conditioning).
fn ak_rounds(perk: &str) -> Option<usize> {
    let mut clips = Vec::new();
    let mut act =
        |level: &mut crate::game::cod4::level::Cod4Level, probes: &mut [Probe], svs: i32| {
            let Some(ps) = level.pm_state(0) else {
                return;
            };
            let fire = u32::from((47_500..49_000).contains(&svs));
            hold(probes, 0, &ps, None, fire, svs);
            // Three cmds a tick, as a client at 60 frames a second: one a tick
            // steps the fire clock 50 ms at a time.
            if let Some((_, cmds)) = probes[0].replay.back_mut() {
                let c = cmds[0];
                *cmds = [-34, -17, 0]
                    .map(|dt| UserCmd {
                        server_time: c.server_time + dt,
                        ..c
                    })
                    .to_vec();
            }
            if (47_400..49_800).contains(&svs) {
                let defs = &level.rt.host.cod4().table.defs;
                let ak = defs.iter().position(|d| d.name == "ak47_mp").unwrap();
                clips.push(ps.ammoclip[defs[ak].clip_slot]);
            }
        };
    let aborts = custom_run(
        "ak47",
        ["specialty_fraggrenade", perk, "specialty_longersprint"],
        49_800,
        &mut act,
    )?;
    assert!(aborts.is_empty(), "{aborts:?}");
    Some((clips[0] - clips.iter().min().unwrap()) as usize)
}

/// `perk_weapRateMultiplier` 0.75. The clock drops what a cmd overshoots: an 85 ms round
/// takes six of these cmds plain, four under the perk (cod4-combat.md 2.1).
#[test]
fn double_tap_fires_faster() {
    let Some(plain) = ak_rounds("specialty_armorvest") else {
        return;
    };
    let fast = ak_rounds("specialty_rof").unwrap();
    assert_eq!((plain, fast), (15, 23));
}

/// The ticks of the target's first breath held on a scoped M40A3,
/// sighted from 47000, the breath key held from 48500, its third perk
/// given.
fn breath_ticks(perk: &str) -> Option<usize> {
    let mut held = 0;
    let mut done = false;
    let mut act =
        |level: &mut crate::game::cod4::level::Cod4Level, probes: &mut [Probe], svs: i32| {
            let Some(ps) = level.pm_state(0) else {
                return;
            };
            let breath = if svs >= 48_500 { 0x2000 } else { 0 };
            hold(probes, 0, &ps, None, 0x800 | breath, svs);
            // `WEAPFLAG_HOLDING_BREATH`.
            if ps.weap_flags & 4 != 0 && !done {
                held += 1;
            } else if held > 0 {
                done = true;
            }
        };
    let aborts = custom_run(
        "m40a3",
        ["specialty_fraggrenade", "specialty_armorvest", perk],
        59_000,
        &mut act,
    )?;
    assert!(aborts.is_empty(), "{aborts:?}");
    Some(held)
}

/// `perk_extraBreath`'s 5 s past `player_breath_hold_time`'s 4.5
/// (`PM_UpdateHoldBreath`).
#[test]
fn iron_lungs_holds_the_breath_longer() {
    let Some(plain) = breath_ticks("specialty_longersprint") else {
        return;
    };
    let long = breath_ticks("specialty_holdbreath").unwrap();
    assert!(plain.abs_diff(90) <= 1, "{plain}");
    assert!(long.abs_diff(190) <= 1, "{long}");
}

/// The shooter's ticks sprinting, the sprint and forward keys held from
/// 47500, its perks given.
fn sprint_ticks(perks: u32) -> Option<usize> {
    let mut ticks = 0;
    let mut act =
        |level: &mut crate::game::cod4::level::Cod4Level, probes: &mut [Probe], svs: i32| {
            let Some(ps) = level.pm_state(1) else {
                return;
            };
            if svs < 47_500 {
                return;
            }
            hold(probes, 1, &ps, None, vcod_cod4::pmove::button::SPRINT, svs);
            if let Some((_, cmds)) = probes[1].replay.back_mut() {
                cmds[0].forwardmove = 127;
            }
            if ps.pm_flags & vcod_cod4::pmove::pmf::SPRINTING != 0 {
                ticks += 1;
            }
        };
    let (_, aborts, _) = with_perks(&[], [0, perks], &[], 57_000, &mut act)?;
    assert!(aborts.is_empty(), "{aborts:?}");
    Some(ticks)
}

/// `perk_sprintMultiplier` 2 over `player_sprintTime`'s 4 s and the M16's
/// `sprintDurationScale` (`BG_GetMaxSprintTime`).
#[test]
fn extreme_conditioning_doubles_the_sprint() {
    let Some(plain) = sprint_ticks(0) else {
        return;
    };
    let long = sprint_ticks(bit("specialty_longersprint")).unwrap();
    assert!(plain > 20, "{plain}");
    assert!(long.abs_diff(plain * 2) <= 1, "{long} of {plain}");
}
