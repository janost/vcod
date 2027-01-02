//! Stock gametypes through a running CoD4 1.7 level: what their setup
//! threads build off the map's entities. Needs `COD4_DIR`.

use std::time::{Duration, Instant};

use super::*;

/// A level of `gametype` on `map`, `sv_pure 0`, run `ms` of frames with
/// nobody on, and its clock; `None` without an install.
fn level(map: &str, gametype: &str, ms: u64) -> Option<(Cod4Server, Instant)> {
    let install = vcod_cod4::testing::cod4_install()?;
    let mut sv = Cod4Server::new(
        Cod4Config {
            map: map.into(),
            gametype: gametype.into(),
            hostname: "vcod".into(),
            max_clients: 8,
        },
        7,
    );
    sv.set_cvar("sv_pure", "0");
    sv.load(Some(&install)).unwrap();
    let mut now = Instant::now();
    run(&mut sv, &mut now, ms);
    Some((sv, now))
}

/// `ms` of frames, the console drained ahead of each.
fn run(sv: &mut Cod4Server, now: &mut Instant, ms: u64) {
    for _ in 0..ms / 50 {
        *now += Duration::from_millis(50);
        <Cod4Game as crate::engine::GameModule>::drain_console(sv);
        sv.tick_frames(*now, 1);
        sv.take_outgoing();
    }
}

/// `koth::SetupRadios`' `isTouching`, a point against the trigger's brushes:
/// without a radio `AbortLevel` runs dm.
#[test]
fn koth_on_mp_crash_finds_its_radios() {
    let Some((mut sv, _)) = level("mp_crash", "koth", 1000) else {
        return;
    };
    let rt = &mut sv.game.level.as_mut().unwrap().rt;
    assert_eq!(rt.host.cvars.get("g_gametype"), "koth");
    assert!(
        !matches!(rt.level_field("radios"), vcod_gsc::Value::Undefined),
        "SetupRadios found map errors"
    );
    let aborts = rt.aborts();
    assert!(aborts.is_empty(), "script errors:\n{}", aborts.join("\n"));
}

/// `--set g_gametype=koth`, as retail's `+set` does.
#[test]
fn a_set_gametype_before_the_load_runs_that_gametype() {
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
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
    sv.set_cvar("g_gametype", "koth");
    sv.load(Some(&install)).unwrap();
    let mut now = Instant::now();
    run(&mut sv, &mut now, 500);
    assert_eq!(sv.cvar("g_gametype"), "koth");
    assert!(sv.configstring(0).contains("\\g_gametype\\koth"));
    let rt = &mut sv.game.level.as_mut().unwrap().rt;
    assert!(!matches!(
        rt.level_field("radios"),
        vcod_gsc::Value::Undefined
    ));
}

/// `objective_state(id, "active")`, a state 1.7 reads (0x80c210a), and the copy into each client's
/// playerstate, its own team's alone (0x80b67a7).
#[test]
fn dom_flags_show_as_objectives_to_their_team() {
    let Some((mut sv, mut now)) = level("mp_crash", "dom", 1000) else {
        return;
    };
    let slots = sv.add_peaceful_bots(2);
    run(&mut sv, &mut now, 8000);
    let level = sv.game.level.as_mut().unwrap();
    for slot in slots {
        let team = level.rt.client_team(slot).wire();
        let table = level.rt.host.objectives;
        let own: Vec<_> = (0..table.len())
            .filter(|&i| table[i].state == 1 && table[i].team_num == team)
            .collect();
        assert_eq!(own.len(), 3, "a record for each flag of mp_crash");
        let sent = level.playerstate(slot).unwrap().objectives;
        for (i, (s, o)) in sent.iter().zip(&table).enumerate() {
            assert_eq!(s.state, own.contains(&i) as u32, "record {i}, team {team}");
            if s.state == 1 {
                assert_eq!(*s, crate::game::cod4::wire::objective(o));
                assert_ne!(o.origin, [0; 3]);
            }
        }
    }
    let rt = &mut level.rt;
    let aborts = rt.aborts();
    assert!(aborts.is_empty(), "script errors:\n{}", aborts.join("\n"));
}

