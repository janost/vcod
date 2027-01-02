//! Live pins of the mount, the gunner's frame, the release and the cursor
//! hint's pick on mp_backlot's crouch SAW 393 (cod4-gsc.md 9.1, 9.2), and
//! of the rounds of a gun and a helicopter.
//! Each test loads the level; all need `COD4_DIR`.

use std::time::{Duration, Instant};

use glam::Vec3;
use vcod_cod4::net::clmsg::UserCmd;
use vcod_common::playerpose::{Leaf, LeafTree};
use vcod_gsc::{EntId, Host, Value};

use super::level::{Cod4Level, ps};
use super::missile::RocketShot;
use crate::cod4::hardpoint_tests::call_builtin;
use crate::cod4::{Cod4Config, Cod4Game, Cod4Server};
use crate::engine::GameModule;
use crate::game::builtins::set::BuiltinSet;
use crate::game::combat::Attacker;

/// mp_backlot's upstairs crouch SAW.
const GUN: u32 = 393;
/// The retail capture's `setviewpos` behind it (cod4-gsc.md 9.2).
const BEHIND: [f32; 3] = [-770.0, 68.0, 320.0];
const CAR: &str = "vehicle_80s_sedan1_yel_destructible_mp";

pub(super) struct Run {
    sv: Cod4Server,
    now: Instant,
    pub(super) slots: Vec<usize>,
}

impl Run {
    fn backlot(bots: usize) -> Option<Run> {
        Run::start("mp_backlot", "war", bots)
    }

    pub(super) fn start(map: &str, gametype: &str, bots: usize) -> Option<Run> {
        Run::start_with(map, gametype, bots, &[])
    }

    /// `map` and `gametype` under `sv_cheats` and `sets` with `bots` bots in play,
    /// taken off bot control.
    fn start_with(map: &str, gametype: &str, bots: usize, sets: &[(&str, &str)]) -> Option<Run> {
        let install = vcod_cod4::testing::cod4_install()?;
        let mut sv = Cod4Server::new(
            Cod4Config {
                map: map.into(),
                gametype: gametype.into(),
                hostname: "pins".into(),
                max_clients: 8,
            },
            3,
        );
        sv.set_cvar("sv_pure", "0");
        sv.set_cvar("sv_cheats", "1");
        for (k, v) in sets {
            sv.set_cvar(k, v);
        }
        sv.load(Some(&install)).unwrap();
        let slots = sv.add_peaceful_bots(bots);
        sv.bots_mut().unwrap().wait_for_graph();
        let mut run = Run {
            sv,
            now: Instant::now(),
            slots,
        };
        for _ in 0..1500 {
            run.tick();
            let all = run.slots.clone().into_iter().all(|s| {
                let level = run.level();
                level.rt.client_field(s, "sessionstate").as_deref() == Some("playing")
                    && level
                        .pm_state(s)
                        .is_some_and(|ps| ps.pm_flags & vcod_cod4::pmove::pmf::FROZEN == 0)
            });
            if all {
                break;
            }
        }
        for s in run.slots.clone() {
            run.sv.bots_mut().unwrap().remove(s);
        }
        for _ in 0..4 {
            run.tick();
        }
        Some(run)
    }

    pub(super) fn tick(&mut self) {
        self.now += Duration::from_millis(50);
        Cod4Game::drain_console(&mut self.sv);
        self.sv.tick_frames(self.now, 1);
        self.sv.take_outgoing();
    }

    pub(super) fn level(&mut self) -> &mut Cod4Level {
        self.sv.game.level.as_mut().unwrap()
    }

    fn gun(&mut self) -> EntId {
        self.level().rt.host.ents.handle(GUN).expect("SAW 393")
    }

    /// One cmd from `slot` looking at `view` (pitch, yaw) with `buttons`.
    pub(super) fn think(&mut self, slot: usize, view: [f32; 2], buttons: u32) {
        self.think_moving(slot, view, buttons, 0);
    }

    fn think_moving(&mut self, slot: usize, view: [f32; 2], buttons: u32, forwardmove: i8) {
        let level = self.level();
        let ps = level.pm_state(slot).unwrap();
        let cmd = UserCmd {
            server_time: level.level_time() + 50,
            buttons,
            angles: vcod_cod4::net::conn::cmd_angles([view[0], view[1], 0.0], ps.delta_angles),
            weapon: ps.weapon as u8,
            offhand: ps.off_hand_index as u8,
            forwardmove,
            ..Default::default()
        };
        level.client_think(slot, &cmd);
    }

    /// `cursorHint`, `cursorHintString`, `cursorHintEntIndex`.
    fn hint(&mut self, slot: usize) -> (u32, u32, u32) {
        let p = self.level().players[slot].as_ref().unwrap();
        (
            p.ps.word(ps!("cursorHint")),
            p.ps.word(ps!("cursorHintString")),
            p.ps.word(ps!("cursorHintEntIndex")),
        )
    }

    /// Drops `slot`'s gun where it stands (`dropWeaponForDeath`) and
    /// waits for it to come to rest; its entity number.
    fn drop_gun(&mut self, slot: usize, at: [f32; 3]) -> u32 {
        self.level().set_view_pos(slot, at, [0.0; 3]);
        self.tick();
        self.level()
            .start_player_script(
                slot,
                "maps/mp/gametypes/_weapons",
                "dropweaponfordeath",
                &["x"],
            )
            .unwrap();
        for _ in 0..60 {
            self.tick();
        }
        let items = &self.level().rt.host.cod4().items;
        let item = items.iter().find(|i| i.resting()).expect("a resting drop");
        item.id.0
    }

