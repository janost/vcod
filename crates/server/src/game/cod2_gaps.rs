//! Combat rules on mp_toujane through `Cod2Level`: `radiusDamage`, triggers, corpses, item swaps,
//! the binoculars and the antilag.

use glam::Vec3;
use vcod_gsc::Value;

use super::cod2_fight::{assert_no_script_errors, fight};

/// A gsc thread on the level that calls `radiusDamage` at `level.probe_at`.
const PROBE: &str = "probe_blast() { radiusDamage(level.probe_at, 300, 60, 20); }\n\
    probe_ignored() { setPlayerIgnoreRadiusDamage(true); probe_blast(); }\n";

/// The row of a side's frag.
fn frag(f: &mut super::cod2_replay::Drive) -> u8 {
    f.level.rt.with_host(|h, _| {
        let all = ["frag_grenade_german_mp", "frag_grenade_british_mp"];
        let held = all.iter().find_map(|n| h.weapon_index(n));
        held.expect("a side's frag") as u8
    })
}

#[test]
fn radius_damage_reaches_a_cod2_body() {
    let Some(mut f) = fight() else {
        return;
    };
    f.face_off();
    let victim = f.level.players[1].as_ref().unwrap().ps.origin;
    let at = victim + Vec3::Z * 10.0;
    f.level.rt.install_for_test(PROBE);
    f.level
        .rt
        .set_level_field_for_test("probe_at", Value::Vector(at.to_array()));
    let ent = f.level.rt.client_entity(1).unwrap();
    f.level.rt.start_thread_for_test(ent, "probe_blast");
    f.frame();
    // 20 + (1 - 10 / 300) * 40 truncated, every probe clear, `none`'s 1.
    assert_eq!(f.health(1), 100 - 58);
    assert_eq!(f.health(0), 100, "the shooter stands outside the radius");
    f.level.rt.start_thread_for_test(ent, "probe_ignored");
    f.frame();
    assert_eq!(f.health(1), 42, "setPlayerIgnoreRadiusDamage is on");
    // The flag stays on, and is the builtin's alone (cod2-combat.md 7).
    let weapon = frag(&mut f);
    f.level.fire_grenade(Some(0), weapon, at, Vec3::ZERO, 50);
    f.frames(3);
    assert!(f.health(1) < 42, "a grenade under the flag");
    assert_no_script_errors(&mut f);
}

/// `GScr_positionWouldTelefrag` 0x811322c.
#[test]
fn a_spot_a_player_moved_to_would_telefrag() {
    let Some(mut f) = fight() else {
        return;
    };
    f.face_off();
    let at = f.level.players[1].as_ref().unwrap().ps.origin;
    f.level
        .rt
        .set_level_field_for_test("probe_at", Value::Vector(at.to_array()));
    f.level.rt.install_for_test(
        "ask() {\n\
             level.log = \"\" + positionWouldTelefrag(level.probe_at);\n\
             level.log += positionWouldTelefrag(level.probe_at + (100, 0, 0));\n\
             level.log += positionWouldTelefrag(level.probe_at + (0, 0, 80));\n\
             self suicide();\n\
             level.log += positionWouldTelefrag(level.probe_at);\n\
         }\n",
    );
    let ent = f.level.rt.client_entity(1).unwrap();
    f.level.rt.start_thread_for_test(ent, "ask");
    f.frame();
    let log = f.level.rt.level_field_str("log");
    assert_eq!(log, "1000", "on him, beside, over his head, on his corpse");
    assert_no_script_errors(&mut f);
}

/// cod2-combat.md 6.3.2, each name on a thread of its own.
#[test]
fn a_running_level_spawns_only_what_it_has() {
    let Some(mut f) = fight() else {
        return;
    };
    f.level.rt.install_for_test(
        "ask() {\n\
             level.log = \"\";\n\
             thread one(\"weapon_MP40_mp\");\n\
             thread one(\"weapon_defaultweapon_mp\");\n\
             thread one(\"weapon_nosuch_mp\");\n\
             thread one(\"weapon_none\");\n\
             thread one(\"nosuch_class\");\n\
             thread one(\"item_health\");\n\
             thread one(\"item_health_small\");\n\
         }\n\
         one(name) {\n\
             gun = spawn(name, (0, 0, 5000), 1);\n\
             level.log += gun.classname + gun.angles[2] + gun.model;\n\
         }\n",
    );
    let ent = f.level.rt.client_entity(1).unwrap();
    f.level.rt.start_thread_for_test(ent, "ask");
    f.frame();
    let log = f.level.rt.level_field_str("log");
    let two = "weapon_MP40_mp0xmodel/weapon_MP40weapon_defaultweapon_mp0xmodel/defaultweapon";
    assert_eq!(log, two);
    let aborts = f.level.rt.aborts();
    let unable = |name: &str| format!("unable to spawn \"{name}\" entity");
    let texts = [
        unable("weapon_nosuch_mp"),
        unable("weapon_none"),
        unable("nosuch_class"),
        unable("item_health"),
        "game tried to register the item 'Small Health' after initialization finished".into(),
    ];
    assert_eq!(aborts.len(), texts.len(), "{aborts:?}");
    for (abort, text) in aborts.iter().zip(texts) {
        assert!(abort.contains(&text), "{abort}: not {text}");
    }
}