/// The configstrings are kept, and 1.7 only prints a name found again at
/// `developer` (0x80bc5f2).
#[test]
fn an_sd_fast_restart_precaches_the_selector_again_without_an_error() {
    let Some((mut sv, mut now)) = level("mp_crash", "sd", 1000) else {
        return;
    };
    let id = sv.server_id();
    sv.core.console.push_back("fast_restart".into());
    run(&mut sv, &mut now, 1000);
    assert_ne!(sv.server_id(), id, "no restart");
    let rt = &sv.game.level.as_ref().unwrap().rt;
    let aborts = rt.aborts();
    assert!(aborts.is_empty(), "script errors:\n{}", aborts.join("\n"));
    assert_eq!(
        rt.host.configstrings[crate::game::cod4::CS_LOC_SEL_MTLS],
        "map_artillery_selector"
    );
}

/// `initialDMScoreUpdate` waits .2 and then sends each player a score, or waits 3 more with nobody
/// on. The restart's clients join after its third 100 ms frame (cod4-gsc.md 4.1).
#[test]
fn a_dm_fast_restart_sends_the_scores_as_soon_as_the_players_are_in() {
    let sets = [("g_gametype", "dm")];
    let Some((mut sv, mut probes, mut now)) = super::vote_tests::two_playing_with(&sets) else {
        return;
    };
    let id = sv.server_id();
    let before: Vec<usize> = probes.iter().map(|p| p.server_commands().len()).collect();
    sv.push_console("fast_restart");
    super::vote_tests::run_ms(&mut sv, &mut probes, &mut now, 1500);
    assert_ne!(sv.server_id(), id, "no restart");
    for (p, n) in probes.iter().zip(before) {
        let sent = &p.server_commands()[n..];
        assert!(sent.iter().any(|c| c.starts_with("I ")), "{sent:?}");
    }
}

/// `tag_aim`, `tag_player`, `tag_flash`: CoD4 has no pak's xmodel.
#[test]
fn the_map_turrets_take_their_tags_from_the_zones() {
    let Some((sv, _)) = level("mp_backlot", "war", 200) else {
        return;
    };
    let host = &sv.game.level.as_ref().unwrap().rt.host;
    assert!(!host.turrets.is_empty(), "no turret on mp_backlot");
    for (id, rec) in &host.turrets {
        assert!(rec.tags.is_some(), "turret {id:?} has no tags");
    }
}

/// A `linkTo` reads the zone's bind tags, which the search path lacks
/// (cod4-gsc.md 3.4).
#[test]
fn a_sound_links_to_a_destructible_cars_tag() {
    let Some((mut sv, mut now)) = level("mp_backlot", "war", 500) else {
        return;
    };
    let rt = &mut sv.game.level.as_mut().unwrap().rt;
    let ids: Vec<_> = rt.host.ents.iter_inuse().map(|(id, _)| id).collect();
    let car = ids
        .into_iter()
        .find(|&id| rt.field_str(id, "model").contains("_destructible_mp"))
        .expect("no destructible car on mp_backlot");
    rt.start_script_thread_for_test("maps/mp/_utility", "play_sound_on_tag", Some(car), |cx| {
        vec![
            vcod_gsc::Value::String(cx.intern_exact("car_glass_break")),
            vcod_gsc::Value::String(cx.intern_exact("tag_glass_back_d")),
        ]
    });
    run(&mut sv, &mut now, 200);
    let rt = &mut sv.game.level.as_mut().unwrap().rt;
    let aborts = rt.aborts();
    assert!(aborts.is_empty(), "script errors:\n{}", aborts.join("\n"));
    assert!(
        rt.host
            .links
            .tagged_children(car)
            .iter()
            .any(|(_, t)| t.eq_ignore_ascii_case("tag_glass_back_d")),
        "nothing linked to the tag"
    );
}

