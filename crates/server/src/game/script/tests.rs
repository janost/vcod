//! Tests of [`ScriptRuntime`]: threads, entities, triggers and the builtins that reach them.

use super::*;
use crate::game::commands::one;
use crate::game::trigger::TriggerKind;
use glam::Vec3;

/// A linked trigger box round `at` with `trigger_think` started on it.
fn zone(
    rt: &mut ScriptRuntime,
    at: [f32; 3],
    kind: TriggerKind,
    (lo, hi): ([f32; 3], [f32; 3]),
) -> EntId {
    let zone = rt.spawn_map_entity_for_test(at);
    let wait = match kind {
        TriggerKind::Multiple => crate::game::trigger::MULTIPLE_DEFAULT_WAIT_MS,
        _ => 0,
    };
    let shape = crate::game::trigger::TriggerShape::boxed(lo, hi);
    rt.host.triggers.register(zone, kind, shape, wait);
    rt.link_trigger_for_test(zone);
    rt.start_thread_for_test(zone, "trigger_think");
    zone
}

#[test]
fn the_per_tick_ammo_copy_keeps_a_queued_op() {
    use crate::game::host::WeaponOp;
    use vcod_common::pmove::weapon::NUM_AMMO;
    let mut rt = ScriptRuntime::for_test("main() {}");
    rt.host.weapon_op(0, WeaponOp::SetAmmo(10, 400));
    rt.host.weapon_op(1, WeaponOp::SetClip(3, 7));
    let mut clip = [0; NUM_AMMO];
    clip[3] = 2;
    rt.set_client_ammo(0, [0; NUM_AMMO], clip);
    assert_eq!(rt.host.clients[0].ammo.ammo[10], 400);
    assert_eq!(rt.host.clients[0].ammo.clip[3], 2, "slot 1's op leaked");
}

/// `probe_delete`'s measurement. The packet pass ahead of both threads must not step the late one
/// early.
#[test]
fn a_deleted_entity_is_gone_by_the_thread_pass_that_looks_past_the_defer() {
    let mut rt = ScriptRuntime::for_test(
        "main() { e = spawn(\"script_origin\", (0, 0, 0)); e delete(); \
         level.now = getentarray(\"script_origin\", \"classname\").size; \
         wait 0.5; \
         level.later = getentarray(\"script_origin\", \"classname\").size; }",
    );
    assert_eq!(
        rt.level_field("now"),
        Value::Int(1),
        "delete() freed at once"
    );
    for frame in 1..=12 {
        rt.run_frame(frame * 50);
    }
    assert_eq!(rt.level_field("later"), Value::Int(0));
}

/// 1.1d 0x5da14, UO 0x68bda.
#[test]
fn delete_notifies_death() {
    let mut rt = ScriptRuntime::for_test(
        "hold(p) { p endon(\"death\"); level waittill(\"go\"); level.held = 1; } \
         watch(p) { p waittill(\"death\", e); level.woke = (e == p); } \
         main() { p = spawn(\"script_origin\", (0, 0, 0)); level thread hold(p); \
         level thread watch(p); wait 0.05; p delete(); wait 0.05; level notify(\"go\"); }",
    );
    for frame in 1..=4 {
        rt.run_frame(frame * 50);
    }
    assert_eq!(rt.level_field("woke"), Value::Int(1));
    assert_eq!(rt.level_field("held"), Value::Undefined);
}

/// `client-probes/probe_removed_entity` on `cod2_lnxded` and `cod4_lnxded` (cod4-gsc.md 11.1).
#[test]
fn a_removed_entity_reads_and_runs_on_as_on_retail() {
    let dir = "../gsc/tests/fixtures/semantics/client-probes";
    let read = |f: &str| std::fs::read_to_string(format!("{dir}/{f}")).unwrap();
    let captures = read("removed-captures.txt");
    let src = read("probe_removed_entity.gsc").replace(
        "maps\\mp\\gametypes\\_callbacksetup::SetupCallbacks();",
        "level thread Callback_StartGameType();",
    ) + "CodeCallback_PlayerConnect() { [[level.callbackPlayerConnect]](); }\n\
         CodeCallback_PlayerDisconnect() { [[level.callbackPlayerDisconnect]](); }\n";
    use crate::game::profile::{COD2, COD4};
    for (profile, game) in [(&COD2, "## CoD2"), (&COD4, "## CoD4")] {
        let retail = captures.lines().skip_while(|l| *l != game).skip(1);
        let retail: Vec<_> = retail.take_while(|l| !l.is_empty()).collect();
        let mut rt = ScriptRuntime::for_test_as(profile, CALLBACK_SETUP, &src);
        rt.vm.set_recover_errors(true);
        for frame in 1..200 {
            rt.run_frame(frame * 50);
            rt.clear_removed();
            let last = rt.script_log().last().cloned().unwrap_or_default();
            match last.trim() {
                "bot wanted" => rt.reconnect_client(0, "bot".into()),
                "kick" => rt.push_client_event(ClientEvent::Disconnect(0)),
                _ => {}
            }
        }
        let ours: Vec<_> = (rt.script_log().iter())
            .filter(|l| l.starts_with("PROBE "))
            .map(|l| l.trim_end())
            .collect();
        assert_eq!(ours, retail, "{game}");
        // Retail raises on the writes and the method call of `errors`, on no read before it.
        let raised = rt.aborts();
        assert!(raised.len() >= 4, "{raised:?}");
        assert!(raised.iter().all(|a| a.contains("::errors:")), "{raised:?}");
    }
}

/// The slot is the connection's until the drop.
#[test]
fn a_deleted_client_keeps_his_entity() {
    let mut rt = ScriptRuntime::for_test_at(
        CALLBACK_SETUP,
        "main() { level.callbackPlayerConnect = ::c; }\n\
         CodeCallback_PlayerConnect() { [[level.callbackPlayerConnect]](); }\n\
         c() { self thread d(); level thread w(self); }\n\
         d() { wait 0.05; self delete(); }\n\
         w(p) { p waittill(\"death\"); level.died = 1; }\n",
    );
    rt.reconnect_client(0, "vcod".into());
    let before = rt.client_entity(0).expect("connected");
    for frame in 1..=6 {
        rt.run_frame(frame * 50);
    }
    assert_eq!(rt.level_field("died"), Value::Int(1));
    assert_eq!(rt.client_entity(0), Some(before));
    assert!(rt.aborts().is_empty(), "{:?}", rt.aborts());
}

/// cod2-gsc-diff.md 5.2.2, cod4-combat.md 14.
#[test]
fn cod2_and_cod4_refuse_to_delete_a_client() {
    refuses_to_delete_a_client(&crate::game::profile::COD2);
    refuses_to_delete_a_client(&crate::game::profile::COD4);
}

fn refuses_to_delete_a_client(profile: &'static crate::game::profile::HostProfile) {
    let mut rt = ScriptRuntime::for_test_at(
        CALLBACK_SETUP,
        "main() { level.callbackPlayerConnect = ::c; }\n\
         CodeCallback_PlayerConnect() { [[level.callbackPlayerConnect]](); }\n\
         c() { self thread d(); level thread w(self); }\n\
         d() { wait 0.05; self delete(); level.past = 1; }\n\
         w(p) { p waittill(\"death\"); level.died = 1; }\n",
    );
    rt.host.set_profile(profile);
    rt.reconnect_client(0, "vcod".into());
    let before = rt.client_entity(0).expect("connected");
    for frame in 1..=6 {
        rt.run_frame(frame * 50);
    }
    let game = profile.game;
    assert_eq!(rt.level_field("died"), Value::Undefined, "{game:?}");
    assert_eq!(rt.level_field("past"), Value::Undefined);
    assert_eq!(rt.client_entity(0), Some(before));
    assert!(
        rt.aborts()
            .iter()
            .any(|a| a.contains("Cannot delete a client entity")),
        "{:?}",
        rt.aborts()
    );
}

/// `probe_entnum` on retail (combat doc 14.7.3).
#[test]
fn a_delete_s_free_runs_after_the_threads_of_its_frame() {
    let mut rt = ScriptRuntime::for_test(
        "main() { wait 0.05; e = spawn(\"script_origin\", (0, 0, 0)); e delete(); \
         wait 0.1; level.at100 = isdefined(e); \
         wait 0.05; level.at150 = isdefined(e); }",
    );
    for frame in 1..=5 {
        rt.run_frame(frame * 50);
    }
    assert_eq!(rt.level_field("at100"), Value::Int(1));
    assert_eq!(rt.level_field("at150"), Value::Int(0));
}

/// `probe_entnum` on retail: the number is reused on the frame after the first entity pass more
/// than 300 ms past the event.
#[test]
fn a_temp_entity_takes_a_spawn_number_and_frees_it_past_300_ms() {
    let mut rt = ScriptRuntime::for_test(
        "num(e) { return e getEntityNumber(); } \
         main() { wait 0.05; a = spawn(\"script_origin\", (0, 0, 0)); playfx(1, (0, 0, 0)); \
         b = spawn(\"script_origin\", (0, 0, 0)); level.a = num(a); level.b = num(b); \
         wait 0.3; level.c = num(spawn(\"script_origin\", (0, 0, 0))); \
         wait 0.05; level.d = num(spawn(\"script_origin\", (0, 0, 0))); \
         wait 0.05; level.e = num(spawn(\"script_origin\", (0, 0, 0))); }",
    );
    // From a frame's thread pass, as the probe's spawns were: there the
    // script clock runs a frame behind `level.time`.
    for frame in 1..=10 {
        rt.run_frame(frame * 50);
    }
    let n = |rt: &mut ScriptRuntime, k: &str| match rt.level_field(k) {
        Value::Int(n) => n,
        other => panic!("{k}: {other:?}"),
    };
    let a = n(&mut rt, "a");
    let got: Vec<i32> = ["b", "c", "d", "e"].map(|k| n(&mut rt, k) - a).to_vec();
    assert_eq!(got, [2, 3, 4, 1]);
}

/// `probe_concnum` on retail (combat doc 13.4): the temp entity's number comes back on the +350
/// pass, `Concussive_fx`'s on the +700 one.
#[test]
fn grenade_explosion_effect_takes_a_temp_and_a_concussion_number() {
    let mut rt = ScriptRuntime::for_test(
        "n(a) { return (spawn(\"script_origin\", (0, 0, 0)) getEntityNumber()) - a; } \
         main() { wait 0.05; a = spawn(\"script_origin\", (0, 0, 0)) getEntityNumber(); \
         grenadeexplosioneffect((0, 0, 0)); level.s = \"\" + n(a); \
         for (i = 1; i <= 16; i++) { wait 0.05; level.s = level.s + \" \" + n(a); } }",
    );
    // From a frame's thread pass, as the probe's calls were (after `wait 1`).
    for frame in 1..=21 {
        rt.run_frame(frame * 50);
    }
    // Retail: the spawn after the call 3, the +400 one the temp's 1,
    // the +750 one the concussion's 2.
    assert_eq!(
        rt.level_field_str("s"),
        "3 4 5 6 7 8 9 10 1 11 12 13 14 15 16 2 17"
    );
}

#[test]
fn a_cod1_load_resumes_the_gametype_compile_where_a_fresh_one_lands() {
    let Some(fs) = vcod_common::testing::game_fs_11() else {
        return;
    };
    let fs = Rc::new(fs);
    let load = |map: &str, carry: Carry| {
        ScriptRuntime::load(
            fs.clone(),
            map,
            "dm",
            vec![String::new(); 2048],
            crate::cvars::Cvars::new(),
            None,
            Rc::new(crate::weapons::WeaponTable::empty(&crate::defs::V1)),
            0,
            carry,
        )
        .unwrap()
    };
    let first = load("mp_pavlov", Carry::default());
    let carry = Carry {
        gametype: first.take_carry().gametype,
        ..Carry::default()
    };
    let resumed = load("mp_carentan", carry);
    let fresh = load("mp_carentan", Carry::default());
    let (a, b, c) = (
        first.compiled().unwrap(),
        resumed.compiled().unwrap(),
        fresh.compiled().unwrap(),
    );
    assert!(Rc::ptr_eq(a.gametype(), b.gametype()));
    assert!(!Rc::ptr_eq(b.gametype(), c.gametype()));
    assert!(b.same_compile(c));
    assert_eq!(resumed.configstrings(), fresh.configstrings());
}

/// `_load.gsc` calls `notsolid()` on `*1`, a `targetname "exploder"`; `*2` has no targetname. Under
/// `sd`, since every other gametype deletes `*1`, a `bombzone` too.
#[test]
fn the_bootstrap_unlinks_mp_depots_exploder_brush_model() {
    let Some(fs) = vcod_common::testing::game_fs_11() else {
        return;
    };
    let bytes = fs.read("maps/mp/mp_depot.bsp").expect("mp_depot.bsp");
    let bsp = vcod_common::bsp::parse(&bytes).unwrap();
    // No paks for the props: only the submodel brushes matter here.
    let world = Rc::new(crate::world::World::from_bsp(&bsp, None));
    ScriptRuntime::load(
        Rc::new(fs),
        "mp_depot",
        "sd",
        vec![String::new(); 2048],
        crate::cvars::Cvars::new(),
        Some(world.clone()),
        Rc::new(crate::weapons::WeaponTable::empty(&crate::defs::V1)),
        0,
        Carry::default(),
    )
    .expect("load mp_depot on sd");
    assert!(!world.collision.model_linked(1), "exploder stays solid");
    assert!(world.collision.model_linked(2));
}

/// The planter's place and yaw are the plant capture's (object model doc 23.3, 23.6).
#[test]
fn get_plant_puts_the_charge_where_retail_did_on_mp_carentan() {
    let Some(fs) = vcod_common::testing::game_fs_11() else {
        return;
    };
    let bytes = fs.read("maps/mp/mp_carentan.bsp").expect("mp_carentan.bsp");
    let bsp = vcod_common::bsp::parse(&bytes).unwrap();
    let world = Rc::new(crate::world::World::from_bsp(&bsp, Some(&fs)));
    let mut rt = ScriptRuntime::load(
        Rc::new(fs),
        "mp_carentan",
        "sd",
        vec![String::new(); 2048],
        crate::cvars::Cvars::new(),
        Some(world),
        Rc::new(crate::weapons::WeaponTable::empty(&crate::defs::V1)),
        0,
        Carry::default(),
    )
    .expect("load mp_carentan on sd");
    rt.install_for_test(
        "plant() { self.angles = (0, 29.6, 0); p = self maps\\mp\\_utility::getPlant(); \
         level.charge = p.origin; objective_add(0, \"current\", p.origin); }",
    );
    let planter = rt.spawn_map_entity_for_test([-192.8, 2457.1, -21.9]);
    rt.start_thread_for_test(planter, "plant");
    rt.run_frame(50);
    assert_eq!(rt.aborts(), Vec::<String>::new());
    let Value::Vector(charge) = rt.level_field("charge") else {
        panic!("getPlant returned no origin");
    };
    // The slot is all retail measured of the charge, and it is truncated,
    // so each component is within a unit of it rather than the point.
    let retail = glam::Vec3::new(-176.0, 2473.0, -22.0);
    assert!(
        (glam::Vec3::from(charge) - retail).abs().max_element() < 1.0,
        "charge at {charge:?}"
    );
    assert_eq!(rt.host.objectives[0].origin_f32(), retail.to_array());
}

