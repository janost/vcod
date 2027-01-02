//! CoD2's stock scripts play on mp_toujane with no unknown call and no dead thread
//! (cod2-gsc-diff.md 5).

use std::rc::Rc;

use crate::game::script::{PakScripts, ScriptRuntime};

/// Two clients through `Cod2Level`: connect, begin, the team menu, the
/// weapon menu, the spawn, then 30 s of running and turning on mp_toujane
/// with no script error and no unanswered builtin.
#[test]
fn cod2_dm_plays_two_clients_on_mp_toujane() {
    use crate::game::cod2::Cod2Level;
    use crate::game::script::MenuRef;
    let gametype = "dm";
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let mut cvars = crate::cvars::Cvars::new();
    cvars.set("developer", "1");
    let mut level = Cod2Level::load(Rc::new(fs), "mp_toujane", gametype, cvars, 0)
        .unwrap_or_else(|e| panic!("{gametype}: {e:#}"));
    assert!(level.rt.unimplemented_builtins().is_empty());
    // What `_gameobjects::main` leaves of mp_toujane's ten `trigger_radius` and three
    // `trigger_use_touch`, as on retail (cod2-gsc-diff.md 5.3).
    let triggers = level.rt.with_host(|h, _| {
        let round = h.triggers.iter().filter(|(_, t)| t.round.is_some()).count();
        let used = (h.triggers.iter())
            .filter(|(_, t)| t.kind == crate::game::trigger::TriggerKind::Use)
            .count();
        (round, used)
    });
    assert_eq!(triggers, (8, 0), "{gametype}");
    // `Callback_StartGameType`'s last statements ran.
    assert_eq!(level.rt.level_field_str("mapended"), "0", "{gametype}");
    let mut now = 0;
    let frame = |level: &mut Cod2Level, now: &mut i32, moving: bool| {
        *now += 50;
        for slot in 0..2 {
            let cmd = vcod_cod2::net::UserCmd2 {
                server_time: *now,
                forward_move: if moving { 127 } else { 0 },
                // A slow turn, so the runs go different ways.
                angles: [0, (*now * 8 + slot * 20000) & 0xffff, 0],
                ..Default::default()
            };
            level.client_think(slot as usize, &cmd);
        }
        level.run_frame(*now);
    };
    level.connect(0, "a");
    level.connect(1, "b");
    frame(&mut level, &mut now, false);
    level.begin(0);
    level.begin(1);
    frame(&mut level, &mut now, false);
    for slot in 0..2 {
        let team = MenuRef::Name("team_britishgerman".into());
        level.rt.menu_response(slot, &team, "autoassign");
    }
    for _ in 0..4 {
        frame(&mut level, &mut now, false);
    }
    let weapons = [
        ("weapon_british", "enfield_mp"),
        ("weapon_german", "kar98k_mp"),
    ];
    for slot in 0..2 {
        let session = level
            .rt
            .client_field(slot, "sessionteam")
            .unwrap_or_default();
        let (menu, weapon) = if session == "axis" {
            weapons[1]
        } else {
            weapons[0]
        };
        level
            .rt
            .menu_response(slot, &MenuRef::Name(menu.into()), weapon);
    }
    for _ in 0..4 {
        frame(&mut level, &mut now, false);
    }
    let spawned: Vec<[f32; 3]> = (0..2)
        .map(|slot| {
            let p = level.players[slot].as_ref().unwrap();
            assert_eq!(
                level.rt.client_field(slot, "sessionstate").as_deref(),
                Some("playing"),
                "{gametype}: slot {slot} never spawned"
            );
            assert_eq!(p.ps.pm_type, vcod_cod2::pmove::pm_type::NORMAL);
            p.ps.origin.to_array()
        })
        .collect();
    let mut farthest = [0.0f32; 2];
    for _ in 0..600 {
        frame(&mut level, &mut now, true);
        for (slot, far) in farthest.iter_mut().enumerate() {
            let p = &level.players[slot].as_ref().unwrap().ps;
            *far = far.max(glam::Vec3::from(spawned[slot]).distance(p.origin));
        }
    }
    for (slot, far) in farthest.into_iter().enumerate() {
        let p = &level.players[slot].as_ref().unwrap().ps;
        assert!(far > 64.0, "{gametype}: slot {slot} ran {far} at most");
        assert_eq!(level.rt.client_origin(slot), p.origin.to_array());
    }
    // Votes go to script under `g_oldVoting` 0: no engine reply.
    level.rt.with_host(|h, _| h.cvars.set("g_oldVoting", "0"));
    let argv = ["callvote", "map", "mp_toujane"].map(String::from);
    assert!(level.rt.vote_command(0, &argv, now).is_empty());
    let argv = ["callvote", "map;quit", ""].map(String::from);
    assert_eq!(level.rt.vote_command(0, &argv, now).len(), 1);
    let argv = ["callvote", "map", "mp_toujane\nquit"].map(String::from);
    assert_eq!(level.rt.vote_command(0, &argv, now).len(), 1);
    // The precaches landed in CoD2's blocks (`CS_LAYOUT_118`): the menus
    // from 1246, the weapons the level named in configstring 7.
    let cs = level.rt.configstrings();
    assert_eq!(cs[1246], "ingame");
    assert!(cs[7].split(' ').any(|w| w == "enfield_mp"), "{}", cs[7]);
    // The loadout's grenade is the offhand (`G_GivePlayerWeapon`).
    for slot in 0..2 {
        let offhand = level.rt.host.cod2().clients[slot].offhand as usize;
        let name = level.rt.host.weapon_name(offhand).unwrap_or_default();
        assert!(
            name.starts_with("frag_grenade_"),
            "{gametype}: offhand {name:?}"
        );
    }
    let aborts = level.rt.aborts();
    assert!(
        aborts.is_empty(),
        "{gametype}: {} script error(s)\n{}",
        aborts.len(),
        aborts.join("\n")
    );
}