/// `cod4_lnxded` 0x808ea9e, 0x808e85a and 0x808e976.
#[test]
fn a_hudelem_names_a_player_a_map_and_a_gametype() {
    let Some((mut sv, mut now)) = level("mp_crash", "war", 100) else {
        return;
    };
    let slot = sv.add_peaceful_bots(2)[1];
    run(&mut sv, &mut now, 100);
    let rt = &mut sv.game.level.as_mut().unwrap().rt;
    rt.install_for_test(&crate::game::builtins::hud::tests::name_strings(
        "mp_backlot",
    ));
    let me = rt.client_entity(slot).unwrap();
    rt.start_thread_for_test(me, "names");
    let aborts = rt.aborts();
    assert!(aborts.is_empty(), "script errors:\n{}", aborts.join("\n"));
    run(&mut sv, &mut now, 50);
    let level = sv.game.level.as_ref().unwrap();
    let rt = &level.rt;
    let huds = &level.playerstate(slot).unwrap().hud_archival;
    let names: Vec<_> = (huds.iter())
        .map(vcod_cod4::hud::HudElem::from_wire)
        .filter(|e| (901.0..905.0).contains(&e.sort))
        .map(|e| (e.kind, e.value))
        .collect();
    assert_eq!(names, [(3, slot as f32), (4, 0.0), (5, 18.0), (2, 3.0)]);
    assert_eq!(rt.host.configstrings[17], "mp_backlot");
    assert_eq!(rt.host.configstrings[18], "sd");
    let aborts = rt.aborts();
    assert!(aborts.is_empty(), "script errors:\n{}", aborts.join("\n"));
}

/// 1.7's `radiusDamage` (0x80bdab0) reads the fifth argument: `Callback_PlayerKilled` reads
/// the planter, not the world (cod4-combat.md 10.10).
#[test]
fn a_bomb_blast_credits_its_attacker() {
    let Some((mut sv, mut now)) = level("mp_crash", "war", 100) else {
        return;
    };
    let slot = sv.add_peaceful_bots(1)[0];
    run(&mut sv, &mut now, 8000);
    let rt = &mut sv.game.level.as_mut().unwrap().rt;
    assert_eq!(
        rt.client_field(slot, "sessionstate").as_deref(),
        Some("playing")
    );
    let me = rt.client_entity(slot).unwrap();
    rt.install_for_test(
        "blast(attacker)\n{\n\tbomb = spawn(\"script_model\", attacker.origin);\n\tbomb radiusDamage(attacker.origin + (0,0,30), 512, 400, 400, attacker);\n}\n\
         respawn(p)\n{\n\tgametype = level.callbackPlayerDamage;\n\tlevel.callbackPlayerDamage = ::took;\n\tlevel.took = 0;\n\
         \tbomb = spawn(\"script_model\", p.origin);\n\tfor (moved = 0; moved < 2; moved++)\n\t{\n\t\told = p.origin + (0,0,10);\n\
         \t\tif (moved)\n\t\t\tp setOrigin(p.origin);\n\t\tp spawn(old + (0,0,110), p.angles);\n\
         \t\tbomb radiusDamage(old, 60, 30, 30);\n\t\tbomb radiusDamage(p.origin + (0,0,10), 60, 20, 20);\n\t}\n\
         \tlevel.callbackPlayerDamage = gametype;\n}\n\
         took(inflictor, attacker, damage, flags, means, weapon, point, dir, loc, time)\n{\n\tlevel.took += damage;\n}\n",
    );
    let entry = rt.entry_for_test().to_string();
    rt.start_script_thread_for_test(&entry, "respawn", None, |_| {
        vec![vcod_gsc::Value::Entity(me)]
    });
    run(&mut sv, &mut now, 200);
    let rt = &mut sv.game.level.as_mut().unwrap().rt;
    let took = rt.level_field("took");
    assert_eq!(took, vcod_gsc::Value::Int(40), "blasts after two spawns");
    rt.start_script_thread_for_test(&entry, "blast", None, |_| vec![vcod_gsc::Value::Entity(me)]);
    run(&mut sv, &mut now, 200);
    let rt = &mut sv.game.level.as_mut().unwrap().rt;
    assert_eq!(
        rt.client_field(slot, "sessionstate").as_deref(),
        Some("dead")
    );
    let aborts = rt.aborts();
    assert!(aborts.is_empty(), "script errors:\n{}", aborts.join("\n"));
}