/// cod2-combat.md 6.3.2: what `startGameType` names is registered, a weapon with no file as the
/// default one.
#[test]
fn a_starting_level_registers_what_it_spawns() {
    let gsc = "main() {\n\
             maps\\mp\\gametypes\\_callbacksetup::SetupCallbacks();\n\
             level.callbackStartGameType = ::start;\n\
         }\n\
         start() {\n\
             precacheItem(\"nosuch_a_mp\");\n\
             level.log = getWeaponModel(\"nosuch_b_mp\");\n\
             level.a = one(\"weapon_nosuch_a_mp\");\n\
             level.small = one(\"item_health_small\");\n\
         }\n\
         one(name) {\n\
             it = spawn(name, (0, 0, 5000), 1);\n\
             level.log += \" \" + it.model;\n\
             return it;\n\
         }\n";
    let Some(mut level) = super::cod2_scriptmodel_ab::level("mp_toujane", "probe_start", gsc)
    else {
        return;
    };
    let rt = &mut level.rt;
    assert!(rt.aborts().is_empty(), "{:?}", rt.aborts());
    let log = "xmodel/defaultweapon xmodel/defaultweapon xmodel/health_small";
    assert_eq!(rt.level_field_str("log"), log);
    let [a, small] = ["a", "small"].map(|name| match rt.level_field(name) {
        Value::Entity(id) => rt.host.ents.get(id).unwrap().item.unwrap().index,
        v => panic!("level.{name}: {v:?}"),
    });
    assert_eq!(rt.host.weapon_name(a.into()).unwrap(), "nosuch_a_mp");
    assert_eq!(small, 129);
    let [weapons, items] = [7, 8].map(|i| rt.host.configstrings[i].clone());
    assert!(weapons.ends_with("nosuch_a_mp nosuch_b_mp"), "{weapons}");
    assert!(
        items.ends_with('2'),
        "row 129 alone past the weapons: {items}"
    );
}

/// `G_RadiusDamage` (0x81022a0) walks the area tree, whose lists start with the last one linked, and
/// runs each `G_Damage` before it measures the next.
#[test]
fn a_blasts_callback_reaches_the_rest_of_its_walk() {
    let Some(mut f) = fight() else {
        return;
    };
    f.face_off();
    let at = f.level.players[0].as_ref().unwrap().ps.origin + Vec3::Z * 10.0;
    f.level
        .rt
        .set_level_field_for_test("probe_at", Value::Vector(at.to_array()));
    f.level.rt.install_for_test(
        "walk() {\n\
             level.log = \"\";\n\
             level.callbackPlayerDamage = ::hit;\n\
             level.moves = false;\n\
             all = getEntArray(\"player\", \"classname\");\n\
             for (last = 1; last >= 0; last--) {\n\
                 all[1 - last] setOrigin(level.probe_at);\n\
                 all[last] setOrigin(level.probe_at);\n\
                 radiusDamage(level.probe_at, 1000, 20, 20);\n\
                 level.log = level.log + \"|\";\n\
             }\n\
             level.moves = true;\n\
             radiusDamage(level.probe_at, 1000, 20, 20);\n\
             level.log = level.log + \"|\";\n\
         }\n\
         hit(inflictor, attacker, damage, flags, means, weapon, point, dir, loc, offset) {\n\
             level.log = level.log + self getEntityNumber();\n\
             if (level.moves)\n\
                 getEntArray(\"player\", \"classname\")[1] setOrigin(level.probe_at + (0, 0, 5000));\n\
         }\n",
    );
    let ent = f.level.rt.client_entity(0).unwrap();
    f.level.rt.start_thread_for_test(ent, "walk");
    f.frame();
    assert_eq!(f.level.rt.level_field_str("log"), "10|01|0|");
    assert_no_script_errors(&mut f);
}

/// `Scr_BulletTrace` 0x8113818, `Scr_BulletTracePassed` 0x8113a4a, `Scr_SightTracePassed`
/// 0x8113b0c (cod2-gsc-diff.md 5.2).
#[test]
fn a_script_trace_stops_at_a_player_s_capsule() {
    let Some(mut f) = fight() else {
        return;
    };
    f.face_off();
    let [me, you] = [0, 1].map(|s| f.level.players[s].as_ref().unwrap().ps.origin + Vec3::Z * 44.0);
    // From outside the shooter's own body to the middle of the other's.
    let from = me + (you - me).normalize() * 40.0;
    for (name, at) in [("from", from), ("to", you)] {
        f.level
            .rt
            .set_level_field_for_test(name, Value::Vector(at.to_array()));
    }
    f.level.rt.install_for_test(
        "ask(chars, skip) {\n\
             t = bulletTrace(level.from, level.to, chars, skip);\n\
             who = \"none\";\n\
             if (isDefined(t[\"entity\"])) who = t[\"entity\"] getEntityNumber();\n\
             level.at = t[\"position\"];\n\
             level.log = who + \" \" + t[\"surfacetype\"] + \" \" \
                 + bulletTracePassed(level.from, level.to, chars, skip) + \" \" \
                 + sightTracePassed(level.from, level.to, chars, skip);\n\
         }\n\
         with() { ask(true, undefined); }\n\
         without() { ask(false, undefined); }\n\
         past() { ask(true, getEntArray(\"player\", \"classname\")[1]); }\n",
    );
    let ent = f.level.rt.client_entity(0).unwrap();
    let ask = |f: &mut super::cod2_replay::Drive, call: &str| {
        f.level.rt.start_thread_for_test(ent, call);
        f.frame();
        f.level.rt.level_field_str("log")
    };
    assert_eq!(ask(&mut f, "with"), "1 default 0 0");
    let Value::Vector(at) = f.level.rt.level_field("at") else {
        panic!("a position");
    };
    let off = (Vec3::from(at) - you).truncate().length();
    assert!((off - 15.0).abs() < 0.2, "{off} from his axis");
    assert_eq!(ask(&mut f, "without"), "none none 1 1", "no characters");
    assert_eq!(
        ask(&mut f, "past"),
        "none none 1 1",
        "he is the ignored one"
    );
    f.level.rt.host.cod2_mut().clients[1].noclip = true;
    assert_eq!(ask(&mut f, "with"), "none none 1 1", "he is in noclip");
    f.level.rt.host.cod2_mut().clients[1].noclip = false;
    f.level.rt.host.clients[1].vitals.dead = true;
    assert_eq!(ask(&mut f, "with"), "none none 1 1", "he died this frame");
    assert_no_script_errors(&mut f);
}

