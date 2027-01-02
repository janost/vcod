//! The moves on an endless flat floor at z 0: what each arm of
//! `PmoveSingle` must do whatever the map. `cod4_moves_ab` holds them to
//! retail.

use glam::Vec3;

use super::*;

use super::testing::FLOOR;

fn cmd(time: i32, buttons: u32, forward: i8) -> Cmd {
    Cmd {
        server_time: time,
        buttons,
        forward_move: forward,
        ..Default::default()
    }
}

/// `n` 50 ms cmds of `buttons` and `forward` from `ps`'s clock.
fn run(ps: &mut PlayerState, n: usize, buttons: u32, forward: i8, weapon: WeaponMove) {
    let mut old = cmd(ps.command_time, 0, 0);
    for _ in 0..n {
        let c = cmd(ps.command_time + 50, buttons, forward);
        player_step(ps, &c, &mut old, &FLOOR, Rules::default(), weapon);
    }
}

fn standing() -> PlayerState {
    let mut ps = PlayerState::spawn(Vec3::new(0.0, 0.0, 0.125), 0.0, 1000);
    ps.ground_entity_num = ENTITYNUM_WORLD;
    ps
}

const RIFLE: WeaponMove = WeaponMove {
    move_speed_scale: 0.95,
    ads_move_speed_scale: 0.5,
    sprint_duration_scale: 1.0,
};

#[test]
fn a_run_settles_at_the_speed_times_the_weapons_and_the_players_scales() {
    let mut ps = standing();
    ps.weapon = 1;
    ps.move_speed_scale_multiplier = 0.95;
    run(&mut ps, 40, 0, 127, RIFLE);
    // 190 * 0.95 * 0.95, snapped.
    assert_eq!(ps.velocity, Vec3::new(171.0, 0.0, 0.0));
    assert!(ps.on_ground());
}

/// The concussion's record slows the walk, the flashbang's does not.
#[test]
fn a_slowing_shellshock_walks_at_four_tenths() {
    let rules = Rules {
        shock_slows: 1 << 2,
        ..Rules::default()
    };
    let speed = |index: i32| {
        let mut ps = standing();
        ps.pm_flags |= pmf::SHELLSHOCKED;
        ps.shellshock_index = index;
        let mut old = cmd(ps.command_time, 0, 0);
        for _ in 0..40 {
            let c = cmd(ps.command_time + 50, 0, 127);
            player_step(&mut ps, &c, &mut old, &FLOOR, rules, WeaponMove::NONE);
        }
        ps.velocity.x
    };
    // 190 and 190 * 0.4, snapped.
    assert_eq!(speed(1), 190.0);
    assert_eq!(speed(2), 76.0);
}

#[test]
fn a_jump_leaves_at_the_speed_that_reaches_jump_height() {
    let mut ps = standing();
    run(&mut ps, 1, button::JUMP, 0, WeaponMove::NONE);
    assert!(ps.pm_flags & pmf::JUMPING != 0);
    assert_eq!(ps.jump_time, ps.command_time);
    assert!(!ps.on_ground());
    // sqrt(2 g h) less the frame's gravity, snapped.
    let v0 = (2.0f32 * 800.0 * 39.0).sqrt();
    assert_eq!(ps.velocity.z, (v0 - 800.0 * 0.05).round());
    // Held, the key does not jump again on landing.
    run(&mut ps, 30, button::JUMP, 0, WeaponMove::NONE);
    assert!(ps.on_ground());
    assert_eq!(ps.velocity.z, 0.0);
    // `allowJump(false)`.
    run(&mut ps, 1, 0, 0, WeaponMove::NONE);
    ps.pm_flags |= pmf::NO_JUMP;
    run(&mut ps, 1, button::JUMP, 0, WeaponMove::NONE);
    assert!(ps.on_ground(), "a barred jump");
}

#[test]
fn a_crouch_lowers_the_eye_to_40_over_200_ms() {
    let mut ps = standing();
    run(&mut ps, 2, button::CROUCH, 0, WeaponMove::NONE);
    assert_eq!(ps.view_height_target, VIEW_CROUCH);
    assert!(ps.view_height_current < 60.0 && ps.view_height_current > 40.0);
    run(&mut ps, 3, button::CROUCH, 0, WeaponMove::NONE);
    assert_eq!(ps.view_height_current, 40.0);
    assert_eq!(ps.pm_flags & (pmf::DUCKED | pmf::PRONE), pmf::DUCKED);
    assert_eq!(ps.e_flags & (ef::CROUCH | ef::PRONE), ef::CROUCH);
}

#[test]
fn a_spectator_flies_level_whatever_its_pitch() {
    let mut ps = PlayerState::spawn(Vec3::new(0.0, 0.0, 100.0), 0.0, 1000);
    ps.pm_type = pm_type::SPECTATOR;
    ps.speed = 400;
    // Pitched 45 down: 1.7's fly takes the forward off the right vector.
    ps.delta_angles[0] = 45.0;
    run(&mut ps, 10, 0, 127, WeaponMove::NONE);
    assert_eq!(ps.velocity.z, 0.0);
    assert!(ps.velocity.x > 300.0);
    assert_eq!(ps.origin.z, 100.0);
    // The lean-right key rises.
    run(&mut ps, 5, button::LEAN_RIGHT, 0, WeaponMove::NONE);
    assert!(ps.origin.z > 100.0);
    // A recording off retail's server: the attack key fires nothing in an empty hand.
    run(&mut ps, 1, button::ATTACK, 0, WeaponMove::NONE);
    assert_eq!(ps.e_flags & ef::FIRING, 0);
    ps.pm_type = pm_type::NORMAL;
    run(&mut ps, 1, button::ATTACK, 0, WeaponMove::NONE);
    assert_ne!(ps.e_flags & ef::FIRING, 0);
}

#[test]
fn a_held_sprint_forces_the_stand_on_every_cmd() {
    // 1.7's `PM_CheckDuck` sprint arm (0x8058dc4) adds the event each cmd,
    // not on the sprint's edge (cod4-pmove.md 8).
    let mut ps = standing();
    ps.weapon = 1;
    run(&mut ps, 4, 0, 127, RIFLE);
    let mut old = cmd(ps.command_time, 0, 0);
    let mut seq = None;
    for _ in 0..40 {
        let c = cmd(ps.command_time + 50, button::SPRINT, 127);
        player_step(&mut ps, &c, &mut old, &FLOOR, Rules::default(), RIFLE);
        assert!(ps.pm_flags & pmf::SPRINTING != 0);
        let s = seq.get_or_insert(ps.event_sequence - 1);
        *s += 1;
        assert_eq!(ps.event_sequence, *s);
        assert_eq!(ps.events[(*s as usize - 1) & 3], ev::STANCE_FORCE_STAND);
    }
}

/// A gunner runs no `PM_Weapon`: his arm takes the press itself.
#[test]
fn a_gunner_flips_night_vision_on_the_press() {
    let mut ps = standing();
    ps.e_flags |= ef::TURRET;
    run(&mut ps, 2, button::NIGHT_VISION, 0, RIFLE);
    assert_eq!(ps.weap_flags, weapon::wf::NIGHT_VISION);
    assert_eq!(ps.event_sequence, 1);
    assert_eq!(ps.events[0], weapon::ev::NIGHTVISION_WEAR);
    run(&mut ps, 1, 0, 0, RIFLE);
    run(&mut ps, 1, button::NIGHT_VISION, 0, RIFLE);
    assert_eq!(ps.weap_flags, 0);
    assert_eq!(ps.events[1], weapon::ev::NIGHTVISION_REMOVE);
}

#[test]
fn a_sighted_body_does_not_start_a_sprint() {
    let mut ps = standing();
    ps.pm_flags |= pmf::SIGHT;
    run(&mut ps, 4, button::SPRINT, 127, RIFLE);
    assert_eq!(ps.pm_flags & (pmf::SPRINTING | pmf::SIGHT), pmf::SIGHT);
    ps.pm_flags &= !pmf::SIGHT;
    run(&mut ps, 1, button::SPRINT, 127, RIFLE);
    assert_ne!(ps.pm_flags & pmf::SPRINTING, 0);
}

/// `sqrt(2 * 96 * 1200)` = 480, at 1200 a second of friction 400 ms.
#[test]
fn a_melee_charge_throws_the_body_along_its_yaw_until_friction_stops_it() {
    let mut ps = standing();
    ps.pm_flags |= pmf::MELEE_CHARGE;
    ps.melee_charge_yaw = 90.0;
    ps.melee_charge_dist = 96;
    let y0 = ps.origin.y;
    run(&mut ps, 1, 0, 0, WeaponMove::NONE);
    assert_eq!(ps.velocity.y, 420.0);
    assert_eq!(ps.melee_charge_time, 350);
    assert!(ps.velocity.x > 0.0, "the forced forward key");
    run(&mut ps, 6, 0, 0, WeaponMove::NONE);
    assert_ne!(ps.pm_flags & pmf::MELEE_CHARGE, 0);
    run(&mut ps, 1, 0, 0, WeaponMove::NONE);
    assert_eq!(ps.pm_flags & pmf::MELEE_CHARGE, 0);
    assert_eq!((ps.melee_charge_dist, ps.melee_charge_time), (0, 0));
    // About the distance the pick asked for.
    let dy = ps.origin.y - y0;
    assert!((dy - 96.0).abs() < 1.0, "{dy}");
}

/// The weapon state machine driven on its own ([`drive`]). The cases are those no capture fires, so
/// the values are the model's own.
mod weapon_pins {
    use super::*;
    use crate::pmove::weapon::{self, WeaponDef};

    const SLOT: usize = 1;

    fn def(fire_type: i32) -> WeaponDef {
        WeaponDef {
            name: "pin_mp".into(),
            fire_type,
            ammo_index: SLOT,
            clip_index: SLOT,
            clip_size: 5,
            max_ammo: 30,
            fire_time: 80,
            reload_time: 300,
            reload_empty_time: 400,
            reload_add_time: 200,
            raise_time: 100,
            drop_time: 100,
            sprint_in_time: 100,
            sprint_out_time: 100,
            oo_pos_anim_length: [1.0 / 200.0, 1.0 / 200.0],
            hip_spread_fire_add: 0.25,
            hip_gun_kick_reduced_kick_bullets: 2,
            ..WeaponDef::default()
        }
    }

    fn armed(clip: i32, reserve: i32) -> PlayerState {
        let mut ps = standing();
        ps.pm_flags &= !pmf::RESPAWNED;
        ps.weapon = 1;
        ps.weapons[0] |= 1 << 1;
        ps.ammoclip[SLOT] = clip;
        ps.ammo[SLOT] = reserve;
        ps
    }

    /// (msec, cmd, count); the cmd's clock is filled in and a weapon
    /// byte of 0 echoes `ps.weapon`.
    type Step = (i32, Cmd, usize);

    #[derive(Default)]
    struct Arm {
        rules: Rules,
        almost_ground_plane: bool,
    }

    fn keys(buttons: u32) -> Cmd {
        Cmd {
            buttons,
            ..Default::default()
        }
    }

    /// `buttons` with weapon `n` asked for.
    fn gun(buttons: u32, n: u8) -> Cmd {
        Cmd {
            weapon: n,
            ..keys(buttons)
        }
    }

    /// Runs `steps` in `PmoveSingle`'s order. A line, the ms since the start in front, for each cmd
    /// that changes the [`hand`] or raises an event and for each step's last.
    fn drive(arm: &Arm, defs: &[WeaponDef], ps: &mut PlayerState, steps: &[Step]) -> String {
        let defs = defs.to_vec();
        let start = ps.clone();
        let mut out = String::new();
        let mut last = String::new();
        let mut old = Cmd {
            server_time: ps.command_time,
            weapon: ps.weapon as u8,
            ..Default::default()
        };
        for &(msec, tmpl, n) in steps {
            for left in (0..n).rev() {
                let cmd = Cmd {
                    server_time: old.server_time + msec,
                    weapon: if tmpl.weapon == 0 {
                        ps.weapon as u8
                    } else {
                        tmpl.weapon
                    },
                    ..tmpl
                };
                let seq = ps.event_sequence;
                let mut pm = Pmove::new(ps, cmd, old, &FLOOR, arm.rules);
                pm.defs = Some(&defs);
                let pml = Pml {
                    msec,
                    frametime: msec as f32 * 0.001,
                    almost_ground_plane: arm.almost_ground_plane,
                    ..Pml::default()
                };
                weapon::adjust_aim_spread(&mut pm, &pml);
                weapon::update_ads_flag(&mut pm, &pml);
                weapon::pm_weapon(&mut pm, &pml);
                let evs: Vec<String> = (seq..ps.event_sequence)
                    .map(|k| {
                        let i = (k & 3) as usize;
                        format!("{}:{}", ps.events[i], ps.event_parms[i])
                    })
                    .collect();
                let now = hand(ps, &start);
                if left == 0 || now != last || !evs.is_empty() {
                    let time = cmd.server_time - start.command_time;
                    out += &format!("+{time}{now}{}", clocks(ps));
                    if !evs.is_empty() {
                        out += &format!(" [{}]", evs.join(" "));
                    }
                    out.push('\n');
                }
                last = now;
                old = cmd;
            }
        }
        out
    }

    /// ` <name><value>` for each value off its rest.
    fn off_rest(fields: &[(&str, String, String)]) -> String {
        let moved = fields.iter().filter(|(_, v, rest)| v != rest);
        moved.map(|(name, v, _)| format!(" {name}{v}")).collect()
    }

    /// State, anim, `weapFlags`, both slots' clip and reserve, the offhand, the sight flag, the
    /// prone override, the charge's distance and yaw; off what `start` holds the weapon and the
    /// `weapons`, `weaponold` and `weaponrechamber` words.
    fn hand(ps: &PlayerState, start: &PlayerState) -> String {
        let dec = |name, v: i32| (name, v.to_string(), "0".to_string());
        let flag = |name, bit: u32| dec(name, i32::from(ps.pm_flags & bit != 0));
        let hex = |name, v: u32, rest: u32| (name, format!("{v:x}"), format!("{rest:x}"));
        format!(
            " s{}{}",
            ps.weapon_state,
            off_rest(&[
                hex("a", ps.weap_anim, 0),
                hex("f", ps.weap_flags, 0),
                dec("c", ps.ammoclip[SLOT]),
                dec("r", ps.ammo[SLOT]),
                dec("C", ps.ammoclip[2]),
                dec("R", ps.ammo[2]),
                dec("o", ps.off_hand_index as i32),
                flag("v", pmf::SIGHT),
                flag("p", pmf::PRONE_STILL),
                flag("m", pmf::MELEE_CHARGE),
                dec("md", ps.melee_charge_dist),
                ("my", ps.melee_charge_yaw.to_string(), "0".into()),
                hex("w", ps.weapon, start.weapon),
                hex("W", ps.weapons[0], start.weapons[0]),
                hex("O", ps.weaponold[0], start.weaponold[0]),
                hex("B", ps.weaponrechamber[0], start.weaponrechamber[0]),
            ])
        )
    }