/// `SP_worldspawn` (0x80c83ea) sets its classname to `worldspawn`, which
/// `Callback_PlayerKilled` compares (cod4-gsc.md 3.5).
#[test]
fn a_blast_with_no_attacker_names_the_world() {
    let Some((mut sv, mut now)) = level("mp_crash", "war", 100) else {
        return;
    };
    let slot = sv.add_peaceful_bots(1)[0];
    run(&mut sv, &mut now, 8000);
    let rt = &mut sv.game.level.as_mut().unwrap().rt;
    let me = rt.client_entity(slot).unwrap();
    rt.install_for_test(
        "blast(victim)\n{\n\tbomb = spawn(\"script_model\", victim.origin);\n\tbomb radiusDamage(victim.origin + (0,0,30), 512, 400, 400);\n}\n",
    );
    let entry = rt.entry_for_test().to_string();
    rt.start_script_thread_for_test(&entry, "blast", None, |_| vec![vcod_gsc::Value::Entity(me)]);
    run(&mut sv, &mut now, 200);
    let rt = &mut sv.game.level.as_mut().unwrap().rt;
    assert_eq!(
        rt.client_field(slot, "sessionstate").as_deref(),
        Some("dead")
    );
    let aborts = rt.aborts();
    assert!(aborts.is_empty(), "script errors:\n{}", aborts.join("\n"));
}

/// `ClientEndFrame` (0x80a68b8) indexes them ahead of its session checks
/// (cod4-player-anims.md 5).
#[test]
fn a_spectators_new_attachment_tag_takes_its_index() {
    let Some((mut sv, mut now)) = level("mp_crash", "sd", 100) else {
        return;
    };
    let slot = sv.add_peaceful_bots(1)[0];
    run(&mut sv, &mut now, 8000);
    let rt = &mut sv.game.level.as_mut().unwrap().rt;
    let me = rt.client_entity(slot).unwrap();
    rt.install_for_test(
        "probe(p)\n{\n\tp.sessionstate = \"spectator\";\n\tp attach(\"prop_suitcase_bomb\", \"tag_inhand\", true);\n}\n",
    );
    let entry = rt.entry_for_test().to_string();
    rt.start_script_thread_for_test(&entry, "probe", None, |_| vec![vcod_gsc::Value::Entity(me)]);
    run(&mut sv, &mut now, 100);
    let rt = &mut sv.game.level.as_mut().unwrap().rt;
    let aborts = rt.aborts();
    assert!(aborts.is_empty(), "script errors:\n{}", aborts.join("\n"));
    let (model, tag) = *rt.client_attachments(slot).last().unwrap();
    assert_ne!(model, 0, "the bomb's model");
    assert_ne!(tag, 0, "tag_inhand took no index");
}

/// 800 ms on, the frozen `slot` stood on the item it dropped, wherever the
/// drop's `crandom`s put it, and 1200 ms more.
fn stand_on_the_drop(sv: &mut Cod4Server, now: &mut Instant, slot: usize) {
    run(sv, now, 800);
    let level = sv.game.level.as_mut().unwrap();
    // The eye 59 over the item puts the feet of a standing body on it.
    let at = level.rt.host.cod4().items[0].origin + glam::Vec3::Z * 59.0;
    level.set_view_pos(slot, at.to_array(), [0.0; 3]);
    run(sv, now, 1200);
}