/// `Scr_Delete` 0x8111ea2 ends in `G_FreeEntity` (0x811ee50).
#[test]
fn a_deleted_grenade_never_goes_off() {
    let Some(mut f) = fight() else {
        return;
    };
    f.face_off();
    f.level.rt.install_for_test(
        "look() { level.at = getEntArray(\"grenade\", \"classname\")[0].origin; }\n\
         remove() { g = getEntArray(\"grenade\", \"classname\")[0]; g.mark = 1; g delete(); \
         level.marked = isDefined(g.mark); wait 0.1; level.kept = isDefined(g.mark); }\n",
    );
    let weapon = frag(&mut f);
    let ent = f.level.rt.client_entity(0).unwrap();
    for deleted in [true, false] {
        let at = f.level.players[1].as_ref().unwrap().ps.origin + Vec3::Z * 40.0;
        let toss = Vec3::new(20.0, 0.0, 150.0);
        f.level.fire_grenade(Some(0), weapon, at, toss, 250);
        for flown in [0, 2] {
            f.frames(flown);
            let origin = f.level.combat.missiles[0].origin;
            f.level.rt.start_thread_for_test(ent, "look");
            f.frame();
            let seen = f.level.rt.level_field("at");
            assert_eq!(seen, Value::Vector(origin.to_array()), "{flown} frames on");
        }
        // In the frame of its fuse.
        if deleted {
            f.level.rt.start_thread_for_test(ent, "remove");
        }
        f.frame();
        assert_eq!(f.level.combat.missiles.is_empty(), deleted);
        f.frames(10);
        assert_eq!(f.level.combat.hits.is_empty(), deleted, "deleted {deleted}");
    }
    // `Scr_FreeEntityList` once a frame (cod4-gsc.md 11.1).
    let mark = ["marked", "kept"].map(|k| f.level.rt.level_field(k));
    assert_eq!(mark, [Value::Int(1), Value::Int(0)]);
    assert_no_script_errors(&mut f);
}

/// `G_RunMissile` (0x810e35b..0x810e39d) traces the move again without what is marked. A frag thrown
/// at the other player, a tank between.
#[test]
fn a_cod2_grenade_flies_through_what_a_script_marked() {
    let Some(mut f) = fight() else {
        return;
    };
    f.face_off();
    f.level.rt.install_for_test(
        "tank() { precacheModel(\"xmodel/vehicle_american_sherman\"); \
         level.tank = spawn(\"script_model\", level.probe_at); \
         level.tank setModel(\"xmodel/vehicle_american_sherman\"); }\n\
         none() { level.tank enableGrenadeBounce(); self enableGrenadeBounce(); }\n\
         tank_only() { level.tank disableGrenadeBounce(); self enableGrenadeBounce(); }\n\
         both() { level.tank disableGrenadeBounce(); self disableGrenadeBounce(); }\n",
    );
    let weapon = frag(&mut f);
    let ent = f.level.rt.client_entity(1).unwrap();
    let [from, at] = [0, 1].map(|s| f.level.players[s].as_ref().unwrap().ps.origin);
    let (way, far) = ((at - from).normalize(), at.distance(from));
    let middle = Value::Vector((from + way * far * 0.6).to_array());
    f.level.rt.set_level_field_for_test("probe_at", middle);
    f.level.rt.host.initializing = true;
    f.level.rt.start_thread_for_test(ent, "tank");
    f.level.rt.host.initializing = false;
    // The most of the way to the player a frag gets, per cent.
    let mut reach = |marked: &str| {
        f.level.rt.start_thread_for_test(ent, marked);
        f.frame();
        let throw = way * 1600.0 + Vec3::Z * far * 0.25;
        let start = from + way * 20.0 + Vec3::Z * 45.0;
        f.level.fire_grenade(None, weapon, start, throw, 4000);
        let mut most = 0.0f32;
        for _ in 0..(far / 80.0) as usize + 3 {
            f.frame();
            let m = f.level.combat.missiles.last().unwrap();
            most = most.max((m.origin - from).dot(way) / far * 100.0);
        }
        f.level.combat.missiles.clear();
        most as i32
    };
    let (none, tank, both) = (reach("none"), reach("tank_only"), reach("both"));
    assert!(none < 60, "{none}% on a tank that bounces it");
    assert!(tank > 90, "{tank}% past the tank");
    assert!(both > tank + 5, "{both}% past the player, {tank}% to him");
    assert_no_script_errors(&mut f);
}