    /// `weaponTime`, `weaponDelay`, the shot count, the kick clock, the fuse, `fWeaponPosFrac`,
    /// `adsDelayTime`, `aimSpreadScale`, the breath's scale and timer.
    fn clocks(ps: &PlayerState) -> String {
        let dec = |name, v: i32| (name, v.to_string(), "0".to_string());
        let float = |name, v: f32, rest: f32| (name, v.to_string(), rest.to_string());
        off_rest(&[
            dec("t", ps.weapon_time),
            dec("d", ps.weapon_delay),
            dec("n", ps.weapon_shot_count),
            dec("k", ps.weapon_restrict_kick_time),
            dec("g", ps.grenade_time_left),
            float("q", ps.weapon_pos_frac, 0.0),
            dec("y", ps.ads_delay_time),
            float("sp", ps.aim_spread_scale, 0.0),
            float("b", ps.hold_breath_scale, 1.0),
            dec("h", ps.hold_breath_timer),
        ])
    }

    fn run(defs: &[WeaponDef], ps: &mut PlayerState, steps: &[Step]) -> String {
        drive(&Arm::default(), defs, ps, steps)
    }

    #[track_caller]
    fn same(got: &str, want: &str) {
        let (mut ours, mut pinned) = (got.lines(), want.lines());
        for n in 1.. {
            let (a, b) = (ours.next(), pinned.next());
            assert!(a == b, "line {n}: {a:?}, pinned {b:?}, in\n{got}");
            if a.is_none() {
                return;
            }
        }
    }

    fn defs_with(d: WeaponDef) -> Vec<WeaponDef> {
        vec![WeaponDef::default(), d]
    }

    const A: u32 = button::ATTACK;

    #[test]
    fn a_bolt_action_rechambers_after_its_one_shot() {
        let d = WeaponDef {
            bolt_action: true,
            rechamber_time: 400,
            rechamber_bolt_time: 150,
            fire_delay: 0,
            ..def(1)
        };
        let mut ps = armed(5, 10);
        let got = run(
            &defs_with(d),
            &mut ps,
            &[(50, keys(A), 4), (50, keys(0), 12), (50, keys(A), 3)],
        );
        same(&got, BOLT);
    }

    #[test]
    fn a_burst_cools_down_and_waits_for_a_fresh_pull() {
        let mut ps = armed(5, 10);
        let got = run(
            &defs_with(def(3)),
            &mut ps,
            &[(30, keys(A), 14), (30, keys(0), 3), (30, keys(A), 10)],
        );
        same(&got, BURST);
    }

    #[test]
    fn the_perks_step_the_fire_and_reload_clocks_faster() {
        let mut ps = armed(2, 3);
        ps.perks = 0x4 | 0x8;
        let mut got = run(&defs_with(def(0)), &mut ps, &[(16, keys(A), 30)]);
        // A shot's clocks by the multiplier; 0 steps by the larger one (0x806394f).
        for multiplier in [0.75, 0.5, 0.0] {
            let mut arm = Arm::default();
            arm.rules.perk_weap_rate_multiplier = multiplier;
            let mut ps = armed(2, 10);
            ps.perks = 0x8;
            ps.weapon_state = weapon::state::FIRE;
            (ps.weapon_time, ps.weapon_delay) = (300, 700);
            got += "--\n";
            got += &drive(&arm, &defs_with(def(0)), &mut ps, &[(50, keys(0), 1)]);
        }
        same(&got, PERKS);
    }

    #[test]
    fn an_empty_gun_clicks_and_waits_half_a_second() {
        let mut ps = armed(1, 0);
        let got = run(&defs_with(def(0)), &mut ps, &[(50, keys(A), 14)]);
        same(&got, EMPTY);
    }

    #[test]
    fn a_prone_shot_overrides_the_prone_move_until_the_gun_idles() {
        let mut ps = armed(5, 10);
        ps.pm_flags |= pmf::PRONE;
        let mut got = run(
            &defs_with(def(1)),
            &mut ps,
            &[(50, keys(A), 2), (50, keys(A), 1)],
        );
        ps.weapon_state = weapon::state::SPRINT_OUT;
        ps.weapon_time = 30;
        got += &run(&defs_with(def(1)), &mut ps, &[(50, keys(0), 2)]);
        same(&got, PRONE);
    }

    #[test]
    fn a_sighted_only_weapon_delays_its_shot_by_the_sight() {
        let d = WeaponDef {
            ads_fire_only: true,
            fire_delay: 40,
            ..def(0)
        };
        let mut ps = armed(5, 10);
        ps.weapon_pos_frac = 0.5;
        let got = run(&defs_with(d), &mut ps, &[(50, keys(A), 6)]);
        same(&got, SIGHTED);
    }

    #[test]
    fn a_held_grenade_pulls_its_pin_and_goes_on_release() {
        let d = WeaponDef {
            weap_type: weapon::WEAPTYPE_GRENADE,
            hold_button_to_throw: true,
            fuse_time: 3000,
            hold_fire_time: 150,
            fire_time: 300,
            ..def(1)
        };
        let mut ps = armed(3, 0);
        let got = run(
            &defs_with(d),
            &mut ps,
            &[(50, keys(A), 6), (50, keys(0), 10)],
        );
        same(&got, GRENADE);
    }

    #[test]
    fn a_body_in_the_air_never_fires_a_freezing_weapon() {
        let d = WeaponDef {
            freeze_movement_when_firing: true,
            ..def(0)
        };
        let mut ps = armed(5, 10);
        ps.ground_entity_num = ENTITYNUM_NONE;
        let mut got = run(&defs_with(d.clone()), &mut ps, &[(50, keys(A), 2)]);
        ps.ground_entity_num = ENTITYNUM_WORLD;
        got += &run(&defs_with(d), &mut ps, &[(50, keys(A), 2)]);
        same(&got, FREEZE);
    }

    const R: u32 = weapon::RELOAD_BUTTON;

    /// A shotgun-style def: a start, a round a reload, an end.
    fn segmented() -> WeaponDef {
        WeaponDef {
            segmented_reload: true,
            clip_size: 4,
            reload_start_time: 200,
            reload_start_add_time: 100,
            reload_start_add: 1,
            reload_time: 150,
            reload_empty_time: 250,
            reload_add_time: 100,
            reload_ammo_add: 1,
            reload_end_time: 120,
            ..def(1)
        }
    }

    /// A second weapon in slot 2, every change time its own.
    fn second() -> WeaponDef {
        WeaponDef {
            name: "pin2_mp".into(),
            ammo_index: 2,
            clip_index: 2,
            drop_time: 110,
            raise_time: 120,
            quick_drop_time: 60,
            quick_raise_time: 70,
            first_raise_time: 300,
            empty_raise_time: 130,
            empty_drop_time: 140,
            alt_drop_time: 40,
            alt_raise_time: 45,
            ..def(1)
        }
    }

    fn two_armed(clip: i32, reserve: i32, clip2: i32) -> PlayerState {
        let mut ps = armed(clip, reserve);
        ps.weapons[0] |= 1 << 2;
        ps.weaponold[0] |= 1 << 1;
        ps.ammoclip[2] = clip2;
        ps.ammo[2] = 7;
        ps
    }

    #[test]
    fn a_segmented_reload_adds_a_round_at_a_time_until_the_reserve_or_the_clip_runs_out() {
        let mut got = String::new();
        for (clip, reserve) in [(1, 2), (1, 10), (0, 10)] {
            let mut ps = armed(clip, reserve);
            got += &run(
                &defs_with(segmented()),
                &mut ps,
                &[(50, keys(R), 1), (50, keys(0), 22)],
            );
            got += "--\n";
        }
        let d = WeaponDef {
            reload_start_add: 0,
            reload_start_add_time: 0,
            ..segmented()
        };
        let mut ps = armed(2, 10);
        got += &run(
            &defs_with(d),
            &mut ps,
            &[(50, keys(R), 1), (50, keys(0), 16)],
        );
        same(&got, SEGMENTED);
    }

    #[test]
    fn the_trigger_interrupts_a_segmented_reload_past_its_starts_first_two_fifths() {
        let mut got = String::new();
        let runs: [(i32, &[Step]); 4] = [
            (
                1,
                &[
                    (50, keys(R), 1),
                    (50, keys(A), 1),
                    (50, keys(0), 1),
                    (50, keys(A), 1),
                    (50, keys(0), 6),
                ],
            ),
            (
                1,
                &[
                    (50, keys(R), 1),
                    (50, keys(0), 6),
                    (50, keys(A), 1),
                    (50, keys(0), 8),
                ],
            ),
            (1, &[(50, keys(R), 1), (50, keys(0), 4), (50, keys(A), 12)]),
            (
                0,
                &[
                    (50, keys(0), 1),
                    (50, keys(0), 2),
                    (50, keys(A), 1),
                    (50, keys(0), 10),
                ],
            ),
        ];
        for (clip, steps) in runs {
            let mut ps = armed(clip, 10);
            got += &run(&defs_with(segmented()), &mut ps, steps);
            got += "--\n";
        }
        // Presses at exactly 0.4 of the start, which does not interrupt, and at
        // 0.5; an empty start that adds nothing goes on interrupted.
        let mut ps = armed(1, 10);
        let steps = [
            (40, keys(R), 1),
            (40, keys(0), 1),
            (40, keys(A), 1),
            (10, keys(0), 1),
            (10, keys(A), 1),
            (40, keys(0), 7),
        ];
        got += &run(&defs_with(segmented()), &mut ps, &steps);
        got += "--\n";
        let d = WeaponDef {
            reload_start_add: 0,
            ..segmented()
        };
        let mut ps = armed(0, 10);
        got += &run(
            &defs_with(d),
            &mut ps,
            &[(50, keys(0), 3), (50, keys(A), 1), (50, keys(0), 10)],
        );
        same(&got, INTERRUPT);
    }

    #[test]
    fn an_empty_clip_reloads_on_its_own_outside_a_shot_and_the_sprint() {
        let mut got = String::new();
        let mut ps = armed(0, 10);
        got += &run(&defs_with(def(0)), &mut ps, &[(50, keys(0), 3)]);
        got += "--\n";
        let mut ps = armed(0, 10);
        ps.pm_flags |= pmf::SPRINTING;
        ps.weapon_state = weapon::state::SPRINT_HOLD;
        got += &run(&defs_with(def(0)), &mut ps, &[(50, keys(0), 2)]);
        got += "--\n";
        let mut ps = armed(0, 10);
        ps.weapon_state = weapon::state::FIRE;
        ps.weapon_time = 20;
        got += &run(&defs_with(def(0)), &mut ps, &[(50, keys(0), 2)]);
        got += "--\n";
        // The script's reload flag on a full clip, then on a part-empty one.
        let mut ps = armed(5, 10);
        ps.weap_flags |= weapon::wf::RELOAD;
        got += &run(&defs_with(def(0)), &mut ps, &[(50, keys(0), 1)]);
        ps.ammoclip[SLOT] = 3;
        ps.weap_flags |= weapon::wf::RELOAD;
        got += &run(&defs_with(def(0)), &mut ps, &[(50, keys(0), 2)]);
        same(&got, AUTO);
    }

    #[test]
    fn a_no_partial_reload_waits_for_room_for_its_whole_add() {
        let mut got = String::new();
        for (add, clip) in [(3, 3), (3, 2), (0, 1), (0, 0), (5, 1)] {
            let d = WeaponDef {
                no_partial_reload: true,
                reload_ammo_add: add,
                ..def(0)
            };
            let mut ps = armed(clip, 10);
            got += &run(
                &defs_with(d),
                &mut ps,
                &[(50, keys(R), 1), (50, keys(0), 1)],
            );
            got += "--\n";
        }
        // A reserve shorter than the room tops up what it has.
        let mut ps = armed(1, 2);
        got += &run(
            &defs_with(def(0)),
            &mut ps,
            &[(50, keys(R), 1), (50, keys(0), 8)],
        );
        same(&got, PARTIAL);
    }

    #[test]
    fn a_bolt_action_reloaded_unchambered_ejects_its_brass_first() {
        let d = WeaponDef {
            bolt_action: true,
            rechamber_time: 400,
            rechamber_bolt_time: 150,
            reload_time: 600,
            reload_add_time: 400,
            ..def(1)
        };
        let mut got = String::new();
        let mut ps = armed(3, 10);
        got += &run(
            &defs_with(d.clone()),
            &mut ps,
            &[(50, keys(A), 3), (50, keys(R), 1), (50, keys(0), 14)],
        );
        got += "--\n";
        let seg = WeaponDef {
            bolt_action: true,
            rechamber_time: 400,
            rechamber_bolt_time: 150,
            ..segmented()
        };
        let mut ps = armed(3, 10);
        got += &run(
            &defs_with(seg.clone()),
            &mut ps,
            &[(50, keys(A), 3), (50, keys(R), 1), (50, keys(0), 14)],
        );
        got += "--\n";
        let quick_bolt = WeaponDef {
            rechamber_bolt_time: 300,
            ..seg
        };
        let mut ps = armed(3, 10);
        got += &run(
            &defs_with(quick_bolt),
            &mut ps,
            &[(50, keys(A), 3), (50, keys(R), 1), (50, keys(0), 14)],
        );
        same(&got, BOLTRELOAD);
    }

    /// `PM_Weapon_ReloadDelayedAction` (0x806258b..0x8062714): the brass ends the step.
    #[test]
    fn an_unchambered_start_without_an_add_time_adds_no_rounds() {
        let d = WeaponDef {
            bolt_action: true,
            rechamber_bolt_time: 150,
            reload_start_add_time: 0,
            ..segmented()
        };
        let mut ps = armed(2, 10);
        ps.weapon_state = weapon::state::RELOAD_OPEN;
        ps.weapon_time = 100;
        ps.weaponrechamber[0] |= 1 << 1;
        let events = ps.event_sequence;
        weapon::reload_delay_out(&mut ps, &d);
        assert_eq!(ps.weaponrechamber[0] & 1 << 1, 0, "the bolt is worked");
        assert_eq!(ps.event_sequence, events + 1, "EV_EJECT_BRASS alone");
        assert_eq!((ps.ammoclip[SLOT], ps.ammo[SLOT]), (2, 10));
    }

    #[test]
    fn a_switch_mid_reload_stops_its_sound_and_raises_the_other_weapon() {
        let defs = vec![WeaponDef::default(), def(1), second()];
        let mut got = String::new();
        let mut ps = two_armed(2, 10, 3);
        let steps = [
            (50, gun(R, 1), 1),
            (50, gun(0, 1), 2),
            (50, gun(0, 2), 10),
            (50, gun(0, 1), 6),
            (50, gun(0, 2), 2),
            (50, gun(0, 1), 4),
        ];
        got += &run(&defs, &mut ps, &steps);
        got += "--\n";
        // Empty, then an unowned and an out-of-range byte.
        let mut ps = two_armed(0, 0, 0);
        let steps = [
            (50, gun(0, 2), 8),
            (50, gun(0, 3), 2),
            (50, gun(0, 9), 2),
            (50, gun(0, 1), 8),
        ];
        got += &run(&defs, &mut ps, &steps);
        same(&got, SWITCH);
    }