/// The map's `main` ran before the code callback, and all three precache kinds reached the table.
/// The order of the two `main`s is `probe_bootstrap_matches_retail`'s.
#[test]
fn the_bootstrap_precaches_the_russian_team_menu_on_mp_pavlov() {
    let Some(fs) = vcod_common::testing::game_fs_11() else {
        return;
    };
    let rt = ScriptRuntime::load(
        Rc::new(fs),
        "mp_pavlov",
        "dm",
        vec![String::new(); 2048],
        crate::cvars::Cvars::new(),
        None,
        Rc::new(crate::weapons::WeaponTable::empty(&crate::defs::V1)),
        0,
        Carry::default(),
    )
    .expect("load mp_pavlov on dm");
    assert_eq!(rt.configstrings()[1180], "team_russiangerman");
    assert_eq!(rt.configstrings()[1181], "weapon_russian");
    assert_eq!(rt.configstrings()[21], "gfx/hud/hud@status_dead.tga");
    assert_eq!(
        rt.configstrings()[1501],
        "levelshots/layouts/hud@layout_mp_pavlov"
    );
}

/// `--gametype` is user input, and `Vm::start_thread` panics on a missing function.
#[test]
fn a_gametype_without_a_main_is_an_error_not_a_panic() {
    let Some(fs) = vcod_common::testing::game_fs_11() else {
        return;
    };
    /// The paks with one gametype path answered by a script that has
    /// every part of a gametype except the entry point.
    struct NoMain(Rc<Pk3Fs>);
    impl ScriptSource for NoMain {
        fn read(&self, canonical: &str) -> Option<String> {
            if canonical == "maps/mp/gametypes/nomain" {
                return Some("notMain() {}\n".to_string());
            }
            PakScripts::new(self.0.clone(), None).read(canonical)
        }
    }
    let fs = Rc::new(fs);
    let err = ScriptRuntime::load_from(
        Box::new(NoMain(fs.clone())),
        fs,
        "mp_pavlov",
        "nomain",
        vec![String::new(); 2048],
        crate::cvars::Cvars::new(),
        None,
        Rc::new(crate::weapons::WeaponTable::empty(&crate::defs::V1)),
        0,
        Carry::default(),
    );
    let Err(err) = err else {
        panic!("a gametype with no main must not load");
    };
    assert!(
        err.to_string().contains("defines no main()"),
        "unexpected error: {err:#}"
    );
}

#[test]
fn a_builtin_another_version_lists_fails_the_load() {
    let Some(fs) = vcod_common::testing::game_fs() else {
        return;
    };
    struct UoCall(Rc<Pk3Fs>);
    impl ScriptSource for UoCall {
        fn read(&self, canonical: &str) -> Option<String> {
            if canonical == "maps/mp/gametypes/uocall" {
                return Some("main() { n = getNumVehicles(); }\n".to_string());
            }
            PakScripts::new(self.0.clone(), None).read(canonical)
        }
    }
    let fs = Rc::new(fs);
    let load = |protocol: &str| {
        let mut cvars = crate::cvars::Cvars::new();
        cvars.set("protocol", protocol);
        ScriptRuntime::load_from(
            Box::new(UoCall(fs.clone())),
            fs.clone(),
            "mp_pavlov",
            "uocall",
            vec![String::new(); 2048],
            cvars,
            None,
            Rc::new(crate::weapons::WeaponTable::empty(&crate::defs::V1)),
            0,
            Carry::default(),
        )
    };
    let Err(err) = load("1") else {
        panic!("getNumVehicles must not compile on 1.1");
    };
    // On UO's paks a second name follows.
    let first: Vec<_> = err
        .to_string()
        .lines()
        .take(4)
        .map(str::to_string)
        .collect();
    assert_eq!(
        first.join("\n"),
        "script compile error\n\
         unknown (builtin) function 'getnumvehicles': \
         (file 'maps\\mp\\gametypes\\uocall.gsc', line 1)\n\
         main() { n = getNumVehicles(); }\n\
         \u{20}            *"
    );
    if let Err(e) = load("22") {
        assert!(!e.to_string().contains("unknown (builtin)"), "{e:#}");
    }
}