/// `hit-rocket-cover`'s spots (cod2-combat.md 9.7): the target behind mp_toujane's static panzer.
#[test]
fn radius_damage_stops_on_a_static_model() {
    let Some(mut f) = fight() else {
        return;
    };
    for (slot, at) in [
        (0, Vec3::new(-113.0, 1229.0, -0.75)),
        (1, Vec3::new(44.3, 861.4, -16.5)),
    ] {
        let p = f.level.players[slot].as_mut().unwrap();
        p.ps.origin = at;
        p.ps.velocity = Vec3::ZERO;
    }
    f.frames(10);
    let victim = f.level.players[1].as_ref().unwrap().ps.origin;
    assert!(
        victim.distance(Vec3::new(44.3, 861.4, -16.5)) < 2.0,
        "{victim}"
    );
    f.level
        .rt
        .install_for_test("probe_blast() { radiusDamage(level.probe_at, 200, 300, 50); }\n");
    f.level
        .rt
        .set_level_field_for_test("probe_at", Value::Vector([-14.0, 997.0, 37.0]));
    let ent = f.level.rt.client_entity(1).unwrap();
    f.level.rt.start_thread_for_test(ent, "probe_blast");
    f.frame();
    assert_eq!(f.health(1), 100);
    assert_no_script_errors(&mut f);
}

const ADS: i32 = vcod_cod2::pmove::button::ADS;

/// The shooter down the sight, then one round.
fn fire_once(f: &mut super::cod2_replay::Drive) {
    f.buttons[0] = ADS;
    f.frames(20);
    f.buttons[0] = ADS | 1;
    f.frame();
    f.buttons[0] = 0;
}

/// A `trigger_damage` the round's leg crosses takes the `damage` notify
/// off `G_CheckHitTriggerDamage` with the weapon's own `damage` and the
/// shooter. The trigger is a box about the victim (no stock map has one).
const TRIGGER: &str = "probe_trigger() {\n\
    self waittill(\"damage\", amount, who);\n\
    level.probe_amount = amount;\n\
    level.probe_who = who getEntityNumber();\n\
}\n";

#[test]
fn a_round_fires_a_damage_trigger() {
    let Some(mut f) = fight() else {
        return;
    };
    f.face_off();
    let victim = f.level.players[1].as_ref().unwrap().ps.origin;
    let id = f.level.rt.spawn_map_entity_for_test(victim.to_array());
    f.level.rt.with_host(|h, cx| {
        let spec = crate::game::damage_trigger::spec_of(&[], false);
        let shape = crate::game::trigger::TriggerShape {
            mins: [-40.0, -40.0, 0.0],
            maxs: [40.0, 40.0, 80.0],
            model: None,
        };
        h.triggers.register_damage(id, shape, spec);
        crate::game::trigger::link(h, cx, id, 0);
    });
    f.level.rt.install_for_test(TRIGGER);
    f.level.rt.start_thread_for_test(id, "probe_trigger");
    fire_once(&mut f);
    f.frames(2);
    let weapon = f.level.rt.host.clients[0].weapons.current;
    let damage = f.level.combat.weapons[usize::from(weapon)]
        .as_ref()
        .unwrap()
        .damage;
    assert_eq!(f.level.rt.level_field("probe_amount"), Value::Int(damage));
    assert_eq!(f.level.rt.level_field("probe_who"), Value::Int(0));
    assert_no_script_errors(&mut f);
}