    #[test]
    fn an_alt_switch_and_a_pistol_change_quick() {
        let mut got = String::new();
        let alt = WeaponDef {
            alt_weapon: 2,
            ..def(1)
        };
        let defs = vec![WeaponDef::default(), alt, second()];
        let mut ps = two_armed(2, 10, 3);
        let steps = [(50, gun(0, 2), 3), (50, gun(0, 1), 6)];
        got += &run(&defs, &mut ps, &steps);
        got += "--\n";
        let pistol = WeaponDef {
            weap_class: weapon::WEAPCLASS_PISTOL,
            ..second()
        };
        let defs = vec![WeaponDef::default(), def(1), pistol];
        let mut ps = two_armed(2, 10, 3);
        got += &run(&defs, &mut ps, &[(50, gun(0, 2), 6)]);
        got += "--\n";
        // Sprinting, an alt switch is a plain one with no anim.
        let defs = vec![
            WeaponDef::default(),
            WeaponDef {
                alt_weapon: 2,
                ..def(1)
            },
            second(),
        ];
        let mut ps = two_armed(2, 10, 3);
        ps.pm_flags |= pmf::SPRINTING;
        ps.weapon_state = weapon::state::SPRINT_HOLD;
        got += &run(&defs, &mut ps, &[(50, gun(0, 2), 7)]);
        same(&got, ALT);
    }

    #[test]
    fn an_empty_clip_only_weapon_is_taken_once_it_is_put_away() {
        let only = WeaponDef {
            clip_only: true,
            ..def(1)
        };
        let defs = vec![WeaponDef::default(), only, second()];
        let mut ps = two_armed(0, 0, 3);
        let got = run(&defs, &mut ps, &[(50, gun(0, 2), 8)]);
        same(&got, CLIPONLY);
    }

    #[test]
    fn the_sprint_lowers_the_gun_and_its_end_raises_it() {
        let mut got = String::new();
        let mut ps = armed(5, 10);
        ps.pm_flags |= pmf::SPRINTING;
        got += &run(&defs_with(def(0)), &mut ps, &[(50, keys(0), 4)]);
        ps.pm_flags &= !pmf::SPRINTING;
        got += &run(&defs_with(def(0)), &mut ps, &[(50, keys(0), 4)]);
        got += "--\n";
        // Mid-raise the sprint waits; a reload holds it off too.
        let mut ps = armed(2, 10);
        got += &run(&defs_with(def(0)), &mut ps, &[(50, keys(R), 1)]);
        ps.pm_flags |= pmf::SPRINTING;
        got += &run(&defs_with(def(0)), &mut ps, &[(50, keys(0), 10)]);
        same(&got, SPRINT);
    }

    #[test]
    fn the_night_vision_press_flips_its_flag_and_leaves_the_gun_alone() {
        const NV: u32 = button::NIGHT_VISION;
        let mut ps = armed(5, 10);
        let got = run(
            &defs_with(def(3)),
            &mut ps,
            &[
                (30, keys(NV), 2),
                (30, keys(A), 1),
                (30, keys(A | NV), 1),
                (30, keys(A), 5),
                (30, keys(NV), 1),
            ],
        );
        same(&got, NIGHT_VISION);
    }

    #[test]
    fn the_ladder_and_disabled_weapons_put_the_gun_away() {
        let defs = vec![WeaponDef::default(), def(1), second()];
        let mut got = String::new();
        let mut ps = two_armed(2, 10, 3);
        ps.pm_flags |= pmf::LADDER;
        got += &run(&defs, &mut ps, &[(50, gun(0, 1), 4)]);
        ps.pm_flags &= !pmf::LADDER;
        got += &run(&defs, &mut ps, &[(50, gun(0, 1), 4)]);
        got += "--\n";
        let mut ps = two_armed(2, 10, 3);
        ps.weap_flags |= weapon::wf::DISABLED;
        got += &run(&defs, &mut ps, &[(50, gun(0, 1), 4)]);
        ps.weap_flags &= !weapon::wf::DISABLED;
        got += &run(&defs, &mut ps, &[(50, gun(0, 2), 8)]);
        got += "--\n";
        // A weapon taken from the hand goes away on its own.
        let mut ps = two_armed(2, 10, 3);
        ps.weapons[0] &= !(1 << 1);
        got += &run(&defs, &mut ps, &[(50, gun(0, 1), 4)]);
        got += "--\n";
        // Frozen, the cmd's change waits.
        let mut ps = two_armed(2, 10, 3);
        ps.pm_flags |= pmf::FROZEN;
        got += &run(&defs, &mut ps, &[(50, gun(0, 2), 2)]);
        same(&got, LADDER);
    }

    const BOLT: &str = concat!(
        "+50 s5 a202 c4 r10 B2 t80 n1 k160 sp63.75 [26:0]\n",
        "+150 s6 a204 c4 r10 B2 t400 d150 n1 k60 [28:0]\n",
        "+200 s6 a204 c4 r10 B2 t350 d100 n1 k10\n",
        "+300 s6 a204 c4 r10 t250 n1 [29:0]\n",
        "+550 s0 a204 c4 r10\n",
        "+800 s0 a204 c4 r10\n",
        "+850 s5 a2 c3 r10 B2 t80 n1 k160 sp63.75 [26:0]\n",
        "+950 s6 a4 c3 r10 B2 t400 d150 n1 k60 [28:0]\n",
    );
    const BURST: &str = concat!(
        "+30 s5 a202 c4 r10 t80 n1 k160 sp63.75 [26:0]\n",
        "+120 s5 a2 c3 r10 t80 n2 k70 sp63.75 [26:0]\n",
        "+210 s5 a202 c2 r10 t80 n3 sp63.75 [26:0]\n",
        "+300 s0 c2 r10 t200 n3\n",
        "+420 s0 c2 r10 t80 n3\n",
        "+510 s0 c2 r10\n",
        "+540 s5 a202 c1 r10 t80 n1 k160 sp63.75 [26:0]\n",
        "+630 s5 a3 r10 t80 n2 k70 sp63.75 [27:0]\n",
        "+720 s7 a20e r10 t400 d200 [14:0 19:0 16:0]\n",
        "+810 s7 a20e r10 t310 d110\n",
    );
    const PERKS: &str = concat!(
        "+16 s5 a202 c1 r3 t80 k160 sp63.75 [26:0]\n",
        "+80 s5 a3 r3 t80 k96 sp63.75 [27:0]\n",
        "+144 s7 a20e r3 t400 d200 k32 [14:0 19:0 16:0]\n",
        "+256 s7 a20e c3 t176 [20:0]\n",
        "+352 s0 c3\n",
        "+368 s5 a202 c2 t80 k160 sp63.75 [26:0]\n",
        "+432 s5 a2 c1 t80 k96 sp63.75 [26:0]\n",
        "+480 s5 a2 c1 t17 k48\n",
        "--\n",
        "+50 s5 c2 r10 t233 d633\n",
        "--\n",
        "+50 s5 c2 r10 t200 d600\n",
        "--\n",
        "+50 s5 a202 c1 r10 t80 sp63.75 [26:0]\n",
    );
    const EMPTY: &str = concat!(
        "+50 s5 a203 t80 k160 sp63.75 [27:0 11:0]\n",
        "+150 s5 t500 k60 [11:0]\n",
        "+650 s5 t500 [11:0]\n",
        "+700 s5 t450\n",
    );
    const PRONE: &str = concat!(
        "+50 s5 a202 c4 r10 p1 t80 n1 k160 sp63.75 [26:0]\n",
        "+100 s5 a202 c4 r10 p1 t30 n1 k110\n",
        "+150 s0 c4 r10 p1 t1 n1 k60\n",
        "+50 s0 a200 c4 r10 k10\n",
        "+100 s0 a200 c4 r10\n",
    );
    const SIGHTED: &str = concat!("+50 s5 c5 r10 t80 d200 k200\n", "+300 s5 c5 r10 t30 d150\n",);
    const GRENADE: &str = concat!(
        "+50 s5 a21a c3 d150 n1 g3000 [25:1]\n",
        "+200 s5 a2 c2 t300 n2 g3000 sp63.75 [26:0]\n",
        "+300 s5 a2 c2 t200 n2 g3000\n",
        "+350 s0 a1 c2 n2 g3000\n",
        "+800 s0 a1 c2 n2 g3000\n",
    );
    const FREEZE: &str = concat!(
        "+50 s0 c5 r10\n",
        "+100 s0 c5 r10\n",
        "+50 s5 a202 c4 r10 t80 k160 sp63.75 [26:0]\n",
        "+100 s5 a202 c4 r10 t30 k110\n",
    );
    const BOLTRELOAD: &str = concat!(
        "+50 s5 a202 c2 r10 B2 t80 n1 k160 sp63.75 [26:0]\n",
        "+150 s6 a204 c2 r10 B2 t400 d150 n1 k60 [28:0]\n",
        "+200 s7 ad c2 r10 B2 t600 d150 k10 [14:0 19:0 15:0]\n",
        "+350 s7 ad c2 r10 t450 d250 [29:0]\n",
        "+600 s7 ad c5 r7 t200 [20:0]\n",
        "+800 s0 a200 c5 r7\n",
        "+900 s0 a200 c5 r7\n",
        "--\n",
        "+50 s5 a202 c2 r10 B2 t80 n1 k160 sp63.75 [26:0]\n",
        "+150 s6 a204 c2 r10 B2 t400 d150 n1 k60 [28:0]\n",
        "+200 s9 af c2 r10 B2 t200 d100 k10 [14:0 19:0 17:0]\n",
        "+300 s9 af c2 r10 t100 d99 [29:0]\n",
        "+400 s7 a20d c3 r9 t150 d100 [20:0 15:0]\n",
        "+500 s7 a20d c4 r8 t50 [20:0]\n",
        "+550 s11 a10 c4 r8 t120 [18:0]\n",
        "+700 s0 a200 c4 r8\n",
        "+900 s0 a200 c4 r8\n",
        "--\n",
        "+50 s5 a202 c2 r10 B2 t80 n1 k160 sp63.75 [26:0]\n",
        "+150 s6 a204 c2 r10 B2 t400 d300 n1 k60 [28:0]\n",
        "+200 s9 af c2 r10 B2 t200 d100 k10 [14:0 19:0 17:0]\n",
        "+300 s9 af c2 r10 t100 d99 [29:0]\n",
        "+400 s7 a20d c3 r9 t150 d100 [20:0 15:0]\n",
        "+500 s7 a20d c4 r8 t50 [20:0]\n",
        "+550 s11 a10 c4 r8 t120 [18:0]\n",
        "+700 s0 a200 c4 r8\n",
        "+900 s0 a200 c4 r8\n",
    );
    const PARTIAL: &str = concat!(
        "+50 s0 c3 r10\n",
        "+100 s0 c3 r10\n",
        "--\n",
        "+50 s7 a20d c2 r10 t300 d200 [14:0 19:0 15:0]\n",
        "+100 s7 a20d c2 r10 t250 d150\n",
        "--\n",
        "+50 s0 c1 r10\n",
        "+100 s0 c1 r10\n",
        "--\n",
        "+50 s7 a20e r10 t400 d200 [14:0 19:0 16:0]\n",
        "+100 s7 a20e r10 t350 d150\n",
        "--\n",
        "+50 s0 c1 r10\n",
        "+100 s0 c1 r10\n",
        "--\n",
        "+50 s7 a20d c1 r2 t300 d200 [14:0 19:0 15:0]\n",
        "+250 s7 a20d c3 t100 [20:0]\n",
        "+350 s0 c3\n",
        "+450 s0 c3\n",
    );
    const SEGMENTED: &str = concat!(
        "+50 s9 a20f c1 r2 t200 d100 [14:0 19:0 17:0]\n",
        "+150 s9 a20f c2 r1 t100 [20:0]\n",
        "+250 s7 ad c2 r1 t150 d100 [15:0]\n",
        "+350 s7 ad c3 t50 [20:0]\n",
        "+400 s11 a210 c3 t120 [18:0]\n",
        "+550 s0 c3\n",
        "+1150 s0 c3\n",
        "--\n",
        "+50 s9 a20f c1 r10 t200 d100 [14:0 19:0 17:0]\n",
        "+150 s9 a20f c2 r9 t100 [20:0]\n",
        "+250 s7 ad c2 r9 t150 d100 [15:0]\n",
        "+350 s7 ad c3 r8 t50 [20:0]\n",
        "+400 s7 a20d c3 r8 t150 d100 [15:0]\n",
        "+500 s7 a20d c4 r7 t50 [20:0]\n",
        "+550 s11 a10 c4 r7 t120 [18:0]\n",
        "+700 s0 a200 c4 r7\n",
        "+1150 s0 a200 c4 r7\n",
        "--\n",
        "+50 s9 a20f r10 t200 d100 [14:0 19:0 17:0]\n",
        "+150 s9 a20f c1 r9 t100 [20:0]\n",
        "+250 s7 ad c1 r9 t150 d100 [15:0]\n",
        "+350 s7 ad c2 r8 t50 [20:0]\n",
        "+400 s7 a20d c2 r8 t150 d100 [15:0]\n",
        "+500 s7 a20d c3 r7 t50 [20:0]\n",
        "+550 s7 ad c3 r7 t150 d100 [15:0]\n",
        "+650 s7 ad c4 r6 t50 [20:0]\n",
        "+700 s11 a210 c4 r6 t120 [18:0]\n",
        "+850 s0 c4 r6\n",
        "+1150 s0 c4 r6\n",
        "--\n",
        "+50 s9 a20f c2 r10 t200 [14:0 19:0 17:0]\n",
        "+250 s7 ad c2 r10 t150 d100 [15:0]\n",
        "+350 s7 ad c3 r9 t50 [20:0]\n",
        "+400 s7 a20d c3 r9 t150 d100 [15:0]\n",
        "+500 s7 a20d c4 r8 t50 [20:0]\n",
        "+550 s11 a10 c4 r8 t120 [18:0]\n",
        "+700 s0 a200 c4 r8\n",
        "+850 s0 a200 c4 r8\n",
    );
    const SWITCH: &str = concat!(
        "+50 s7 a20d c2 r10 C3 R7 t300 d200 [14:0 19:0 15:0]\n",
        "+150 s7 a20d c2 r10 C3 R7 t200 d100\n",
        "+200 s3 aa c2 r10 C3 R7 t100 [2:7 23:0]\n",
        "+300 s1 a20c c2 r10 C3 R7 w2 O6 t300 sp255 [22:0]\n",
        "+600 s0 c2 r10 C3 R7 w2 O6\n",
        "+650 s0 c2 r10 C3 R7 w2 O6\n",
        "+700 s3 a20a c2 r10 C3 R7 w2 O6 t110 [23:0]\n",
        "+850 s1 ab c2 r10 C3 R7 O6 t100 sp255 [21:0]\n",
        "+950 s0 a200 c2 r10 C3 R7 O6\n",
        "+1000 s3 aa c2 r10 C3 R7 O6 t100 [23:0]\n",
        "+1050 s3 aa c2 r10 C3 R7 O6 t50\n",
        "+1100 s0 a1 c2 r10 C3 R7 O6\n",
        "+1250 s0 a1 c2 r10 C3 R7 O6\n",
        "--\n",
        "+50 s1 a16 R7 w2 O6 t130 sp255 [23:0 22:0]\n",
        "+200 s0 a200 R7 w2 O6\n",
        "+250 s7 ae R7 w2 O6 t400 d200 [14:0 19:0 16:0]\n",
        "+400 s7 ae R7 w2 O6 t250 d50\n",
        "+450 s7 ae C5 R2 w2 O6 t200 [20:0]\n",
        "+500 s7 ae C5 R2 w2 O6 t150\n",
        "+600 s7 ae C5 R2 w2 O6 t50\n",
        "+650 s3 a20a C5 R2 w2 O6 t110 [2:7 23:0]\n",
        "+800 s1 a16 C5 R2 O6 sp255 [21:0]\n",
        "+850 s0 a200 C5 R2 O6\n",
        "+1000 s0 a200 C5 R2 O6\n",
    );
    const ALT: &str = concat!(
        "+50 s2 a12 c2 r10 C3 R7 w2 O6 t45 sp128 [24:0]\n",
        "+100 s0 a200 c2 r10 C3 R7 w2 O6\n",
        "+150 s0 a200 c2 r10 C3 R7 w2 O6\n",
        "+200 s3 aa c2 r10 C3 R7 w2 O6 t110 [23:0]\n",
        "+350 s1 a20b c2 r10 C3 R7 O6 t100 sp255 [21:0]\n",
        "+450 s0 c2 r10 C3 R7 O6\n",
        "--\n",
        "+50 s1 ac c2 r10 C3 R7 w2 O6 t300 sp255 [23:0 22:0]\n",
        "+300 s1 ac c2 r10 C3 R7 w2 O6 t50\n",
        "--\n",
        "+50 s3 c2 r10 C3 R7 t100 [23:0]\n",
        "+150 s1 a20c c2 r10 C3 R7 w2 O6 t300 sp255 [22:0]\n",
        "+350 s1 a20c c2 r10 C3 R7 w2 O6 t100\n",
    );
    const CLIPONLY: &str = concat!(
        "+50 s1 ac C3 R7 w2 W4 O6 t300 sp255 [23:0 22:0]\n",
        "+350 s0 a200 C3 R7 w2 W4 O6\n",
        "+400 s0 a200 C3 R7 w2 W4 O6\n",
    );
    const AUTO: &str = concat!(
        "+50 s7 a20e r10 t400 d200 [14:0 19:0 16:0]\n",
        "+150 s7 a20e r10 t300 d100\n",
        "--\n",
        "+50 s23 r10\n",
        "+100 s23 r10\n",
        "--\n",
        "+50 s0 r10\n",
        "+100 s7 a20e r10 t400 d200 [14:0 19:0 16:0]\n",
        "--\n",
        "+50 s0 c5 r10\n",
        "+50 s7 a20d c3 r10 t300 d200 [14:0 19:0 15:0]\n",
        "+100 s7 a20d c3 r10 t250 d150\n",
    );
    const LADDER: &str = concat!(
        "+50 s1 a16 c2 r10 C3 R7 w0 O3 sp255 [23:0 22:0]\n",
        "+100 s0 a200 c2 r10 C3 R7 w0 O3\n",
        "+200 s0 a200 c2 r10 C3 R7 w0 O3\n",
        "+50 s1 ab c2 r10 C3 R7 w1 t100 sp255\n",
        "+150 s0 a200 c2 r10 C3 R7 w1\n",
        "+200 s0 a200 c2 r10 C3 R7 w1\n",
        "--\n",
        "+50 s3 a20a f80 c2 r10 C3 R7 t100 [23:0]\n",
        "+150 s1 a16 f80 c2 r10 C3 R7 w0 O3 sp255 [22:0]\n",
        "+200 s0 a200 f80 c2 r10 C3 R7 w0 O3\n",
        "+50 s1 ac c2 r10 C3 R7 w2 O7 t300 sp255\n",
        "+350 s0 a200 c2 r10 C3 R7 w2 O7\n",
        "+400 s0 a200 c2 r10 C3 R7 w2 O7\n",
        "--\n",
        "+50 s1 a216 c2 r10 C3 R7 w0 O3 sp255 [22:0]\n",
        "+100 s0 c2 r10 C3 R7 w0 O3\n",
        "+200 s0 c2 r10 C3 R7 w0 O3\n",
        "--\n",
        "+50 s0 c2 r10 C3 R7\n",
        "+100 s0 c2 r10 C3 R7\n",
    );
    const NIGHT_VISION: &str = concat!(
        "+30 s0 f40 c5 r10 [64:0]\n",
        "+60 s0 f40 c5 r10\n",
        "+90 s5 a202 f40 c4 r10 t80 n1 k160 sp63.75 [26:0]\n",
        "+120 s5 a202 f40 c4 r10 t50 n1 k130\n",
        "+180 s5 a2 f40 c3 r10 t80 n2 k70 sp63.75 [26:0]\n",
        "+270 s5 a202 f40 c2 r10 t80 n3 sp63.75 [26:0]\n",
        "+300 s5 a202 c2 r10 t50 n3 [65:0]\n",
    );
    const SPRINT: &str = concat!(
        "+50 s22 a217 c5 r10 t100\n",
        "+150 s23 a18 c5 r10\n",
        "+200 s23 a18 c5 r10\n",
        "+50 s24 a219 c5 r10 t100\n",
        "+150 s0 c5 r10\n",
        "+200 s0 c5 r10\n",
        "--\n",
        "+50 s7 a20d c2 r10 t300 d200 [14:0 19:0 15:0]\n",
        "+50 s22 a17 c2 r10 t100\n",
        "+150 s23 a218 c2 r10\n",
        "+500 s23 a218 c2 r10\n",
    );
    const INTERRUPT: &str = concat!(
        "+50 s9 a20f c1 r10 t200 d100 [14:0 19:0 17:0]\n",
        "+100 s9 a20f c1 r10 t150 d50\n",
        "+150 s9 a20f c2 r9 t100 [20:0]\n",
        "+200 s10 a20f c2 r9 t50\n",
        "+250 s11 a10 c2 r9 t120 [18:0]\n",
        "+400 s0 a200 c2 r9\n",
        "+500 s0 a200 c2 r9\n",
        "--\n",
        "+50 s9 a20f c1 r10 t200 d100 [14:0 19:0 17:0]\n",
        "+150 s9 a20f c2 r9 t100 [20:0]\n",
        "+250 s7 ad c2 r9 t150 d100 [15:0]\n",
        "+350 s7 ad c3 r8 t50 [20:0]\n",
        "+400 s11 a210 c3 r8 t120 [18:0]\n",
        "+550 s0 c3 r8\n",
        "+800 s0 c3 r8\n",
        "--\n",
        "+50 s9 a20f c1 r10 t200 d100 [14:0 19:0 17:0]\n",
        "+150 s9 a20f c2 r9 t100 [20:0]\n",
        "+250 s7 ad c2 r9 t150 d100 [15:0]\n",
        "+300 s8 ad c2 r9 t100 d50\n",
        "+350 s8 ad c3 r8 t50 [20:0]\n",
        "+400 s11 a210 c3 r8 t120 [18:0]\n",
        "+550 s0 c3 r8\n",
        "+600 s5 a202 c2 r8 t80 n1 k160 sp63.75 [26:0]\n",
        "+700 s0 c2 r8 t1 n1 k60\n",
        "+850 s0 c2 r8 t1 n1\n",
        "--\n",
        "+50 s9 a20f r10 t200 d100 [14:0 19:0 17:0]\n",
        "+150 s9 a20f c1 r9 t100 [20:0]\n",
        "+200 s10 a20f c1 r9 t50\n",
        "+250 s11 a10 c1 r9 t120 [18:0]\n",
        "+400 s0 a200 c1 r9\n",
        "+700 s0 a200 c1 r9\n",
        "--\n",
        "+40 s9 a20f c1 r10 t200 d100 [14:0 19:0 17:0]\n",
        "+80 s9 a20f c1 r10 t160 d60\n",
        "+120 s9 a20f c1 r10 t120 d20\n",
        "+130 s9 a20f c1 r10 t110 d10\n",
        "+140 s10 a20f c2 r9 t100 [20:0]\n",
        "+260 s11 a10 c2 r9 t120 [18:0]\n",
        "+380 s0 a200 c2 r9\n",
        "+420 s0 a200 c2 r9\n",
        "--\n",
        "+50 s9 a20f r10 t200 d100 [14:0 19:0 17:0]\n",
        "+150 s9 a20f r10 t100\n",
        "+200 s10 a20f r10 t50\n",
        "+250 s8 ae r10 t250 d100 [16:0]\n",
        "+350 s8 ae c1 r9 t150 [20:0]\n",
        "+500 s11 a210 c1 r9 t120 [18:0]\n",
        "+650 s0 c1 r9\n",
        "+700 s0 c1 r9\n",
    );