    /// The gunner's and the gun's state the turret code writes.
    fn mount_state(&mut self, slot: usize) -> Mount {
        let gun = self.gun();
        let level = self.level();
        let rec = &level.rt.host.turrets[&gun];
        let p = level.players[slot].as_ref().unwrap();
        let w = |k: &str| p.ps.word(super::level::ps_word(k));
        let f = |k: &str| f32::from_bits(w(k));
        Mount {
            gun: (rec.owner, rec.busy, rec.mount_stance.is_some()),
            barrel: (rec.angles2[0], rec.angles2[1]),
            // Less the teleport bit.
            player: (p.turret_active, w("eFlags") & !0x2, w("pm_flags")),
            locked: (w("viewlocked"), w("viewlocked_entNum")),
            clamp: [
                f("viewAngleClampBase[0]"),
                f("viewAngleClampRange[0]"),
                f("viewAngleClampBase[1]"),
                f("viewAngleClampRange[1]"),
            ],
            origin: ["origin[0]", "origin[1]", "origin[2]"].map(f),
            view_yaw: f("viewangles[1]"),
            hint: w("cursorHintEntIndex"),
        }
    }
}

struct Mount {
    /// Owner, `busy`, and whether a stance to go back to is held.
    gun: (Option<usize>, u8, bool),
    /// Pitch and yaw.
    barrel: (f32, f32),
    /// `active`, `eFlags`, `pm_flags`.
    player: (u8, u32, u32),
    /// `viewlocked`, `viewlocked_entNum`.
    locked: (u32, u32),
    clamp: [f32; 4],
    origin: [f32; 3],
    view_yaw: f32,
    hint: u32,
}

/// Retail recordings' `angles2[0]` of the idle guns (cod4-gsc.md 9.1). The stocks of three on
/// mp_carentan and mp_convoy rest on static models.
#[test]
fn idle_guns_rest_where_retails_do() {
    for (map, want) in [
        ("mp_overgrown", &[-87.0, -75.0][..]),
        ("mp_carentan", &[-84.0, -78.0, -78.0]),
        ("mp_convoy", &[-78.0, -75.0]),
    ] {
        let Some(level) = super::level::probe_level(map, std::path::Path::new("")) else {
            return;
        };
        let guns = level.rt.host.turrets.values();
        let mut rest: Vec<f32> = guns.map(|t| t.rest_pitch).collect();
        rest.sort_by(f32::total_cmp);
        assert_eq!(rest, want, "{map}");
    }
}