/// `Player_UpdateLookAtEntity`, lnxded 0x812200a.
#[test]
fn a_look_fires_a_trigger_lookat_and_backs_islookingat() {
    const LOOK: u32 = 0x30_0000;
    let Some(mut f) = fight() else {
        return;
    };
    f.face_off();
    let eye = super::cod2::Cod2Level::view_origin(&f.level.players[0].as_ref().unwrap().ps);
    let chest = f.level.players[1].as_ref().unwrap().ps.origin + Vec3::Z * 44.0;
    let (between, behind) = (eye.lerp(chest, 0.5), eye.lerp(chest, 1.3));
    let zone = f.level.rt.spawn_map_entity_for_test(between.to_array());
    f.level.rt.with_host(|h, cx| {
        use crate::game::trigger::{TriggerKind, TriggerShape, link};
        let shape = TriggerShape::boxed([-8.0; 3], [8.0; 3]);
        h.triggers.register(zone, TriggerKind::LookAt, shape, 0);
        link(h, cx, zone, 0);
    });
    f.level.rt.install_for_test(
        "probe_zone() { level.zone = self; level.fires = 0; for(;;) { \
         self waittill(\"trigger\", who); level.fires++; level.who = who getEntityNumber(); } }\n\
         probe_look() { level.at_zone = self isLookingAt(level.zone); \
         level.at_other = self isLookingAt(getEntArray(\"player\", \"classname\")[1]); }",
    );
    f.level.rt.start_thread_for_test(zone, "probe_zone");
    let me = f.level.rt.client_entity(0).unwrap();
    let look = |f: &mut crate::game::cod2_replay::Drive, case: &str| {
        // The last look's fire is still queued.
        f.frame();
        f.level.rt.set_level_field_for_test("fires", Value::Int(0));
        f.frames(3);
        f.level.rt.start_thread_for_test(me, "probe_look");
        let mut int = |name: &str| match f.level.rt.level_field(name) {
            Value::Int(n) => n,
            v => panic!("{case}: {name} is {v:?}"),
        };
        let got = [int("fires"), int("at_zone"), int("at_other")];
        let flags = f.level.players[0].as_ref().unwrap().ps.pm_flags & LOOK;
        (got.map(|n| n.min(1)), flags)
    };
    assert_eq!(look(&mut f, "before him"), ([1, 1, 0], 0x20_0000));
    assert_eq!(f.level.rt.level_field("who"), Value::Int(0));
    f.level.readers = 0;
    assert_eq!(look(&mut f, "a bot's look").0, [1, 1, 0]);
    f.level.readers = u64::MAX;
    let yaw = f.aim[0][1];
    f.aim[0][1] = yaw + 90.0;
    assert_eq!(look(&mut f, "turned away"), ([0, 0, 0], 0));
    f.aim[0][1] = yaw;
    f.level.rt.with_host(|h, cx| {
        use vcod_gsc::Host;
        let origin = cx.intern_folded("origin");
        let at = Value::Vector(behind.to_array());
        h.set_field(cx, zone, origin, at).unwrap();
    });
    assert_eq!(look(&mut f, "behind him"), ([0, 0, 1], 0x20_0000));
    // Past his rifle's `enemyCrosshairRange`, inside a gun's 4000.
    let held = usize::from(f.level.players[0].as_ref().unwrap().ws.weapon);
    f.level.combat.weapons[held]
        .as_mut()
        .unwrap()
        .enemy_crosshair_range = 50.0;
    assert_eq!(look(&mut f, "past the rifle's range"), ([0, 0, 0], 0));
    f.level.rt.install_for_test(&format!(
        "probe_gun() {{ level.gun = spawnTurret(\"misc_turret\", self.origin, \
         \"mg42_bipod_stand_mp\"); level.gun.angles = (0, {yaw}, 0); \
         level.gun setModel(\"xmodel/weapon_mg42\"); }}"
    ));
    f.level.rt.start_thread_for_test(me, "probe_gun");
    f.frame();
    let Value::Entity(gun) = f.level.rt.level_field("gun") else {
        panic!("no gun");
    };
    f.level.mount_turret(0, gun);
    assert_eq!(look(&mut f, "the same on a gun"), ([0, 0, 1], 0x20_0000));
    assert_eq!(f.level.manned_gun(0), Some(gun));
    f.level.stop_using_turret(gun);
    // Past `g_friendlyfireDist` 256, inside `g_friendlyNameDist` 15000.
    for slot in 0..2 {
        f.level.rt.set_client_team_for_test(slot, "allies");
    }
    assert_eq!(look(&mut f, "a teammate"), ([0, 0, 1], 0));
    f.level.rt.host.cvars.set("g_friendlyNameDist", "100");
    assert_eq!(look(&mut f, "a teammate past the distance"), ([0, 0, 0], 0));
    // Without a `model` only `isTouching` finds one: the area tree holds none (movers doc 19.1).
    let feet = f.level.players[0].as_ref().unwrap().ps.origin;
    f.level.rt.with_host(|h, cx| {
        use crate::game::trigger::{entity_contact, lookat_on, touched};
        for class in ["trigger_lookat", "trigger_multiple", "trigger_hurt"] {
            let class = Value::String(cx.intern_exact(class));
            let args = [class, Value::Vector([0.0, 0.0, 8.0])];
            let spawned = crate::game::builtins::entity::spawn(h, cx, None, &args);
            let Ok(Value::Entity(id)) = spawned else {
                panic!("{spawned:?}");
            };
            assert!(entity_contact(h, cx, me, id), "in the world 8 up");
            assert!(!touched(h, cx, 0, feet.to_array()).contains(&id));
            let met = lookat_on(h, cx, eye, feet - Vec3::Z * 64.0);
            assert!(met.is_none_or(|(_, hit)| hit != id));
        }
    });
    assert_no_script_errors(&mut f);
}

/// The clients predict off the mirror.
#[test]
fn a_jump_goes_as_high_as_the_dvar_says() {
    let Some(mut f) = fight() else {
        return;
    };
    let stock = vcod_cod2::pmove::Rules {
        mantle_anims: f.level.rules.mantle_anims,
        ..Default::default()
    };
    assert_eq!(f.level.rules, stock, "the registered defaults");
    f.face_off();
    let mut rise = |height: &str| {
        f.level.rt.host.cvars.set("jump_height", height);
        f.frames(30);
        let z = |f: &super::cod2_replay::Drive| f.level.players[0].as_ref().unwrap().ps.origin.z;
        let from = z(&f);
        f.buttons[0] = vcod_cod2::pmove::button::JUMP;
        f.frame();
        f.buttons[0] = 0;
        let mut top = z(&f);
        for _ in 0..20 {
            f.frame();
            top = top.max(z(&f));
        }
        top - from
    };
    assert!((30.0..39.5).contains(&rise("39")));
    assert!((85.0..100.5).contains(&rise("100")));
}