/// `G_TouchTriggers` (0x80a5352; cod4-combat.md 6.2.1): his own item is not his
/// for 1000 ms, but he and it are notified `"touch"` every frame.
#[test]
fn a_dropped_weapon_is_notified_touch_then_trigger() {
    let Some((mut sv, mut now)) = level("mp_crash", "war", 100) else {
        return;
    };
    let slot = sv.add_peaceful_bots(1)[0];
    run(&mut sv, &mut now, 8000);
    let rt = &mut sv.game.level.as_mut().unwrap().rt;
    let me = rt.client_entity(slot).unwrap();
    rt.install_for_test(
        "drop(p)\n{\n\tw = p getCurrentWeapon();\n\tp freezeControls(true);\n\titem = p dropItem(w);\n\tlevel.model = item.model == getWeaponModel(w);\n\titem itemWeaponSetAmmo(30, 60);\n\tp giveWeapon(w);\n\tp setWeaponAmmoStock(w, 0);\n\tlevel.wakes = 0;\n\tlevel.touches = 0;\n\titem thread once();\n\titem thread count();\n\titem thread taken();\n\tp thread mine(item);\n}\n\
         once()\n{\n\tself waittill(\"touch\", who);\n\tlevel.wakes++;\n\tlevel.toucher = who;\n}\n\
         count()\n{\n\tfor(;;)\n\t{\n\t\tself waittill(\"touch\", who);\n\t\tlevel.touches++;\n\t}\n}\n\
         taken()\n{\n\tself waittill(\"trigger\", who, dropped);\n\tlevel.taker = who;\n\tlevel.no_drop = !isDefined(dropped);\n\tlevel.touches_at_take = level.touches;\n}\n\
         mine(item)\n{\n\tself waittill(\"touch\", other);\n\tlevel.mine = other == item;\n}\n",
    );
    let entry = rt.entry_for_test().to_string();
    rt.start_script_thread_for_test(&entry, "drop", None, |_| vec![vcod_gsc::Value::Entity(me)]);
    stand_on_the_drop(&mut sv, &mut now, slot);
    let level = sv.game.level.as_mut().unwrap();
    let rt = &mut level.rt;
    let aborts = rt.aborts();
    assert!(aborts.is_empty(), "script errors:\n{}", aborts.join("\n"));
    let int = |rt: &mut crate::game::script::ScriptRuntime, n: &str| match rt.level_field(n) {
        vcod_gsc::Value::Int(i) => i,
        v => panic!("level.{n}: {v:?}"),
    };
    assert_eq!(int(rt, "wakes"), 1);
    assert_eq!(int(rt, "model"), 1, "the drop's `.model`");
    assert!(matches!(rt.level_field("toucher"), vcod_gsc::Value::Entity(e) if e == me));
    assert_eq!(int(rt, "mine"), 1, "the dropper's touch names the item");
    assert!(matches!(rt.level_field("taker"), vcod_gsc::Value::Entity(e) if e == me));
    assert_eq!(int(rt, "no_drop"), 1);
    // A touch each frame he stood on it while it was not his to take.
    let touches = int(rt, "touches_at_take");
    assert!(touches >= 4, "{touches} touches");
    assert!(rt.host.cod4().items.is_empty(), "the item is still there");
    assert!(level.pm_state(slot).unwrap().ammo.iter().sum::<i32>() > 0);
}