    /// The sight, the spread, the breath, the offhand and the melee.
    mod hands {
        use super::*;

        /// A rifle in slot 1 that sights and swings, a cooking frag in
        /// slot 2, a smoke in 3 and a flash in 4, each its own ammo slot.
        fn rifle() -> WeaponDef {
            WeaponDef {
                aim_down_sight: true,
                quick_drop_time: 60,
                quick_raise_time: 70,
                melee_damage: 50,
                melee_time: 300,
                melee_delay: 100,
                melee_charge_time: 500,
                melee_charge_delay: 150,
                position_reload_trans_time: 100,
                oo_pos_anim_length: [1.0 / 150.0, 1.0 / 100.0],
                hip_spread_stand_min: 2.0,
                hip_spread_stand_max: 8.0,
                hip_spread_ducked_min: 1.0,
                hip_spread_ducked_max: 6.0,
                hip_spread_prone_min: 0.5,
                hip_spread_prone_max: 4.0,
                hip_spread_decay_rate: 2.0,
                hip_spread_ducked_decay: 1.5,
                hip_spread_prone_decay: 3.0,
                hip_spread_turn_add: 0.6,
                hip_spread_move_add: 0.8,
                ..def(1)
            }
        }

        fn offhand(slot: usize, class: i32) -> WeaponDef {
            WeaponDef {
                name: format!("offhand{slot}_mp"),
                weap_type: weapon::WEAPTYPE_GRENADE,
                offhand_class: class,
                ammo_index: slot,
                clip_index: slot,
                clip_size: 2,
                clip_only: true,
                hold_fire_time: 150,
                fire_time: 120,
                fire_delay: 50,
                fuse_time: 1000,
                ..WeaponDef::default()
            }
        }

        fn frag() -> WeaponDef {
            WeaponDef {
                cook_off_hold: true,
                ..offhand(2, weapon::OFFHAND_CLASS_FRAG)
            }
        }

        fn kit(rifle: WeaponDef, frag: WeaponDef) -> Vec<WeaponDef> {
            vec![
                WeaponDef::default(),
                rifle,
                frag,
                offhand(3, weapon::OFFHAND_CLASS_SMOKE),
                offhand(4, weapon::OFFHAND_CLASS_FLASH),
            ]
        }

        fn stock() -> Vec<WeaponDef> {
            kit(rifle(), frag())
        }

        /// A player with the rifle up, two frags, a smoke and a flash.
        fn kitted() -> PlayerState {
            let mut ps = armed(5, 10);
            ps.other_flags |= POF_PLAYER;
            ps.weapons[0] |= 0b11100;
            ps.ammoclip[2] = 2;
            ps.ammoclip[3] = 1;
            ps.ammoclip[4] = 1;
            ps
        }

        const F: u32 = button::FRAG;
        const S: u32 = button::SMOKE;
        const M: u32 = button::MELEE;
        const ADS: u32 = button::ADS_MODE;

        #[test]
        fn a_cooked_frag_runs_its_fuse_down_while_the_key_holds() {
            let mut got = run(
                &stock(),
                &mut kitted(),
                &[(50, keys(F), 12), (50, keys(0), 10)],
            );
            got += "--\n";
            // Not cooked, the fuse waits for the release.
            let d = kit(rifle(), offhand(2, weapon::OFFHAND_CLASS_FRAG));
            got += &run(&d, &mut kitted(), &[(50, keys(F), 10), (50, keys(0), 8)]);
            same(&got, COOK);
        }

        #[test]
        fn a_frag_held_past_its_fuse_goes_off_in_the_hand() {
            let d = kit(
                rifle(),
                WeaponDef {
                    fuse_time: 300,
                    ..frag()
                },
            );
            let mut got = run(&d, &mut kitted(), &[(50, keys(F), 14), (50, keys(0), 4)]);
            got += "--\n";
            // A grenade thrown back costs no round.
            let mut ps = kitted();
            ps.throw_back_grenade_owner = 5;
            ps.throw_back_grenade_time_left = 300;
            ps.ammoclip[2] = 0;
            got += &run(&d, &mut ps, &[(50, keys(F), 14), (50, keys(0), 4)]);
            same(&got, SUICIDE);
        }

        #[test]
        fn the_smoke_key_throws_the_smoke_or_under_offhand_secondary_the_flash() {
            let mut got = run(
                &stock(),
                &mut kitted(),
                &[(50, keys(S), 1), (50, keys(0), 12)],
            );
            got += "--\n";
            let mut ps = kitted();
            ps.offhand_secondary = 1;
            got += &run(&stock(), &mut ps, &[(50, keys(S), 1), (50, keys(0), 12)]);
            same(&got, SMOKE);
        }

        #[test]
        fn the_offhand_keys_wait_out_the_sprint_and_click_on_an_empty_class() {
            let mut got = String::new();
            let mut ps = kitted();
            ps.pm_flags |= pmf::SPRINTING;
            ps.weapon_state = weapon::state::SPRINT_HOLD;
            got += &run(&stock(), &mut ps, &[(50, keys(F), 2)]);
            got += "--\n";
            // No frag left but one held: the click and the frag hint.
            let mut ps = kitted();
            ps.ammoclip[2] = 0;
            got += &run(&stock(), &mut ps, &[(50, keys(F), 2)]);
            got += "--\n";
            // No flash held at all: the click alone.
            let mut ps = kitted();
            ps.offhand_secondary = 1;
            ps.weapons[0] &= !(1 << 4);
            got += &run(&stock(), &mut ps, &[(50, keys(S), 1)]);
            got += "--\n";
            // A special grenade held but spent: the special hint.
            let mut ps = kitted();
            ps.ammoclip[3] = 0;
            got += &run(&stock(), &mut ps, &[(50, keys(S), 1)]);
            got += "--\n";
            // The cmd's offhand byte is taken where held, not where not.
            let mut ps = kitted();
            let pick = |o| Cmd {
                offhand: o,
                ..keys(0)
            };
            got += &run(&stock(), &mut ps, &[(50, pick(3), 1), (50, pick(6), 1)]);
            got += "--\n";
            // Weapons off, on a turret, or mid-throw the keys do nothing.
            let mut ps = kitted();
            ps.weap_flags |= weapon::wf::DISABLED;
            got += &run(&stock(), &mut ps, &[(50, keys(F), 1)]);
            let mut ps = kitted();
            ps.weapon_state = weapon::state::GRENADE_HELD;
            ps.off_hand_index = 3;
            got += &run(&stock(), &mut ps, &[(50, keys(F), 1)]);
            same(&got, BARRED);
        }

        #[test]
        fn empty_hands_go_straight_to_the_pin_unless_a_use_hint_shows() {
            let mut got = String::new();
            for hint in [ENTITYNUM_NONE, 0] {
                let mut ps = kitted();
                ps.weapon = 0;
                ps.cursor_hint_ent_index = hint;
                got += &run(&stock(), &mut ps, &[(50, keys(F), 1), (50, keys(0), 9)]);
                got += "--\n";
            }
            same(&got, EMPTYHANDS);
        }