/// Nothing in CoD2 MP gives a script model `takedamage`, so its `health` stands.
#[test]
fn a_script_model_stops_a_round() {
    let Some(mut f) = fight() else {
        return;
    };
    f.face_off();
    let eye = super::cod2::Cod2Level::view_origin(&f.level.players[0].as_ref().unwrap().ps);
    let chest = f.level.players[1].as_ref().unwrap().ps.origin + Vec3::Z * 44.0;
    let mid = (eye + chest) * 0.5 - Vec3::Z * 16.0;
    let id = f.level.rt.spawn_map_entity_for_test(mid.to_array());
    f.level.rt.with_host(|h, cx| {
        use vcod_gsc::Host;
        for (name, v) in [
            ("classname", Value::String(cx.intern_exact("script_model"))),
            ("model", Value::String(cx.intern_exact("xmodel/crate01"))),
            ("health", Value::Int(1000)),
        ] {
            let atom = cx.intern_folded(name);
            h.set_field(cx, id, atom, v).unwrap();
        }
    });
    fire_once(&mut f);
    let health = f.level.rt.with_host(|h, cx| {
        use vcod_gsc::Host;
        let health = cx.intern_folded("health");
        h.get_field(cx, id, health)
    });
    assert_eq!(health, Value::Int(1000));
    assert!(
        f.level.combat.hits.is_empty(),
        "the crate stopped the round"
    );
    assert_eq!(f.health(1), 100);
    use vcod_common::net::event_ids as v1;
    let impact = f.level.rt.temp_entities().any(|(_, te)| {
        te.event == v1::EV_BULLET_HIT_LARGE && Vec3::from(te.origin).distance(mid) < 40.0
    });
    assert!(impact, "the impact went out on the crate");
    assert_no_script_errors(&mut f);
}

#[test]
fn a_corpse_falls_and_rests() {
    let Some(mut f) = fight() else {
        return;
    };
    f.face_off();
    let p2 = vcod_cod2::net::PROTOCOL_118.as_cod1_shim();
    let floor = f.level.players[1].as_ref().unwrap().ps.origin;
    let p = f.level.players[1].as_mut().unwrap();
    p.ps.origin = floor + Vec3::Z * 120.0;
    p.ps.velocity = Vec3::ZERO;
    f.frame();
    f.level.kill(1);
    f.frame();
    let body = |f: &mut super::cod2_replay::Drive| {
        f.level
            .rt
            .host
            .bodies
            .entities()
            .next()
            .map(|(_, e)| e)
            .expect("a corpse")
    };
    let z = |e: &vcod_common::net::msg::EntityState| {
        f32::from_bits(e.field_i32(p2, "pos.trBase[2]") as u32)
    };
    let first = body(&mut f);
    let tr_type = |e: &vcod_common::net::msg::EntityState| e.field_i32(p2, "pos.trType");
    assert_eq!(tr_type(&first), vcod_cod2::trajectory::TR_GRAVITY);
    assert!(z(&first) > floor.z + 60.0, "launched from the air");
    f.frames(20);
    let rest = body(&mut f);
    assert_eq!(tr_type(&rest), vcod_cod2::trajectory::TR_INTERPOLATE);
    // On the ground, after its death anim's root slid it along the slope.
    assert!(
        (z(&rest) - floor.z).abs() < 4.0,
        "{} on {}",
        z(&rest),
        floor.z
    );
    assert_eq!(rest.field_i32(p2, "groundEntityNum"), 1022);
    // `kill` draws the death anim, so `cloneplayer` gets its duration and
    // the body queue's think takes the fresh bit out at its end.
    let anim = f.level.rt.host.cod2().clients[1].death_anim;
    assert_ne!(anim, 0, "kill drew a death anim");
    assert_ne!(first.field_i32(p2, "eFlags") & 0x8_0000, 0);
    f.frames(80);
    assert_eq!(body(&mut f).field_i32(p2, "eFlags") & 0x8_0000, 0);
    assert_no_script_errors(&mut f);
}

/// The stock `_deathicons.gsc` reads the clone's `origin` (cod2-hud.md 19.1).
#[test]
fn a_death_icon_sits_over_the_corpse() {
    let Some(mut f) = fight() else {
        return;
    };
    f.face_off();
    let at = f.level.players[1].as_ref().unwrap().ps.origin;
    f.level.kill(1);
    f.frame();
    let icons: Vec<[f32; 3]> = f.level.rt.with_host(|h, cx| {
        let ids: Vec<_> = h
            .ents
            .iter_hud_elems()
            .filter(|(_, e)| e.hud.is_some_and(|s| s.elem_type == 13))
            .map(|(id, _)| id)
            .collect();
        ids.into_iter()
            .map(|id| {
                ["x", "y", "z"].map(|n| {
                    let a = cx.intern_folded(n);
                    match vcod_gsc::Host::get_field(h, cx, id, a) {
                        Value::Float(v) => v,
                        Value::Int(v) => v as f32,
                        v => panic!("{n} reads {v:?}"),
                    }
                })
            })
            .collect()
    });
    // One for the victim's team and one for the spectators.
    assert_eq!(icons.len(), 2, "{icons:?}");
    for icon in icons {
        assert_eq!([icon[0], icon[1]], [at.x, at.y], "{icon:?} over {at}");
        assert!((icon[2] - (at.z + 54.0)).abs() < 1.0, "{icon:?} over {at}");
    }
    assert_no_script_errors(&mut f);
}

/// The live weapon items: entity, row, `count`, clip, origin.
fn items(f: &mut super::cod2_replay::Drive) -> Vec<(vcod_gsc::EntId, u8, Vec3)> {
    f.level.rt.with_host(|h, cx| {
        let ids: Vec<_> = h
            .ents
            .iter_inuse()
            .filter_map(|(id, e)| e.item.filter(|i| !i.taken).map(|i| (id, i.index)))
            .collect();
        ids.into_iter()
            .map(|(id, index)| {
                let at = h.vec_field(cx, id, "origin").to_array();
                (id, index, Vec3::from(at))
            })
            .collect()
    })
}