/// Retail's answers on the same spot (cod4-combat.md 6.1.1), each unknown class on a thread of its
/// own.
#[test]
fn a_script_spawns_a_weapon_and_reads_where_it_lies() {
    let Some((mut sv, mut now)) = level("mp_crash", "war", 100) else {
        return;
    };
    let rt = &mut sv.game.level.as_mut().unwrap().rt;
    rt.install_for_test(
        "ask()\n{\n\tspot = (1400, -2000, 128.125);\n\thung = spawn(\"weapon_AK47_mp\", spot + (0, 0, 50), 1);\n\thung.origin = spot;\n\thung.angles = (0, 30, 0);\n\tfell = spawn(\"weapon_m16_gl_mp\", spot + (60, 0, 0));\n\tlevel.first = lies(hung) + lies(fell);\n\tthread one(\"weapon_nosuch_mp\");\n\tthread one(\"weapon_none\");\n\tthread one(\"item_health\");\n\tthread one(\"script_brushmodel\");\n\twait 1.5;\n\tlevel.last = lies(hung) + lies(fell);\n}\n\
         lies(gun)\n{\n\treturn gun.classname + \" \" + gun.model + \" \" + gun.origin + \" \" + gun.angles + \"; \";\n}\n\
         one(name)\n{\n\tspawn(name, (0, 0, 5000));\n}\n",
    );
    let entry = rt.entry_for_test().to_string();
    rt.start_script_thread_for_test(&entry, "ask", None, |_| Vec::new());
    run(&mut sv, &mut now, 2000);
    let rt = &mut sv.game.level.as_mut().unwrap().rt;
    let hung = "weapon_AK47_mp weapon_ak47 (1400, -2000, 128.125) (0, 30, 0); ";
    let fell = |z| format!("weapon_m16_gl_mp weapon_m16gr_sp (1460, -2000, {z}) (0, 0, 90); ");
    assert_eq!(
        rt.level_field_str("first"),
        hung.to_string() + &fell("128.125")
    );
    assert_eq!(
        rt.level_field_str("last"),
        hung.to_string() + &fell("67.125")
    );
    let aborts = rt.aborts();
    let names = [
        "weapon_nosuch_mp",
        "weapon_none",
        "item_health",
        "script_brushmodel",
    ];
    assert_eq!(aborts.len(), names.len(), "{aborts:?}");
    for (abort, name) in aborts.iter().zip(names) {
        let text = format!("unable to spawn \"{name}\" entity");
        assert!(abort.contains(&text), "{abort}");
    }
    // As a map places them (0x8090df6): over that floor, and in it.
    let ids = [128.125, 40.0].map(|z| {
        rt.with_host(|h, cx| {
            let id = h.ents.spawn(cx).unwrap();
            let origin = cx.intern_folded("origin");
            let at = vcod_gsc::Value::Vector([1400.0, -2000.0, z]);
            vcod_gsc::Host::set_field(h, cx, id, origin, at).unwrap();
            crate::game::builtins::cod4::place_weapon(h, cx, id, "ak47_mp", 0).unwrap();
            id
        })
    });
    run(&mut sv, &mut now, 200);
    let host = &sv.game.level.as_ref().unwrap().rt.host;
    let item = |id| host.cod4().items.iter().find(move |i| i.id == id);
    let lies = item(ids[0]).expect("placed");
    assert_eq!((lies.origin.z, lies.angles.z), (67.125, 90.0));
    assert!(lies.resting() && lies.ground == 1022);
    assert!(item(ids[1]).is_none() && host.ents.get(ids[1]).is_none());
}

/// `Reached_ScriptMover` (0x809ac0e), as retail's script reads the car (cod4-pmove.md 21.4).
#[test]
fn a_turned_script_model_ends_on_its_whole_angle() {
    let Some((mut sv, mut now)) = level("mp_crash", "war", 100) else {
        return;
    };
    let rt = &mut sv.game.level.as_mut().unwrap().rt;
    rt.install_for_test(
        "turn()\n{\n\tcar = spawn(\"script_model\", (1400, -2200, 88.125));\n\tcar rotatePitch(10, 0.1);\n\twait 0.3;\n\tlevel.turned = \"\" + car.angles;\n}\n",
    );
    let entry = rt.entry_for_test().to_string();
    rt.start_script_thread_for_test(&entry, "turn", None, |_| Vec::new());
    run(&mut sv, &mut now, 500);
    let rt = &mut sv.game.level.as_mut().unwrap().rt;
    assert_eq!(rt.level_field_str("turned"), "(10, 0, 0)");
}