        #[test]
        fn a_hold_to_throw_grenade_let_go_early_is_put_back() {
            let d = kit(
                rifle(),
                WeaponDef {
                    hold_button_to_throw: true,
                    ..frag()
                },
            );
            let mut got = run(&d, &mut kitted(), &[(50, keys(F), 3), (50, keys(0), 3)]);
            got += "--\n";
            // Held past the pin it throws as soon as it can.
            got += &run(&d, &mut kitted(), &[(50, keys(F), 6), (50, keys(0), 6)]);
            got += "--\n";
            // A main-hand one let go in its shot goes back to ready.
            let main = WeaponDef {
                weap_type: weapon::WEAPTYPE_GRENADE,
                hold_button_to_throw: true,
                fire_time: 300,
                ..def(1)
            };
            let mut ps = kitted();
            got += &run(
                &kit(main, frag()),
                &mut ps,
                &[(50, keys(A), 2), (50, keys(0), 2)],
            );
            got += "--\n";
            // A main-hand grenade held by its key keeps the offhand off;
            // a detonator's key is 0x80000.
            let main = WeaponDef {
                weap_type: weapon::WEAPTYPE_GRENADE,
                fire_time: 300,
                fire_delay: 100,
                ..def(1)
            };
            got += &run(
                &kit(main.clone(), frag()),
                &mut kitted(),
                &[(50, keys(A | F), 3)],
            );
            let det = WeaponDef {
                has_detonator: true,
                ..main
            };
            got += "--\n";
            got += &run(
                &kit(det, frag()),
                &mut kitted(),
                &[(50, keys(0x8_0000 | F), 3)],
            );
            same(&got, CANCEL);
        }

        /// 1.7's recording of `c4_mp`: state 21 on a delay of 230 ms and 830 in all, `EV_DETONATE`
        /// as the delay runs out (cod4-combat.md 2).
        #[test]
        fn the_attack_key_presses_a_detonator() {
            let det = kit(
                WeaponDef {
                    weap_type: weapon::WEAPTYPE_GRENADE,
                    has_detonator: true,
                    detonate_delay: 230,
                    detonate_time: 830,
                    ..def(1)
                },
                frag(),
            );
            let after = |gun: u8, state: i32| {
                let mut ps = kitted();
                ps.weapon_state = state;
                let then = Cmd {
                    weapon: gun,
                    ..Cmd::default()
                };
                let log = run(&det, &mut ps, &[(50, keys(A), 1), (50, then, 20)]);
                let at = |found: &dyn Fn(&str) -> bool| {
                    let line = log.lines().find(|l| found(l))?;
                    line.split(' ').next()?.parse::<i32>().ok()
                };
                let gone = at(&|l| !l.contains(" s21 "));
                let raised = at(&|l| l.contains("[63:0]"));
                (gone, raised, log.matches("63:0").count())
            };
            assert_eq!(after(1, weapon::state::READY), (Some(900), Some(300), 1));
            // Another gun takes the hand on the cmd the delay runs out on, ahead of the event.
            assert_eq!(after(2, weapon::state::READY), (Some(300), None, 0));
            assert_eq!(after(1, weapon::state::SPRINT_HOLD).2, 1, "off a sprint");
            assert_eq!(after(1, weapon::state::FIRE).2, 0, "in its throw");
        }

        #[test]
        fn the_melee_key_swings_hits_and_raises_a_knife() {
            let mut got = run(
                &stock(),
                &mut kitted(),
                &[(50, keys(M), 1), (50, keys(0), 7)],
            );
            got += "--\n";
            let knife = WeaponDef {
                knife_model: true,
                ..rifle()
            };
            got += &run(
                &kit(knife, frag()),
                &mut kitted(),
                &[(50, keys(M), 1), (50, keys(0), 9)],
            );
            got += "--\n";
            // Prone, the swing overrides the prone move.
            let mut ps = kitted();
            ps.pm_flags |= pmf::PRONE;
            got += &run(&stock(), &mut ps, &[(50, keys(M), 1), (50, keys(0), 2)]);
            same(&got, MELEE);
        }

        #[test]
        fn a_melee_cmd_with_a_distance_starts_the_charge_swing() {
            let lunge = Cmd {
                melee_charge_dist: 90,
                melee_charge_yaw: 0x4000,
                ..keys(M)
            };
            let charged = WeaponDef {
                melee_charge_anim: true,
                knife_model: true,
                ..rifle()
            };
            let mut got = run(
                &kit(charged, frag()),
                &mut kitted(),
                &[(50, lunge, 1), (50, keys(0), 13)],
            );
            got += "--\n";
            // No charge anim: the plain swing, the charge still set.
            got += &run(&stock(), &mut kitted(), &[(50, lunge, 1), (50, keys(0), 1)]);
            got += "--\n";
            // A press with no distance clears a charge left over.
            let mut ps = kitted();
            ps.pm_flags |= pmf::MELEE_CHARGE;
            ps.melee_charge_dist = 40;
            ps.melee_charge_yaw = 10.0;
            got += &run(&stock(), &mut ps, &[(50, keys(M), 1)]);
            same(&got, CHARGE);
        }

        #[test]
        fn the_melee_waits_for_its_edge_a_damage_and_no_scope() {
            let mut got = String::new();
            // Held from the last cmd: no edge.
            got += &run(&stock(), &mut kitted(), &[(50, keys(M), 3)]);
            got += "--\n";
            let mut ps = kitted();
            ps.weapon_pos_frac = 0.5;
            let scoped = WeaponDef {
                overlay_reticle: 1,
                ..rifle()
            };
            got += &run(
                &kit(scoped.clone(), frag()),
                &mut ps,
                &[(50, keys(0), 1), (50, keys(M), 1)],
            );
            got += "--\n";
            // Down out of the sight the scope swings.
            let mut ps = kitted();
            got += &run(
                &kit(scoped, frag()),
                &mut ps,
                &[(50, keys(0), 1), (50, keys(M), 1)],
            );
            got += "--\n";
            let blunt = WeaponDef {
                melee_damage: 0,
                ..rifle()
            };
            got += &run(
                &kit(blunt, frag()),
                &mut kitted(),
                &[(50, keys(0), 1), (50, keys(M), 1)],
            );
            got += "--\n";
            // A shot's delay holds it; a reload's does not; a raise does.
            let delayed = WeaponDef {
                fire_delay: 120,
                ..rifle()
            };
            got += &run(
                &kit(delayed, frag()),
                &mut kitted(),
                &[(50, keys(A), 1), (50, keys(M), 1)],
            );
            got += "--\n";
            got += &run(
                &stock(),
                &mut kitted(),
                &[(50, keys(R), 1), (50, keys(M), 1)],
            );
            got += "--\n";
            let mut ps = kitted();
            ps.weapon_state = weapon::state::RAISE;
            ps.weapon_time = 200;
            got += &run(&stock(), &mut ps, &[(50, keys(0), 1), (50, keys(M), 1)]);
            same(&got, NOMELEE);
        }

        #[test]
        fn the_sight_comes_up_on_its_key_and_goes_down_without_it() {
            let got = run(
                &stock(),
                &mut kitted(),
                &[(50, keys(ADS), 5), (50, keys(0), 3)],
            );
            same(&got, SIGHT);
            let arm = Arm {
                rules: Rules {
                    ads_exit_delay: 120,
                    ..Rules::default()
                },
                ..Arm::default()
            };
            for (n, want) in [(1, (1.0, 1420)), (3, (1.0, 1420)), (4, (0.5, 0))] {
                let mut ps = kitted();
                let steps = [(50, keys(ADS), 5), (50, keys(0), n)];
                drive(&arm, &stock(), &mut ps, &steps);
                let got = (ps.weapon_pos_frac, ps.ads_delay_time);
                assert_eq!(got, want, "player_adsExitDelay 120, cmd {n}");
            }
            // `player_scopeExitOnDamage`, `damageCount`, `overlayReticle`.
            for (on, count, overlay, down) in [
                (true, 40, 1, true),
                (false, 40, 1, false),
                (true, 0, 1, false),
                (true, 40, 0, false),
            ] {
                let mut arm = Arm::default();
                arm.rules.scope_exit_on_damage = on;
                let gun = WeaponDef {
                    overlay_reticle: overlay,
                    ..rifle()
                };
                let mut ps = kitted();
                ps.weapon_pos_frac = 1.0;
                ps.damage_count = count;
                drive(&arm, &kit(gun, frag()), &mut ps, &[(50, keys(ADS), 1)]);
                let sighted = ps.pm_flags & pmf::SIGHT != 0;
                let reset = ps.events[0] == weapon::ev::RESET_ADS && ps.event_sequence == 1;
                let got = (ps.weapon_pos_frac, sighted, reset);
                let want = (if down { 0.0 } else { 1.0 }, !down, down);
                assert_eq!(got, want, "exit on damage {on}, {count}, overlay {overlay}");
            }
            // The gun is away in 60 ms, its sight down in 400: the pin's cmd still lowers it, the
            // next reads the grenade in hand (0x8061a4d).
            let slow = WeaponDef {
                oo_pos_anim_length: [1.0 / 150.0, 1.0 / 400.0],
                ..rifle()
            };
            for (n, want) in [
                (2, (weapon::state::OFFHAND_LOWER, 0.875)),
                (3, (weapon::state::GRENADE_PIN, 0.75)),
                (4, (weapon::state::GRENADE_PIN, 0.0)),
            ] {
                let mut ps = kitted();
                ps.weapon_pos_frac = 1.0;
                let steps = [(50, keys(ADS | F), n)];
                run(&kit(slow.clone(), frag()), &mut ps, &steps);
                let got = (ps.weapon_state, ps.weapon_pos_frac);
                assert_eq!(got, want, "a frag drawn from the sight, cmd {n}");
            }
        }

        /// A shot, a throw and a grenade gone off in the hand (0x80641df, 0x8063cc8, 0x8064009).
        #[test]
        fn no_round_goes_under_player_sustain_ammo() {
            for sustain in [false, true] {
                let mut arm = Arm::default();
                arm.rules.sustain_ammo = sustain;
                let left = |steps: &[Step]| {
                    let mut ps = kitted();
                    drive(&arm, &stock(), &mut ps, steps);
                    (ps.ammoclip[SLOT], ps.ammoclip[2])
                };
                let got = [
                    left(&[(50, keys(A), 1)]),
                    left(&[(50, keys(F), 6), (50, keys(0), 8)]),
                    left(&[(50, keys(F), 40)]),
                ];
                let want = match sustain {
                    true => [(5, 2); 3],
                    false => [(4, 2), (5, 1), (5, 1)],
                };
                assert_eq!(got, want, "player_sustainAmmo {sustain}");
            }
        }

        #[test]
        fn the_sprint_key_drops_the_sight_but_a_scope_holding_its_breath() {
            let mut got = run(
                &stock(),
                &mut kitted(),
                &[(50, keys(ADS), 4), (50, keys(ADS | button::SPRINT), 2)],
            );
            got += "--\n";
            let scoped = WeaponDef {
                overlay_reticle: 1,
                ..rifle()
            };
            got += &run(
                &kit(scoped, frag()),
                &mut kitted(),
                &[
                    (50, keys(ADS), 4),
                    (50, keys(ADS | button::SPRINT | 0x2000), 2),
                    (50, keys(ADS | button::SPRINT), 1),
                ],
            );
            same(&got, SPRINTSIGHT);
        }

        #[test]
        fn prone_the_sight_takes_the_keys_edge_or_a_still_body() {
            let mut got = String::new();
            let moving = |b| Cmd {
                forward_move: 127,
                ..keys(b)
            };
            let mut ps = kitted();
            ps.pm_flags |= pmf::PRONE;
            ps.e_flags |= ef::PRONE;
            got += &run(
                &stock(),
                &mut ps,
                &[(50, moving(ADS), 2), (50, moving(0), 1), (50, keys(ADS), 1)],
            );
            got += "--\n";
            // Held into prone while crawling, the sight waits.
            let mut ps = kitted();
            ps.pm_flags |= pmf::PRONE;
            ps.e_flags |= ef::PRONE;
            got += &run(
                &stock(),
                &mut ps,
                &[(50, moving(0), 1), (50, moving(ADS), 1)],
            );
            ps.pm_flags &= !pmf::SIGHT;
            got += &run(&stock(), &mut ps, &[(50, keys(ADS), 1)]);
            got += "--\n";
            // A scope part way into its sight sights whatever the move.
            let scoped = WeaponDef {
                overlay_reticle: 1,
                ..rifle()
            };
            let mut ps = kitted();
            ps.pm_flags |= pmf::PRONE;
            ps.e_flags |= ef::PRONE;
            ps.weapon_pos_frac = 0.25;
            got += &run(
                &kit(scoped, frag()),
                &mut ps,
                &[(50, moving(ADS), 1), (50, moving(ADS), 2)],
            );
            same(&got, PRONESIGHT);
        }

        #[test]
        fn the_sight_drops_on_a_ladder_a_reload_and_a_rechamber() {
            let mut got = String::new();
            let mut defs = stock();
            defs.push(WeaponDef {
                ammo_index: 5,
                clip_index: 5,
                ..rifle()
            });
            let mut ps = kitted();
            ps.weapons[0] |= 1 << 5;
            ps.weapon_pos_frac = 1.0;
            ps.pm_flags |= pmf::LADDER;
            got += &run(&defs, &mut ps, &[(50, keys(ADS), 4)]);
            got += "--\n";
            let mut ps = kitted();
            ps.ammoclip[SLOT] = 2;
            got += &run(
                &stock(),
                &mut ps,
                &[
                    (50, keys(ADS), 4),
                    (50, keys(ADS | R), 1),
                    (50, keys(ADS), 8),
                ],
            );
            got += "--\n";
            let seg = WeaponDef {
                segmented_reload: true,
                reload_start_time: 200,
                reload_start_add: 1,
                reload_ammo_add: 1,
                reload_add_time: 100,
                reload_time: 150,
                reload_end_time: 150,
                ..rifle()
            };
            let mut ps = kitted();
            ps.ammoclip[SLOT] = 4;
            got += &run(
                &kit(seg, frag()),
                &mut ps,
                &[
                    (50, keys(ADS), 4),
                    (50, keys(ADS | R), 1),
                    (50, keys(ADS), 10),
                ],
            );
            got += "--\n";
            for keep in [false, true] {
                let bolt = WeaponDef {
                    bolt_action: true,
                    rechamber_time: 200,
                    rechamber_while_ads: keep,
                    ..rifle()
                };
                let mut ps = kitted();
                got += &run(
                    &kit(bolt, frag()),
                    &mut ps,
                    &[
                        (50, keys(ADS), 4),
                        (50, keys(ADS | A), 1),
                        (50, keys(ADS), 5),
                    ],
                );
                got += "--\n";
            }
            same(&got, LOWERED);
        }