#[test]
fn a_dead_players_weapon_drops_and_is_swapped_up() {
    let Some(mut f) = fight() else {
        return;
    };
    // The victim holds an mp40 in his primary slot, which the shooter has
    // not got.
    let (index, clip_index, ammo_index, clip_size) = f.level.rt.with_host(|h, _| {
        let i = h.weapon_index("mp40_mp").expect("mp40_mp");
        let d = h.weapons.get(i).unwrap();
        (i, d.clip_index, d.ammo_index, d.clip_size)
    });
    let h = &mut f.level.rt.host;
    let held = h.clients[1].weapons.current;
    h.clients[1].weapons.take(usize::from(held));
    h.clients[1].weapons.give(index, 1);
    h.clients[1].weapons.current = index as u8;
    h.clients[1].ammo.clip[clip_index] = clip_size as i16;
    h.clients[1].ammo.ammo[ammo_index] = 64;
    f.face_off();
    let victim_weapon = f.level.rt.host.clients[1].weapons.current;
    let own = f.level.rt.host.clients[0].weapons.current;
    assert_ne!(victim_weapon, own);
    fire_once(&mut f);
    f.frames(2);
    assert_eq!(f.field(1, "sessionstate"), "dead");
    // The weapon in hand, and the offhand grenades (`dropOffhand`).
    let weapon_item = |f: &mut super::cod2_replay::Drive| {
        items(f)
            .into_iter()
            .find(|i| i.1 == victim_weapon)
            .expect("the dropped weapon")
    };
    let (id, _, _) = weapon_item(&mut f);
    f.frames(40);
    let at = weapon_item(&mut f).2;
    let floor = f.level.combat.floor_under(at + Vec3::Z * 8.0).unwrap();
    assert!((at.z - floor.z).abs() < 4.0, "rests at {at} over {floor}");
    // On top of it: no room, so no touch pickup.
    let p = f.level.players[0].as_mut().unwrap();
    p.ps.origin = at + Vec3::new(20.0, 0.0, 0.25);
    p.ps.velocity = Vec3::ZERO;
    f.frames(4);
    assert!(
        items(&mut f).iter().any(|i| i.0 == id),
        "a full player takes nothing by touch"
    );
    assert_eq!(f.level.rt.host.clients[0].weapons.current, own);
    let eye = super::cod2::Cod2Level::view_origin(&f.level.players[0].as_ref().unwrap().ps);
    let ang = vcod_cod2::pmove::aim::vectoangles((at - eye).to_array());
    f.aim[0] = [ang[0], ang[1]];
    f.frames(2);
    f.buttons[0] = 0x8;
    f.frame();
    f.buttons[0] = 0;
    f.frames(2);
    let w = f.level.rt.host.clients[0].weapons;
    assert!(
        w.holds(usize::from(victim_weapon)),
        "the swap gave the weapon"
    );
    assert!(!w.holds(usize::from(own)), "the swap took his own");
    let left = items(&mut f);
    assert!(left.iter().all(|i| i.0 != id), "{left:?}");
    assert!(
        left.iter().any(|i| i.1 == own && i.2.distance(at) < 1.0),
        "{left:?}"
    );
    assert_no_script_errors(&mut f);
}

#[test]
fn the_binoculars_come_up_on_the_server() {
    let Some(mut f) = fight() else {
        return;
    };
    const WATCH: &str = "probe_binoc() {\n\
        self waittill(\"binocular_enter\");\n\
        level.probe_binoc = 1;\n\
    }\n";
    f.level.rt.install_for_test(WATCH);
    let ent = f.level.rt.client_entity(0).unwrap();
    f.level.rt.start_thread_for_test(ent, "probe_binoc");
    use vcod_cod2::pmove::weapon::{key, state, wpf};
    f.buttons[0] = key::BINOCULARS;
    f.frame();
    f.buttons[0] = 0;
    f.frames(30);
    let p = f.level.players[0].as_ref().unwrap();
    assert_eq!(p.ws.state, state::BINOCULARS_HOLD);
    assert_ne!(p.ps.pm_flags & wpf::BINOCULARS, 0);
    assert_eq!(p.ws.pos_frac, 1.0, "zoomed without the sight key");
    assert_eq!(f.level.rt.level_field("probe_binoc"), Value::Int(1));
    assert_no_script_errors(&mut f);
}

/// The damage callback's view of a shot's rewind: `level.probe_origin` and
/// `level.probe_attacker` are `self.origin` and the attacker's inside it.
const REWIND: &str = "probe_hook() {\n\
    setarchive(true);\n\
    level.callbackPlayerDamage = ::probe_damage;\n\
}\n\
probe_damage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc, timeOffset) {\n\
    level.probe_origin = self.origin;\n\
    level.probe_offset = timeOffset;\n\
}\n";

