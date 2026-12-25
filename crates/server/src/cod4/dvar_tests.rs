//! The movement dvars move the players (cod4-pmove.md 12), and the console
//! holds the cheat protected ones (cod4-handshake.md 14.5). Needs
//! `COD4_DIR`; without it every test passes.

use std::time::Instant;

use vcod_cod4::pmove::{Rules, button};
use vcod_cod4::ps_word as ps;

use glam::Vec3;

use super::test_harness::Probe;
use super::vote_tests::{run_ms, step, two_playing_with};
use super::*;
use crate::game::cod4::level::Cod4Level;

type Joined = (Cod4Server, Vec<Probe>, Instant);

/// [`two_playing_with`] past the prematch, which holds the players still.
fn moving(sets: &[(&str, &str)]) -> Option<Joined> {
    let start = [
        ("scr_game_playerwaittime", "1"),
        ("scr_game_matchstarttime", "1"),
    ];
    let mut j = two_playing_with(&[&start, sets].concat())?;
    run_ms(&mut j.0, &mut j.1, &mut j.2, 6_000);
    Some(j)
}

fn feet(sv: &Cod4Server) -> f32 {
    let level = sv.game.level.as_ref().unwrap();
    level.pm_state(0).unwrap().origin.z
}

fn health(sv: &Cod4Server) -> i32 {
    let level = sv.game.level.as_ref().unwrap();
    level.rt.client_vitals(0).health
}

/// How far client 0's cmds, one a 50 ms frame, take him up in a jump.
fn rise((sv, probes, now): &mut Joined) -> f32 {
    run_ms(sv, probes, now, 2_000);
    let from = feet(sv);
    probes[0].last_cmd.buttons |= button::JUMP;
    let mut top = from;
    for _ in 0..30 {
        step(sv, probes, now);
        probes[0].last_cmd.buttons &= !button::JUMP;
        top = top.max(feet(sv));
    }
    top - from
}

/// A dvar a script writes moves the server's body on the next frame, as it
/// moves the clients' prediction; the stock level runs `Rules::default`.
#[test]
fn cod4_a_jump_goes_as_high_as_the_dvar_says() {
    let Some(mut j) = moving(&[]) else {
        return;
    };
    let rules = j.0.game.level.as_ref().unwrap().rules;
    let stock = Rules {
        mantle_anims: rules.mantle_anims,
        shock_slows: rules.shock_slows,
        ..Rules::default()
    };
    assert_eq!(rules, stock);
    let up = rise(&mut j);
    assert!((30.0..39.5).contains(&up), "{up}");
    j.0.set_cvar("jump_height", "100");
    let up = rise(&mut j);
    assert!((85.0..100.5).contains(&up), "{up}");
}

/// Old School (`scr_oldschool`): `_globallogic.gsc` raises the jump to 64
/// and the falls that hurt to 256, so 200 units down does nothing. The
/// same fall hurts on a stock level.
#[test]
fn cod4_old_school_jumps_64_and_falls_200_unhurt() {
    let mut hurt = Vec::new();
    for sets in [&[("scr_oldschool", "1")][..], &[]] {
        let Some(mut j) = moving(sets) else {
            return;
        };
        if !sets.is_empty() {
            let up = rise(&mut j);
            assert!((55.0..64.5).contains(&up), "{up}");
        }
        let (sv, probes, now) = &mut j;
        run_ms(sv, probes, now, 1_000);
        let level = sv.game.level.as_mut().unwrap();
        let p = level.players[0].as_mut().unwrap();
        let z = ps!(3 "origin")[2];
        let up = f32::from_bits(p.ps.word(z)) + 200.0;
        p.ps.words[z] = up.to_bits();
        let before = health(sv);
        let mut least = before;
        for _ in 0..30 {
            step(sv, probes, now);
            least = least.min(health(sv));
        }
        assert!((feet(sv) - (up - 200.0)).abs() < 2.0, "never landed");
        hurt.push(before - least);
    }
    assert_eq!(hurt[0], 0);
    assert!(hurt[1] > 0, "a stock fall of 200 hurts");
}

/// `player_meleeRange` (64) is how far a knife reaches, and a grenade
/// hurts whom it strikes only above `g_minGrenadeDamageSpeed` (400).
#[test]
fn cod4_the_knife_and_a_thrown_grenade_read_their_dvars() {
    let Some((mut sv, mut probes, mut now)) = moving(&[]) else {
        return;
    };
    let mut lost = |set: &[(&str, &str)], act: fn(&mut Cod4Level, Vec3)| {
        for (name, value) in set {
            sv.set_cvar(name, value);
        }
        let level = sv.game.level.as_mut().unwrap();
        level.heal_for_test(0);
        let at = level.pm_state(0).unwrap().origin;
        let before = level.rt.client_vitals(0).health;
        act(level, at);
        run_ms(&mut sv, &mut probes, &mut now, 200);
        before - health(&sv)
    };
    let knife = |level: &mut Cod4Level, at: Vec3| {
        level.set_view_pos(1, [at.x - 90.0, at.y, at.z + 60.0], [15.0, 0.0, 0.0]);
        level.fire_melee_for_test(1);
    };
    assert_eq!(lost(&[], knife), 0);
    assert!(lost(&[("player_meleeRange", "200")], knife) > 0);
    let grenade = |level: &mut Cod4Level, at: Vec3| {
        let (from, vel) = (at + Vec3::new(0.0, 0.0, 90.0), Vec3::new(0.0, 0.0, -200.0));
        let id = level.fire_grenade_for_test(1, "frag_grenade_mp", from, vel, 3_000);
        id.unwrap();
    };
    assert_eq!(lost(&[], grenade), 0);
    assert!(lost(&[("g_minGrenadeDamageSpeed", "100")], grenade) > 0);
}

/// The console may not write a cheat protected dvar while `sv_cheats` is 0
/// and may with 1; `player_sprintForwardMinimum` (0x100) is free.
#[test]
fn cod4_the_console_holds_the_cheat_dvars() {
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    for cheats in ["0", "1"] {
        let mut sv = Cod4Server::new(super::test_harness::test_cfg("mp_crash", "war"), 7);
        sv.set_cvar("sv_cheats", cheats);
        sv.load(Some(&install)).unwrap();
        for (name, value) in [
            ("jump_height", "100"),
            ("player_meleeRange", "100"),
            ("g_minGrenadeDamageSpeed", "10"),
        ] {
            let was = sv.cvar(name).to_string();
            let mut out = crate::rcon::Redirect::default();
            sv.run_line(&format!("{} {value}", name.to_uppercase()), &mut out);
            let said = out.finish().concat();
            if cheats == "0" {
                assert_eq!(said, format!("print\n{name} is cheat protected.\n"));
                assert_eq!(sv.cvar(name), was);
            } else {
                assert_eq!((said.as_str(), sv.cvar(name)), ("print\n", value));
            }
        }
        sv.run_line("player_sprintForwardMinimum 50", &mut Default::default());
        assert_eq!(sv.cvar("player_sprintForwardMinimum"), "50");
    }
}