/// `text` with its `//` and `/* */` comments dropped.
fn uncommented(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while !rest.is_empty() {
        let line = rest.find("//");
        let block = rest.find("/*");
        match (line, block) {
            (Some(l), b) if b.is_none_or(|b| l < b) => {
                out.push_str(&rest[..l]);
                rest = rest[l..].find('\n').map_or("", |e| &rest[l + e..]);
            }
            (_, Some(b)) => {
                out.push_str(&rest[..b]);
                rest = rest[b..].find("*/").map_or("", |e| &rest[b + e + 2..]);
            }
            _ => {
                out.push_str(rest);
                rest = "";
            }
        }
    }
    out
}

/// Each map's `_fx` script waits, so three seconds are run; one `ET_FX` entity for each of its
/// `loopfx` lines.
#[test]
fn cod2_stock_map_fx_scripts_run() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    vcod_cod2::model::register();
    let fs = Rc::new(fs);
    let maps = crate::game::cod2_gametypes::stock_maps(&fs);
    let mut failures = Vec::new();
    for map in &maps {
        let bytes = fs.read(&format!("maps/mp/{map}.d3dbsp")).unwrap();
        let world = vcod_cod2::world::from_bytes(&bytes).expect("parse map");
        let mut cvars = crate::cvars::Cvars::new();
        cvars.set("g_gametype", "dm");
        cvars.set("mapname", map);
        let mut rt = ScriptRuntime::load_cod2(
            Box::new(PakScripts::new(fs.clone(), None)),
            fs.clone(),
            &world,
            map,
            "dm",
            vec![String::new(); 2048],
            cvars,
            0,
        )
        .unwrap_or_else(|e| panic!("{map}: {e:#}"));
        for f in 1..=60 {
            rt.run_frame(f * 50);
        }
        let fx = rt
            .packet_entities(vcod_cod2::net::PROTOCOL_118.as_cod1_shim())
            .values()
            .filter(|e| {
                e.field_i32(vcod_cod2::net::PROTOCOL_118.as_cod1_shim(), "eType")
                    == vcod_cod2::net::events::ET_FX
            })
            .count();
        let effects = rt.with_host(|h, _| {
            let (lo, hi) = h
                .allocators
                .layout()
                .bounds(vcod_common::net::protocol::CsRange::Effect);
            (lo..=hi)
                .filter(|&i| !h.configstrings[i].is_empty())
                .count()
        });
        let script = fs
            .read(&format!("maps/mp/{map}_fx.gsc"))
            .map(|b| vcod_common::text::latin1(&b))
            .unwrap_or_default();
        let loops = uncommented(&script).matches("_fx::loopfx(").count();
        // `soundfx`'s `ent = level thread createfx_showOrigin(..)` reads the struct the thread
        // returned before it suspended (cod2-gsc-diff.md 3.5).
        let aborts = rt.aborts();
        let left = rt.unimplemented_builtins();
        eprintln!(
            "{map}: {effects} effects, {fx} ET_FX for {loops} loopfx lines, unanswered: {left:?}"
        );
        if !aborts.is_empty() || !left.is_empty() || fx < loops {
            failures.push(format!(
                "{map}: {fx} < {loops}?\n{}\n{left:?}",
                aborts.join("\n")
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