/// cod2-combat.md 2.3.2.
#[test]
fn a_shot_moves_its_victim_back_until_the_rounds_are_done() {
    let Some(mut f) = fight() else {
        return;
    };
    f.level.rt.install_for_test(REWIND);
    let ent = f.level.rt.client_entity(0).unwrap();
    f.level.rt.start_thread_for_test(ent, "probe_hook");
    f.face_off();
    // The victim slides sideways a unit a frame, the archive keeping each.
    for _ in 0..12 {
        f.level.players[1].as_mut().unwrap().ps.origin.y += 1.0;
        f.frame();
        let world = f.level.world_entities(f.now);
        let roster: Vec<_> = (0..2).map(|s| f.level.client_state(s)).collect();
        f.level.archive_frame(Some(&world), &roster);
    }
    assert!(f.level.rt.host.archive_on);
    let lag = f.now - 200;
    let live = f.level.players[1].as_ref().unwrap().ps.origin;
    let back = f
        .level
        .rewound_origin(1, lag)
        .and_then(|r| r.at())
        .expect("archived");
    assert!(back.distance(live) > 2.0, "{back} {live}");
    f.level.fire_weapon(0, lag);
    let seen = match f.level.rt.level_field("probe_origin") {
        Value::Vector(v) => Vec3::from(v),
        v => panic!("the callback never ran: {v:?}"),
    };
    assert_eq!(seen, back);
    assert_eq!(f.level.rt.level_field("probe_offset"), Value::Int(200));
    assert_eq!(Vec3::from(f.level.rt.client_origin(1)), live);
    let body = f.level.rt.host.cod2().clients[1].body.unwrap();
    assert_eq!((body.origin, body.ps_origin), (live, live));
    assert_no_script_errors(&mut f);
}

/// Retail divides 0 by 0 and links the victim at NaN (cod2-combat.md 2.3.3).
#[test]
fn a_shot_past_the_archive_start_strikes_no_rewound_body() {
    let Some(mut f) = fight() else {
        return;
    };
    f.level.rt.install_for_test(REWIND);
    f.face_off();
    // Down the sight, so the round flies true.
    f.buttons[0] = ADS;
    f.frames(20);
    // On only now: no frame archived yet.
    let ent = f.level.rt.client_entity(0).unwrap();
    f.level.rt.start_thread_for_test(ent, "probe_hook");
    f.frame();
    assert!(f.level.rt.host.archive_on);
    let live = f.level.players[1].as_ref().unwrap().ps.origin;
    let lag = f.now - 200;
    assert_eq!(
        f.level.rewound_origin(1, lag),
        Some(super::cod2_archive::Rewind::Nowhere)
    );
    f.level.fire_weapon(0, lag);
    assert_eq!(f.level.rt.level_field("probe_origin"), Value::Undefined);
    assert_eq!(f.health(1), 100);
    assert_eq!(Vec3::from(f.level.rt.client_origin(1)), live);
    // The same round with no lag strikes.
    f.level.fire_weapon(0, f.now);
    assert!(matches!(
        f.level.rt.level_field("probe_origin"),
        Value::Vector(_)
    ));
    assert_no_script_errors(&mut f);
}

/// `HECmd_SetPlayerNameString`, `_SetMapNameString`, `_SetGameTypeString` (0x8103ea2, 0x8103fa4,
/// 0x8103f14).
#[test]
fn a_hudelem_names_a_player_a_map_and_a_gametype() {
    let Some(mut f) = fight() else {
        return;
    };
    let src = super::builtins::hud::tests::name_strings("mp_carentan");
    f.level.rt.install_for_test(&src);
    let ent = f.level.rt.client_entity(1).unwrap();
    f.level.rt.start_thread_for_test(ent, "names");
    f.frame();
    let host = &f.level.rt.host;
    let (sent, _) = super::cod2_wire::hud_elems(host, 0, 0);
    let elems = sent.iter().map(vcod_cod2::hudelem::HudElem::from_wire);
    let names: Vec<_> = elems
        .filter(|e| (901.0..905.0).contains(&e.sort))
        .map(|e| (e.kind, e.value))
        .collect();
    assert_eq!(names, [(3, 1.0), (4, 0.0), (5, 20.0), (2, 3.0)]);
    assert_eq!(host.configstrings[19], "mp_carentan");
    assert_eq!(host.configstrings[20], "sd");
    assert_no_script_errors(&mut f);
}

/// Retail's `toujane-corpse-trace.txt` (cod2-combat.md 6.2.1).
#[test]
fn script_traces_stop_on_a_fresh_corpse_as_retails() {
    const GSC: &str = include_str!("../../../cod2/tests/fixtures/bodies/probe_corpse_trace.gsc");
    const TAKE: &str = include_str!("../../../cod2/tests/fixtures/bodies/toujane-corpse-trace.txt");
    let Some(mut f) = fight() else {
        return;
    };
    f.level.rt.install_for_test(&format!(
        "{}\nstands() {{ self setOrigin((-440, 1840, 146.125)); wait 0.5; self probe(); }}\n",
        // Past the gametype's own functions, which `dm` has too.
        &GSC[GSC.find("probe()\n{").unwrap()..]
    ));
    let ent = f.level.rt.client_entity(0).unwrap();
    f.level.rt.start_thread_for_test(ent, "stands");
    f.frames(140);
    let rows = |l: &str| l.starts_with("PROBE");
    let log = f.level.rt.script_log();
    let ours: Vec<&str> = log
        .iter()
        .map(|l| l.trim_end())
        .filter(|l| rows(l))
        .collect();
    let retail: Vec<&str> = TAKE.lines().filter(|l| rows(l)).collect();
    assert_eq!((ours.len(), retail.len()), (73, 73));
    let off = ours.iter().zip(&retail).filter(|(a, r)| a != r);
    let off: Vec<String> = off.map(|(a, r)| format!("ours {a}\nretail {r}")).collect();
    assert!(off.is_empty(), "{} off:\n{}", off.len(), off.join("\n"));
    assert_no_script_errors(&mut f);
}