/// The view is 70 past the yaw arc and 40 above the pitch arc. `turret_think_client` tests
/// `sessionState` (0x80b7a40).
#[test]
fn the_saw_mounts_at_its_arc_limits_and_lets_go_on_death() {
    let Some(mut run) = Run::backlot(1) else {
        return;
    };
    let slot = run.slots[0];
    run.level().set_view_pos(slot, BEHIND, [0.0; 3]);
    run.tick();
    run.tick();
    assert_eq!(run.hint(slot), (12, 0, GUN));
    let view = [-40.0, 70.0];
    let mount = |run: &mut Run| {
        for _ in 0..10 {
            run.think(slot, view, 0x8);
            run.tick();
            if run.level().manned_gun(slot).is_some() {
                break;
            }
        }
        assert_eq!(run.level().manned_gun(slot), Some(run.gun()));
    };
    mount(&mut run);
    let mounted = run.mount_state(slot);
    run.think(slot, view, 0);
    run.tick();
    let tracked = run.mount_state(slot);
    // The trigger held three frames, then let go.
    let mut fire = Vec::new();
    for buttons in [1, 1, 1, 0] {
        run.think(slot, view, buttons);
        run.tick();
        let gun = run.gun();
        let level = run.level();
        let rec = &level.rt.host.turrets[&gun];
        let (firing, cooldown, lp) = (rec.firing, rec.cooldown_ms, rec.loop_left_ms);
        let p = level.players[slot].as_ref().unwrap();
        let locked = p.ps.word(ps!("viewlocked"));
        let down = p.trigger_down;
        let shots = level.combat_shots().len();
        fire.push((firing, cooldown, lp, locked, down, shots));
    }
    run.level().kill_command(slot);
    run.tick();
    let dead = run.mount_state(slot);
    // The respawn places him at a spawn point, never back on the spot.
    let playing = |run: &mut Run| {
        run.level().rt.client_session(slot).map(|s| s.state)
            == Some(crate::follow::SessionState::Playing)
    };
    for _ in 0..400 {
        if playing(&mut run) {
            break;
        }
        run.tick();
    }
    assert!(playing(&mut run), "never respawned");
    let respawned = run.mount_state(slot);
    // cod4-gsc.md 9.2: the arc's limits, the clamp and the lock.
    let clamp = [7.4999995, 22.5, 360.0, 45.0];
    let near = |a: f32, b: f32| (a - b).abs() < 0.001;
    let held = (Some(slot), 1, true);
    for (act, got, pm_flags, e_flags) in [
        ("mounted", &mounted, 0, 0x200),
        ("tracked", &tracked, 0x2, 0x204),
    ] {
        assert_eq!(got.gun, held, "{act}");
        assert!(
            near(got.barrel.0, -15.0) && got.barrel.1 == 45.0,
            "{act}: {:?}",
            got.barrel
        );
        assert_eq!(got.player, (1, e_flags, pm_flags), "{act}");
        assert_eq!((got.locked, got.hint), ((1, GUN), 1023), "{act}");
        assert_eq!(got.clamp, clamp, "{act}");
    }
    assert_eq!(mounted.origin, [-770.0, 68.0, 258.125], "mounted");
    assert!(
        near(mounted.view_yaw, 70.0),
        "mounted: {}",
        mounted.view_yaw
    );
    assert_eq!(tracked.origin, [-751.03937, 48.727333, 258.125], "tracked");
    assert!(
        near(tracked.view_yaw, 45.0),
        "tracked: {}",
        tracked.view_yaw
    );
    for (act, got, e_flags) in [("dead", &dead, 0x4), ("respawned", &respawned, 0)] {
        assert_eq!(got.gun, (None, 0, false), "{act}");
        assert_eq!(got.player, (0, e_flags, 0), "{act}");
        assert_eq!(got.locked, (0, 1023), "{act}");
    }
    assert_eq!(dead.clamp, clamp, "dead");
    assert_eq!(respawned.clamp, [0.0; 4], "respawned");
    // The free gun droops to rest.
    assert_eq!(respawned.barrel, (-51.0, 0.0), "respawned");
    assert_eq!(
        fire,
        [
            (true, 50, 150, 2, true, 1),
            (true, 50, 150, 2, true, 2),
            (true, 50, 150, 2, true, 3),
            (false, 0, 150, 1, false, 3),
        ]
    );

    // The arcs a script gives the gun, a negative one 0 (0x80c5940, 0x80c58c8, 0x80c59ba, 0x80c5a32).
    run.level().set_view_pos(slot, BEHIND, [0.0; 3]);
    let recv = Some(vcod_gsc::Target::Entity(run.gun()));
    for (name, degrees) in [
        ("settoparc", 5.0),
        ("setbottomarc", -3.0),
        ("setleftarc", 7.0),
        ("setrightarc", 9.0),
    ] {
        let arc = BuiltinSet::cod4().get(name).unwrap();
        let args = [Value::Float(degrees)];
        (run.level().rt).with_host(|h, cx| arc(h, cx, recv, &args).unwrap());
    }
    run.tick();
    run.tick();
    mount(&mut run);
    for (look, aim) in [
        ([-40.0, 0.0], [-5.0, 0.0]),
        ([40.0, 0.0], [0.0, 0.0]),
        ([0.0, 40.0], [0.0, 7.0]),
        ([0.0, -40.0], [0.0, -9.0]),
    ] {
        run.think(slot, look, 0);
        run.tick();
        let gun = run.gun();
        let barrel = run.level().rt.host.turrets[&gun].angles2;
        let off = (0..2).map(|k| (barrel[k] - aim[k]).abs());
        assert!(
            off.fold(0.0, f32::max) < 0.001,
            "looking {look:?}: {barrel:?}"
        );
    }

    // His hit boxes stand by the rows the placement weighted, on the gun and in the fade off it
    // (cod4-player-anims.md 6.2).
    let legs = |run: &mut Run| {
        let [(_, legs), _] = run.level().player_leaves_for_test(slot).unwrap();
        let rows = legs.iter().find_map(|n| match n {
            LeafTree::Node(w, _) => Some((*w, n.leaves().into_iter().cloned().collect())),
            LeafTree::Leaf(_) => None,
        });
        rows as Option<(f32, Vec<Leaf>)>
    };
    let clips = |l: &[Leaf]| -> Vec<_> { l.iter().map(|l| (l.clip.clone(), l.weight)).collect() };
    let step = |run: &mut Run, buttons: u32| {
        run.think(slot, [40.0, 0.0], buttons);
        run.tick();
    };
    (0..8).for_each(|_| step(&mut run, 0));
    let (on, rows) = legs(&mut run).expect("rows on the gun");
    for buttons in [0x8, 0, 0] {
        step(&mut run, buttons);
    }
    assert_eq!(run.level().manned_gun(slot), None);
    let (off, left) = legs(&mut run).expect("rows in the fade");
    assert_eq!((on, clips(&left)), (1.0, clips(&rows)));
    assert!(off > 0.0 && off < 1.0, "{off}");
}