        #[test]
        fn the_sight_is_barred_off_the_ground_on_a_turret_and_on_an_empty_mag() {
            let mut got = String::new();
            let mut ps = kitted();
            ps.pm_type = pm_type::NORMAL_LINKED;
            let arm = Arm {
                almost_ground_plane: true,
                ..Arm::default()
            };
            got += &drive(&arm, &stock(), &mut ps, &[(50, keys(ADS), 2)]);
            got += "--\n";
            let mut ps = kitted();
            ps.other_flags = 0;
            got += &run(&stock(), &mut ps, &[(50, keys(ADS), 2)]);
            got += "--\n";
            let mut ps = kitted();
            ps.weap_flags |= weapon::wf::NO_ADS;
            got += &run(&stock(), &mut ps, &[(50, keys(ADS), 2)]);
            got += "--\n";
            let dry = WeaponDef {
                no_ads_when_mag_empty: true,
                ..rifle()
            };
            let mut ps = kitted();
            ps.ammoclip[SLOT] = 0;
            ps.ammo[SLOT] = 0;
            got += &run(&kit(dry, frag()), &mut ps, &[(50, keys(ADS), 2)]);
            got += "--\n";
            let mut ps = kitted();
            ps.weapon_pos_frac = 0.5;
            ps.e_flags |= 0x100;
            got += &run(&stock(), &mut ps, &[(50, keys(ADS), 1)]);
            got += "--\n";
            let flat = WeaponDef {
                aim_down_sight: false,
                ..rifle()
            };
            let mut ps = kitted();
            ps.weapon_pos_frac = 0.5;
            got += &run(&kit(flat, frag()), &mut ps, &[(50, keys(ADS), 1)]);
            got += "--\n";
            // The empty hand drops the sight at once.
            let mut ps = kitted();
            ps.weapon = 0;
            ps.weapon_pos_frac = 0.5;
            ps.ads_delay_time = 9;
            got += &run(&stock(), &mut ps, &[(50, keys(ADS), 1)]);
            same(&got, BARREDSIGHT);
        }

        #[test]
        fn the_hip_spread_decays_by_stance_and_grows_with_turns_runs_and_air() {
            let mut got = String::new();
            for (pm, e) in [(0, 0), (pmf::DUCKED, ef::CROUCH), (pmf::PRONE, ef::PRONE)] {
                let mut ps = kitted();
                ps.pm_flags |= pm;
                ps.e_flags |= e;
                ps.aim_spread_scale = 200.0;
                ps.spread_override = 4;
                got += &run(&stock(), &mut ps, &[(50, keys(0), 2)]);
            }
            got += "--\n";
            // In the air: half the decay, then the air's add.
            let mut ps = kitted();
            ps.ground_entity_num = ENTITYNUM_NONE;
            ps.aim_spread_scale = 100.0;
            got += &run(&stock(), &mut ps, &[(50, keys(0), 2)]);
            got += "--\n";
            // A turn of the view: the cmd angles move 2 degrees a cmd.
            let mut ps = kitted();
            ps.aim_spread_scale = 50.0;
            let mut steps = Vec::new();
            for i in 1..4u16 {
                steps.push((
                    50,
                    Cmd {
                        angles: [i * 364, i * 182, 0],
                        ..keys(0)
                    },
                    1,
                ));
            }
            got += &run(&stock(), &mut ps, &steps);
            got += "--\n";
            // A run past the threshold, then a crawl's pin at 255.
            let mut ps = kitted();
            ps.aim_spread_scale = 50.0;
            ps.velocity = Vec3::new(150.0, 40.0, 0.0);
            ps.speed = 190;
            let run_cmd = Cmd {
                forward_move: 127,
                ..keys(0)
            };
            got += &run(&stock(), &mut ps, &[(50, run_cmd, 2)]);
            ps.velocity = Vec3::new(8.0, 0.0, 0.0);
            got += &run(&stock(), &mut ps, &[(50, run_cmd, 1)]);
            ps.pm_flags |= pmf::PRONE;
            got += &run(&stock(), &mut ps, &[(50, run_cmd, 1)]);
            got += "--\n";
            // Sighted, no add; under the override state the decay is
            // scaled until the scale comes under 255.
            let mut ps = kitted();
            ps.aim_spread_scale = 120.0;
            ps.weapon_pos_frac = 1.0;
            ps.ground_entity_num = ENTITYNUM_NONE;
            got += &run(&stock(), &mut ps, &[(50, keys(ADS), 1)]);
            let mut ps = kitted();
            ps.aim_spread_scale = 250.0;
            ps.spread_override = 6;
            ps.spread_override_state = 1;
            got += &run(&stock(), &mut ps, &[(50, keys(0), 8)]);
            got += "--\n";
            // No decay rate: a whole 255 off a cmd; empty hands likewise.
            let still = WeaponDef {
                hip_spread_decay_rate: 0.0,
                ..rifle()
            };
            let mut ps = kitted();
            ps.aim_spread_scale = 200.0;
            got += &run(&kit(still, frag()), &mut ps, &[(50, keys(0), 1)]);
            let mut ps = kitted();
            ps.weapon = 0;
            ps.aim_spread_scale = 200.0;
            got += &run(&stock(), &mut ps, &[(50, keys(0), 1)]);
            same(&got, SPREAD);
        }

        #[test]
        fn a_sighted_scope_holds_its_breath_until_it_gasps() {
            let scoped = WeaponDef {
                overlay_reticle: 1,
                oo_pos_anim_length: [1.0 / 50.0, 1.0 / 50.0],
                ..rifle()
            };
            let rules = Rules {
                breath_hold_time: 0.4,
                breath_gasp_time: 0.3,
                ..Rules::default()
            };
            let arm = Arm {
                rules,
                ..Arm::default()
            };
            let hold = keys(ADS | 0x2000);
            let mut got = drive(
                &arm,
                &kit(scoped.clone(), frag()),
                &mut kitted(),
                &[(50, keys(ADS), 1), (50, hold, 12), (50, keys(ADS), 8)],
            );
            got += "--\n";
            // Let go mid-hold it recovers; a fresh press waits for 0.
            let mut ps = kitted();
            got += &drive(
                &arm,
                &kit(scoped.clone(), frag()),
                &mut ps,
                &[
                    (50, keys(ADS), 1),
                    (50, hold, 3),
                    (50, keys(ADS), 1),
                    (50, hold, 4),
                ],
            );
            got += "--\n";
            // The perk adds its 5 s.
            let mut ps = kitted();
            ps.perks |= 0x10;
            got += &drive(
                &arm,
                &kit(scoped.clone(), frag()),
                &mut ps,
                &[(50, keys(ADS), 1), (50, hold, 10)],
            );
            got += "--\n";
            // A plain sight, an item and a hold time of 0 never hold.
            got += &drive(
                &arm,
                &stock(),
                &mut kitted(),
                &[(50, keys(ADS), 4), (50, hold, 2)],
            );
            let item = WeaponDef {
                weap_class: weapon::WEAPCLASS_ITEM,
                ..scoped.clone()
            };
            got += &drive(
                &arm,
                &kit(item, frag()),
                &mut kitted(),
                &[(50, keys(ADS), 1), (50, hold, 2)],
            );
            let none = Arm {
                rules: Rules {
                    breath_hold_time: 0.0,
                    ..rules
                },
                ..Arm::default()
            };
            let mut ps = kitted();
            ps.hold_breath_scale = 3.0;
            ps.hold_breath_timer = 200;
            got += &drive(&none, &kit(scoped, frag()), &mut ps, &[(50, hold, 2)]);
            same(&got, BREATH);
            for (fire_delay, timer) in [(0.0, 150), (0.1, 250), (30.0, 400)] {
                let arm = Arm {
                    rules: Rules {
                        breath_fire_delay: fire_delay,
                        ..rules
                    },
                    ..Arm::default()
                };
                let mut ps = kitted();
                let shot = keys(ADS | 0x2000 | A);
                let steps = [(50, keys(ADS), 1), (50, hold, 2), (50, shot, 1)];
                let scoped = WeaponDef {
                    overlay_reticle: 1,
                    oo_pos_anim_length: [1.0 / 50.0; 2],
                    ..rifle()
                };
                drive(&arm, &kit(scoped, frag()), &mut ps, &steps);
                let got = (ps.weap_flags & 4, ps.hold_breath_timer);
                assert_eq!(got, (0, timer), "player_breath_fire_delay {fire_delay}");
            }
        }

        /// 1.7 tests the hold time with the perk's added (0x8062ea1): at
        /// `player_breath_hold_time` 0 the perk alone holds the breath.
        #[test]
        fn the_perk_holds_the_breath_with_no_hold_time() {
            let scoped = WeaponDef {
                overlay_reticle: 1,
                oo_pos_anim_length: [1.0 / 50.0, 1.0 / 50.0],
                ..rifle()
            };
            // 0.1 s gasps on the third cmd; past an int's range is `cvttss2si`'s 0x80000000.
            for (extra, want) in [(5.0, (4, 150)), (0.1, (0, 400)), (f32::MAX, (0, 0))] {
                let arm = Arm {
                    rules: Rules {
                        breath_hold_time: 0.0,
                        breath_gasp_time: 0.3,
                        perk_extra_breath: extra,
                        ..Rules::default()
                    },
                    ..Arm::default()
                };
                let mut ps = kitted();
                ps.perks |= 0x10;
                let hold = keys(ADS | 0x2000);
                drive(
                    &arm,
                    &kit(scoped.clone(), frag()),
                    &mut ps,
                    &[(50, keys(ADS), 1), (50, hold, 3)],
                );
                let got = (ps.weap_flags & 4, ps.hold_breath_timer);
                assert_eq!(got, want, "perk_extraBreath {extra}");
            }
        }

        /// The breath reads the view weapon's def (0x8062e42): a sighted
        /// scope with the offhand showing (`weapFlags` 2) holds nothing.
        #[test]
        fn the_breath_reads_the_offhand_while_it_shows() {
            let scoped = WeaponDef {
                overlay_reticle: 1,
                oo_pos_anim_length: [1.0 / 50.0, 1.0 / 50.0],
                ..rifle()
            };
            let arm = Arm {
                rules: Rules {
                    breath_hold_time: 0.4,
                    breath_gasp_time: 0.3,
                    ..Rules::default()
                },
                ..Arm::default()
            };
            let defs = kit(scoped, frag());
            let hold = keys(ADS | 0x2000);
            let held = |showing: bool| {
                let mut ps = kitted();
                drive(&arm, &defs, &mut ps, &[(50, keys(ADS), 1)]);
                assert_eq!(ps.weapon_pos_frac, 1.0);
                if showing {
                    ps.weap_flags |= 2;
                    ps.off_hand_index = 2;
                }
                drive(&arm, &defs, &mut ps, &[(50, hold, 3)]);
                (ps.weap_flags & 4, ps.hold_breath_timer)
            };
            assert_eq!(held(false), (4, 150));
            assert_eq!(held(true), (0, 0));
        }

        /// `PM_MeleeChargeUpdate` through the whole step: the charge
        /// stops on a ladder, a turret and a dead or linked body.
        #[test]
        fn a_melee_charge_is_cleared_off_the_plain_walk() {
            let mut got = String::new();
            let charged = |f: &dyn Fn(&mut PlayerState)| {
                let mut ps = standing();
                ps.pm_flags |= pmf::MELEE_CHARGE;
                ps.melee_charge_yaw = 30.0;
                ps.melee_charge_dist = 70;
                f(&mut ps);
                run_steps(&mut ps, 2);
                format!(
                    "{} {} {} {:?}\n",
                    u8::from(ps.pm_flags & pmf::MELEE_CHARGE != 0),
                    ps.melee_charge_dist,
                    ps.melee_charge_time,
                    ps.velocity
                )
            };
            got += &charged(&|_| {});
            got += &charged(&|ps| ps.pm_flags |= pmf::LADDER);
            got += &charged(&|ps| ps.e_flags |= 0x200);
            got += &charged(&|ps| ps.pm_type = pm_type::NORMAL_LINKED);
            got += &charged(&|ps| ps.pm_type = pm_type::DEAD);
            assert_eq!(got, CHARGEOFF, "{got}");
        }

        fn run_steps(ps: &mut PlayerState, n: usize) {
            super::super::run(ps, n, 0, 0, WeaponMove::NONE);
        }