/// The functions a mod's script calls and no stock one does, through a script on each game that
/// lists them (cod11-gsc-object-model.md 23.8, cod2-gsc-diff.md 1.5).
#[test]
fn what_mods_call_beyond_the_stock_scripts_answers() {
    use crate::game::profile::{COD1_11, COD1_15, COD1_UO, COD2, COD4};
    const TURRET: &str = "main() {}
        ask() {
            t = spawnTurret(\"misc_turret\", (1, 2, 3), \"mg42_bipod_stand_mp\");
            level.r = t.classname + (distance(t.origin, (1, 2, 3)) == 0);
        }";
    const SHARED: &str = "main() {}
        ask() {
            self.origin = (100, 0, 8);
            self.angles = (0, 90, 0);
            level.r = \"\" + isDefined(getEntByNum(1)) + isDefined(getEntByNum(5))
                + isDefined(getEntByNum(-1)) + isDefined(getEntByNum(5000)) + \" \"
                + (getEntByNum(1) == self) + \" \" + worldEntNumber() + \" \"
                + isPlayerNumber(63) + isPlayerNumber(64) + isPlayerNumber(-1) + \" \"
                + getTeamPlayersAlive(\"allies\") + getTeamPlayersAlive(\"axis\");
            eye = self getEye();
            level.eye = eye[2] - self.origin[2];
            at = self localToWorldCoords((10, 1, 2));
            level.at = distance(at, (99, 10, 10)) < 0.01;
            level.start = getStartTime();
        }";
    const NEWER: &str = "main() {}
        ask() {
            t = strTok(\"a b,c\", \" ,\");
            level.r = \"\" + t.size + t[2] + isSubStr(\"abc\", \"bc\") + isSubStr(\"abc\", \"x\")
                + getSubStr(\"abcdef\", 2, 4) + toLower(\"AbC\") + isString(\"a\") + isString(1);
            clientPrint(self, \"a \\\"b\\\"\");
            allClientsPrint(\"all\");
            kick(3);
            ban(4);
            map(\"mp_nosuch\");
        }
        gun() { spawnTurret(\"misc_turret\", (0, 0, 0), \"nosuch_mp\"); }
        go() {
            map(level.name + \";quit\");
            map(level.name);
        }";
    let run = |profile, src: &str| {
        let mut rt = ScriptRuntime::for_test_as(profile, "test", src);
        rt.host.start_time_ms = 700;
        for (slot, team) in [(0, "allies"), (1, "axis"), (2, "axis")] {
            rt.spawn_client_for_test(slot, [0.0; 3]);
            rt.set_client_team_for_test(slot, team);
            rt.set_client_health_for_test(slot, if slot == 2 { 0 } else { 100 });
        }
        rt.host.client_commands.clear();
        let me = rt.client_entity(1).unwrap();
        rt.start_script_thread_for_test("test", "ask", Some(me), |_| vec![]);
        assert!(rt.aborts().is_empty(), "{:?}", rt.aborts());
        rt
    };
    for profile in [&COD1_11, &COD2, &COD4] {
        let mut rt = run(profile, SHARED);
        let game = profile.game;
        assert_eq!(rt.level_field_str("r"), "1000 1 1022 100 11", "{game:?}");
        assert_eq!(rt.level_field_str("eye"), "40", "{game:?}");
        assert_eq!(rt.level_field_str("at"), "1", "{game:?}");
        assert_eq!(rt.level_field_str("start"), "700", "{game:?}");
    }
    const HINT: &str = "main() {}
        ask() { self setCursorHint(\"hint_friendly\"); }
        inherit() { self setCursorHint(\"HINT_INHERIT\"); }
        foreign() { self setCursorHint(level.foreign); }";
    for (profile, friendly, foreign) in [
        (&COD1_11, 9, "HINT_LMG"),
        (&COD1_15, 9, "HINT_LMG"),
        (&COD1_UO, 10, "HINT_NOICON"),
        (&COD2, 4, "HINT_DOOR"),
        (&COD4, 4, "HINT_NONE"),
    ] {
        let game = profile.game;
        let mut rt = run(profile, HINT);
        let me = rt.client_entity(1).unwrap();
        let shown = |rt: &ScriptRuntime| rt.host.ents.get(me).unwrap().cursor_hint;
        assert_eq!(shown(&rt), friendly, "{game:?}");
        // Another build's name, and `HINT_INHERIT` on what is no use trigger.
        let v = rt.with_host(|_, cx| Value::String(cx.intern_exact(foreign)));
        rt.set_level_field_for_test("foreign", v);
        for name in ["foreign", "inherit"] {
            rt.start_thread_for_test(me, name);
            let aborts = rt.aborts();
            assert!(
                aborts.last().is_some_and(|a| a.contains("valid hint type")),
                "{game:?}: {name} {aborts:?}"
            );
            assert_eq!(shown(&rt), friendly, "{game:?}");
        }
    }
    const CONFIG: &str = "main() {}
        ask() { self disableGrenadeBounce(); exec(\"sub/pb\"); exec(\"pb.cfg\"); }
        again() { self spawn((0, 0, 0), (0, 0, 0)); }
        go() { exec(level.name); }";
    let mut rt = run(&COD1_UO, CONFIG);
    let me = rt.client_entity(1).unwrap();
    assert!(rt.host.ents.get(me).unwrap().grenades_pass);
    let configs = ["exec sub/pb", "exec pb.cfg"];
    assert_eq!(rt.host.console, configs);
    rt.start_thread_for_test(me, "again");
    assert!(!rt.host.ents.get(me).unwrap().grenades_pass, "a spawn");
    // Names a mod could build from what a client sent.
    for name in [
        "pb;quit",
        "pb\nquit",
        "pb quit",
        "pb\"quit",
        "../pb.cfg",
        "/etc/pb.cfg",
        "c:pb.cfg",
        "ban.txt",
        ".hidden",
        "",
    ] {
        let v = rt.with_host(|_, cx| Value::String(cx.intern_exact(name)));
        rt.set_level_field_for_test("name", v);
        rt.start_script_thread_for_test("test", "go", None, |_| vec![]);
        assert_eq!(rt.host.console, configs, "{name:?}");
    }
    let mut rt = run(&COD1_15, TURRET);
    assert_eq!(rt.level_field_str("r"), "misc_turret1");
    for profile in [&COD2, &COD4] {
        let mut rt = run(profile, NEWER);
        let game = profile.game;
        assert_eq!(rt.level_field_str("r"), "3c10cdabc10", "{game:?}");
        let console = &rt.host.console;
        assert_eq!(*console, ["tempBanClient 3", "banClient 4"], "{game:?}");
        let sent: Vec<_> = rt.host.client_commands.iter().cloned().collect();
        let want = [
            (crate::game::commands::one(1), "e \"a 'b'\"".to_string()),
            (
                crate::game::commands::Recipient::All,
                "e \"all\"".to_string(),
            ),
        ];
        assert_eq!(sent, want, "{game:?}");
        rt.start_script_thread_for_test("test", "gun", None, |_| vec![]);
        let aborts = rt.aborts();
        assert!(
            aborts.last().is_some_and(|a| a.contains("bad weaponinfo")),
            "{game:?}: {aborts:?}"
        );

        let name = match &mut rt.host.ext {
            crate::game::host::HostExt::Cod4(c4) => {
                c4.install = vcod_cod4::testing::cod4_install();
                c4.install.is_some().then_some("mp_crash")
            }
            _ => {
                rt.host.fs = vcod_common::testing::cod2_fs().map(Rc::new);
                rt.host.fs.is_some().then_some("mp_carentan")
            }
        };
        let Some(name) = name else { continue };
        rt.host.console.clear();
        let v = rt.with_host(|_, cx| Value::String(cx.intern_exact(name)));
        rt.set_level_field_for_test("name", v);
        rt.start_script_thread_for_test("test", "go", None, |_| vec![]);
        let line = format!("map {name}");
        assert_eq!(rt.host.console, [line], "one line, of a map there is");
    }
}

/// What `modfunctions_ab` cannot show without a client: cod11-gsc-object-model.md 23.10,
/// coduo-diff.md 13.1.
#[test]
fn a_mods_functions_on_a_player_and_their_errors() {
    use crate::game::profile::{COD1_11, COD1_15, COD1_UO};
    let run = |profile, body: &str| {
        let src = format!("main() {{}} ask() {{ gun = getEntByNum(level.gun); {body} }}");
        let mut rt = ScriptRuntime::for_test_as(profile, "test", &src);
        Rc::make_mut(&mut rt.host.defs).weapons = crate::defs::V1.weapons.clone();
        let layout = &rt.host.defs.proto.cs;
        rt.host.allocators = crate::configstrings::Allocators::seeded(&[], layout);
        rt.host.weapons = Rc::new(crate::game::pickup::tests_table());
        for (slot, team) in [(0, "axis"), (1, "axis"), (2, "allies")] {
            rt.spawn_client_for_test(slot, [0.0; 3]);
            rt.set_client_team_for_test(slot, team);
            rt.set_client_state_for_test(slot, "playing");
            rt.set_client_health_for_test(slot, 100);
            rt.host.clients[slot].vitals.max_health = 200;
            rt.host.clients[slot].squad = 1 + slot as u8;
            rt.host.clients[slot].roster = Some(crate::game::scoreboard::RosterSlot {
                active: true,
                ..Default::default()
            });
        }
        let fg42 = crate::defs::V1.weapon_index("fg42_mp").unwrap();
        let ammo = rt.host.weapons.get(fg42).unwrap().ammo_index;
        rt.host.clients[1].weapons.give(fg42, 1);
        rt.host.clients[1].ammo.ammo[ammo] = 40;
        let gun = rt.spawn_map_entity_for_test([0.0; 3]);
        rt.host.turrets.insert(gun, turret_record());
        rt.set_level_field_for_test("gun", Value::Int(gun.0 as i32));
        rt.host.client_commands.clear();
        rt.host.level_time_ms = 5000;
        let me = rt.client_entity(1).unwrap();
        rt.start_script_thread_for_test("test", "ask", Some(me), |_| vec![]);
        rt
    };
    for (body, answer) in [
        ("self getFractionStartAmmo(\"FG42_mp\")", "0.25"),
        ("self getFractionMaxAmmo(\"fg42_mp\")", "0.125"),
        ("self getFractionMaxAmmo(\"colt_mp\")", "1"),
        ("self getFractionMaxAmmo(\"nosuch\")", "1"),
        ("self getNormalHealth()", "0.5"),
    ] {
        let mut rt = run(&COD1_11, &format!("level.r = {body};"));
        assert_eq!(rt.level_field_str("r"), answer, "{body} {:?}", rt.aborts());
    }
    for (share, health) in [("0.25", 50), ("3", 200), ("0.001", 100)] {
        let rt = run(&COD1_11, &format!("self setNormalHealth({share});"));
        assert_eq!(rt.host.clients[1].vitals.health, health, "{share}");
    }
    for (body, sent) in [
        ("self setReverb(\"hall\");", "r \"hall\" 0.5 0"),
        ("self setReverb(\"hall\", 1);", "r \"hall\" 1 0"),
        ("self setReverb(\"hall\", 0.25, 2);", "r \"hall\" 0.25 2"),
    ] {
        let rt = run(&COD1_11, body);
        assert_eq!(rt.host.client_commands, [(one(1), sent.to_string())]);
    }
    for (profile, body, slot, value) in [
        (&COD1_11, "setWinningPlayer(self);", 20, "\\winner\\2"),
        (&COD1_15, "setWinningTeam(\"allies\");", 20, "\\winner\\-2"),
        (&COD1_UO, "setWinningTeam(\"axis\");", 21, "\\winner\\-1"),
        (&COD1_UO, "setWinningTeam(\"none\");", 21, "\\winner\\0"),
        (&COD1_11, "ambientStop();", 3, "t\\5000"),
        (&COD1_11, "ambientStop(1.5);", 3, "t\\6500"),
        (
            &COD1_UO,
            "setWind((1, -2.346, 0), 7);",
            12,
            "1.00 -2.35 0.00 7.00",
        ),
    ] {
        let rt = run(profile, body);
        let aborts = rt.aborts();
        assert_eq!(rt.host.configstrings[slot], *value, "{body} {aborts:?}");
    }
    let bounce = "self disableGrenadeBounce(); self enableGrenadeBounce(); self setEnterTime(5);";
    let rt = run(&COD1_11, bounce);
    let me = rt.client_entity(1).unwrap();
    assert!(!rt.host.ents.get(me).unwrap().grenades_pass);
    assert!(rt.aborts().is_empty(), "{:?}", rt.aborts());

    let arcs = "gun setRightArc(10); gun setLeftArc(20); gun setTopArc(30); gun setBottomArc(-5);
        prof_begin(\"a\"); prof_end(\"a\");";
    let rt = run(&COD1_15, arcs);
    let gun = rt.host.turrets.values().next().unwrap();
    assert_eq!(gun.yaw_range, [-10.0, 20.0], "{:?}", rt.aborts());
    assert_eq!(gun.pitch_range, [-30.0, 0.0]);
    let rt = run(&COD1_15, "self saySquad(&\"QUICK\");");
    let to: Vec<_> = rt.host.client_commands.iter().map(|c| c.0).collect();
    assert_eq!(to, [one(1)], "a mate in another squad hears nothing");
    let line = &rt.host.client_commands[0].1;
    assert!(line.contains("SQUADBRAVO") && line.contains("\u{14}QUICK"));

    let rt = run(
        &COD1_UO,
        "self giveClipAmmo(\"fg42_mp\", 5); playFxOnPlayer(79);",
    );
    let def = rt
        .host
        .weapons
        .get(crate::defs::V1.weapon_index("fg42_mp").unwrap());
    let def = def.unwrap();
    let ammo = &rt.host.clients[1].ammo;
    let rounds = (ammo.ammo[def.ammo_index], ammo.clip[def.clip_index]);
    assert_eq!(rounds, (80, 20), "five clips, one of them loaded");
    assert_eq!(rt.host.cvars.get("cg_atmos"), "79");

    for (profile, body, error) in [
        (&COD1_11, "gun setReverb(\"a\");", "not a player"),
        (&COD1_11, "self setReverb();", "USAGE: player setReverb"),
        (&COD1_11, "gun getFractionMaxAmmo(\"a\");", "not a player"),
        (
            &COD1_11,
            "setWinningTeam(\"x\");",
            "Illegal team string 'x'",
        ),
        (
            &COD1_11,
            "setWinningPlayer(5);",
            "cannot cast int to entity",
        ),
        (
            &COD1_11,
            "getBrushModelCenter(level);",
            "cannot cast struct to entity",
        ),
        (&COD1_11, "ambientStop(1, 2);", "USAGE: ambientStop"),
        (&COD1_11, "ambientStop(-1);", "fade time must be >= 0"),
        (
            &COD1_11,
            "getAnimLength(\"a\");",
            "cannot cast string to anim",
        ),
        (&COD1_11, "getAnimLength(%legs);", "no concept of length"),
        (&COD1_11, "getMoveDelta(%legs, 0, 1.5);", "end time must be"),
        (&COD1_11, "getAngleDelta(%legs, -1);", "start time must be"),
        (&COD1_11, "getNumParts(\"a\");", "bad model name 'a'"),
        (&COD1_11, "getPartName(\"xmodel/a\", 0);", "bad model"),
        (
            &COD1_11,
            "getPartName(\"xmodel/a\", 1);",
            "out of range (0 - 0)",
        ),
        (&COD1_15, "self setLeftArc(5);", "entity is not a turret"),
        (&COD1_15, "self saySquad(gun);", "Entity is not a player"),
        (&COD1_UO, "playFxOnPlayer(80);", "effect id 80 is invalid"),
        (&COD1_UO, "setWind();", "USAGE: SetWind"),
        (&COD1_UO, "setWind((1, 1, 1), 1, 1);", "USAGE: SetWind"),
    ] {
        let rt = run(profile, body);
        let aborts = rt.aborts();
        let found = aborts.iter().any(|a| a.contains(error));
        assert!(found, "{body} {error:?} {aborts:?}");
    }
}

/// `probe_mf1` on 1.1d, 1.5b and UO: 12.3264 13.1233 64.7456 off the model (object model doc 23.2.1).
#[test]
fn a_players_link_takes_the_tag_and_the_offset() {
    let Some(fs) = vcod_common::testing::game_fs() else {
        return;
    };
    const LINK: &str = "main() {}
        go() {
            precacheModel(\"xmodel/playerbody_american_airborne\");
            m = spawn(\"script_model\", (100, 200, 300));
            m setModel(\"xmodel/playerbody_american_airborne\");
            m.angles = (10, 30, 5);
            self linkTo(m, \"Bip01 Head\", (5, 7, 11), (0, 90, 0));
        }";
    let mut rt = ScriptRuntime::for_test_as(&crate::game::profile::COD1_11, "test", LINK);
    rt.host.fs = Some(Rc::new(fs));
    rt.host.initializing = true;
    rt.spawn_client_for_test(0, [0.0; 3]);
    let me = rt.client_entity(0).unwrap();
    rt.start_script_thread_for_test("test", "go", Some(me), |_| vec![]);
    assert!(rt.aborts().is_empty(), "{:?}", rt.aborts());
    let ops = std::mem::take(&mut rt.host.client_link_ops);
    let [(0, crate::game::host::LinkOp::Link(link))] = &ops[..] else {
        panic!("{ops:?}");
    };
    let at = rt.linked_spot(link).unwrap() - glam::Vec3::new(100.0, 200.0, 300.0);
    let retail = glam::Vec3::new(12.3264, 13.1233, 64.7456);
    assert!(at.distance(retail) < 0.001, "{at}");
}

/// 1.5's setter floors `g_speed` at 0 and copies it into `speed`; 1.1's end frame stores `g_speed`
/// itself.
#[test]
fn maxspeed_seeds_from_g_speed_and_feeds_the_end_frame() {
    let src = "main() { level.callbackPlayerConnect = ::c; }\n\
               CodeCallback_PlayerConnect() { [[level.callbackPlayerConnect]](); }\n\
               c() { level.seeded = self.maxspeed; self.maxspeed = -5; \
                     level.floored = self.maxspeed; level.ent = self.speed; \
                     self.maxspeed = 220; }\n";
    let mut rt = ScriptRuntime::for_test_at(CALLBACK_SETUP, src);
    rt.host.set_profile(&crate::game::profile::COD1_15);
    rt.host.cvars.set("g_speed", "300.9");
    rt.reconnect_client(0, "vcod".into());
    assert_eq!(rt.level_field("seeded"), vcod_gsc::Value::Int(300));
    assert_eq!(rt.level_field("floored"), vcod_gsc::Value::Int(0));
    assert_eq!(rt.level_field("ent"), vcod_gsc::Value::Float(0.0));
    assert_eq!(rt.host.client_speed(0), 220);
    // A later `g_speed` waits for the next connect.
    rt.host.cvars.set("g_speed", "190");
    assert_eq!(rt.host.client_speed(0), 220);

    rt.host.set_profile(&crate::game::profile::COD1_11);
    assert_eq!(rt.host.client_speed(0), 190);
}

#[test]
fn a_carried_pers_is_back_on_the_client_the_next_level_connects() {
    fn src(default_team: &str) -> String {
        format!(
            "main() {{ level.callbackPlayerConnect = ::c; }}\n\
             CodeCallback_PlayerConnect() {{ [[level.callbackPlayerConnect]](); }}\n\
             c() {{ if (!isdefined(self.pers[\"team\"])) self.pers[\"team\"] = \"{default_team}\"; \
                   self.statusicon = self.pers[\"team\"]; }}\n"
        )
    }

    let mut before = ScriptRuntime::for_test_at(CALLBACK_SETUP, &src("axis"));
    before.reconnect_client(0, "vcod".into());
    assert_eq!(before.client_pers(0, "team").as_deref(), Some("axis"));
    // Something only the first level wrote, to show what does not carry.
    before.host.clients[0].vitals.health = 42;
    let carry = before.take_carry();

    let mut after = ScriptRuntime::for_test_at(CALLBACK_SETUP, &src("allies"));
    after.host.pers_carry = carry.pers;
    after.reconnect_client(0, "vcod".into());
    assert_eq!(
        after.client_pers(0, "team").as_deref(),
        Some("axis"),
        "the carried pers did not reach the reconnected client"
    );
    // Retail bzeroes the `gclient_t` in `ClientConnect`.
    assert_eq!(after.host.clients[0].vitals.health, 0);

    // The connect that took the carry spent it.
    after.reconnect_client(0, "vcod".into());
    assert_eq!(after.client_pers(0, "team").as_deref(), Some("allies"));
}

/// `map_restart`'s `n` can drop the client whose `pers[]` was just lifted.
#[test]
fn a_disconnect_spends_the_slot_s_carried_pers() {
    fn src(default_team: &str) -> String {
        format!(
            "main() {{ level.callbackPlayerConnect = ::c; \
                      level.callbackPlayerDisconnect = ::d; }}\n\
             CodeCallback_PlayerConnect() {{ [[level.callbackPlayerConnect]](); }}\n\
             CodeCallback_PlayerDisconnect() {{ [[level.callbackPlayerDisconnect]](); }}\n\
             c() {{ if (!isdefined(self.pers[\"team\"])) self.pers[\"team\"] = \"{default_team}\"; }}\n\
             d() {{ level.gone = 1; }}\n"
        )
    }

    let mut before = ScriptRuntime::for_test_at(CALLBACK_SETUP, &src("axis"));
    before.reconnect_client(0, "vcod".into());
    assert_eq!(before.client_pers(0, "team").as_deref(), Some("axis"));
    let carry = before.take_carry();

    let mut after = ScriptRuntime::for_test_at(CALLBACK_SETUP, &src("allies"));
    after.host.pers_carry = carry.pers;
    // The drop the restart's `n` can cause: the slot has no entity in
    // this runtime yet, its `ClientConnect` has not run.
    after.push_client_event(ClientEvent::Disconnect(0));
    after.run_frame(50);

    after.reconnect_client(0, "stranger".into());
    assert_eq!(
        after.client_pers(0, "team").as_deref(),
        Some("allies"),
        "the dropped client's carried pers reached the next occupant"
    );
    assert!(after.aborts().is_empty(), "{:?}", after.aborts());
}

#[test]
fn a_connect_into_a_used_slot_starts_with_no_vitals_or_spectate_mask() {
    use crate::game::host::Vitals;
    let mut rt = ScriptRuntime::for_test_at(
        CALLBACK_SETUP,
        "main() { level.callbackPlayerConnect = ::c; }\n\
         CodeCallback_PlayerConnect() { [[level.callbackPlayerConnect]](); }\n\
         CodeCallback_PlayerDisconnect() {}\n\
         c() { level.h = self.health; level.m = self.maxhealth; \
               level.alive = isAlive(self); }\n",
    );
    rt.reconnect_client(0, "first".into());
    rt.host.clients[0].vitals = Vitals {
        health: 100,
        max_health: 100,
        dead: false,
        takedamage: true,
    };
    rt.host.clients[0].no_spectate = 0x17;
    rt.client_disconnect(0);
    rt.run_frame(50);

    rt.reconnect_client(0, "second".into());
    assert_eq!(rt.level_field("h"), vcod_gsc::Value::Int(0));
    assert_eq!(rt.level_field("m"), vcod_gsc::Value::Int(0));
    assert_eq!(rt.level_field("alive"), vcod_gsc::Value::Int(0));
    assert_eq!(rt.host.clients[0].vitals, Vitals::default());
    assert_eq!(rt.host.clients[0].no_spectate, 0);
}

/// A level of `src` with "vcod" connected in `slot` and one frame run.
fn connected(src: &str, slot: usize) -> (ScriptRuntime, EntId) {
    let mut rt = ScriptRuntime::for_test_at(CALLBACK_SETUP, src);
    rt.push_client_event(ClientEvent::Connect {
        slot,
        name: "vcod".into(),
    });
    rt.run_frame(50);
    let ent = rt.client_entity(slot).expect("connect allocated no entity");
    (rt, ent)
}

/// `client-probes/probe_dropclient`, all three retail servers.
#[test]
fn a_drop_notifies_menuresponse_for_the_next_frame() {
    let (mut rt, _) = connected(
        "main() { level.lvl = \"none\"; level.own = \"none\"; }\n\
         CodeCallback_PlayerConnect() { level thread lvl(self); self thread own(); }\n\
         CodeCallback_PlayerDisconnect() { level.cb = getTime(); }\n\
         lvl(p) { p waittill(\"menuresponse\", menu, response); \
                  level.lvl = menu + \" \" + response + \" \" + getTime(); }\n\
         own() { self waittill(\"menuresponse\", menu, response); level.own = menu; }\n",
        0,
    );
    rt.client_disconnect(0);
    assert_eq!(rt.level_field("cb"), Value::Int(50));
    // `CalculateRanks` closes `ClientDisconnect`.
    assert!(std::mem::take(&mut rt.host.ranks_dirty));
    assert_eq!(rt.level_field_str("lvl"), "none");
    rt.run_frame(100);
    assert_eq!(rt.level_field_str("lvl"), "-1 disconnect 100");
    assert_eq!(rt.level_field_str("own"), "none");
    assert!(rt.aborts().is_empty(), "{:?}", rt.aborts());
}

/// `client-probes/probe_dropclient`, all three retail servers.
#[test]
fn the_begin_waiter_runs_on_the_next_frames_clock() {
    let (mut rt, ent) = connected(
        "main() { level.callbackPlayerConnect = ::c; }\n\
         CodeCallback_PlayerConnect() { [[level.callbackPlayerConnect]](); }\n\
         c() { self waittill(\"begin\"); self.probe_out = \"\" + getTime(); }\n",
        0,
    );
    rt.push_client_event(ClientEvent::Begin(0));
    rt.run_frame(100);
    assert_eq!(rt.field_str(ent, "probe_out"), "100");
    assert!(rt.aborts().is_empty(), "{:?}", rt.aborts());
}

/// A first usercmd that lands before the next `run_frame`.
#[test]
fn a_connect_and_a_begin_in_one_frame_still_release_the_wait() {
    let mut rt = ScriptRuntime::for_test_at(
        CALLBACK_SETUP,
        "main() { level.callbackPlayerConnect = ::c; }\n\
         CodeCallback_PlayerConnect() { [[level.callbackPlayerConnect]](); }\n\
         c() { self.probe_out = \"connecting\"; self waittill(\"begin\"); \
               self.probe_out = \"begun\"; }\n",
    );
    rt.push_client_event(ClientEvent::Connect {
        slot: 0,
        name: "vcod".into(),
    });
    rt.push_client_event(ClientEvent::Begin(0));
    rt.run_frame(50);
    let ent = rt.client_entity(0).expect("connect allocated no entity");
    assert_eq!(rt.field_str(ent, "probe_out"), "begun");
    assert!(rt.aborts().is_empty(), "{:?}", rt.aborts());
}

/// A probe gametype on retail 1.1d logged both before the `waittill("begin")`.
#[test]
fn a_fresh_client_entity_carries_its_name_and_an_indexable_pers() {
    let mut rt = ScriptRuntime::for_test_at(
        CALLBACK_SETUP,
        "main() { level.callbackPlayerConnect = ::c; }\n\
         CodeCallback_PlayerConnect() { [[level.callbackPlayerConnect]](); }\n\
         c() { if(!isdefined(self.pers[\"team\"])) self.pers[\"team\"] = \"spectator\"; \
               self.probe_out = self.name + \":\" + self.pers[\"team\"]; }\n",
    );
    rt.push_client_event(ClientEvent::Connect {
        slot: 0,
        name: "player".into(),
    });
    rt.run_frame(50);
    let ent = rt.client_entity(0).expect("connect allocated no entity");
    assert_eq!(rt.field_str(ent, "probe_out"), "player:spectator");
    assert!(rt.aborts().is_empty(), "{:?}", rt.aborts());
}

/// The join loop compares the name against `game["menu_team"]` and hands it back to `openMenu`.
#[test]
fn a_menu_response_notifies_the_menu_name_and_the_response() {
    let mut rt = ScriptRuntime::for_test_at(
        CALLBACK_SETUP,
        "main() { level.callbackPlayerConnect = ::c; }\n\
         CodeCallback_PlayerConnect() { [[level.callbackPlayerConnect]](); }\n\
         c() { self waittill(\"menuresponse\", menu, response); \
               self.probe_out = menu + \":\" + response; }\n",
    );
    let (lo, _) = vcod_common::net::protocol::PROTOCOL_V1
        .cs
        .bounds(crate::configstrings::CsRange::Menu);
    rt.host.configstrings.set(lo + 1, "weapon_russian");
    rt.push_client_event(ClientEvent::Connect {
        slot: 0,
        name: "vcod".into(),
    });
    rt.run_frame(50);
    let ent = rt.client_entity(0).expect("connect allocated no entity");

    rt.menu_response(0, &MenuRef::Index(1), "mosin_nagant_mp");
    rt.run_frame(100);
    assert_eq!(
        rt.field_str(ent, "probe_out"),
        "weapon_russian:mosin_nagant_mp"
    );
    assert!(rt.aborts().is_empty(), "{:?}", rt.aborts());
}

/// cod2-gsc-diff.md 3.7.
#[test]
fn logged_lines_are_freed_between_frames() {
    let mut rt = ScriptRuntime::for_test(
        "main() { for (n = 0; ; n++) { for (i = 0; i < 100; i++) \
         logPrint(\"K;\" + n + \";\" + i + \";a line of the log that never rotates\\n\"); \
         wait 0.05; } }",
    );
    for frame in 1..=600 {
        rt.run_frame(frame * 50);
    }
    assert_eq!(rt.host.game_log.len(), 60_000);
    let bytes = rt.vm.interner().bytes();
    assert!(bytes < 3 << 19, "{bytes} bytes of strings for 60,000 lines");
}

#[test]
fn distinct_menu_responses_stop_at_the_client_s_string_budget() {
    let (mut rt, ent) = connected(
        "main() { level.callbackPlayerConnect = ::c; }\n\
         CodeCallback_PlayerConnect() { [[level.callbackPlayerConnect]](); }\n\
         c() { for (;;) { self waittill(\"menuresponse\", menu, response); \
               if (response == \"autoassign\") self.probe_out = menu; } }\n",
        0,
    );
    let before = rt.vm.string_lengths().len();
    for i in 0..200 {
        rt.menu_response(0, &MenuRef::Name("team".into()), &format!("{i:0>1000}"));
    }
    let added = rt.vm.string_lengths().len() - before;
    assert!(added <= CLIENT_STRING_BUDGET / 1000 + 1, "{added} strings");
    rt.run_frame(75);
    rt.menu_response(0, &MenuRef::Name("team".into()), "autoassign");
    rt.run_frame(100);
    assert_eq!(rt.field_str(ent, "probe_out"), "team");
}

#[test]
fn disconnect_runs_the_callback_before_it_frees_the_slot() {
    let (mut rt, _) = connected(
        "main() { level.callbackPlayerDisconnect = ::d; }\n\
         CodeCallback_PlayerConnect() {}\n\
         CodeCallback_PlayerDisconnect() { [[level.callbackPlayerDisconnect]](); }\n\
         d() { level.gone = self getEntityNumber(); }\n",
        3,
    );
    assert!(rt.client_entity(3).is_some());

    rt.push_client_event(ClientEvent::Disconnect(3));
    rt.run_frame(100);
    assert_eq!(rt.level_field("gone"), vcod_gsc::Value::Int(3));
    assert!(rt.client_entity(3).is_none());
    assert!(rt.aborts().is_empty(), "{:?}", rt.aborts());
}

#[test]
fn kill_from_a_spectator_who_played_is_ignored() {
    let mut rt = ScriptRuntime::for_test_at(
        CALLBACK_SETUP,
        "main() {}\n\
         CodeCallback_PlayerConnect() {}\n\
         CodeCallback_PlayerKilled(a, b, c, d, e, f, g) { level.killed = 1; }\n",
    );
    rt.spawn_client_for_test(0, [0.0; 3]);
    rt.host.clients[0].vitals.max_health = 100;
    rt.host.clients[0].vitals.health = 100;
    rt.set_client_state_for_test(0, "spectator");
    assert!(!rt.kill_client(0));
    rt.run_frame(50);
    assert!(!rt.host.clients[0].vitals.dead);
    assert!(rt.host.client_sim_ops.is_empty());
    assert_eq!(rt.level_field("killed"), Value::Undefined);
    rt.set_client_state_for_test(0, "playing");
    assert!(rt.kill_client(0));
    rt.run_frame(100);
    assert_eq!(rt.level_field("killed"), Value::Int(1));
}

#[test]
fn a_disconnect_keeps_the_other_riders_seat_ops() {
    use crate::game::vehicle::seat::SeatOp;
    let (mut rt, _) = connected(
        "main() {}\n\
         CodeCallback_PlayerConnect() {}\n\
         CodeCallback_PlayerDisconnect() {}\n",
        3,
    );
    let exit = |slot| SeatOp::Exit {
        slot,
        origin: None,
        velocity: None,
    };
    rt.host.vehicles.seat_ops = vec![exit(1), exit(3), exit(2)];
    rt.client_disconnect(3);
    let left: Vec<usize> = rt.host.vehicles.seat_ops.iter().map(SeatOp::slot).collect();
    assert_eq!(left, [1, 2]);
}

#[test]
fn a_disconnect_drops_the_overheated_gunner() {
    let (mut rt, _) = connected(
        "main() {}\n\
         CodeCallback_PlayerConnect() {}\n\
         CodeCallback_PlayerDisconnect() {}\n",
        3,
    );
    rt.host.vehicles.overheated_gunners = vec![1, 3];
    rt.client_disconnect(3);
    assert_eq!(rt.host.vehicles.overheated_gunners, [1]);
}

/// The stock `waitRespawnButton` polls a dead player who left.
#[test]
fn a_disconnect_kills_the_threads_running_on_the_player() {
    let (mut rt, _) = connected(
        "main() {}\n\
         CodeCallback_PlayerConnect() { self thread poll(); }\n\
         CodeCallback_PlayerDisconnect() {}\n\
         poll() { for(;;) { level.polls = self useButtonPressed(); wait .05; } }\n",
        3,
    );
    rt.run_frame(100);
    assert!(rt.aborts().is_empty(), "{:?}", rt.aborts());

    rt.push_client_event(ClientEvent::Disconnect(3));
    for f in 3..8 {
        rt.run_frame(f * 50);
    }
    assert!(rt.aborts().is_empty(), "{:?}", rt.aborts());
}

/// The missile `fire_grenade` just spawned.
fn live_missile(rt: &ScriptRuntime) -> EntId {
    rt.host
        .ents
        .iter_inuse()
        .map(|(id, _)| id)
        .find(|&id| rt.host.missiles.contains(id))
        .expect("a missile in the pool")
}

/// Combat doc 13.8.
#[test]
fn a_deleted_grenade_flies_on_and_goes_unexploded() {
    let mut rt = ScriptRuntime::for_test("main() {}\ndel() { self delete(); }\n");
    let v = glam::Vec3::new(100.0, 0.0, 0.0);
    rt.fire_grenade(0, 1, 0, glam::Vec3::Z * 100.0, v, glam::Vec3::ZERO, 3000, 0);
    let g = live_missile(&rt);
    rt.run_frame(50);
    rt.start_thread_for_test(g, "del");
    assert!(rt.aborts().is_empty(), "{:?}", rt.aborts());
    rt.run_frame(100);
    assert!(rt.host.missiles.contains(g), "it flies on until the free");
    rt.run_frame(150);
    assert!(!rt.host.missiles.contains(g), "the free took it out");
    assert!(rt.host.ents.get(g).is_none());
}

/// Items doc 8, combat doc 13.8.
#[test]
fn on_1_1_a_grenade_on_an_evicted_ring_number_goes_unexploded() {
    let (mut rt, _) = connected(
        "main() {}\n\
         CodeCallback_PlayerConnect() {}\n",
        0,
    );
    let health = 68;
    rt.host.precache_items_for_test(&["item_health"]);
    let host = &mut rt.host;
    let drops: Vec<EntId> = rt.vm.with_cx(|cx| {
        (0..crate::game::item::DROP_RING)
            .map(|_| crate::game::item::drop_item(host, cx, 0, health).unwrap())
            .collect()
    });
    rt.host.free_entity(drops[0]);
    let v = glam::Vec3::new(100.0, 0.0, 0.0);
    rt.fire_grenade(
        0,
        1,
        0,
        glam::Vec3::Z * 100.0,
        v,
        glam::Vec3::ZERO,
        3000,
        50,
    );
    let g = live_missile(&rt);
    assert_eq!(
        g.0, drops[0].0,
        "the grenade took the picked-up drop's number"
    );
    let host = &mut rt.host;
    rt.vm
        .with_cx(|cx| crate::game::item::drop_item(host, cx, 0, health))
        .unwrap();
    rt.run_frame(100);
    assert!(!rt.host.missiles.contains(g), "the eviction freed it");
    assert!(rt.host.ents.get(g).is_none());
}

/// UO `fire_artillery` 0x6002d, combat doc 13.7.
#[test]
fn a_barrage_whose_caller_left_hangs_shells_nobody_owns() {
    let (mut rt, _) = connected(
        "main() {}\n\
         CodeCallback_PlayerConnect() {}\n\
         CodeCallback_PlayerDisconnect() {}\n",
        3,
    );
    let def = vcod_common::weapon::WeaponDef {
        projectile_count: 4,
        projectile_radius: 100,
        projectile_delay: 100,
        projectile_spacing: (100, 100),
        projectile_speed: 10_000.0,
        damage: 2000,
        proj_explosion_type: "artillery".into(),
        ..Default::default()
    };
    let host = &mut rt.host;
    let id = rt.vm.with_cx(|cx| host.ents.spawn(cx)).unwrap();
    let strike = crate::game::artillery::Barrage::new(id, 3, 6, glam::Vec3::ZERO, &def, 50);
    rt.host.barrages.push(strike);
    rt.push_client_event(ClientEvent::Disconnect(3));
    for f in 2..12 {
        rt.run_frame(f * 50);
    }
    let shells: Vec<Option<usize>> = rt
        .host
        .ents
        .iter_inuse()
        .filter_map(|(id, _)| rt.host.missiles.owner_of(id))
        .collect();
    assert!(!shells.is_empty(), "no shell was hung");
    assert!(shells.iter().all(Option::is_none), "{shells:?}");
}

/// Combat doc 13.7.
#[test]
fn a_hit_with_no_inflictor_and_no_attacker_reaches_the_callback_undefined() {
    let mut rt = ScriptRuntime::for_test_at(
        CALLBACK_SETUP,
        "main() {}\n\
         CodeCallback_PlayerConnect() {}\n\
         CodeCallback_PlayerDamage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc) {\n\
             self.seen = isDefined(eInflictor) + \" \" + isDefined(eAttacker) + \" \" + sWeapon;\n\
         }\n",
    );
    rt.push_client_event(ClientEvent::Connect {
        slot: 0,
        name: "vcod".into(),
    });
    rt.run_frame(0);
    rt.host.clients[0].vitals.takedamage = true;
    rt.deliver_hits(vec![crate::game::combat::Hit {
        victim: 0,
        attacker: None,
        inflictor: None,
        damage: 300,
        dflags: 0,
        mod_: "MOD_ARTILLERY",
        weapon: "none".into(),
        point: [0.0; 3],
        dir: [0.0, 0.0, -1.0],
        hitloc: "none",
    }]);
    rt.run_frame(50);
    assert!(rt.aborts().is_empty(), "{:?}", rt.aborts());
    assert_eq!(rt.client_field(0, "seen").as_deref(), Some("0 0 none"));
}

/// `G_ExplodeMissile`'s `parent` (game.mp.uo 0x5e2fc, combat doc 13.7).
#[test]
fn a_blast_charged_to_a_vehicle_names_it() {
    let mut rt = ScriptRuntime::for_test_at(
        CALLBACK_SETUP,
        "main() {}\n\
         CodeCallback_PlayerConnect() {}\n\
         CodeCallback_PlayerDamage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc) {\n\
             self.seen = eAttacker getEntityNumber() + \" \" + isPlayer(eAttacker);\n\
         }\n",
    );
    rt.push_client_event(ClientEvent::Connect {
        slot: 0,
        name: "vcod".into(),
    });
    rt.run_frame(0);
    rt.host.clients[0].vitals.takedamage = true;
    let tank = rt.vm.with_cx(|cx| rt.host.ents.spawn(cx)).unwrap();
    rt.host
        .vehicles
        .live
        .insert(tank, crate::game::vehicle::Vehicle::for_test(0));
    let attacker = rt.charged_owner(Some(crate::game::combat::Attacker::Entity(tank)));
    assert_eq!(attacker, Some(crate::game::combat::Attacker::Entity(tank)));
    rt.deliver_hits(vec![crate::game::combat::Hit {
        victim: 0,
        attacker,
        inflictor: None,
        damage: 30,
        dflags: crate::game::combat::DFLAG_RADIUS,
        mod_: "MOD_PROJECTILE_SPLASH",
        weapon: "none".into(),
        point: [0.0; 3],
        dir: [0.0, 0.0, -1.0],
        hitloc: "none",
    }]);
    // The record has no info for the frame's vehicle think.
    rt.host.vehicles.live.remove(&tank);
    rt.run_frame(50);
    assert!(rt.aborts().is_empty(), "{:?}", rt.aborts());
    assert_eq!(rt.client_field(0, "seen"), Some(format!("{} 0", tank.0)));
}

/// `Scr_AddEntity` reads the freed entity's number, 0 after the memset (game.mp.uo 0x5dcff, combat
/// doc 13.7).
#[test]
fn a_hit_charged_to_an_empty_slot_names_entity_0() {
    let mut rt = ScriptRuntime::for_test_at(
        CALLBACK_SETUP,
        "main() {}\n\
         CodeCallback_PlayerConnect() {}\n\
         CodeCallback_PlayerDamage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc) {\n\
             self.seen = eAttacker getEntityNumber();\n\
         }\n",
    );
    for slot in [0, 1] {
        rt.push_client_event(ClientEvent::Connect {
            slot,
            name: "vcod".into(),
        });
    }
    rt.run_frame(0);
    rt.host.clients[1].vitals.takedamage = true;
    let client = |slot| Some(crate::game::combat::Attacker::Client(slot));
    assert_eq!(rt.charged_owner(client(0)), client(0));
    let attacker = rt.charged_owner(client(5));
    assert_eq!(attacker, Some(crate::game::combat::Attacker::Unspawned));
    rt.deliver_hits(vec![crate::game::combat::Hit {
        victim: 1,
        attacker,
        inflictor: None,
        damage: 30,
        dflags: 0,
        mod_: "MOD_PROJECTILE",
        weapon: "none".into(),
        point: [0.0; 3],
        dir: [0.0, 0.0, -1.0],
        hitloc: "none",
    }]);
    rt.run_frame(50);
    assert!(rt.aborts().is_empty(), "{:?}", rt.aborts());
    assert_eq!(rt.client_field(1, "seen").as_deref(), Some("0"));
}

/// `G_TouchTriggers` (0x3f88c).
/// Retail's plant bar carries the `scaleStartTime` of the first snapshot it is on (object model doc
/// 23.1).
#[test]
fn touching_a_trigger_notifies_the_parked_thread() {
    let mut rt = ScriptRuntime::for_test(
        "main() { level.hits = 0; level thread watch(); }\n\
         watch() { for(;;) { level waittill(\"go\"); } }\n",
    );
    // The trigger's own thread, started on the entity the test registers.
    let src = "trigger_think() { for(;;) { self waittill(\"trigger\", other); \
               level.hits = level.hits + 1; level.who = other; level.at = getTime(); } }";
    rt.install_for_test(src);

    zone(
        &mut rt,
        [0.0, 0.0, 0.0],
        TriggerKind::Multiple,
        ([-64.0, -64.0, 0.0], [64.0, 64.0, 64.0]),
    );
    rt.run_frame(0);

    let player = rt.spawn_client_for_test(0, [10.0, 0.0, 0.0]);
    assert_eq!(rt.client_entity(0), Some(player));
    rt.set_client_state_for_test(0, "playing");

    rt.touch_triggers(0, 0);
    rt.run_frame(50);
    assert_eq!(rt.level_field("hits"), Value::Int(1), "one notify");
    assert_eq!(rt.level_field("who"), Value::Entity(player));

    assert_eq!(
        rt.level_field("at"),
        Value::Int(50),
        "the next frame's clock"
    );

    // Out of the box: no second notify.
    rt.set_client_origin(0, [500.0, 0.0, 0.0]);
    rt.touch_triggers(0, 100);
    rt.run_frame(100);
    assert_eq!(rt.level_field("hits"), Value::Int(1));
}

/// A death drop leaves the dead carrier's `hasobj` set.
#[test]
fn the_retrieval_carrier_is_who_the_compass_follows() {
    let mut rt = ScriptRuntime::for_test(
        "main() {
            game[\"re_attackers\"] = \"allies\";
            game[\"re_defenders\"] = \"axis\";
            obj = spawn(\"script_model\", (0, 0, 0));
            obj.trigger = spawn(\"script_origin\", (0, 0, 0));
            obj.goal = spawn(\"script_origin\", (500, 0, 0));
            obj.objnum = 1;
            objective_add(1, \"current\", (100, 0, 0));
            level.retrieval_objective = [];
            level.retrieval_objective[0] = obj;
        }
        stale() {
            self.hasobj = [];
            self.hasobj[1] = level.retrieval_objective[0];
            level.stale = 1;
        }
        carry() { objective_onEntity(1, self); }",
    );
    rt.run_frame(0);
    let o = rt.re_objectives(4);
    assert_eq!(o.objectives[0].carrier, None);
    assert_eq!(o.objectives[0].laid, Some([100.0, 0.0, 0.0]));
    let dead = rt.spawn_client_for_test(0, [0.0; 3]);
    let live = rt.spawn_client_for_test(1, [0.0; 3]);
    rt.start_thread_for_test(dead, "stale");
    rt.start_thread_for_test(live, "carry");
    rt.run_frame(50);
    assert_eq!(rt.level_field("stale"), Value::Int(1));
    let o = rt.re_objectives(4);
    assert_eq!(o.objectives[0].carrier, Some(1));
    assert_eq!(o.objectives[0].shown_to, 0);
    assert_eq!(o.objectives[0].laid, Some([100.0, 0.0, 0.0]));
}

#[test]
fn a_uo_dom_flag_being_capped_reads_as_taken() {
    let mut rt = ScriptRuntime::for_test(
        "main() {
            a = spawn(\"script_origin\", (0, 0, 0));
            a.targetname = \"flag1\";
            a.team = \"axis\";
            a.beingcapped = 1;
            b = spawn(\"script_origin\", (500, 0, 0));
            b.targetname = \"flag2\";
            b.team = \"allies\";
            b.beingcapped = 0;
        }",
    );
    rt.run_frame(0);
    let Some(UoObjectives::Dom(flags)) = rt.uo_objectives("dom", 0) else {
        panic!("no dom flags");
    };
    let read: Vec<(i32, bool)> = flags.iter().map(|f| (f.team, f.taken)).collect();
    assert_eq!(read, [(TEAM_AXIS, true), (TEAM_ALLIES, false)]);
}

#[test]
fn an_hq_radio_is_entered_by_the_other_sides_count() {
    let mut rt = ScriptRuntime::for_test(
        "main() {
            a = spawn(\"script_model\", (0, 0, 0));
            a.team = \"axis\";
            a.radius = 120;
            a.allies = 1;
            a.axis = 0;
            b = spawn(\"script_model\", (500, 0, 0));
            b.team = \"allies\";
            b.radius = 120;
            b.allies = 3;
            b.axis = 0;
            level.radio = [];
            level.radio[0] = a;
            level.radio[1] = b;
        }",
    );
    rt.run_frame(0);
    let Some(UoObjectives::Hq { radios, .. }) = rt.uo_objectives("hq", 0) else {
        panic!("no hq radios");
    };
    let read: Vec<(i32, bool)> = radios.iter().map(|r| (r.team, r.entered)).collect();
    assert_eq!(read, [(TEAM_AXIS, true), (TEAM_ALLIES, false)]);
}

/// `CalcMuzzlePoints` truncates: an eye at z 60.9 aims from z 60 (object model doc 23.1).
#[test]
fn the_aim_trace_starts_at_the_truncated_eye() {
    let mut rt = ScriptRuntime::for_test("main() { level.hits = 0; }");
    rt.install_for_test(
        "trigger_think() { for(;;) { self waittill(\"trigger\", other); \
         level.hits = level.hits + 1; } }",
    );
    zone(
        &mut rt,
        [100.0, 0.0, 44.5],
        TriggerKind::LookAt,
        ([-8.0, -8.0, 0.0], [8.0, 8.0, 16.0]),
    );
    rt.run_frame(0);
    rt.spawn_client_for_test(0, [0.9, 0.0, 0.0]);
    rt.set_client_state_for_test(0, "playing");
    rt.host.clients[0].pm_type = 0;
    rt.host.clients[0].aim = ([0.9, 0.0, 60.9], [0.0, 0.0], false);
    rt.aim_lookat(0, 50);
    rt.run_frame(100);
    assert_eq!(rt.level_field("hits"), Value::Int(1));
}

/// Object model doc 23.1.
#[test]
fn aiming_at_a_lookat_trigger_notifies_it_and_backs_islookingat() {
    let mut rt = ScriptRuntime::for_test("main() { level.hits = 0; }");
    rt.install_for_test(
        "trigger_think() { for(;;) { self waittill(\"trigger\", other); \
         level.hits = level.hits + 1; level.who = other; } }\n\
         check() { level.looking = self islookingat(level.zone); }",
    );
    let zone = zone(
        &mut rt,
        [300.0, 0.0, 0.0],
        TriggerKind::LookAt,
        ([-20.0, -20.0, 40.0], [20.0, 20.0, 80.0]),
    );
    rt.set_level_field_for_test("zone", Value::Entity(zone));
    rt.run_frame(0);

    let player = rt.spawn_client_for_test(0, [0.0, 0.0, 0.0]);
    rt.set_client_state_for_test(0, "playing");
    rt.host.clients[0].pm_type = 0;

    rt.host.clients[0].aim = ([0.0, 0.0, 60.0], [0.0, 0.0], false);
    rt.aim_lookat(0, 50);
    rt.run_frame(50);
    assert_eq!(rt.level_field("hits"), Value::Int(1), "one notify");
    assert_eq!(rt.level_field("who"), Value::Entity(player));
    rt.start_thread_for_test(player, "check");
    rt.run_frame(100);
    assert_eq!(rt.level_field("looking"), Value::Int(1));

    // Aimed away: no fire, and the answer drops.
    rt.host.clients[0].aim = ([0.0, 0.0, 60.0], [0.0, 90.0], false);
    rt.aim_lookat(0, 150);
    rt.run_frame(150);
    assert_eq!(rt.level_field("hits"), Value::Int(1));
    rt.start_thread_for_test(player, "check");
    rt.run_frame(200);
    assert_eq!(rt.level_field("looking"), Value::Int(0));

    // Every frame it is aimed at, since `G_Trigger` gates nothing.
    rt.host.clients[0].aim = ([0.0, 0.0, 60.0], [0.0, 0.0], false);
    rt.aim_lookat(0, 250);
    rt.run_frame(250);
    rt.aim_lookat(0, 300);
    rt.run_frame(300);
    assert_eq!(rt.level_field("hits"), Value::Int(3));

    let boxed = rt.with_host(|h, cx| Charge::on_trigger(h, cx, zone));
    assert_eq!(boxed.aim, [300.0, 0.0, 60.0], "the middle of its box");
    assert_eq!(rt.charge_look(0, &boxed, 300), None, "a box needs no fan");

    // One without a `model` is the world's floor and wall, here 30 over them (movers doc 19.1).
    let wall = (Vec3::new(200.0, -64.0, 0.0), Vec3::new(210.0, 64.0, 128.0));
    rt.host.world = Some(std::rc::Rc::new(crate::world::World::bare(
        vcod_common::collision::test_world(&[wall]),
    )));
    rt.host.model_bounds = vec![([-1024.0, -1024.0, -16.0], [1024.0, 1024.0, 0.0])];
    let bare = rt.with_host(|h, cx| {
        let class = Value::String(cx.intern_exact("trigger_lookat"));
        let args = [class, Value::Vector([500.0, 500.0, 30.0])];
        match crate::game::builtins::entity::spawn(h, cx, None, &args) {
            Ok(Value::Entity(id)) => id,
            r => panic!("{r:?}"),
        }
    });
    rt.start_thread_for_test(bare, "trigger_think");
    rt.set_level_field_for_test("zone", Value::Entity(bare));
    let eye = Vec3::Z * 60.0;
    let looks = |rt: &mut ScriptRuntime, aim: [f32; 2], met: i32| {
        rt.set_level_field_for_test("hits", Value::Int(0));
        rt.host.clients[0].aim = (eye.into(), aim, false);
        rt.aim_lookat(0, 350);
        rt.run_frame(350);
        rt.start_thread_for_test(player, "check");
        rt.run_frame(400);
        let got = ["hits", "looking"].map(|f| rt.level_field(f));
        assert_eq!(got, [Value::Int(met); 2], "no `model`, aim {aim:?}");
    };
    looks(&mut rt, [45.0, 180.0], 1);
    looks(&mut rt, [-45.0, 180.0], 0);

    // Under the floor and behind the player only its wall, 100 ahead, shows.
    let charge = rt.with_host(|h, cx| {
        let origin = cx.intern_folded("origin");
        (vcod_gsc::Host::set_field(h, cx, bare, origin, Value::Vector([-100.0, 0.0, -30.0])))
            .unwrap();
        Charge::on_trigger(h, cx, bare)
    });
    let found = rt.charge_look(0, &charge, 400).expect("a look at the wall");
    for (at, met) in [(charge.aim, 0), (found, 1)] {
        let to = Vec3::from(at) - eye;
        let pitch = -to.z.atan2(to.truncate().length()).to_degrees();
        looks(&mut rt, [pitch, to.y.atan2(to.x).to_degrees()], met);
    }
}

fn body(slot: usize, x: f32, y: f32) -> crate::game::combat::HitBody {
    crate::game::combat::HitBody {
        slot,
        origin: glam::Vec3::new(x, y, 0.0),
        mins: crate::game::trigger::PLAYER_MINS.into(),
        maxs: crate::game::trigger::PLAYER_MAXS.into(),
        pose: Default::default(),
    }
}

/// The second pass's mask 0x22802001 carries BODY (object model doc 23.1).
#[test]
fn a_body_between_the_eye_and_a_lookat_blocks_the_fire_and_islookingat() {
    let mut rt = ScriptRuntime::for_test("main() { level.hits = 0; }");
    rt.install_for_test(
        "trigger_think() { for(;;) { self waittill(\"trigger\", other); \
         level.hits = level.hits + 1; } }\n\
         check() { level.looking = self islookingat(level.zone); }",
    );
    let zone = zone(
        &mut rt,
        [300.0, 0.0, 0.0],
        TriggerKind::LookAt,
        ([-20.0, -20.0, 40.0], [20.0, 20.0, 80.0]),
    );
    rt.set_level_field_for_test("zone", Value::Entity(zone));
    rt.run_frame(0);
    let player = rt.spawn_client_for_test(0, [0.0, 0.0, 0.0]);
    rt.set_client_state_for_test(0, "playing");
    rt.host.clients[0].pm_type = 0;
    rt.host.clients[0].body = Some(body(0, 0.0, 0.0));
    rt.host.clients[1].body = Some(body(1, 150.0, 0.0));
    rt.host.clients[0].aim = ([0.0, 0.0, 60.0], [0.0, 0.0], false);
    rt.aim_lookat(0, 50);
    rt.run_frame(50);
    assert_eq!(rt.level_field("hits"), Value::Int(0), "the body blocks");
    rt.start_thread_for_test(player, "check");
    rt.run_frame(100);
    assert_eq!(rt.level_field("looking"), Value::Int(0));

    rt.host.clients[1].body = Some(body(1, 150.0, 100.0));
    rt.aim_lookat(0, 150);
    rt.run_frame(150);
    assert_eq!(rt.level_field("hits"), Value::Int(1), "moved aside");
    rt.start_thread_for_test(player, "check");
    rt.run_frame(200);
    assert_eq!(rt.level_field("looking"), Value::Int(1));
}

/// `sd.gsc` deletes both bombzones at the plant.
#[test]
fn a_deleted_trigger_takes_its_row_and_leaves_the_reused_number_clean() {
    let mut rt = ScriptRuntime::for_test("main() { level.hits = 0; }");
    rt.install_for_test(
        "trigger_think() { for(;;) { self waittill(\"trigger\", other); \
         level.hits = level.hits + 1; } }\n\
         remove() { self delete(); }",
    );
    let zone = zone(
        &mut rt,
        [0.0, 0.0, 0.0],
        TriggerKind::Multiple,
        ([-64.0, -64.0, 0.0], [64.0, 64.0, 64.0]),
    );
    rt.spawn_client_for_test(0, [10.0, 0.0, 0.0]);
    rt.set_client_state_for_test(0, "playing");
    rt.touch_triggers(0, 0);
    rt.run_frame(0);
    assert_eq!(rt.level_field("hits"), Value::Int(1), "the row fires first");

    // `delete()` defers the free by `DELETE_DEFER_MS`; 200 is past it.
    rt.start_thread_for_test(zone, "remove");
    rt.run_frame(0);
    rt.run_frame(200);

    assert!(rt.host.ents.get(zone).is_none(), "the entity is gone");
    assert!(rt.host.triggers.get(zone).is_none(), "the row is gone");

    // The free list hands the number straight back out.
    let reused = rt.spawn_map_entity_for_test([300.0, 0.0, 0.0]);
    assert_eq!(reused.0, zone.0, "the number is reused");
    let host = &mut rt.host;
    let bounds = rt
        .vm
        .with_cx(|cx| crate::game::trigger::entity_abs_bounds(host, cx, reused));
    assert_eq!(bounds, ([300.0, 0.0, 0.0], [300.0, 0.0, 0.0]));

    // And standing back in the old box notifies nobody.
    rt.set_client_origin(0, [10.0, 0.0, 0.0]);
    rt.touch_triggers(0, 250);
    rt.run_frame(250);
    assert_eq!(rt.level_field("hits"), Value::Int(1), "no further notify");
}

/// Object model doc 8.2. A corpse in a minefield re-armed `minefield_kill` on every pass.
#[test]
fn only_a_living_client_touches_a_trigger() {
    let mut rt = ScriptRuntime::for_test("main() { level.hits = 0; }");
    rt.install_for_test(
        "trigger_think() { for(;;) { self waittill(\"trigger\", other); \
         level.hits = level.hits + 1; } }",
    );
    zone(
        &mut rt,
        [0.0, 0.0, 0.0],
        TriggerKind::Multiple,
        ([-64.0, -64.0, 0.0], [64.0, 64.0, 64.0]),
    );
    rt.spawn_client_for_test(0, [10.0, 0.0, 0.0]);
    rt.run_frame(0);

    // The compare takes a spectator out, not his `sessionstate`.
    rt.set_client_state_for_test(0, "spectator");
    rt.host.clients[0].pm_type = crate::spectate::PM_SPECTATOR;
    rt.touch_triggers(0, 50);
    rt.run_frame(50);
    assert_eq!(rt.level_field("hits"), Value::Int(0), "a spectator touched");

    rt.set_client_state_for_test(0, "intermission");
    rt.host.clients[0].pm_type = crate::spectate::PM_INTERMISSION;
    rt.touch_triggers(0, 75);
    rt.run_frame(75);
    assert_eq!(
        rt.level_field("hits"),
        Value::Int(0),
        "an intermission camera touched"
    );

    rt.set_client_state_for_test(0, "dead");
    rt.host.clients[0].pm_type = crate::spectate::PM_DEAD;
    rt.touch_triggers(0, 100);
    rt.run_frame(100);
    assert_eq!(rt.level_field("hits"), Value::Int(0), "a corpse touched");

    // And the living player the gate is there to let through.
    rt.set_client_state_for_test(0, "playing");
    rt.host.clients[0].pm_type = 0;
    rt.touch_triggers(0, 125);
    rt.run_frame(125);
    assert_eq!(
        rt.level_field("hits"),
        Value::Int(1),
        "a live player did not"
    );
}

#[test]
fn a_trigger_hurt_damages_the_player_in_it() {
    let mut rt = ScriptRuntime::for_test_at(
        CALLBACK_SETUP,
        "main() {}\n\
         CodeCallback_PlayerDamage(inflictor, attacker, damage, flags, mod, weapon, point, \
         dir, hitloc) { level.damage = damage; level.mod = mod; \
         self.health = self.health - damage; }\n",
    );
    rt.spawn_client_for_test(0, [0.0, 0.0, 0.0]);
    rt.set_client_state_for_test(0, "playing");
    rt.set_client_health_for_test(0, 100);

    let hurt = rt.spawn_map_entity_for_test([0.0, 0.0, 0.0]);
    rt.register_hurt_for_test(
        hurt,
        crate::game::trigger::TriggerShape::boxed([-64.0, -64.0, 0.0], [64.0, 64.0, 64.0]),
        5,
    );

    rt.touch_triggers(0, 100);
    rt.run_frame(100);
    let expected_mod = rt
        .vm
        .with_cx(|cx| cx.intern_exact(crate::game::trigger::MOD_TRIGGER_HURT));
    assert_eq!(rt.level_field("damage"), Value::Int(5));
    assert_eq!(rt.level_field("mod"), Value::String(expected_mod));
    assert_eq!(rt.client_vitals(0).health, 95);

    rt.touch_triggers(0, 150);
    rt.run_frame(150);
    assert_eq!(rt.client_vitals(0).health, 95, "inside the 100 ms window");

    rt.touch_triggers(0, 200);
    rt.run_frame(200);
    assert_eq!(rt.client_vitals(0).health, 90);
}

/// Combat doc 5.9.
#[test]
fn a_script_spawned_trigger_hurt_reads_dmg_5() {
    let mut rt = ScriptRuntime::for_test(
        "main() { t = spawn(\"trigger_hurt\", (0, 0, 0), 16); level.t = t; \
         level.dmg = t.dmg; }",
    );
    rt.run_frame(50);
    assert_eq!(rt.level_field("dmg"), Value::Int(5));
    let Value::Entity(t) = rt.level_field("t") else {
        panic!("no trigger");
    };
    assert_eq!(
        rt.host.triggers.get(t).map(|t| t.kind),
        Some(crate::game::trigger::TriggerKind::Hurt)
    );
}

/// cod11-gametypes-re-bel.md 4.
#[test]
fn a_trigger_use_fires_off_the_aim_and_never_off_contact() {
    let mut rt = pickup_rig();
    rt.install_for_test(
        "trigger_think() { level.hits = 0; for(;;) { self waittill(\"trigger\", other); \
         level.hits = level.hits + 1; } } \
         hint() { self setHintString(&\"RE_PRESS_TO_PICKUP_GENERIC\"); } \
         unhint() { self setHintString(\"\"); } \
         activate() { self setCursorHint(\"HINT_ACTIVATE\"); } \
         inherit() { self setCursorHint(\"hint_inherit\"); }",
    );
    let pickup = rt.spawn_map_entity_for_test([40.0, 0.0, 30.0]);
    rt.host.triggers.register(
        pickup,
        crate::game::trigger::TriggerKind::Use,
        crate::game::trigger::TriggerShape::boxed([-8.0, -8.0, -8.0], [8.0, 8.0, 8.0]),
        0,
    );
    rt.link_trigger_for_test(pickup);
    rt.start_thread_for_test(pickup, "activate");
    rt.start_thread_for_test(pickup, "trigger_think");
    rt.run_frame(0);
    let use_key = vcod_common::net::msg::BUTTON_USE;

    rt.set_client_origin(0, [40.0, 0.0, 0.0]);
    rt.item_pass(0, 0, EYE, [-36.0, 0.0, 0.0], 0.0);
    rt.touch_triggers(0, 50);
    rt.item_pass(0, use_key, EYE, [-36.0, 0.0, 0.0], 0.0);
    rt.run_frame(50);
    assert_eq!(rt.level_field("hits"), Value::Int(0), "inside, aimed away");

    rt.item_pass(0, 0, EYE, AT_ITEM, 0.0);
    rt.item_pass(0, use_key, EYE, AT_ITEM, 0.0);
    rt.run_frame(100);
    assert_eq!(rt.level_field("hits"), Value::Int(1), "aimed at it");

    assert_eq!(rt.cursor_hint_pass(0, EYE, AT_ITEM), (2, Some(-1)));
    rt.start_thread_for_test(pickup, "hint");
    let slot = rt
        .cursor_hint_pass(0, EYE, AT_ITEM)
        .1
        .expect("a hint string");
    assert_eq!(
        rt.host.configstrings[1212 + slot as usize],
        "RE_PRESS_TO_PICKUP_GENERIC\u{15}"
    );
    rt.start_thread_for_test(pickup, "unhint");
    assert_eq!(rt.cursor_hint_pass(0, EYE, AT_ITEM), (2, Some(-1)));
    rt.start_thread_for_test(pickup, "inherit");
    assert_eq!(rt.cursor_hint_pass(0, EYE, AT_ITEM), (-1, Some(-1)));
}

#[test]
fn a_freed_parent_has_no_origin_once_its_slot_is_reused() {
    let mut rt = ScriptRuntime::for_test("main() {}");
    let parent = rt.spawn_map_entity_for_test([1.0, 2.0, 3.0]);
    assert_eq!(rt.entity_origin_of(parent), Some([1.0, 2.0, 3.0]));
    rt.host.free_entity(parent);
    let next = rt.spawn_map_entity_for_test([9.0, 9.0, 9.0]);
    assert_eq!(next.0, parent.0, "the slot was not reused");
    assert_eq!(rt.entity_origin_of(parent), None);
}

/// `sd.gsc`'s `isdefined(other.progressbackground)` reads 0 on a destroyed hudelem (`#
/// probe_stale_handle`), so the first attacker's retry makes a bar of its own.
#[test]
fn a_retried_plant_gets_its_own_bar_after_another_took_the_freed_one() {
    let mut rt = ScriptRuntime::for_test("main() {}");
    // Past the first wait `setShader` only finds a precached shader.
    rt.host
        .allocators
        .index(
            &mut rt.host.configstrings,
            crate::configstrings::CsRange::Shader,
            "black",
        )
        .unwrap();
    rt.install_for_test(
        "plant() { \
           if(!isdefined(self.progressbackground)) \
             self.progressbackground = newClientHudElem(self); \
           self.progressbackground setShader(\"black\", 124, 12); } \
         abort() { self.progressbackground destroy(); }",
    );
    let a = rt.spawn_client_for_test(0, [0.0; 3]);
    let b = rt.spawn_client_for_test(1, [0.0; 3]);
    let bar = |rt: &mut ScriptRuntime, p: EntId| {
        use vcod_gsc::Host;
        let host = &mut rt.host;
        rt.vm.with_cx(|cx| {
            let f = cx.intern_folded("progressbackground");
            host.get_field(cx, p, f)
        })
    };
    rt.start_thread_for_test(a, "plant");
    let Value::Entity(first) = bar(&mut rt, a) else {
        panic!("no bar for the first attempt");
    };
    rt.start_thread_for_test(a, "abort");
    rt.start_thread_for_test(b, "plant");
    let Value::Entity(b_bar) = bar(&mut rt, b) else {
        panic!("no bar for the second attacker");
    };
    assert_eq!(b_bar.0, first.0, "the second bar did not reuse the record");
    rt.start_thread_for_test(a, "plant");
    assert_eq!(rt.aborts(), Vec::<String>::new());

    let Value::Entity(a_bar) = bar(&mut rt, a) else {
        panic!("the retry made no bar");
    };
    assert_ne!(a_bar, b_bar, "the retry reused the other attacker's bar");
    let owner = |rt: &ScriptRuntime, id| rt.host.ents.get(id).and_then(|e| e.hud).map(|h| h.owner);
    assert_eq!(owner(&rt, a_bar), Some(a.0));
    assert_eq!(owner(&rt, b_bar), Some(b.0));
}

/// A connect callback that returns at once, so a test client gets its
/// entity without the stock menus.
const PICKUP_CALLBACKS: &str = "main() {}\nCodeCallback_PlayerConnect() {}\n";

/// One client at the origin with 100/100 health, the allied loadout on
/// the host mirrors, and a table built from the stock numbers.
fn pickup_rig() -> ScriptRuntime {
    pickup_rig_with(PICKUP_CALLBACKS)
}

fn pickup_rig_with(callbacks: &str) -> ScriptRuntime {
    use crate::game::host::Vitals;
    let mut rt = ScriptRuntime::for_test_at(CALLBACK_SETUP, callbacks);
    rt.host.weapons = Rc::new(crate::game::pickup::tests_table());
    rt.push_client_event(ClientEvent::Connect {
        slot: 0,
        name: "p".into(),
    });
    rt.run_frame(0);
    rt.host.clients[0].vitals = Vitals {
        health: 100,
        max_health: 100,
        dead: false,
        takedamage: true,
    };
    for (name, s) in [("m1carbine_mp", 1), ("colt_mp", 3), ("fraggrenade_mp", 4)] {
        rt.host.precache_items_for_test(&[name]);
        let w = crate::defs::V1.weapon_index(name).unwrap();
        let d = rt.host.weapons.get(w).unwrap().clone();
        rt.host.clients[0].weapons.give(w, s);
        rt.host.clients[0].ammo.clip[d.clip_index] = d.clip_size as i16;
        if !d.clip_only {
            rt.host.clients[0].ammo.ammo[d.ammo_index] = d.max_ammo as i16;
        }
    }
    rt.host.clients[0].weapons.current =
        crate::defs::V1.weapon_index("m1carbine_mp").unwrap() as u8;
    rt.set_client_origin(0, [0.0; 3]);
    rt
}

const DOWN: [f32; 3] = [87.9, 0.0, 0.0];

/// One cmd's touch pass and use key, in `ClientThink_real`'s order.
fn cmd(rt: &mut ScriptRuntime, slot: usize, buttons: u8, eye: [f32; 3], view: [f32; 3]) {
    let now = rt.host.level_time_ms;
    rt.touch_triggers(slot, now);
    rt.item_pass(slot, buttons, eye, view, 0.0);
}

/// The view's trace stops on the hull's own brushes (`G_GetActivateEnt` 0x56e85), and the fall is
/// at most 80 units/s (`VEH_LinkPlayer` 0x89a9b).
#[test]
fn the_use_key_boards_the_vehicle_the_view_stops_on() {
    use crate::game::vehicle::{CONTENTS_COLLMAP, Vehicle, info, link, pose_collmap};
    let mut rt = ScriptRuntime::for_test_as(
        &crate::game::profile::COD1_UO,
        CALLBACK_SETUP,
        &format!(
            "{PICKUP_CALLBACKS}CodeCallback_PlayerDamage(i, a, dmg) {{ self.health -= dmg; }}"
        ),
    );
    rt.spawn_client_for_test(0, [0.0; 3]);
    rt.set_client_health_for_test(0, 100);
    let tank = rt.spawn_map_entity_for_test([100.0, 0.0, 0.0]);
    // The file's box is 100 high, the hull's brush 40.
    let hull = ([-50.0, -50.0, 0.0], [50.0, 50.0, 40.0]);
    rt.host.world = Some(Rc::new(crate::world::World::bare(
        vcod_common::collision::submodel_test_world("", &[hull]),
    )));
    rt.host.model_bounds = vec![Default::default(), hull];
    let info = info::VehicleInfo {
        kind: info::KIND_TANK,
        mins: [-50.0, -50.0, 0.0],
        maxs: [50.0, 50.0, 100.0],
        ..Default::default()
    };
    let mut v = Vehicle::for_test(0);
    v.pose.origin = [100.0, 0.0, 0.0];
    (v.collmap, v.contents) = (Some(1), CONTENTS_COLLMAP);
    rt.host.vehicles.infos.list.push(Rc::new(info));
    rt.host.vehicles.slots[0] = Some(tank);
    rt.host.vehicles.live.insert(tank, v);
    rt.with_host(|host, cx| {
        let health = cx.intern_folded("health");
        vcod_gsc::Host::set_field(host, cx, tank, health, Value::Int(100)).unwrap();
        link(host, cx, tank);
        pose_collmap(host, tank);
    });
    rt.host.level_time_ms = 5000;
    rt.host.clients[0].on_ground = false;
    let use_key = vcod_common::net::msg::BUTTON_USE;
    for (what, pitch, man, fall, seat) in [
        ("over the hull", 0.0, None, 0.0, None),
        ("a man before it", 30.0, Some(body(1, 30.0, 0.0)), 0.0, None),
        ("a fast fall", 30.0, None, -200.0, None),
        ("at the hull", 30.0, None, -50.0, Some((tank, 1))),
    ] {
        rt.host.clients[1].body = man;
        rt.item_pass(0, 0, EYE, [pitch, 0.0, 0.0], fall);
        rt.item_pass(0, use_key, EYE, [pitch, 0.0, 0.0], fall);
        assert_eq!(rt.host.vehicles.seat_of(0), seat, "{what}");
    }
    // A missile's blast: its walk's next victims meet him out of the tank (coduo-vehicles.md 13.3).
    rt.with_host(|host, cx| {
        let health = cx.intern_folded("health");
        vcod_gsc::Host::set_field(host, cx, tank, health, Value::Int(1)).unwrap();
    });
    rt.host.clients[0].vitals.takedamage = true;
    let itself = crate::game::combat::Attacker::Entity(tank);
    rt.damage_vehicle(tank, 100, itself, tank, EYE, "MOD_EXPLOSIVE");
    assert!(rt.aborts().is_empty(), "{:?}", rt.aborts());
    assert_eq!(rt.host.vehicles.seat_of(0), None, "the tank blown up");
}

#[test]
fn a_health_pack_underfoot_heals_and_leaves_the_wire() {
    let mut rt = pickup_rig();
    rt.host.clients[0].vitals.health = 50;
    let id = rt.place_item("item_health", [0.0, 0.0, 1.0], 0);
    cmd(&mut rt, 0, 0, [0.0, 0.0, 60.0], DOWN);
    assert_eq!(rt.host.clients[0].vitals.health, 75);
    assert!(rt.host.ents.get(id).unwrap().item.unwrap().taken);
    assert_eq!(
        std::mem::take(&mut rt.host.client_sim_ops),
        vec![(
            0,
            crate::game::host::SimOp::Event {
                event: 146,
                parm: 68
            }
        )]
    );
    assert_eq!(
        rt.host.client_commands.take(),
        vec![(one(0), "f \"GAME_PICKUP_HEALTH\u{15}25\"".to_string())]
    );
    assert!(rt.script_log().iter().any(|l| l == "Item: 0 item_health"));
}

/// Items doc 7, removal.
#[test]
fn a_grabbed_drop_is_freed_and_a_grabbed_placed_item_stays_hidden() {
    let mut rt = pickup_rig();
    rt.host.clients[0].vitals.health = 10;
    let placed = rt.place_item("item_health", [0.0, 0.0, 1.0], 0);
    let drop = rt.place_item("item_health", [4.0, 0.0, 1.0], 0);
    rt.host
        .ents
        .get_mut(drop)
        .unwrap()
        .item
        .as_mut()
        .unwrap()
        .dropped = true;
    cmd(&mut rt, 0, 0, [0.0, 0.0, 60.0], DOWN);
    rt.run_frame(50);
    assert!(rt.host.ents.get(drop).is_some(), "freed before 100 ms");
    rt.run_frame(100);
    assert!(rt.host.ents.get(drop).is_none(), "the drop was not freed");
    rt.run_frame(1000);
    assert!(rt.host.ents.get(placed).unwrap().item.unwrap().taken);
    let p = &vcod_common::net::protocol::PROTOCOL_V1;
    assert!(!rt.packet_entities(p).contains_key(&placed.0));
}

#[test]
fn a_health_pack_at_full_health_stays() {
    let mut rt = pickup_rig();
    let id = rt.place_item("item_health", [0.0, 0.0, 1.0], 0);
    cmd(&mut rt, 0, 0, [0.0, 0.0, 60.0], DOWN);
    assert!(!rt.host.ents.get(id).unwrap().item.unwrap().taken);
    assert!(rt.host.client_sim_ops.is_empty());
}

#[test]
fn a_dead_or_spectating_player_takes_nothing() {
    use crate::game::host::Vitals;
    let mut rt = pickup_rig();
    rt.host.clients[0].vitals.health = 50;
    let id = rt.place_item("item_health", [0.0, 0.0, 1.0], 0);
    rt.host.clients[0].pm_type = 4;
    cmd(
        &mut rt,
        0,
        vcod_common::net::msg::BUTTON_USE,
        [0.0, 0.0, 60.0],
        DOWN,
    );
    rt.host.clients[0].pm_type = 0;
    rt.host.clients[0].vitals = Vitals {
        health: 0,
        max_health: 100,
        dead: true,
        takedamage: true,
    };
    cmd(&mut rt, 0, 0, [0.0, 0.0, 60.0], DOWN);
    assert!(!rt.host.ents.get(id).unwrap().item.unwrap().taken);
}

#[test]
fn a_held_use_key_grabs_once() {
    let mut rt = pickup_rig();
    rt.host.clients[0].vitals.health = 10;
    let a = rt.place_item("item_health", [40.0, 0.0, 30.0], 0);
    let b = rt.place_item("item_health", [40.0, 4.0, 30.0], 0);
    for _ in 0..10 {
        cmd(
            &mut rt,
            0,
            vcod_common::net::msg::BUTTON_USE,
            [0.0, 0.0, 60.0],
            [36.0, 0.0, 0.0],
        );
    }
    let taken = [a, b]
        .iter()
        .filter(|id| rt.host.ents.get(**id).unwrap().item.unwrap().taken)
        .count();
    assert_eq!(taken, 1);
    assert_eq!(rt.host.clients[0].vitals.health, 35);
}

/// The second grab reads the mirror the first one moved.
#[test]
fn two_items_in_reach_on_one_cmd_see_each_others_ammo() {
    let mut rt = pickup_rig();
    let fg = crate::defs::V1.weapon_index("fg42_mp").unwrap();
    let d = rt.host.weapons.get(fg).unwrap().clone();
    rt.host.clients[0].weapons.give(fg, 2);
    rt.host.clients[0].ammo.clip[d.clip_index] = 20;
    rt.host.clients[0].ammo.ammo[d.ammo_index] = 300;
    let a = rt.place_item("mpweapon_fg42", [0.0, 0.0, 1.0], 90);
    let b = rt.place_item("mpweapon_fg42", [4.0, 0.0, 1.0], 90);
    // The later link heads the list, so b is met first, not a.
    let walk = rt.host.area.entities_in_box([-50.0; 3], [50.0; 3], -1);
    assert_eq!(walk, [b.0, a.0]);
    cmd(&mut rt, 0, 0, [0.0, 0.0, 60.0], DOWN);
    assert!(rt.host.ents.get(b).unwrap().item.unwrap().taken);
    assert!(!rt.host.ents.get(a).unwrap().item.unwrap().taken);
    assert_eq!(rt.host.clients[0].ammo.ammo[d.ammo_index], 320);
}

#[test]
fn a_weapon_item_with_a_reserve_behind_an_empty_clip_is_not_empty() {
    let mut rt = pickup_rig();
    let placed = rt.place_item("mpweapon_m1carbine", [0.0, 0.0, 30.0], 0);
    let reserve = rt.place_item("mpweapon_m1carbine", [100.0, 0.0, 30.0], 30);
    let empty = rt.place_item("mpweapon_m1carbine", [200.0, 0.0, 30.0], -1);
    for id in [reserve, empty] {
        rt.host
            .ents
            .get_mut(id)
            .unwrap()
            .item
            .as_mut()
            .unwrap()
            .clip = -1;
    }
    let items = rt.weapon_items();
    let at = |x: f32| items.iter().find(|i| i.1[0] == x).unwrap().2;
    assert!(!at(0.0), "{placed:?} unset counts are filled at the pickup");
    assert!(!at(100.0), "a reserve behind an empty clip");
    assert!(at(200.0));
}

#[test]
fn the_use_key_swaps_and_the_trigger_notify_names_the_drop() {
    let mut rt = pickup_rig();
    let fg = crate::defs::V1.weapon_index("fg42_mp").unwrap();
    rt.host.clients[0].weapons.give(fg, 2);
    let pf = rt.place_item("mpweapon_panzerfaust", [40.0, 0.0, 30.0], 0);
    cmd(&mut rt, 0, 0, [0.0, 0.0, 60.0], [36.0, 0.0, 0.0]);
    cmd(
        &mut rt,
        0,
        vcod_common::net::msg::BUTTON_USE,
        [0.0, 0.0, 60.0],
        [36.0, 0.0, 0.0],
    );
    assert!(rt.host.ents.get(pf).unwrap().item.unwrap().taken);
    let carbine = crate::defs::V1.weapon_index("m1carbine_mp").unwrap();
    let (drop, state) = rt
        .host
        .ents
        .iter_inuse()
        .find_map(|(id, e)| {
            e.item
                .filter(|i| i.index as usize == carbine)
                .map(|i| (id, i))
        })
        .expect("the carbine was dropped");
    assert_eq!(state.owner, Some(0));
    assert_eq!(state.clip, 15);
    assert_eq!(rt.entity_origin_of(drop), Some([40.0, 0.0, 30.0]));
    let client = rt.client_entity(0).unwrap();
    assert!(
        rt.host
            .engine_notifies
            .iter()
            .any(|(id, ev, args)| *id == pf
                && *ev == "trigger"
                && args == &vec![Value::Entity(client), Value::Entity(drop)])
    );
    // `Cmd_Activate_f` notifies the item alone, never the player.
    assert!(
        !rt.host
            .engine_notifies
            .iter()
            .any(|(id, ev, _)| *id == client && *ev == "touch")
    );
    let panzerfaust = crate::defs::V1.weapon_index("panzerfaust_mp").unwrap();
    assert!(
        rt.host
            .client_commands
            .take()
            .contains(&(one(0), format!("a {panzerfaust}")))
    );
}

fn turret_record() -> crate::game::turret::TurretRecord {
    let def = crate::game::turret::TurretDef::parse(
        "WEAPONFILE\\weaponClass\\turret\\leftArc\\45\\rightArc\\45\\topArc\\40\\bottomArc\\40\\useHintString\\CGAME_USEMG42",
    )
    .unwrap();
    crate::game::turret::TurretRecord::new("mg42_bipod_stand_mp", def, Default::default(), 0.0)
}

/// A stock stand turret at (40, 0, 0) facing +x, and `pickup_rig`'s
/// client plus a second one, both on the ground behind it.
fn turret_rig() -> (ScriptRuntime, EntId) {
    use vcod_gsc::Host;
    let mut rt = pickup_rig();
    rt.push_client_event(ClientEvent::Connect {
        slot: 1,
        name: "q".into(),
    });
    rt.run_frame(0);
    rt.host.clients[1].vitals = rt.host.clients[0].vitals;
    rt.set_client_origin(1, [0.0, 4.0, 0.0]);
    rt.host.clients[0].on_ground = true;
    rt.host.clients[1].on_ground = true;
    rt.host.configstrings.set(1212, "CGAME_USEMG42");
    let host = &mut rt.host;
    let gun = rt.vm.with_cx(|cx| {
        let id = host.ents.spawn(cx).unwrap();
        let a = cx.intern_folded("origin");
        host.set_field(cx, id, a, Value::Vector([40.0, 0.0, 0.0]))
            .unwrap();
        id
    });
    rt.host.turrets.insert(gun, turret_record());
    // `G_SpawnTurret`'s link: the use key's walk lists it off the tree.
    let host = &mut rt.host;
    rt.vm.with_cx(|cx| host.link_turret(cx, gun));
    (rt, gun)
}

const AT_GUN: [f32; 3] = [30.0, 0.0, 0.0];

/// How many mounts the drain after `slot`'s pass applied.
fn mount_queued(rt: &mut ScriptRuntime, slot: usize) -> usize {
    rt.take_turret_mounts(slot, [0.0; 3], vcod_common::pmove::Stance::Stand, AT_GUN)
        .len()
}

#[test]
fn a_usable_turret_hints_mg42_with_its_hint_string_slot() {
    let (mut rt, _) = turret_rig();
    assert_eq!(rt.cursor_hint_pass(0, EYE, AT_GUN), (6, Some(0)));
}

/// Combat doc 14.7.
#[test]
fn freeing_a_manned_gun_links_its_gunner_at_once() {
    use vcod_gsc::Host;
    let (mut rt, gun) = turret_rig();
    let rec = rt.host.turrets.get_mut(&gun).unwrap();
    rec.owner = Some(0);
    rec.busy = 1;
    rec.mount_origin = [10.0, 20.0, 0.0];
    let gunner_box = rt.host.client_box(0);
    rt.host
        .link_client(0, [30.0, 0.0, 0.0], gunner_box, 0x0200_0000, true);
    rt.host.free_entity(gun);
    let link = rt.host.area.last_link(0).expect("linked");
    assert_eq!(
        (link.absmin, link.contents),
        ([-6.0, 4.0, 0.0], 0x0200_0000),
        "a unit up, box and contents kept"
    );
    let me = rt.client_entity(0).unwrap();
    let host = &mut rt.host;
    let origin = rt.vm.with_cx(|cx| {
        let f = cx.intern_folded("origin");
        host.get_field(cx, me, f)
    });
    assert_eq!(origin, Value::Vector([10.0, 20.0, 1.0]));
    assert_eq!(rt.host.clients[0].link_origin, [10.0, 20.0, 1.0]);
}

/// A 1.1 reconnect's memset leaves it so; `ClientEndFrame` tests the mounted bits first (0x41494;
/// cod11-server-handshake.md, "A reconnect into a held slot").
#[test]
fn an_unmounted_owner_leaves_the_gun_owned() {
    let (mut rt, gun) = turret_rig();
    let rec = rt.host.turrets.get_mut(&gun).unwrap();
    rec.owner = Some(0);
    rec.busy = 1;
    let angles = vcod_common::net::msg::NULL_USERCMD.angles;
    let mut sim = crate::spectate::ClientSim::spectator([0.0, 0.0, 8.0], 0.0, angles);
    sim.become_player([0.0, 0.0, 8.0], 0.0, angles);
    assert!(rt.turret_think_client(0, &mut sim, true, None).is_none());
    assert_eq!(rt.host.turrets[&gun].owner, Some(0));
    assert_eq!(rt.host.turrets[&gun].busy, 1);
    assert_eq!(rt.host.turrets[&gun].angles2, [0.0; 3], "no aim");
    assert_eq!(sim.viewlocked, 0);
}

#[test]
fn two_presses_on_one_gun_mount_only_the_first() {
    let (mut rt, gun) = turret_rig();
    cmd(&mut rt, 0, vcod_common::net::msg::BUTTON_USE, EYE, AT_GUN);
    assert_eq!(mount_queued(&mut rt, 0), 1);
    cmd(&mut rt, 1, vcod_common::net::msg::BUTTON_USE, EYE, AT_GUN);
    assert_eq!(mount_queued(&mut rt, 1), 0);
    assert_eq!(rt.host.turrets[&gun].owner, Some(0));
}

/// `turret_use` (game.mp.uo 0x5c919) and `G_ClientStopUsingTurret` (0x5bcc8). The other servers
/// have neither word.
#[test]
fn a_uo_gun_tells_its_scripts_who_mans_it_and_when_he_lets_go() {
    use crate::game::profile::{COD1_15, COD1_UO};
    use crate::game::turret::{AimRule, mount_sim};
    use vcod_common::net::msg::{BUTTON_USE, NULL_USERCMD};
    for (game, by_key) in [(&COD1_UO, true), (&COD1_UO, false), (&COD1_15, true)] {
        let mut rt = ScriptRuntime::for_test_as(
            game,
            CALLBACK_SETUP,
            r#"main() {}
               watch() {
                   self waittill("activated", gunner);
                   logPrint("manned by " + gunner getEntityNumber());
                   self waittill("deactivated");
                   logPrint("free");
               }
               take() { level.gun useBy(self); }"#,
        );
        let me = rt.spawn_client_for_test(0, [0.0; 3]);
        rt.set_client_health_for_test(0, 100);
        rt.host.clients[0].on_ground = true;
        let mut sim = crate::spectate::ClientSim::spectator([0.0; 3], 0.0, NULL_USERCMD.angles);
        sim.become_player([0.0; 3], 0.0, NULL_USERCMD.angles);
        let gun = rt.place_turret([40.0, 0.0, 0.0]);
        rt.start_thread_for_test(gun, "watch");
        let stand = vcod_common::pmove::Stance::Stand;
        if by_key {
            cmd(&mut rt, 0, BUTTON_USE, EYE, AT_GUN);
            let (id, stance, view) = rt.take_turret_mounts(0, [0.0; 3], stand, AT_GUN)[0];
            mount_sim(&mut sim, AimRule::of(rt.host.defs.proto), id, stance, view);
        } else {
            rt.set_level_field_for_test("gun", Value::Entity(gun));
            rt.start_thread_for_test(me, "take");
            let rule = AimRule::of(rt.host.defs.proto);
            mount_sim(
                &mut sim,
                rule,
                gun.0,
                crate::game::turret::TurretStance::Stand,
                AT_GUN,
            );
        }
        rt.run_frame(50);
        let uo = rt.host.defs.proto.is_uo();
        let heard = |n: usize| {
            if uo {
                &["manned by 0", "free"][..n]
            } else {
                &[]
            }
        };
        assert_eq!(rt.script_log(), heard(1), "by key {by_key}");
        cmd(&mut rt, 0, 0, EYE, AT_GUN);
        cmd(&mut rt, 0, BUTTON_USE, EYE, AT_GUN);
        rt.turret_think_client(0, &mut sim, false, None);
        rt.run_frame(100);
        assert_eq!(rt.script_log(), heard(2), "by key {by_key}");
    }
}

/// Turrets doc 4.1: the press counts whatever the pm_type.
#[test]
fn a_gunners_use_press_asks_for_the_release_and_mounts_nothing() {
    for pm_type in [0, 6] {
        let (mut rt, gun) = turret_rig();
        cmd(&mut rt, 0, vcod_common::net::msg::BUTTON_USE, EYE, AT_GUN);
        mount_queued(&mut rt, 0);
        assert_eq!(rt.cursor_hint_pass(0, EYE, AT_GUN), (0, None));
        let fg42 = rt.place_item("mpweapon_fg42", [40.0, 0.0, 40.0], 90);
        cmd(&mut rt, 0, 0, EYE, AT_GUN);
        rt.host.clients[0].pm_type = pm_type;
        cmd(&mut rt, 0, vcod_common::net::msg::BUTTON_USE, EYE, AT_GUN);
        assert!(rt.host.turret_ops.is_empty());
        assert_eq!(rt.host.turrets[&gun].busy, 2);
        assert!(!rt.host.ents.get(fg42).unwrap().item.unwrap().taken);
    }
}

const EYE: [f32; 3] = [0.0, 0.0, 60.0];

const AT_ITEM: [f32; 3] = [36.0, 0.0, 0.0];

/// `spawnTriggerMount`'s box from two unsorted corners.
fn spawn_mount(rt: &mut ScriptRuntime, a: [f32; 3], b: [f32; 3], crouch: bool) -> EntId {
    let args = [
        Value::Vector(a),
        Value::Vector(b),
        Value::Int(i32::from(crouch)),
    ];
    let made = rt.with_host(|host, cx| {
        crate::game::builtins::uo::spawn_trigger_mount(host, cx, None, &args)
    });
    match made {
        Ok(Value::Entity(id)) => id,
        v => panic!("{v:?}"),
    }
}

/// The area query's mask is 0x405c0008; retail UO's `probe_mounttouch` (coduo-movement.md 11).
#[test]
fn set_contents_moves_a_mount_in_and_out_of_the_touch_pass() {
    let mut rt = pickup_rig();
    let mount = spawn_mount(&mut rt, [-40.0, -40.0, -10.0], [40.0, 40.0, 80.0], false);
    let touched = |rt: &mut ScriptRuntime, contents: Option<i32>| {
        rt.with_host(|host, cx| {
            if let Some(c) = contents {
                let recv = Some(Target::Entity(mount));
                crate::game::builtins::uo::set_contents(host, cx, recv, &[Value::Int(c)]).unwrap();
            }
            crate::game::trigger::touched(host, cx, 0, [0.0; 3]).contains(&mount)
        })
    };
    assert!(touched(&mut rt, None));
    assert!(!touched(&mut rt, Some(0x4000)));
    assert!(touched(&mut rt, Some(0x40_0000)));
    assert!(!touched(&mut rt, Some(0)));
    assert!(touched(&mut rt, Some(0x4000_0000)));
    assert!(touched(&mut rt, Some(0x401c_4008)));
}

/// The probe point is 15 ahead and 1 up (coduo-movement.md 11).
#[test]
fn a_held_lmg_hints_7_at_a_script_mount() {
    let mut rt = pickup_rig();
    let away = [0.0, 180.0, 0.0];
    let stand = spawn_mount(&mut rt, [20.0, 5.0, 10.0], [10.0, -5.0, -10.0], false);
    assert_eq!(
        rt.with_host(|host, cx| {
            let c = cx.intern_folded("classname");
            match vcod_gsc::Host::get_field(host, cx, stand, c) {
                Value::String(a) => cx.resolve(a).to_string(),
                v => format!("{v:?}"),
            }
        }),
        "trigger_mount"
    );
    let boxes = rt.mount_boxes();
    assert_eq!(boxes.len(), 1);
    assert_eq!(boxes[0].mins, glam::Vec3::new(10.0, -5.0, -10.0));
    assert_eq!(boxes[0].contents, 0x401c_4008);
    let lmg = |yaw_deg, sighted| LmgHint {
        origin: [0.0; 3],
        yaw_deg,
        sighted,
        hint_string: None,
        boxes: &boxes,
    };
    let at = |hint, val| CursorHint {
        hint,
        val,
        string: Some(-1),
    };
    assert_eq!(
        rt.cursor_hints(0, EYE, away, Some(lmg(0.0, false))),
        at(7, 0)
    );
    assert_eq!(
        rt.cursor_hints(0, EYE, away, Some(lmg(0.0, true))),
        at(0, 0)
    );
    assert_eq!(
        rt.cursor_hints(0, EYE, away, Some(lmg(180.0, false))),
        at(0, 0)
    );
    assert_eq!(rt.cursor_hints(0, EYE, away, None), at(0, 0));

    // A crouched one whose box stops half a unit short of the probe.
    let mut rt = pickup_rig();
    spawn_mount(&mut rt, [15.5, -5.0, -10.0], [25.0, 5.0, 10.0], true);
    let boxes = rt.mount_boxes();
    assert_eq!(boxes[0].contents, 0x405c_0008);
    let lmg = |x: f32| LmgHint {
        origin: [x, 0.0, 0.0],
        yaw_deg: 0.0,
        sighted: false,
        hint_string: None,
        boxes: &boxes,
    };
    assert_eq!(rt.cursor_hints(0, EYE, away, Some(lmg(0.0))), at(7, 1));
    assert_eq!(rt.cursor_hints(0, EYE, away, Some(lmg(1.0))), at(7, 0));
    assert_eq!(rt.cursor_hints(0, EYE, away, Some(lmg(-2.0))), at(0, 0));
}

#[test]
fn aiming_at_an_unowned_fg42_hints_nine_past_its_index() {
    let mut rt = pickup_rig();
    rt.place_item("mpweapon_fg42", [40.0, 0.0, 30.0], 90);
    // fg42 is index 6: the capture's 15 (docs/research/cod11-items.md 12.3).
    assert_eq!(rt.cursor_hint_pass(0, EYE, AT_ITEM).0, 15);
    // A script's own hint replaces the item's, and shows only where one does.
    rt.install_for_test(
        "door() { getEnt(\"mpweapon_fg42\", \"classname\") setCursorHint(\"HINT_DOOR\"); }",
    );
    let me = rt.client_entity(0).unwrap();
    rt.start_thread_for_test(me, "door");
    assert_eq!(rt.cursor_hint_pass(0, EYE, AT_ITEM).0, 4);
    assert_eq!(rt.cursor_hint_pass(0, EYE, [-36.0, 0.0, 0.0]).0, 0);
    rt.host.clients[0].vitals = crate::game::host::Vitals {
        health: 0,
        max_health: 100,
        dead: true,
        takedamage: true,
    };
    assert_eq!(rt.cursor_hint_pass(0, EYE, AT_ITEM).0, 0);
}

/// The capture reads 79.
#[test]
fn an_owned_weapon_hints_73_past_its_index_until_taken() {
    let mut rt = pickup_rig();
    let fg = crate::defs::V1.weapon_index("fg42_mp").unwrap();
    let d = rt.host.weapons.get(fg).unwrap().clone();
    rt.host.clients[0].weapons.give(fg, 2);
    rt.host.clients[0].ammo.ammo[d.ammo_index] = 100;
    rt.place_item("mpweapon_fg42", [40.0, 0.0, 30.0], 90);
    assert_eq!(rt.cursor_hint_pass(0, EYE, AT_ITEM).0, 79);
    cmd(&mut rt, 0, vcod_common::net::msg::BUTTON_USE, EYE, AT_ITEM);
    assert_eq!(rt.cursor_hint_pass(0, EYE, AT_ITEM).0, 0);
}

/// The capture's swap: 32 on the panzerfaust, 21 once the lock clears.
#[test]
fn an_owner_locked_drop_hints_nothing_until_its_lock_clears() {
    let mut rt = pickup_rig();
    let fg = crate::defs::V1.weapon_index("fg42_mp").unwrap();
    rt.host.clients[0].weapons.give(fg, 2);
    rt.place_item("mpweapon_panzerfaust", [40.0, 0.0, 30.0], 0);
    assert_eq!(rt.cursor_hint_pass(0, EYE, AT_ITEM).0, 32);
    cmd(&mut rt, 0, vcod_common::net::msg::BUTTON_USE, EYE, AT_ITEM);
    let carbine = crate::defs::V1.weapon_index("m1carbine_mp").unwrap();
    let drop = rt
        .host
        .ents
        .iter_inuse()
        .find_map(|(id, e)| e.item.filter(|i| i.index as usize == carbine).map(|_| id))
        .expect("the carbine was dropped");
    assert_eq!(rt.cursor_hint_pass(0, EYE, AT_ITEM).0, 0);
    rt.host
        .ents
        .get_mut(drop)
        .unwrap()
        .item
        .as_mut()
        .unwrap()
        .owner = None;
    assert_eq!(rt.cursor_hint_pass(0, EYE, AT_ITEM).0, 21);
}

#[test]
fn a_touch_notify_wakes_a_waiting_player_thread() {
    let mut rt = pickup_rig_with(
        "main() {}\nCodeCallback_PlayerConnect() { self waittill(\"touch\", item); logPrint(\"touched \" + item.classname); }\n",
    );
    let id = rt.place_item("item_health", [0.0, 0.0, 1.0], 0);
    cmd(&mut rt, 0, 0, [0.0, 0.0, 60.0], DOWN);
    assert!(!rt.host.ents.get(id).unwrap().item.unwrap().taken);
    rt.run_frame(50);
    assert!(rt.script_log().iter().any(|l| l == "touched item_health"));
}

/// Retail's `probe_pickup` (items doc 13.1).
#[test]
fn an_item_notified_thread_runs_before_the_frames_waits() {
    let mut rt = pickup_rig_with(
        "main() { level.flag = 0; thread poll(); }\n\
         poll() { for (;;) { wait 0.05; if (level.flag) { logPrint(\"seen \" + getTime()); return; } } }\n\
         watch() { self waittill(\"trigger\", player); level.flag = 1; }\n\
         CodeCallback_PlayerConnect() {}\n",
    );
    rt.host.clients[0].vitals.health = 50;
    let id = rt.place_item("item_health", [0.0, 0.0, 1.0], 0);
    rt.start_thread_for_test(id, "watch");
    // The loop's first `wait` from the load falls due on the first
    // frame and runs on the second; from there it polls every frame.
    rt.run_frame(50);
    cmd(&mut rt, 0, 0, [0.0, 0.0, 60.0], DOWN);
    rt.run_frame(100);
    rt.run_frame(150);
    let seen: Vec<&String> = rt
        .script_log()
        .iter()
        .filter(|l| l.starts_with("seen"))
        .collect();
    assert_eq!(seen, vec!["seen 100"]);
}

#[test]
fn an_item_in_a_hazard_is_left_lying() {
    let mut rt = ScriptRuntime::for_test("main() {}");
    rt.host.weapons = Rc::new(crate::game::pickup::tests_table());
    let side = |n: glam::Vec3| (n, 64.0);
    let (x, y, z) = (glam::Vec3::X, glam::Vec3::Y, glam::Vec3::Z);
    rt.host.world = Some(Rc::new(crate::world::World {
        hazards: vec![crate::game::hulls::BrushHull {
            planes: [x, -x, y, -y, z, -z].map(side).to_vec(),
        }],
        ..crate::world::World::bare(vcod_common::collision::test_world(&[]))
    }));
    let clear = [200.0, 0.0, 0.0];
    for at in [[0.0; 3], clear] {
        rt.place_item("item_health", at, 0);
        rt.place_item("mpweapon_m1garand", at, 0);
    }
    assert_eq!(rt.health_items(), vec![clear]);
    let guns: Vec<[f32; 3]> = rt.weapon_items().iter().map(|i| i.1).collect();
    assert_eq!(guns, vec![clear]);
}