/// Retail lets go before `ClientSpawn` places him (0x80a7b8c..0x80a7ecf) and clears the client
/// (0x80a7cc9); a freed gun lets its gunner go in the call (0x80b8b8c).
#[test]
fn a_gunner_lets_go_at_his_respawn_and_when_a_script_deletes_the_gun() {
    let Some(mut run) = Run::backlot(2) else {
        return;
    };
    let slot = run.slots[1];
    let mount = |run: &mut Run| {
        run.level().set_view_pos(slot, BEHIND, [0.0; 3]);
        run.tick();
        run.tick();
        for press in 0..10 {
            run.think(slot, [0.0, 0.0], [0x8, 0][press % 2]);
            run.tick();
            if run.level().manned_gun(slot).is_some() {
                break;
            }
        }
        assert!(run.level().manned_gun(slot).is_some());
    };
    mount(&mut run);
    let gun = run.gun();
    let level = run.level();
    let p = level.players[slot].as_mut().unwrap();
    (p.old_velocity, p.use_hold) = ([190.0, 0.0], Some((gun, 0)));
    level.rt.host.cod4_mut().clients[slot].velocity = [190.0, 0.0, 0.0];
    level.combat.bodies[slot].life.gun_angles = [9.0, 9.0];
    level
        .start_player_script(slot, "maps/mp/gametypes/_globallogic", "spawnplayer", &[])
        .unwrap();
    run.tick();
    let level = run.level();
    assert_eq!(level.manned_gun(slot), None);
    let named =
        level.entities()[&gun.0].0[vcod_cod4::es_word!(super::turret::ET_MG42, "otherEntityNum")];
    assert_eq!(named, slot as u32, "the gun names its last gunner");
    let ps = level.pm_state(slot).unwrap();
    assert_eq!(ps.e_flags & vcod_cod4::pmove::ef::TURRET, 0);
    let spot = Vec3::new(-770.0, 68.0, 259.125);
    assert!(ps.origin.distance(spot) > 100.0, "{:?}", ps.origin);
    let p = level.players[slot].as_ref().unwrap();
    assert_eq!(p.old_velocity, [0.0; 2], "the last life's oldVelocity");
    assert_eq!(p.use_hold, None, "the last life's use target");
    let mirrored = level.rt.host.cod4().clients[slot].velocity;
    assert_eq!(mirrored, [0.0; 3], "the last life's getVelocity");
    let kept = level.combat.bodies[slot].life.gun_angles;
    assert_ne!(kept, [9.0; 2], "the last life's gun angles");

    mount(&mut run);
    let rt = &mut run.level().rt;
    let rec = &rt.host.turrets[&gun];
    let (weapon, model) = (rec.weapon.clone(), rec.model.clone());
    let (at, _) = rt.link_anchor(gun).unwrap();
    // `delete()` less its `death` notify.
    crate::game::builtins::entity::unlink_and_free(&mut run.level().rt.host, gun);
    run.tick();
    let level = run.level();
    let ps = level.pm_state(slot).unwrap();
    assert_eq!(ps.e_flags & vcod_cod4::pmove::ef::TURRET, 0, "deleted gun");
    let locked = level.players[slot].as_ref().unwrap();
    assert_eq!(locked.ps.word(ps!("viewlocked")), 0, "deleted gun");
    for _ in 0..5 {
        run.think_moving(slot, [0.0, 180.0], 0, 127);
        run.tick();
    }
    let walked = run.level().pm_state(slot).unwrap().origin;
    assert!(walked.distance(ps.origin) > 10.0, "{walked:?}");

    // A script's gun in its place, with no spawn keys (0x80c0f52).
    let rt = &mut run.level().rt;
    rt.install_for_test(&format!(
        "spawned() {{ level.gun = spawnTurret(\"misc_turret\", ({}, {}, {}), \"{weapon}\"); \
         level.gun setModel(\"{model}\"); }}\n\
         other() {{ spawnTurret(\"misc_turret\", (0, 0, 0), \"m16_gl_mp\"); }}\n",
        at[0], at[1], at[2],
    ));
    let me = rt.client_entity(slot).unwrap();
    rt.start_thread_for_test(me, "spawned");
    let Value::Entity(gun) = rt.level_field("gun") else {
        panic!("no gun: {:?}", rt.aborts());
    };
    assert_eq!(rt.aborts(), Vec::<String>::new());
    mount(&mut run);
    assert_eq!(run.level().manned_gun(slot), Some(gun), "a script's gun");
    let rt = &mut run.level().rt;
    rt.start_thread_for_test(me, "other");
    let aborts = rt.aborts();
    assert!(
        aborts.last().unwrap().contains("isn't a turret"),
        "{aborts:?}"
    );
    // A weapon the level has not named gets its number in the load.
    let c4 = rt.host.cod4();
    let mut files = c4.weapon_files.keys();
    let name = files
        .find(|n| c4.table.index(n).is_none())
        .cloned()
        .unwrap();
    rt.install_for_test(&format!("precache() {{ precacheTurret(\"{name}\"); }}"));
    for (initializing, listed) in [(false, false), (true, true)] {
        rt.host.initializing = initializing;
        rt.start_thread_for_test(me, "precache");
        assert_eq!(rt.host.cod4().table.index(&name).is_some(), listed);
    }
}

/// `ClientConnect`'s clears (0x80a8453, 0x80a8492) and `G_FreeEntity`'s of a missile's owner:
/// `G_RadiusDamage` does nothing with no attacker (0x80b2f9e), a direct hit names none (0x80c2920).
#[test]
fn a_new_client_inherits_nothing_of_the_slots_last_one() {
    let Some(mut run) = Run::backlot(2) else {
        return;
    };
    let [left, stays] = run.slots[..] else {
        panic!("two bots");
    };
    let replace = |level: &mut Cod4Level| {
        level.disconnect(left);
        level.connect(left, "new", ([0.0, 0.0, 400.0], [0.0; 3]));
        level.begin(left);
    };
    let level = run.level();
    let feet = level.pm_state(stays).unwrap().origin;
    level
        .rest_grenade_for_test(left, "frag_grenade_mp", feet + Vec3::X * 40.0, 200)
        .unwrap();
    let c = &mut level.rt.host.cod4_mut().clients[left];
    assert!(c.corpse_source.is_some() && c.state.is_some() && c.death_state.is_some());
    (c.buttons, c.buttons_since, c.pm_flags) = (1, 1, vcod_cod4::pmove::pmf::LADDER);
    (c.velocity, c.view_angles) = ([190.0, 0.0, 0.0], [10.0, 20.0, 0.0]);
    level.combat.bodies[left].life.gun_angles = [9.0, 9.0];
    replace(level);
    let fresh = super::Cod4ClientState::default();
    assert!(level.rt.host.cod4().clients[left] == fresh, "a clean slot");
    assert_eq!(level.combat.bodies[left].life.gun_angles, [0.0; 2]);
    let health = |level: &Cod4Level| level.rt.client_vitals(stays).health;
    let whole = health(level);
    for _ in 0..8 {
        run.tick();
    }
    let level = run.level();
    assert!(level.rt.host.cod4().missiles.is_empty(), "the frag burst");
    assert_eq!(health(level), whole, "the frag of a client who left");

    let aim = level.pm_state(stays).unwrap().origin + Vec3::Z * 40.0;
    let from = clear_spot(level, aim);
    let rpg = level.combat.defs.iter().position(|d| d.name == "rpg_mp");
    let rpg = rpg.unwrap();
    let def = level.combat.defs[rpg].clone();
    let id = (level.rt.with_host(|h, cx| h.ents.spawn(cx).ok())).unwrap();
    let shot = RocketShot {
        owner: Attacker::Client(left),
        team: String::new(),
        start: from,
        dir: aim - from,
        gun_vel: Vec3::ZERO,
        target: None,
        target_offset: Vec3::ZERO,
    };
    let stable = BuiltinSet::cod4().get("setstablemissile").unwrap();
    let recv = level.rt.client_entity(left).map(vcod_gsc::Target::Entity);
    (level.rt).with_host(|h, cx| stable(h, cx, recv, &[Value::Int(1)]).unwrap());
    level.g_fire_rocket(id, rpg as u32, &def, shot);
    let steady = level.rt.host.cod4().missiles[0].flags;
    assert_eq!(
        steady & super::missile::FL_STEADY,
        super::missile::FL_STEADY
    );
    replace(level);
    level.rt.host.clients[stays].vitals.health = 1;
    let mut killers = Vec::new();
    for _ in 0..40 {
        run.tick();
        killers.extend(
            (run.level().rt.temp_entities())
                .filter(|(_, te)| te.event == super::combat::ev::OBITUARY)
                .map(|(_, te)| te.attacker),
        );
    }
    assert!(!killers.is_empty(), "the rocket's direct hit");
    assert!(!killers.contains(&(left as i32)), "{killers:?}");
}