        const COOK: &str = concat!(
            "+50 s15 a213 c5 r10 C2 o2 t60 [34:2 14:0]\n",
            "+150 s16 a1a f2 c5 r10 C2 o2 t150 [32:2]\n",
            "+300 s18 a1a f2 c5 r10 C2 o2 g1000\n",
            "+600 s18 a1a f2 c5 r10 C2 o2 d1 g700\n",
            "+650 s17 a202 f2 c5 r10 C2 o2 t120 d50 g650\n",
            "+700 s19 a202 f2 c5 r10 C1 o2 t70 g600 [33:2]\n",
            "+800 s20 a14 c5 r10 C1 o2 t70 g500\n",
            "+900 s0 a200 c5 r10 C1 o2 g500\n",
            "+1100 s0 a200 c5 r10 C1 o2 g500\n",
            "--\n",
            "+50 s15 a213 c5 r10 C2 o2 t60 [34:2 14:0]\n",
            "+150 s16 a1a f2 c5 r10 C2 o2 t150 [32:2]\n",
            "+300 s18 a1a f2 c5 r10 C2 o2 g1000\n",
            "+500 s18 a1a f2 c5 r10 C2 o2 d1 g1000\n",
            "+550 s17 a202 f2 c5 r10 C2 o2 t120 d50 g1000\n",
            "+600 s19 a202 f2 c5 r10 C1 o2 t70 g1000 [33:2]\n",
            "+700 s20 a14 c5 r10 C1 o2 t70 g1000\n",
            "+800 s0 a200 c5 r10 C1 o2 g1000\n",
            "+900 s0 a200 c5 r10 C1 o2 g1000\n",
        );
        const SUICIDE: &str = concat!(
            "+50 s15 a213 c5 r10 C2 o2 t60 [34:2 14:0]\n",
            "+150 s16 a1a f2 c5 r10 C2 o2 t150 [32:2]\n",
            "+300 s18 a1a f2 c5 r10 C2 o2 g300\n",
            "+600 s18 a1a f2 c5 r10 C1 o2 d1 g-1 [62:2]\n",
            "+700 s18 a1a f2 c5 r10 C1 o2 d1 g-1\n",
            "+750 s17 a202 f2 c5 r10 C1 o2 t120 d50 g-1\n",
            "+800 s19 a202 f2 c5 r10 o2 t70 g-1 [33:2]\n",
            "+900 s20 a14 c5 r10 o2 t70 g-1\n",
            "--\n",
            "+50 s15 a213 c5 r10 o2 t60 [34:2 14:0]\n",
            "+150 s16 a1a f2 c5 r10 o2 t150 [32:2]\n",
            "+300 s18 a1a f2 c5 r10 o2 g300\n",
            "+600 s18 a1a f2 c5 r10 o2 d1 g-1 [62:2]\n",
            "+700 s18 a1a f2 c5 r10 o2 d1 g-1\n",
            "+750 s17 a202 f2 c5 r10 o2 t120 d50 g-1\n",
            "+800 s19 a202 f2 c5 r10 o2 t70 g-1 [33:2 13:0]\n",
            "+900 s20 a14 c5 r10 o2 t70 g-1\n",
        );
        const SMOKE: &str = concat!(
            "+50 s15 a213 c5 r10 C2 o3 t60 [34:3 14:0]\n",
            "+150 s16 a1a f2 c5 r10 C2 o3 t150 [32:3]\n",
            "+300 s18 a1a f2 c5 r10 C2 o3 g1000\n",
            "+350 s17 a202 f2 c5 r10 C2 o3 t120 d50 g1000\n",
            "+400 s19 a202 f2 c5 r10 C2 o3 t70 g1000 [33:3]\n",
            "+500 s20 a14 c5 r10 C2 o3 t70 g1000\n",
            "+600 s0 a200 c5 r10 C2 o3 g1000\n",
            "+650 s0 a200 c5 r10 C2 o3 g1000\n",
            "--\n",
            "+50 s15 a213 c5 r10 C2 o4 t60 [34:4 14:0]\n",
            "+150 s16 a1a f2 c5 r10 C2 o4 t150 [32:4]\n",
            "+300 s18 a1a f2 c5 r10 C2 o4 g1000\n",
            "+350 s17 a202 f2 c5 r10 C2 o4 t120 d50 g1000\n",
            "+400 s19 a202 f2 c5 r10 C2 o4 t70 g1000 [33:4]\n",
            "+500 s20 a14 c5 r10 C2 o4 t70 g1000\n",
            "+600 s0 a200 c5 r10 C2 o4 g1000\n",
            "+650 s0 a200 c5 r10 C2 o4 g1000\n",
        );
        const BARRED: &str = concat!(
            "+50 s23 c5 r10 C2\n",
            "+100 s23 c5 r10 C2\n",
            "--\n",
            "+50 s0 c5 r10 [13:0 67:0]\n",
            "+100 s0 c5 r10 [13:0 67:0]\n",
            "--\n",
            "+50 s0 c5 r10 C2 [13:0]\n",
            "--\n",
            "+50 s0 c5 r10 C2 [13:0 68:0]\n",
            "--\n",
            "+50 s0 c5 r10 C2 o3\n",
            "+100 s0 c5 r10 C2 o3\n",
            "--\n",
            "+50 s3 a20a f80 c5 r10 C2 t100 [23:0]\n",
            "+50 s17 a202 f2 c5 r10 C2 o3 t120 d50\n",
        );
        const EMPTYHANDS: &str = concat!(
            "+50 s16 a21a f2 c5 r10 C2 o2 t150 [34:2 32:2]\n",
            "+200 s18 a21a f2 c5 r10 C2 o2 g1000\n",
            "+250 s17 a2 f2 c5 r10 C2 o2 t120 d50 g950\n",
            "+300 s19 a2 f2 c5 r10 C1 o2 t70 g900 [33:2]\n",
            "+400 s20 a2 c5 r10 C1 o2 d1 g800\n",
            "+450 s0 a200 c5 r10 C1 o2 g800\n",
            "+500 s0 a200 c5 r10 C1 o2 g800\n",
            "--\n",
            "+50 s15 c5 r10 C2 o2 t100 [34:2 14:0]\n",
            "+150 s16 a21a f2 c5 r10 C2 o2 t150 [32:2]\n",
            "+300 s18 a21a f2 c5 r10 C2 o2 g1000\n",
            "+350 s17 a2 f2 c5 r10 C2 o2 t120 d50 g950\n",
            "+400 s19 a2 f2 c5 r10 C1 o2 t70 g900 [33:2]\n",
            "+500 s20 a2 c5 r10 C1 o2 d1 g800\n",
            "--\n",
        );
        const CANCEL: &str = concat!(
            "+50 s15 a213 c5 r10 C2 o2 t60 [34:2 14:0]\n",
            "+150 s16 a1a f2 c5 r10 C2 o2 t150 [32:2]\n",
            "+200 s20 a214 c5 r10 C2 o2 t70\n",
            "+300 s0 c5 r10 C2 o2\n",
            "--\n",
            "+50 s15 a213 c5 r10 C2 o2 t60 [34:2 14:0]\n",
            "+150 s16 a1a f2 c5 r10 C2 o2 t150 [32:2]\n",
            "+300 s18 a1a f2 c5 r10 C2 o2 g1000\n",
            "+350 s17 a202 f2 c5 r10 C2 o2 t120 d50 g950\n",
            "+400 s19 a202 f2 c5 r10 C1 o2 t70 g900 [33:2]\n",
            "+500 s20 a14 c5 r10 C1 o2 t70 g800\n",
            "+600 s0 a200 c5 r10 C1 o2 g800\n",
            "--\n",
            "+50 s5 a2 c4 r10 C2 t300 n1 sp63.75 [25:1 26:0]\n",
            "+100 s5 a2 c4 r10 C2 t250 n1\n",
            "+150 s0 a1 c4 r10 C2 n1\n",
            "+200 s0 a1 c4 r10 C2 n1\n",
            "--\n",
            "+50 s5 a2 c4 r10 C2 t300 n1 sp63.75 [25:1 26:0]\n",
            "+150 s5 a2 c4 r10 C2 t200 n1\n",
            "--\n",
            "+50 s5 a2 c4 r10 C2 t300 n1 sp63.75 [25:1 26:0]\n",
            "+150 s5 a2 c4 r10 C2 t200 n1\n",
        );
        const MELEE: &str = concat!(
            "+50 s12 a208 c5 r10 C2 t300 d100 sp255 [30:0]\n",
            "+150 s13 a208 c5 r10 C2 t200 sp255 [31:0]\n",
            "+350 s0 c5 r10 C2 sp255\n",
            "+400 s0 c5 r10 C2 sp229.5\n",
            "--\n",
            "+50 s12 a208 c5 r10 C2 t300 d100 sp255 [30:0]\n",
            "+150 s13 a208 c5 r10 C2 t200 sp255 [31:0]\n",
            "+350 s14 a14 c5 r10 C2 t70 sp255\n",
            "+450 s0 a200 c5 r10 C2 sp255\n",
            "+500 s0 a200 c5 r10 C2 sp229.5\n",
            "--\n",
            "+50 s12 a208 c5 r10 C2 p1 t300 d100 sp255 [30:0]\n",
            "+150 s13 a208 c5 r10 C2 p1 t200 sp255 [31:0]\n",
        );
        const CHARGE: &str = concat!(
            "+50 s12 a209 c5 r10 C2 m1 md90 my90 t500 d150 sp255 [30:0]\n",
            "+200 s13 a209 c5 r10 C2 m1 md90 my90 t350 sp255 [31:0]\n",
            "+550 s14 a14 c5 r10 C2 m1 md90 my90 t70 sp255\n",
            "+650 s0 a200 c5 r10 C2 m1 md90 my90 sp255\n",
            "+700 s0 a200 c5 r10 C2 m1 md90 my90 sp229.5\n",
            "--\n",
            "+50 s12 a208 c5 r10 C2 m1 md90 my90 t300 d100 sp255 [30:0]\n",
            "+100 s12 a208 c5 r10 C2 m1 md90 my90 t250 d50 sp255\n",
            "--\n",
            "+50 s12 a208 c5 r10 C2 t300 d100 sp255 [30:0]\n",
        );
        const NOMELEE: &str = concat!(
            "+50 s12 a208 c5 r10 C2 t300 d100 sp255 [30:0]\n",
            "+150 s13 a208 c5 r10 C2 t200 sp255 [31:0]\n",
            "--\n",
            "+50 s0 c5 r10 C2 q0.000000011175871\n",
            "+100 s12 a208 c5 r10 C2 t300 d100 sp255 [30:0]\n",
            "--\n",
            "+50 s0 c5 r10 C2\n",
            "+100 s12 a208 c5 r10 C2 t300 d100 sp255 [30:0]\n",
            "--\n",
            "+50 s0 c5 r10 C2\n",
            "+100 s0 c5 r10 C2\n",
            "--\n",
            "+50 s5 c5 r10 C2 t80 d120 n1 k280\n",
            "+100 s5 c5 r10 C2 t30 d70 n1 k230\n",
            "--\n",
            "+50 s0 c5 r10 C2\n",
            "+100 s12 a208 c5 r10 C2 t300 d100 sp255 [30:0]\n",
            "--\n",
            "+50 s1 c5 r10 C2 t150\n",
            "+100 s1 c5 r10 C2 t100\n",
        );
        const SIGHT: &str = concat!(
            "+50 s0 c5 r10 C2 v1 q0.33333334\n",
            "+250 s0 c5 r10 C2 v1 q1\n",
            "+300 s0 c5 r10 C2 q0.5\n",
            "+400 s0 c5 r10 C2\n",
        );
        const SPRINTSIGHT: &str = concat!(
            "+50 s0 c5 r10 C2 v1 q0.33333334\n",
            "+200 s0 c5 r10 C2 v1 q1\n",
            "+250 s0 c5 r10 C2 q0.5 [14:0]\n",
            "+300 s0 c5 r10 C2 q0.000000011175871 [14:0]\n",
            "--\n",
            "+50 s0 c5 r10 C2 v1 q0.33333334\n",
            "+200 s0 c5 r10 C2 v1 q1\n",
            "+250 s0 f4 c5 r10 C2 v1 q1 b0.95 h50\n",
            "+300 s0 f4 c5 r10 C2 v1 q1 b0.9025 h100\n",
            "+350 s0 c5 r10 C2 q0.5 b0.9365227 h50 [14:0]\n",
        );
        const PRONESIGHT: &str = concat!(
            "+50 s0 c5 r10 C2 v1 p1 q0.33333334 sp255\n",
            "+100 s0 c5 r10 C2 p1 sp255\n",
            "+150 s0 c5 r10 C2 p1 sp255\n",
            "+200 s0 c5 r10 C2 v1 p1 q0.33333334 sp178.5\n",
            "--\n",
            "+50 s0 c5 r10 C2 sp255\n",
            "+100 s0 c5 r10 C2 v1 p1 q0.33333334 sp255\n",
            "+50 s0 c5 r10 C2 v1 p1 q0.6666667 sp178.5\n",
            "--\n",
            "+50 s0 c5 r10 C2 v1 q0.5833333 sp255\n",
            "+150 s0 c5 r10 C2 v1 q1 sp178.5\n",
        );
        const LOWERED: &str = concat!(
            "+50 s4 a213 c5 r10 C2 v1 t60 q1 [23:0]\n",
            "+100 s4 a213 c5 r10 C2 t10 q0.5\n",
            "+150 s1 a16 c5 r10 C2 w0 O1 q0.000000011175871 sp255 [22:0]\n",
            "+200 s0 a200 c5 r10 C2 w0 O1\n",
            "--\n",
            "+50 s0 c2 r10 C2 v1 q0.33333334\n",
            "+200 s0 c2 r10 C2 v1 q1\n",
            "+250 s7 a20d c2 r10 C2 v1 t300 d200 q1 [14:0 19:0 15:0]\n",
            "+450 s7 a20d c5 r7 C2 v1 t100 [20:0]\n",
            "+550 s0 c5 r7 C2 v1 q0.6666667\n",
            "+650 s0 c5 r7 C2 v1 q1\n",
            "--\n",
            "+50 s0 c4 r10 C2 v1 q0.33333334\n",
            "+200 s0 c4 r10 C2 v1 q1\n",
            "+250 s9 a20f c4 r10 C2 v1 t200 q1 [14:0 19:0 17:0]\n",
            "+450 s7 ad c4 r10 C2 v1 t150 d100 [15:0]\n",
            "+550 s7 ad c5 r9 C2 v1 t50 [20:0]\n",
            "+600 s11 a210 c5 r9 C2 v1 t150 [18:0]\n",
            "+750 s0 c5 r9 C2 v1 q0.6666667\n",
            "--\n",
            "+50 s0 c5 r10 C2 v1 q0.33333334\n",
            "+200 s0 c5 r10 C2 v1 q1\n",
            "+250 s5 a205 c4 r10 C2 v1 B2 t80 n1 q1 [26:0]\n",
            "+350 s0 c4 r10 C2 v1 B2 q1\n",
            "+400 s6 a207 c4 r10 C2 v1 B2 t200 d1 q1 [28:0]\n",
            "+450 s6 a207 c4 r10 C2 v1 t150 q0.5 [29:0]\n",
            "+500 s6 a207 c4 r10 C2 v1 t100 q0.000000011175871\n",
            "--\n",
            "+50 s0 c5 r10 C2 v1 q0.33333334\n",
            "+200 s0 c5 r10 C2 v1 q1\n",
            "+250 s5 a205 c4 r10 C2 v1 B2 t80 n1 q1 [26:0]\n",
            "+350 s0 c4 r10 C2 v1 B2 q1\n",
            "+400 s6 a207 c4 r10 C2 v1 B2 t200 d1 q1 [28:0]\n",
            "+450 s6 a207 c4 r10 C2 v1 t150 q1 [29:0]\n",
            "+500 s6 a207 c4 r10 C2 v1 t100 q1\n",
            "--\n",
        );
        const BARREDSIGHT: &str = concat!(
            "+50 s0 c5 r10 C2\n",
            "+100 s0 c5 r10 C2\n",
            "--\n",
            "+50 s0 c5 r10 C2\n",
            "+100 s0 c5 r10 C2\n",
            "--\n",
            "+50 s0 f20 c5 r10 C2\n",
            "+100 s0 f20 c5 r10 C2\n",
            "--\n",
            "+50 s0 C2\n",
            "+100 s0 C2\n",
            "--\n",
            "+50 s0 c5 r10 C2 q0.5\n",
            "--\n",
            "+50 s0 c5 r10 C2\n",
            "--\n",
            "+50 s0 c5 r10 C2\n",
        );
        const SPREAD: &str = concat!(
            "+50 s0 c5 r10 C2 sp174.5\n",
            "+100 s0 c5 r10 C2 sp149\n",
            "+50 s0 c5 r10 C2 sp161.75\n",
            "+100 s0 c5 r10 C2 sp123.5\n",
            "+50 s0 c5 r10 C2 sp123.5\n",
            "+100 s0 c5 r10 C2 sp46.999996\n",
            "--\n",
            "+50 s0 c5 r10 C2 sp132.64\n",
            "+100 s0 c5 r10 C2 sp165.28\n",
            "--\n",
            "+50 s0 c5 r10 C2 sp54.58888\n",
            "+100 s0 c5 r10 C2 sp59.177757\n",
            "+150 s0 c5 r10 C2 sp63.766636\n",
            "--\n",
            "+50 s0 c5 r10 C2 sp58.33403\n",
            "+100 s0 c5 r10 C2 sp66.66806\n",
            "+50 s0 c5 r10 C2 sp41.16806\n",
            "+50 s0 c5 r10 C2 sp255\n",
            "--\n",
            "+50 s0 c5 r10 C2 v1 q1 sp107.25\n",
            "+50 s0 c5 r10 C2 sp141.16667\n",
            "+400 s0 c5 r10 C2\n",
            "--\n",
            "+50 s0 c5 r10 C2\n",
            "+50 s0 c5 r10 C2\n",
        );
        const BREATH: &str = concat!(
            "+50 s0 c5 r10 C2 v1 q1\n",
            "+100 s0 f4 c5 r10 C2 v1 q1 b0.95 h50\n",
            "+500 s0 c5 r10 C2 v1 q1 b1.8143942 h700\n",
            "+650 s0 c5 r10 C2 v1 q1 b3.2120872 h550\n",
            "+1050 s0 c5 r10 C2 v1 q1 b2.2686958 h150\n",
            "--\n",
            "+50 s0 c5 r10 C2 v1 q1\n",
            "+100 s0 f4 c5 r10 C2 v1 q1 b0.95 h50\n",
            "+200 s0 f4 c5 r10 C2 v1 q1 b0.85737497 h150\n",
            "+250 s0 c5 r10 C2 v1 q1 b1.0501624 h100\n",
            "+400 s0 f4 c5 r10 C2 v1 q1 b1.0232257 h50\n",
            "+450 s0 f4 c5 r10 C2 v1 q1 b0.9720644 h100\n",
            "--\n",
            "+50 s0 c5 r10 C2 v1 q1\n",
            "+100 s0 f4 c5 r10 C2 v1 q1 b0.95 h50\n",
            "+550 s0 f4 c5 r10 C2 v1 q1 b0.5987369 h500\n",
            "--\n",
            "+50 s0 c5 r10 C2 v1 q0.33333334\n",
            "+200 s0 c5 r10 C2 v1 q1\n",
            "+300 s0 c5 r10 C2 v1 q1\n",
            "+50 s0 c5 r10 C2 v1 q1\n",
            "+150 s0 c5 r10 C2 v1 q1\n",
            "+50 s0 c5 r10 C2 v1 q1\n",
            "+100 s0 c5 r10 C2 v1 q1\n",
        );
        const CHARGEOFF: &str = concat!(
            "1 70 241 Vec3(251.0, 145.0, 0.0)\n",
            "0 0 0 Vec3(58.0, 0.0, 0.0)\n",
            "0 0 0 Vec3(0.0, 0.0, 0.0)\n",
            "0 0 0 Vec3(0.0, 0.0, 0.0)\n",
            "0 0 0 Vec3(-0.0, 0.0, 0.0)\n",
        );
    }
}