/// `Touch_Item`'s ammo-only take (0x8060dd4, 0x8091d44; cod4-combat.md 6.2.1):
/// the clip stays with the item.
#[test]
fn a_weapon_on_the_same_ammo_slot_takes_the_stock_only() {
    let Some((mut sv, mut now)) = level("mp_crash", "war", 100) else {
        return;
    };
    let slot = sv.add_peaceful_bots(1)[0];
    run(&mut sv, &mut now, 8000);
    let level = sv.game.level.as_mut().unwrap();
    let w = level.pm_state(slot).unwrap().weapon as usize;
    let defs = &level.rt.host.cod4().table.defs;
    let twin = (1..defs.len())
        .find(|&k| k != w && defs[k].ammo_slot == defs[w].ammo_slot && defs[k].alt != w)
        .map(|k| defs[k].name.clone())
        .expect("a weapon sharing the ammo slot");
    let rt = &mut level.rt;
    let me = rt.client_entity(slot).unwrap();
    rt.install_for_test(
        "drop(p, twin)\n{\n\tw = p getCurrentWeapon();\n\tp freezeControls(true);\n\titem = p dropItem(w);\n\titem itemWeaponSetAmmo(30, 60);\n\tp takeWeapon(w);\n\tp giveWeapon(twin);\n\tp setWeaponAmmoStock(twin, 0);\n\tlevel.item = item;\n\titem thread taken();\n}\n\
         taken()\n{\n\tself waittill(\"trigger\", who);\n\tlevel.taken = 1;\n}\n",
    );
    let entry = rt.entry_for_test().to_string();
    rt.start_script_thread_for_test(&entry, "drop", None, |cx| {
        vec![
            vcod_gsc::Value::Entity(me),
            vcod_gsc::Value::String(cx.intern_exact(&twin)),
        ]
    });
    stand_on_the_drop(&mut sv, &mut now, slot);
    let level = sv.game.level.as_mut().unwrap();
    let aborts = level.rt.aborts();
    assert!(aborts.is_empty(), "script errors:\n{}", aborts.join("\n"));
    assert!(matches!(
        level.rt.level_field("taken"),
        vcod_gsc::Value::Int(1)
    ));
    let items = &level.rt.host.cod4().items;
    assert_eq!(items.len(), 1, "the item went");
    assert_eq!((items[0].clip, items[0].stock), (30, 0));
    let ammo = level.pm_state(slot).unwrap().ammo;
    assert_eq!(ammo[level.rt.host.cod4().table.defs[w].ammo_slot], 60);
}

/// `SV_SetGametype` 0x817bffc. After a script that does not compile the last
/// gametype that ran loads.
#[test]
fn a_gametype_with_no_script_loads_dm_and_a_failed_load_keeps_the_cvars() {
    let Some((mut sv, mut now)) = level("mp_crash", "war", 100) else {
        return;
    };
    let script = |sv: &Cod4Server| sv.game.cfg.gametype.clone();
    sv.set_cvar("rcon_password", "hunter2");
    for lines in [
        &["g_gametype tdm", "map_restart"][..],
        &[
            "set sv_mapRotation \"gametype _teams map mp_crash\"",
            "map_rotate",
        ],
    ] {
        sv.set_cvar("g_gametype", "war");
        for line in lines {
            sv.push_console(line);
        }
        run(&mut sv, &mut now, 100);
        assert!(sv.fatal().is_none(), "{lines:?}");
        assert!(sv.game.level.is_some(), "{lines:?}");
        assert_eq!(
            (script(&sv).as_str(), sv.cvar("g_gametype")),
            ("dm", "dm"),
            "{lines:?}"
        );
    }

    let dir = tempfile::tempdir().unwrap();
    let scripts = dir.path().join("maps/mp/gametypes");
    std::fs::create_dir_all(&scripts).unwrap();
    std::fs::write(scripts.join("broken.gsc"), "main() { level.x = ; }\n").unwrap();
    sv.set_script_overrides(dir.path().to_path_buf());
    sv.push_console("g_gametype broken");
    sv.push_console("map_restart");
    run(&mut sv, &mut now, 100);
    assert!(sv.fatal().is_none());
    assert!(sv.game.level.is_some());
    assert_eq!((script(&sv).as_str(), sv.cvar("g_gametype")), ("dm", "dm"));
    assert_eq!(sv.game.cvars().get("rcon_password"), "hunter2");
    assert_eq!(sv.game.cvars().get("sv_pure"), "0");
}