#[test]
fn the_hint_picks_by_the_use_list_and_a_gunner_keeps_the_drop_hint() {
    let Some(mut run) = Run::backlot(2) else {
        return;
    };
    let (slot, dropper) = (run.slots[0], run.slots[1]);
    // A drop just behind the gunner's spot, of a weapon he does not hold: it
    // leaves the dropper's hand and lands some 50 units ahead of him.
    let behind = run.drop_gun(dropper, [BEHIND[0] - 70.0, BEHIND[1], BEHIND[2]]);
    let level = run.level();
    let w = level
        .rt
        .host
        .cod4()
        .items
        .iter()
        .find(|i| i.id.0 == behind)
        .unwrap()
        .weapon;
    let c4 = level.rt.host.cod4_mut();
    let table = std::mem::take(&mut c4.table);
    let l = &mut c4.clients[slot].loadout;
    l.take(&table, w as usize);
    c4.table = table;
    let l = &mut c4.clients[slot].loadout;
    let held = l.held().find(|&h| h != w as usize).unwrap_or(0);
    l.weapon = held;
    run.level().set_view_pos(slot, BEHIND, [0.0; 3]);
    let look = |run: &mut Run, view: [f32; 2]| {
        for _ in 0..2 {
            run.think(slot, view, 0);
            run.tick();
        }
        run.hint(slot)
    };
    let facing_gun = look(&mut run, [0.0, 0.0]);
    let facing_drop = look(&mut run, [0.0, 180.0]);
    let looking_down = look(&mut run, [60.0, 0.0]);
    let down_behind = look(&mut run, [60.0, 180.0]);
    // Its aim point hung off a brush: well clear, 0.06 off it and 0.075 behind it
    // (cod4-collision.md 3.4.1.9).
    let level = run.level();
    let eye = super::combat::view_origin(
        &level.pm_state(slot).unwrap(),
        &level.rules.bob,
        level.level_time(),
    );
    let clip = level.clip.clone().unwrap();
    // Behind him, where the gun scores behind the drop.
    let mut views = (0..96).map(|k| [(k / 8) as f32 * 5.0, 160.0 + (k % 8) as f32 * 5.0]);
    let face = views.find_map(|view| {
        let [pitch, yaw] = view;
        let to = eye + Vec3::from(crate::game::spawn::angle_forward([pitch, yaw, 0.0])) * 100.0;
        let t = clip.trace(eye, to, Vec3::ZERO, Vec3::ZERO, 0x11);
        let off = |d: f32| eye.lerp(to, t.fraction) + t.normal * (d - 0.125);
        let brush = t.fraction < 1.0 && clip.world.sees(eye, off(0.06), 0x11);
        brush.then(|| (view, [5.0, 0.06, -0.075].map(off)))
    });
    let (view, spots) = face.expect("a brush in reach");
    let by_brush = spots.map(|at| {
        let items = &mut run.level().rt.host.cod4_mut().items;
        items.iter_mut().find(|i| i.id.0 == behind).unwrap().base = at;
        look(&mut run, view).2 == behind
    });
    run.level().set_view_pos(slot, BEHIND, [0.0; 3]);
    run.tick();
    for _ in 0..10 {
        run.think(slot, [0.0, 0.0], 0x8);
        run.tick();
        if run.level().manned_gun(slot).is_some() {
            break;
        }
    }
    run.think(slot, [60.0, 180.0], 0);
    run.tick();
    let mounted = run.hint(slot);
    assert_eq!(w, 14);
    assert_eq!(facing_gun, (12, 0, GUN));
    assert_eq!(facing_drop, (18, u32::MAX, behind));
    assert_eq!(looking_down, (12, 0, GUN));
    assert_eq!(down_behind, (18, u32::MAX, behind));
    assert_eq!(by_brush, [true, true, false], "the drop by a brush");
    assert_eq!(mounted, (12, 1, 1023));
}