/// The floor, with foliage filling `x` 100..300 for a contents-2 test.
struct Brush;

impl PmWorld for Brush {
    fn trace(&self, start: Vec3, end: Vec3, mins: Vec3, maxs: Vec3, pass: u32, mask: u32) -> Tr {
        if mask == 2 {
            let mut t = Tr::default();
            if (100.0..300.0).contains(&start.x) {
                t.fraction = 0.0;
                t.startsolid = true;
                t.contents = 2;
            }
            return t;
        }
        FLOOR.trace(start, end, mins, maxs, pass, mask)
    }
}

/// One scripted run: per cmd its buttons and forward key, 50 ms apart.
type Script = Vec<(u32, i8)>;

fn hold(n: usize, buttons: u32, forward: i8) -> Script {
    vec![(buttons, forward); n]
}

/// An FNV-1a digest of every field the frame's head, the sprint, the
/// foliage and the tail write, after each cmd of `script`.
fn digest(mut ps: PlayerState, script: &Script, rules: Rules, weapon: WeaponMove) -> pin::Pin {
    let mut p = pin::Pin::bytes();
    let mut old = cmd(ps.command_time, 0, 0);
    for &(buttons, forward) in script {
        let mut c = cmd(ps.command_time + 50, buttons, forward);
        c.right_move = if buttons & 0x8_0000 != 0 { 64 } else { 0 };
        player_step(&mut ps, &c, &mut old, &Brush, rules, weapon);
        let s = ps.sprint;
        p.step();
        p.u32("pm_flags", ps.pm_flags);
        p.u32("e_flags", ps.e_flags);
        p.i32("pm_time", ps.pm_time);
        p.i32("event_sequence", ps.event_sequence);
        for e in ps.events {
            p.u32("event", e);
        }
        p.i32("foliage_sound_time", ps.foliage_sound_time);
        p.i32("sprint_last_start", s.last_start);
        p.i32("sprint_last_end", s.last_end);
        p.i32("sprint_start_max_length", s.start_max_length);
        p.u32(
            "sprint_delay_up",
            u32::from(s.delay) | u32::from(s.button_up_required) << 1,
        );
        p.i32("ground", ps.ground_entity_num);
        p.i32("view_height_target", ps.view_height_target);
        p.vec("origin", ps.origin);
        p.vec("velocity", ps.velocity);
        p.f32("old_velocity_x", ps.old_velocity[0]);
        p.f32("old_velocity_y", ps.old_velocity[1]);
    }
    p
}

/// Pins `PmoveSingle`'s head, every arm's call order, the foliage sounds and
/// the sprints no capture runs (`cod4_moves_ab` holds the rest).
#[test]
fn pmove_single_and_the_sprint_hold_their_pinned_traces() {
    const SPRINT: u32 = button::SPRINT;
    let cat = |parts: &[Script]| parts.concat();
    let flagged = |flags: u32| {
        let mut ps = standing();
        ps.pm_flags |= flags;
        ps
    };
    let typed = |t: i32| {
        let mut ps = standing();
        ps.pm_type = t;
        ps
    };
    let state = |w: i32| {
        let mut ps = standing();
        ps.weapon_state = w;
        ps
    };
    let ducked = {
        let mut ps = standing();
        ps.pm_flags |= pmf::DUCKED;
        ps.view_height_target = VIEW_CROUCH;
        ps
    };
    let turret = {
        let mut ps = standing();
        ps.e_flags |= ef::TURRET;
        ps
    };
    let pause = Rules {
        sprint_recharge_pause: 1.5,
        sprint_min_time: 0.5,
        ..Rules::default()
    };
    let half = WeaponMove {
        sprint_duration_scale: 0.5,
        ..RIFLE
    };
    let runout = cat(&[
        hold(100, SPRINT, 127),
        hold(4, 0, 127),
        hold(60, SPRINT, 127),
    ]);
    let enders = cat(&[
        hold(6, SPRINT, 127),
        hold(4, SPRINT, 100),
        hold(2, 0, 127),
        hold(6, SPRINT, 127),
        hold(4, SPRINT | button::LEAN_LEFT, 127),
        hold(2, 0, 127),
        hold(6, SPRINT, 127),
        hold(4, SPRINT | button::CROUCH, 127),
        hold(2, 0, 127),
        hold(6, SPRINT, 127),
        hold(4, SPRINT | button::ADS_MODE, 127),
        hold(4, SPRINT | button::JUMP, 127),
        hold(20, SPRINT, 127),
    ]);
    let heads = cat(&[
        hold(4, button::TALK | SPRINT | button::ATTACK, 127),
        hold(4, button::ATTACK | 0x8_0000, -127),
        hold(4, 0x101, 0),
        hold(4, 0, 127),
        hold(4, 0x8_0000, 0),
    ]);
    let walk = cat(&[hold(30, 0, 127), hold(30, 0, 40), hold(30, SPRINT, 127)]);
    let cases: Vec<(&str, PlayerState, Script, Rules, WeaponMove, u64)> = vec![
        (
            "pause",
            standing(),
            runout.clone(),
            pause,
            RIFLE,
            0x1372f82bddb58844,
        ),
        (
            "half",
            standing(),
            runout.clone(),
            Rules::default(),
            half,
            0xfaf70c1b424b2229,
        ),
        (
            "unarmed",
            standing(),
            runout,
            Rules::default(),
            WeaponMove::NONE,
            0x5d4b7ea3a4f3a6d3,
        ),
        (
            "enders",
            standing(),
            enders.clone(),
            Rules::default(),
            RIFLE,
            0x9f7492951d85040c,
        ),
        (
            "ducked",
            ducked,
            cat(&[hold(6, SPRINT | button::CROUCH, 127), enders.clone()]),
            Rules::default(),
            RIFLE,
            0xdd9fe14069cc0108,
        ),
        (
            "offhand",
            state(15),
            enders.clone(),
            Rules::default(),
            RIFLE,
            0xe3fd63f74f93e46f,
        ),
        (
            "state25",
            state(25),
            enders.clone(),
            Rules::default(),
            RIFLE,
            0x7abe3054bc7f4443,
        ),
        (
            "nosprint",
            flagged(pmf::NO_SPRINT),
            enders.clone(),
            Rules::default(),
            RIFLE,
            0x8783e031a2a26903,
        ),
        (
            "shocked",
            flagged(pmf::SHELLSHOCKED),
            enders.clone(),
            Rules::default(),
            RIFLE,
            0xdbbb762a79e4533f,
        ),
        (
            "frozen",
            flagged(pmf::FROZEN),
            heads.clone(),
            Rules::default(),
            RIFLE,
            0xf3a0114114a260bd,
        ),
        (
            "respawned",
            flagged(pmf::RESPAWNED),
            heads.clone(),
            Rules::default(),
            RIFLE,
            0x6f52e5bf45c460ae,
        ),
        (
            "sighted",
            flagged(pmf::SIGHT),
            heads.clone(),
            Rules::default(),
            RIFLE,
            0xd967e9267c1db1c2,
        ),
        (
            "prone",
            flagged(pmf::PRONE | pmf::PRONE_STILL),
            heads.clone(),
            Rules::default(),
            RIFLE,
            0x3c233fd660bb0642,
        ),
        (
            "mantle",
            flagged(pmf::MANTLE),
            heads.clone(),
            Rules::default(),
            RIFLE,
            0x5fab39f02b012815,
        ),
        (
            "turret",
            turret,
            heads.clone(),
            Rules::default(),
            RIFLE,
            0xaba2811e36c000fd,
        ),
        (
            "linked",
            typed(pm_type::NORMAL_LINKED),
            heads.clone(),
            Rules::default(),
            RIFLE,
            0x2c3c0110f1406ca5,
        ),
        (
            "noclip",
            typed(pm_type::NOCLIP),
            heads.clone(),
            Rules::default(),
            RIFLE,
            0x27741bc92c33ee77,
        ),
        (
            "ufo",
            typed(pm_type::UFO),
            heads.clone(),
            Rules::default(),
            RIFLE,
            0xda4cbda58097b422,
        ),
        (
            "spectator",
            typed(pm_type::SPECTATOR),
            heads.clone(),
            Rules::default(),
            RIFLE,
            0x680818678ce8bfbf,
        ),
        (
            "intermission",
            typed(pm_type::INTERMISSION),
            heads.clone(),
            Rules::default(),
            RIFLE,
            0xca2b79b70b6f52bd,
        ),
        (
            "laststand",
            typed(pm_type::LASTSTAND),
            heads.clone(),
            Rules::default(),
            RIFLE,
            0x2b78d6efe60fadfd,
        ),
        (
            "dead",
            typed(pm_type::DEAD),
            heads.clone(),
            Rules::default(),
            RIFLE,
            0xf54f452db9bae39d,
        ),
        (
            "deadlinked",
            typed(pm_type::DEAD_LINKED),
            heads,
            Rules::default(),
            RIFLE,
            0x2c3c0110f1406ca5,
        ),
        (
            "foliage",
            standing(),
            walk,
            Rules::default(),
            RIFLE,
            0xb0dea394c7e90443,
        ),
    ];
    let mut wrong = Vec::new();
    for (name, ps, script, rules, weapon, want) in cases {
        let got = digest(ps, &script, rules, weapon);
        if let Some(m) = got.miss(&format!("pmove_single_{name}"), want) {
            wrong.push(m);
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// `PM_FoliageSounds` (0x805d05e) at each `bg_foliagesnd_*`: the ms from one rustle of a run at 190
/// to the next, and from the last one to the cleared timer once he stops.
#[test]
fn foliage_rustles_at_the_dvars_pace() {
    let stock = Rules::default();
    let with = |f: fn(&mut Rules)| {
        let mut r = stock;
        f(&mut r);
        r
    };
    let cases = [
        ("stock", stock, Some(550), 550),
        ("fast", with(|r| r.foliage_fast_ms = 200), Some(250), 550),
        (
            "slow",
            with(|r| (r.foliage_max_speed, r.foliage_slow_ms) = (1e30, 800)),
            Some(850),
            550,
        ),
        ("reset", with(|r| r.foliage_reset_ms = 900), Some(550), 950),
        ("min", with(|r| r.foliage_min_speed = 300.0), None, 0),
        (
            "0 / 0",
            with(|r| (r.foliage_min_speed, r.foliage_max_speed) = (190.0, 190.0)),
            Some(50),
            550,
        ),
        (
            "past an int",
            with(|r| (r.foliage_slow_ms, r.foliage_reset_ms) = (i32::MAX, i32::MAX)),
            Some(550),
            250,
        ),
    ];
    let full = WeaponMove {
        move_speed_scale: 1.0,
        ..RIFLE
    };
    for (name, rules, apart, cleared) in cases {
        let mut ps = standing();
        ps.origin.x = 200.0;
        ps.move_speed_scale_multiplier = 1.0;
        let mut old = cmd(ps.command_time, 0, 0);
        let mut rustles = Vec::new();
        for _ in 0..80 {
            if rustles.len() == 3 {
                break;
            }
            let mut c = cmd(ps.command_time + 50, 0, 127);
            c.angles[1] = 0x4000;
            player_step(&mut ps, &c, &mut old, &Brush, rules, full);
            if ps.foliage_sound_time == ps.command_time {
                rustles.push(ps.command_time);
            }
        }
        assert_eq!(ps.velocity.length(), 190.0, "{name}");
        let last = rustles.last().copied();
        let between = rustles.last_chunk().map(|[a, b]| b - a);
        assert_eq!(between, apart, "{name}: {rustles:?}");
        let Some(last) = last else { continue };
        while ps.foliage_sound_time != 0 {
            let c = cmd(ps.command_time + 50, 0, 0);
            player_step(&mut ps, &c, &mut old, &Brush, rules, full);
        }
        assert_eq!(ps.command_time - last, cleared, "{name}");
    }
}

/// A cap of 0, -1 or 1e-30 off the server's dvar mirror, a yaw of 1e30 or infinity off its
/// playerstate.
#[test]
fn hostile_mantle_caps_and_yaws_step() {
    for (cap, yaw) in [
        (0.0, 0.0),
        (-1.0, 0.0),
        (1e-30, 0.0),
        (60.0, 1e30),
        (60.0, 1e20),
        (0.0, f32::INFINITY),
    ] {
        let mut ps = standing();
        ps.pm_flags |= pmf::MANTLE;
        ps.mantle.yaw = yaw;
        ps.view_angles[1] = 90.0;
        let mut ps = PlayerState::from_wire(&ps.to_wire(&Default::default()));
        let rules = Rules {
            mantle_view_yawcap: cap,
            ..Rules::default()
        };
        let mut old = cmd(ps.command_time, 0, 0);
        for _ in 0..2 {
            let mut c = cmd(ps.command_time + 50, 0, 0);
            c.angles[1] = 0x4000;
            player_step(&mut ps, &c, &mut old, &FLOOR, rules, RIFLE);
        }
    }
}

/// The view's drag onto it goes a degree at a time.
#[test]
fn a_hostile_prone_direction_steps() {
    for dir in [323_396_416.0, 1_178_548_736.0, -2_190_096_896.0, 1e30] {
        let mut ps = standing();
        ps.pm_flags |= pmf::PRONE;
        ps.origin.z += 500.0;
        ps.ground_entity_num = ENTITYNUM_WORLD;
        ps.prone_direction = dir;
        let mut ps = PlayerState::from_wire(&ps.to_wire(&Default::default()));
        let mut old = cmd(ps.command_time, 0, 0);
        for _ in 0..2 {
            let c = cmd(ps.command_time + 50, 0, 0);
            player_step(&mut ps, &c, &mut old, &FLOOR, Rules::default(), RIFLE);
        }
    }
}

/// Retail's bits off its gdb log (cod4-pmove.md 13.2). `|dot|` taken unstored lands z an ulp low
/// (0x3a8d2adf).
#[test]
fn the_clip_stores_the_dots_magnitude_as_1_7_does() {
    let v =
        |x: u32, y: u32, z: u32| Vec3::new(f32::from_bits(x), f32::from_bits(y), f32::from_bits(z));
    let out = clip_velocity(
        v(0x3b09_b3b8, 0xbb4c_c0c6, 0x3f80_0188),
        v(0xbbff_9114, 0xb832_c1cd, 0x3f7f_fe02),
    );
    assert_eq!(
        out.to_array().map(f32::to_bits),
        [0x3c22_14c2, 0xbb49_f676, 0x3a8d_2ae0]
    );
}