/// One of only bad ones ends on the map that ran; with none left the client is
/// told (cod11-map-cycle.md 5.4.1).
#[test]
#[cfg(unix)]
fn a_cod4_rotation_goes_past_bad_entries() {
    let Some(stock) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for d in ["zone", "main"] {
        std::os::unix::fs::symlink(stock.root().join(d), root.join(d)).unwrap();
    }
    let bad = root.join("usermaps/mp_bad");
    std::fs::create_dir_all(&bad).unwrap();
    let zone = std::fs::read(stock.zone("english", "mp_crash")).unwrap();
    std::fs::write(bad.join("mp_bad.ff"), &zone[..100_000]).unwrap();
    let scripts = root.join("scripts/maps/mp/gametypes");
    std::fs::create_dir_all(&scripts).unwrap();
    let broken = "main() { level.x = ; }\n";
    std::fs::write(scripts.join("broken.gsc"), broken).unwrap();

    let mut sv = Cod4Server::new(test_harness::test_cfg("mp_crash", "war"), 7);
    sv.set_cvar("sv_pure", "0");
    sv.set_cvar("rcon_password", "hunter2");
    sv.set_script_overrides(root.join("scripts"));
    sv.load(Install::at(root).as_ref()).unwrap();
    let mut now = Instant::now();
    let mut p = test_harness::Probe::new("rotation", 0, 28995, 0, &[]);
    p.join(&mut sv, now);
    for (rotation, gametype, says) in [
        (
            "gametype dm map nosuch map mp_bad map mp_crash",
            "dm",
            [
                "no map \"nosuch\" on this server",
                "map mp_bad failed to load",
            ],
        ),
        (
            "gametype nosuch map nosuch",
            "dm",
            [
                "names no map this server has",
                "g_gametype nosuch is not a valid gametype, defaulting to dm\n",
            ],
        ),
        (
            "map mp_bad",
            "dm",
            ["map mp_bad failed to load", "restarting the map"],
        ),
        (
            "gametype broken map mp_crash gametype war map mp_crash",
            "war",
            ["", ""],
        ),
        (
            "gametype broken map mp_crash",
            "war",
            ["map mp_crash failed to load", ""],
        ),
    ] {
        let id = sv.server_id();
        sv.set_cvar("sv_mapRotation", rotation);
        sv.set_cvar("sv_mapRotationCurrent", "");
        let mut out = Default::default();
        sv.run_line("map_rotate", &mut out);
        let out = out.finish().concat();
        assert!(says.iter().all(|s| out.contains(s)), "{rotation}: {out}");
        run(&mut sv, &mut now, 100);
        assert!(sv.fatal().is_none(), "{rotation}");
        assert!(sv.game.level.is_some(), "{rotation}");
        assert_ne!(sv.server_id(), id, "{rotation}: the old level sits on");
        assert_eq!(sv.game.cfg.map, "mp_crash", "{rotation}");
        assert_eq!(sv.game.cfg.gametype, gametype, "{rotation}");
        assert_eq!(sv.client_count(), 1, "{rotation}");
    }

    std::fs::write(scripts.join("war.gsc"), broken).unwrap();
    sv.push_console("map_restart");
    sv.run_console();
    sv.take_outgoing();
    let why = sv.fatal().expect("no map is left");
    assert!(
        format!("{why:#}").contains("mp_crash failed to load"),
        "{why:#}"
    );
    assert!(sv.quit_requested());
    assert!(sv.take_outgoing().iter().any(|(to, _)| *to == p.addr));
    assert_eq!(sv.cvar("rcon_password"), "hunter2");
}

/// A start (`G_InitGame` 0x80b56ee, 0x80b56f6) against the load the seeded matches use.
#[test]
fn two_starts_draw_their_own_script_numbers() {
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    let draw = |seed: u64, pin: Option<u32>, start: bool| {
        let mut sv = Cod4Server::new(super::test_harness::test_cfg("mp_crash", "war"), seed);
        if let Some(pin) = pin {
            sv.pin_game_seed(pin);
        }
        let up = if start {
            sv.start(Some(&install))
        } else {
            sv.load(Some(&install))
        };
        up.unwrap();
        let host = &mut sv.game.level.as_mut().unwrap().rt.host;
        [(); 4].map(|()| host.script_irand(0, 30_000))
    };
    assert_ne!(draw(7, None, true), draw(9, None, true), "two clocks");
    assert_eq!(draw(7, Some(5), true), draw(9, Some(5), true), "pinned");
    assert_eq!(draw(7, None, false), draw(9, None, false), "a match's load");
}