/// An `sd` bomb zone on mp_crash.
#[test]
fn a_bomb_zone_and_a_drop_under_one_player() {
    let Some(mut run) = Run::start("mp_crash", "sd", 3) else {
        return;
    };
    let (a, b, dropper) = (run.slots[0], run.slots[1], run.slots[2]);
    let level = run.level();
    let zone = level.rt.with_host(|h, cx| {
        let classname = cx.intern_folded("classname");
        let ids: Vec<EntId> = h.triggers.iter().map(|(id, _)| id).collect();
        let mut zones = Vec::new();
        for id in ids {
            let touch = matches!(h.get_field(cx, id, classname),
                vcod_gsc::Value::String(s) if cx.resolve(s) == "trigger_use_touch");
            if let Some(l) = h.area.last_link(id.0).filter(|_| touch) {
                zones.push((id.0, l));
            }
        }
        zones.sort_by_key(|z| z.0);
        zones.first().map(|(n, l)| {
            let mid = |k: usize| (l.absmin[k] + l.absmax[k]) * 0.5;
            (*n, [mid(0), mid(1), l.absmin[2]])
        })
    });
    let (zone, at) = zone.expect("a bomb zone");
    let eye = [at[0], at[1], at[2] + 60.0];
    let drop = run.drop_gun(dropper, eye);
    run.level().set_view_pos(
        dropper,
        [eye[0] + 2000.0, eye[1], eye[2] + 2000.0],
        [0.0; 3],
    );
    let w = run
        .level()
        .rt
        .host
        .cod4()
        .items
        .iter()
        .find(|i| i.id.0 == drop)
        .unwrap()
        .weapon;
    let mut seen = Vec::new();
    for slot in [a, b] {
        let level = run.level();
        let team = level.rt.client_team(slot).wire();
        let c4 = level.rt.host.cod4_mut();
        let table = std::mem::take(&mut c4.table);
        let l = &mut c4.clients[slot].loadout;
        l.take(&table, w as usize);
        c4.table = table;
        let l = &mut c4.clients[slot].loadout;
        let held = l.held().find(|&h| h != w as usize).unwrap_or(0);
        l.weapon = held;
        run.level().set_view_pos(slot, eye, [60.0, 0.0, 0.0]);
        for _ in 0..2 {
            run.think(slot, [60.0, 0.0], 0);
            run.tick();
        }
        seen.push((team, run.hint(slot)));
        run.level()
            .set_view_pos(slot, [eye[0] + 2000.0, eye[1], eye[2] + 2000.0], [0.0; 3]);
        run.tick();
    }
    // A `trigger_use` is taken from behind too, until it wants a look.
    let level = run.level();
    let id = level.rt.host.ents.handle(zone).unwrap();
    level.rt.with_host(|h, cx| {
        let class = cx.intern_folded("classname");
        let v = vcod_gsc::Value::String(cx.intern_exact("trigger_use"));
        vcod_gsc::Host::set_field(h, cx, id, class, v).unwrap();
    });
    let aside = [eye[0] - 60.0, eye[1], eye[2]];
    let hinted = |run: &mut Run, yaw: f32| {
        run.level().set_view_pos(a, aside, [0.0, yaw, 0.0]);
        for _ in 0..2 {
            run.think(a, [0.0, yaw], 0);
            run.tick();
        }
        run.hint(a).2 == zone
    };
    let before = [0.0, 180.0].map(|yaw| hinted(&mut run, yaw));
    let look = BuiltinSet::cod4().get("usetriggerrequirelookat");
    let recv = Some(vcod_gsc::Target::Entity(id));
    (run.level().rt).with_host(|h, cx| look.unwrap()(h, cx, recv, &[]).unwrap());
    let after = [0.0, 180.0].map(|yaw| hinted(&mut run, yaw));
    assert_eq!((before, after), ([true, true], [true, false]));
    assert_eq!(zone, 118);
    assert_eq!(seen, [(2, (1, 0, zone)), (1, (w + 4, u32::MAX, drop))]);
}

/// The retail SAW capture's impacts read `otherEntityNum` 393, the gun (cod4-effects.md 12.4).
#[test]
fn a_mounted_guns_rounds_name_it_and_hit_a_helicopter() {
    let Some(mut run) = Run::backlot(1) else {
        return;
    };
    run.sv.set_cvar("sv_clientSideBullets", "0");
    let slot = run.slots[0];
    run.level().set_view_pos(slot, BEHIND, [0.0; 3]);
    run.tick();
    run.tick();
    let view = [-40.0, 70.0];
    for _ in 0..10 {
        run.think(slot, view, 0x8);
        run.tick();
        if run.level().manned_gun(slot).is_some() {
            break;
        }
    }
    run.think(slot, view, 0);
    run.tick();
    let mut shooters = Vec::new();
    for _ in 0..3 {
        run.think(slot, view, 1);
        run.tick();
        let level = run.level();
        shooters.extend(
            level
                .rt
                .temp_entities()
                .filter(|(_, te)| te.event == super::combat::ev::BULLET_HIT)
                .map(|(_, te)| te.other),
        );
    }
    assert!(!shooters.is_empty());
    assert!(shooters.iter().all(|&s| s == GUN), "{shooters:?}");

    let level = run.level();
    let &(_, _, from, _, to) = level.combat_shots().last().unwrap();
    let wall = from.lerp(to, level.shot_trace_for_test(from, to).fraction);
    let id = helicopter(level, slot, wall, Vec3::ZERO);
    let health = |level: &Cod4Level| {
        let c4 = level.rt.host.cod4();
        c4.helis.iter().find(|h| h.id == id).unwrap().health
    };
    let before = health(level);
    for _ in 0..4 {
        run.think(slot, view, 1);
        run.tick();
    }
    let left = health(run.level());
    assert!(
        left < before,
        "a helicopter in the line: {left} of {before}"
    );
}

/// `owner`'s stock helicopter at `at` with its nose along `angles`.
fn helicopter(level: &mut Cod4Level, owner: usize, at: Vec3, angles: Vec3) -> EntId {
    let owner = level.rt.client_entity(owner).unwrap();
    let [info, model] = (level.rt).with_host(|_, cx| {
        ["cobra_mp", "vehicle_cobra_helicopter_fly"].map(|n| Value::String(cx.intern_exact(n)))
    });
    let place = [at, angles].map(|v| Value::Vector(v.to_array()));
    let args = vec![Value::Entity(owner), place[0], place[1], info, model];
    let Value::Entity(id) = call_builtin(level, "spawnhelicopter", None, args) else {
        panic!("no helicopter");
    };
    id
}

/// Open air 450 from `aim` with a clear line to it.
fn clear_spot(level: &mut Cod4Level, aim: Vec3) -> Vec3 {
    let spot = (0..64).find_map(|k| {
        let yaw = (k % 16) as f32 * 22.5_f32.to_radians();
        let up = Vec3::Z * (40.0 + 60.0 * (k / 16) as f32);
        let from = aim + Vec3::new(yaw.cos(), yaw.sin(), 0.0) * 450.0 + up;
        (level.shot_trace_for_test(from, aim).fraction >= 1.0).then_some(from)
    });
    spot.expect("no open ground round the player")
}

/// `heli_think`'s fields, which the stock callbacks read off the attacker.
fn call_in(level: &mut Cod4Level, heli: EntId, owner: usize) {
    let caller = Value::Entity(level.rt.client_entity(owner).unwrap());
    let team = level.rt.client_field(owner, "sessionteam").unwrap();
    level.rt.with_host(|h, cx| {
        let team = Value::String(cx.intern_exact(&team));
        for (name, v) in [("team", team), ("owner", caller)] {
            let field = cx.intern_folded(name);
            h.set_field(cx, heli, field, v).unwrap();
        }
    });
    (level.rt).set_level_field_for_test("chopper", Value::Entity(heli));
}

/// `Bullet_Fire` at 0x809dd74, `Weapon_RocketLauncher_Fire` at 0x809de60.
#[test]
fn a_car_stands_in_the_helicopters_line() {
    let Some(mut run) = Run::backlot(2) else {
        return;
    };
    let [owner, victim] = run.slots[..] else {
        panic!("two bots");
    };
    let (mut hurt, mut cars) = (Vec::new(), Vec::new());
    for (target, car, rocket) in [
        (victim, false, false),
        (victim, true, false),
        (owner, false, false),
        (victim, false, true),
        (owner, false, true),
    ] {
        run.level().heal_for_test(target);
        run.tick();
        let level = run.level();
        // A rocket at the feet bursts beside a body it would pass.
        let up = if rocket { 4.0 } else { 40.0 };
        let aim = level.pm_state(target).unwrap().origin + Vec3::Z * up;
        let from = clear_spot(level, aim);
        let nose = crate::game::builtins::math::vectoangles((aim - from).to_array());
        let heli = helicopter(level, owner, from, Vec3::from(nose));
        call_in(level, heli, owner);
        let car = car.then(|| {
            let at = from.lerp(aim, 0.5) - Vec3::Z * 30.0;
            let id = level.script_model_for_test(at, Vec3::Y * (nose[1] + 90.0), CAR);
            level.open_to_damage_for_test(id, 100_000);
            id
        });
        if rocket {
            let ffar =
                (level.rt).with_host(|_, cx| Value::String(cx.intern_exact("cobra_FFAR_mp")));
            call_builtin(level, "setvehweapon", Some(heli), vec![ffar]);
        }
        let before = level.rt.client_vitals(target).health;
        call_builtin(level, "fireweapon", Some(heli), Vec::new());
        let queued = level.rt.host.engine_notifies.len();
        level.run_vehicles();
        let told: Vec<Value> = (level.rt.host.engine_notifies[queued..].iter())
            .filter(|(e, name, _)| Some(*e) == car && *name == "damage")
            .map(|(_, _, args)| args[1])
            .collect();
        if rocket {
            assert_eq!(level.rt.host.cod4().missiles.len(), 1, "a rocket flies");
            for _ in 0..40 {
                run.tick();
            }
            assert!(run.level().rt.host.cod4().missiles.is_empty(), "it burst");
        }
        let level = run.level();
        hurt.push(before - level.rt.client_vitals(target).health);
        cars.push(told == car.map(|_| Value::Entity(heli)).as_slice());
        level.rt.host.free_entity(heli);
        run.tick();
    }
    let [open, behind, own, rocket, own_rocket] = hurt[..] else {
        unreachable!()
    };
    assert!(open > 0, "a player in the open: {hurt:?}");
    assert!(behind < open, "a player behind the car: {hurt:?}");
    assert!(rocket > 0, "a rocket at a player: {hurt:?}");
    assert_eq!((own, own_rocket), (0, 0), "the owner in war: {hurt:?}");
    assert_eq!(cars, [true; 5], "the car's damage names the helicopter");
}

/// `Callback_PlayerKilled` turns the vehicle into its `.owner`; the killcam rides the vehicle.
#[test]
fn a_helicopters_kill_is_its_owners() {
    let Some(mut run) = Run::backlot(2) else {
        return;
    };
    let [owner, victim] = run.slots[..] else {
        panic!("two bots");
    };
    let level = run.level();
    let chest = level.pm_state(victim).unwrap().origin + Vec3::Z * 40.0;
    let from = clear_spot(level, chest);
    let nose = crate::game::builtins::math::vectoangles((chest - from).to_array());
    let heli = helicopter(level, owner, from, Vec3::from(nose));
    call_in(level, heli, owner);
    level.rt.host.clients[victim].vitals.health = 1;
    let scored = level.hit_count();
    call_builtin(level, "fireweapon", Some(heli), Vec::new());
    level.run_vehicles();
    let hits: Vec<(usize, usize)> = level.hits_since(scored).map(|h| (h.0, h.1)).collect();
    assert_eq!(
        hits,
        [(owner, victim)],
        "whom the bots take for the shooter"
    );
    let obituaries: Vec<(u32, i32)> = (level.rt.temp_entities())
        .filter(|(_, te)| te.event == super::combat::ev::OBITUARY)
        .map(|(_, te)| (te.other, te.attacker))
        .collect();
    assert_eq!(obituaries, [(victim as u32, owner as i32)]);
    let kills = level.rt.client_field(owner, "kills");
    assert_eq!(kills.as_deref(), Some("1"));
    let mut cam = (None, None);
    for _ in 0..100 {
        run.tick();
        let rt = &mut run.level().rt;
        cam = (
            rt.client_field(victim, "spectatorclient"),
            rt.client_field(victim, "killcamentity"),
        );
        if cam.0.as_deref() != Some("-1") {
            break;
        }
    }
    assert_eq!(cam, (Some(owner.to_string()), Some(heli.0.to_string())));
}

/// Two manned frames of a gdb log of `G_PlayerTurretPositionAndBlend` on retail (cod4-gsc.md
/// 9.2.2).
#[test]
fn the_gunner_is_placed_to_the_bit_as_1_7_places_him() {
    use super::turret_place as tp;
    /// `crouchSAWgunner_aim`'s legs anim.
    const LEGS: i32 = 0x35;
    let Some(mut run) = Run::backlot(1) else {
        return;
    };
    let id = run.gun();
    let level = run.level();
    let rec = level.rt.host.turrets.get(&id).unwrap();
    let (model, inc) = (rec.model.clone(), rec.def.anim_hor_rotate_inc);
    let c4 = level.rt.host.cod4();
    let skel = c4.model_rigs[&model].skel.clone().unwrap();
    let names = c4.model_bones[&model].clone();
    let src = level.combat.src.clone().unwrap();
    let set = level.combat.anims().unwrap();
    let anims = set.anims.clone();
    let rows = tp::turret_rows(&anims, |n| set.clip(&*src, n), LEGS).unwrap();
    let v = |b: [u32; 3]| Vec3::from_array(b.map(f32::from_bits));
    // cod4-gsc.md 9.2.3.
    let vectors = include_str!("../../../../cod4/tests/fixtures/gunner_place/client-vectors.txt");
    let full = vcod_cod4::gunner_place::turret_rows(&anims, |n| set.clip(&*src, n), LEGS).unwrap();
    let leaves: Vec<String> = full
        .iter()
        .enumerate()
        .flat_map(|(r, row)| {
            row.iter().enumerate().map(move |(c, l)| {
                let w = [l.trans.x, l.trans.y, l.trans.z, l.rot[0], l.rot[1]];
                let w: Vec<String> = w.iter().map(|x| format!("{:08x}", x.to_bits())).collect();
                format!("leaf {r} {c} {}", w.join(" "))
            })
        })
        .collect();
    let fixture: Vec<&str> = vectors.lines().filter(|l| l.starts_with("leaf ")).collect();
    assert_eq!(leaves, fixture);
    assert!(vectors.contains(&format!("inc {:08x}", inc.to_bits())));
    let gun = Vec3::new(-720.0, 68.0, 290.0);
    let axis = tp::angles_to_axis([0.0; 3]);
    for (yaw, from, to) in [
        (
            0xc043_7801,
            [0xc43c_7590, 0x4297_9f3b, 0x4381_1000],
            [0xc43c_484b, 0x429a_4c49, 0x4381_1000],
        ),
        (
            0xc228_0bfc,
            [0xc438_b4e7, 0x42c7_62b1, 0x4381_1000],
            [0xc438_c172, 0x42c7_066f, 0x4381_1000],
        ),
    ] {
        let tag = tp::tag_weapon(&skel, &names, [0.0, f32::from_bits(yaw), 0.0]).unwrap();
        let (at, _) = tp::place(&axis, gun, &tag, v(from), &rows, inc).unwrap();
        assert_eq!(at.to_array().map(f32::to_bits), to, "barrel yaw {yaw:#x}");
    }
}

/// `_oldschool.gsc`'s `trackPickup` on mp_crash's AK47: it waits for the item's `trigger` with the
/// taker and the gun he gave up, then spawns another where it hung.
#[test]
fn an_old_school_gun_is_swapped_for_and_comes_back() {
    const AT: Vec3 = Vec3::new(-618.0, 1308.0, 275.1);
    let sets = [
        ("scr_oldschool", "1"),
        ("scr_os_pickupweaponrespawntime", "1"),
    ];
    let Some(mut run) = Run::start_with("mp_crash", "war", 1, &sets) else {
        return;
    };
    let slot = run.slots[0];
    let level = run.level();
    let ak = level.rt.host.cod4().table.index("ak47_mp").unwrap() as u32;
    let hangs = |run: &mut Run| {
        let items = &run.level().rt.host.cod4().items;
        let at = |i: &&super::combat::Item4| i.weapon == ak && i.origin == AT && i.resting();
        items.iter().find(at).map(|i| (i.id, i.clip, i.stock))
    };
    let (first, clip, stock) = hangs(&mut run).expect("the map's AK47");
    assert_eq!((clip, stock), (30, 60), "`setPickupStartAmmo`");
    run.level()
        .set_view_pos(slot, (AT + Vec3::Z * 40.0).into(), [0.0; 3]);
    run.tick();
    for _ in 0..40 {
        run.think(slot, [0.0, 0.0], 0x8);
        run.tick();
        if run.level().pm_state(slot).unwrap().has_weapon(ak) {
            break;
        }
    }
    assert!(run.level().pm_state(slot).unwrap().has_weapon(ak), "taken");
    assert!(hangs(&mut run).is_none());
    run.level()
        .set_view_pos(slot, [1400.0, -2200.0, 150.0], [0.0; 3]);
    for _ in 0..30 {
        run.tick();
    }
    let (second, ..) = hangs(&mut run).expect("it is back");
    assert_ne!(first, second);
    let aborts = run.level().rt.aborts();
    assert!(aborts.is_empty(), "{aborts:?}");
}
