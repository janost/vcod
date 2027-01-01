//! The map cycle in process (cod2-map-cycle.md): two vcod CoD2 clients follow
//! the console's four level commands, a `tdm` time limit to the next map and an
//! `sd` round's `map_restart(true)`.

use std::net::SocketAddr;
use std::rc::Rc;
use std::time::{Duration, Instant};

use glam::Vec3;
use vcod_cod2::net::oob::{self, Reply};
use vcod_cod2::net::{Client, latin1};
use vcod_common::pk3::Pk3Fs;

use super::*;

struct Player {
    addr: SocketAddr,
    cl: Client,
    team: &'static str,
    /// The cmd's buttons.
    buttons: i32,
    /// Every server command and OOB line, in arrival order, gamestates as
    /// `gamestate <serverid>`.
    log: Vec<String>,
    /// Frames a new map's gamestate keeps the client busy loading: it
    /// sends nothing and reads nothing.
    load_frames: usize,
    /// Frames left of the current load.
    loading: usize,
}

struct Rig {
    sv: Cod2Server,
    fs: Rc<Pk3Fs>,
    now: Instant,
    players: Vec<Player>,
}

impl Rig {
    fn new(map: &str, gametype: &str, set: &[(&str, &str)]) -> Option<Rig> {
        Rig::with_slots(map, gametype, set, 4)
    }

    /// [`Rig::new`] with `slots` client slots.
    fn with_slots(map: &str, gametype: &str, set: &[(&str, &str)], slots: usize) -> Option<Rig> {
        let fs = Rc::new(vcod_common::testing::cod2_fs()?);
        let now = Instant::now();
        let mut cfg = super::tests::cfg(map);
        cfg.gametype = gametype.into();
        cfg.max_clients = slots;
        let mut sv = Cod2Server::new(cfg, 7, now);
        sv.exec_default_cfg(&*fs);
        sv.set_cvar("sv_pure", "0");
        for (k, v) in set {
            sv.set_cvar(k, v);
        }
        sv.load(Some(fs.clone())).unwrap();
        let mut rig = Rig {
            sv,
            fs,
            now,
            players: Vec::new(),
        };
        for (i, team) in ["allies", "axis"].into_iter().enumerate() {
            let addr = SocketAddr::from(([127, 0, 0, 1], 28961 + i as u16));
            rig.sv.handle_packet(addr, &oob::getchallenge(None), now);
            let out = rig.sv.take_outgoing();
            let Reply::Challenge(c) = oob::parse_reply(oob::payload(&out[0].1).unwrap()) else {
                panic!("no challenge");
            };
            let qport = 4660 + i as u16;
            let ui = format!("\\name\\p{i}\\rate\\25000\\snaps\\20");
            rig.sv
                .handle_packet(addr, &oob::connect(&ui, c, qport), now);
            rig.sv.take_outgoing();
            rig.players.push(Player {
                addr,
                cl: Client::new(qport, c),
                team,
                buttons: 0,
                log: Vec::new(),
                load_frames: 0,
                loading: 0,
            });
        }
        Some(rig)
    }

    /// `secs` of frames: a cmd a frame from each client, the script menus
    /// answered (serverinfo closed, the team, the class's rifle).
    fn run(&mut self, secs: f32) {
        for _ in 0..(secs * 20.0) as usize {
            for p in self.players.iter_mut() {
                if p.loading > 0 {
                    p.loading -= 1;
                    continue;
                }
                let pkt = if p.cl.parser.gamestate.is_some() {
                    let base = p.cl.parser.snapshot().map_or(0, |s| s.server_time.raw());
                    let mut cmd = p.cl.idle_cmd(base + FRAME_MS);
                    cmd.buttons = p.buttons;
                    p.cl.build_packets(&[cmd]).unwrap().concat()
                } else {
                    p.cl.build_packets(&[]).unwrap().concat()
                };
                self.sv.handle_packet(p.addr, &pkt, self.now);
            }
            self.now += Duration::from_millis(FRAME_MS as u64);
            self.sv.drain_console();
            self.sv.tick_frames(self.now, 1);
            for (to, pkt) in self.sv.take_outgoing() {
                assert_ne!(to.port(), 0, "a packet to a bot");
                let Some(p) = self.players.iter_mut().find(|p| p.addr == to) else {
                    continue;
                };
                if p.loading > 0 {
                    continue;
                }
                if let Some(pl) = oob::payload(&pkt) {
                    p.log.push(format!("oob {}", latin1(pl).replace('\n', " ")));
                    continue;
                }
                let parsed = p.cl.receive(&pkt).expect("a message that parses");
                let Some(parsed) = parsed else { continue };
                if parsed.gamestate {
                    // vcod's client loads the map off a new gamestate.
                    if p.log.iter().any(|l| l.starts_with("gamestate ")) {
                        p.loading = p.load_frames;
                    }
                    let gs = p.cl.parser.gamestate.as_ref().unwrap();
                    p.log.push(format!("gamestate {}", p.cl.server_id()));
                    let map = vcod_common::net::info_value_for_key(gs.configstring(0), "mapname")
                        .unwrap_or("")
                        .to_string();
                    let si = gs.configstring(1).to_string();
                    self.fs.clear_references();
                    self.fs.touch(&format!("maps/mp/{map}.d3dbsp"));
                    let feed = gs.checksum_feed;
                    let cp = vcod_cod2::net::pure::pure_command(&self.fs, feed, &si);
                    p.cl.add_reliable(&cp);
                }
                for (_, text) in &parsed.commands {
                    let text = latin1(text);
                    p.log.push(text.clone());
                    // `CL_SystemInfoChanged`: a `fast_restart`'s new id.
                    if let Some(si) = text.strip_prefix("d 1 ") {
                        p.cl.set_systeminfo(si);
                    }
                    if let Some(n) = text.strip_prefix("t ") {
                        let n: u16 = n.trim().parse().unwrap();
                        let gs = p.cl.parser.gamestate.as_ref().unwrap();
                        let menu = gs.configstring(1246 + n).to_string();
                        let reply = if menu.starts_with("serverinfo_") {
                            "close"
                        } else if menu.starts_with("team_") {
                            p.team
                        } else {
                            match menu.strip_prefix("weapon_") {
                                Some("german") => "kar98k_mp",
                                Some("british") => "enfield_mp",
                                Some("american") => "m1garand_mp",
                                Some(_) => "mosin_nagant_mp",
                                None => continue,
                            }
                        };
                        let mr = format!("mr {} {n} {reply}", p.cl.server_id());
                        p.cl.add_reliable(&mr);
                    }
                }
            }
        }
    }

    /// Puts `slot`'s body on the floor under `at` (the first spot of a few
    /// around it the body fits), still, as a `setOrigin` would.
    fn teleport(&mut self, slot: usize, at: Vec3) {
        let game = self.sv.game.level.as_mut().unwrap();
        let (mins, maxs) = (Vec3::new(-15.0, -15.0, 0.0), Vec3::new(15.0, 15.0, 70.0));
        let spot = [
            (0.0, 0.0),
            (24.0, 0.0),
            (-24.0, 0.0),
            (0.0, 24.0),
            (0.0, -24.0),
            (-40.0, 0.0),
            (0.0, 40.0),
            (0.0, -40.0),
        ]
        .into_iter()
        .find_map(|(x, y)| {
            let top = at + Vec3::new(x, y, 64.0);
            let tr = game
                .world
                .collision
                .box_trace(top, top - Vec3::Z * 320.0, mins, maxs);
            (!tr.startsolid && tr.fraction < 1.0).then_some(tr.endpos + Vec3::Z * 0.125)
        })
        .expect("a floor under the spot");
        let ps = &mut game.players[slot].as_mut().unwrap().ps;
        ps.origin = spot;
        ps.velocity = Vec3::ZERO;
    }

    /// Every use trigger's (team byte, box centre, entity), in entity
    /// order.
    fn use_triggers(&mut self) -> Vec<(u8, Vec3, vcod_gsc::EntId)> {
        let game = self.sv.game.level.as_mut().unwrap();
        game.rt.with_host(|host, cx| {
            let origin = cx.intern_folded("origin");
            let rows: Vec<_> = host
                .triggers
                .iter()
                .filter(|(_, t)| t.kind == crate::game::trigger::TriggerKind::Use)
                .map(|(id, t)| (id, *t))
                .collect();
            rows.into_iter()
                .map(|(id, t)| {
                    let o = match vcod_gsc::Host::get_field(host, cx, id, origin) {
                        vcod_gsc::Value::Vector(v) => Vec3::from(v),
                        _ => Vec3::ZERO,
                    };
                    let c = o + (Vec3::from(t.shape.mins) + Vec3::from(t.shape.maxs)) * 0.5;
                    (t.team, c, id)
                })
                .collect()
        })
    }

    /// The box centre of the trigger named `targetname`.
    fn trigger_named(&mut self, targetname: &str) -> Vec3 {
        let game = self.sv.game.level.as_mut().unwrap();
        game.rt.with_host(|host, cx| {
            let (origin, name) = (cx.intern_folded("origin"), cx.intern_folded("targetname"));
            let rows: Vec<_> = host.triggers.iter().map(|(id, t)| (id, *t)).collect();
            rows.into_iter()
                .find_map(|(id, t)| {
                    let n = match vcod_gsc::Host::get_field(host, cx, id, name) {
                        vcod_gsc::Value::String(s) => cx.resolve(s).to_string(),
                        _ => return None,
                    };
                    if n != targetname {
                        return None;
                    }
                    let o = match vcod_gsc::Host::get_field(host, cx, id, origin) {
                        vcod_gsc::Value::Vector(v) => Vec3::from(v),
                        _ => Vec3::ZERO,
                    };
                    Some(o + (Vec3::from(t.shape.mins) + Vec3::from(t.shape.maxs)) * 0.5)
                })
                .unwrap_or_else(|| panic!("no trigger {targetname}"))
        })
    }

    fn team_scores(&self) -> [i32; 2] {
        self.sv.game.level.as_ref().unwrap().rt.host.team_scores
    }

    fn level_str(&mut self, name: &str) -> String {
        let game = self.sv.game.level.as_mut().unwrap();
        game.rt.level_field_str(name)
    }

    /// A script freezes client 0 and puts his gun away, and the word its
    /// next snapshot carries for both.
    fn hold(&mut self) -> i32 {
        let rt = &mut self.sv.game.level.as_mut().unwrap().rt;
        rt.install_for_test("hold() { self freezeControls(true); self disableWeapon(); }\n");
        let me = rt.client_entity(0).unwrap();
        rt.start_thread_for_test(me, "hold");
        self.run(0.2);
        self.held()
    }

    /// Client 0's frozen and weapons-disabled bits, as he is sent them.
    fn held(&self) -> i32 {
        let ps = &self.players[0].cl.parser.snapshot().unwrap().ps;
        ps.i32("pm_flags") & 0x400_8000
    }

    fn console(&mut self, line: &str) {
        for p in &mut self.players {
            p.log.push(format!("-- {line}"));
        }
        self.sv.push_console(line);
    }

    /// Both clients in the world and playing, on the server's id.
    fn assert_playing(&self, what: &str) {
        let game = self.sv.game.level.as_ref().unwrap();
        for (i, p) in self.players.iter().enumerate() {
            assert!(
                game.playing(i),
                "{what}: client {i} not playing\n{:#?}",
                &p.log[p.log.len().saturating_sub(60)..]
            );
            assert_eq!(
                i32::from(p.cl.server_id()),
                self.sv.server_id(),
                "{what}: client {i}"
            );
            let snap = p.cl.parser.snapshot().unwrap();
            assert_eq!(snap.ps.i32("pm_type"), 0, "{what}: client {i}");
        }
        let aborts: Vec<_> = game
            .rt
            .aborts()
            .into_iter()
            .filter(|a| !a.starts_with("maps/mp/_fx::soundfx:"))
            .collect();
        assert!(aborts.is_empty(), "{what}: {}", aborts.join("\n"));
    }

    /// Every bot in `slots` in the world and playing.
    fn bots_playing(&mut self, slots: &[usize], what: &str) {
        let game = self.sv.game.level.as_mut().unwrap();
        for &slot in slots {
            let state = game.rt.client_field(slot, "sessionstate");
            assert!(game.playing(slot), "{what}: bot {slot} {state:?}");
        }
    }

    /// Client 0's log since the last `-- <line>` marker.
    fn since(&self, line: &str) -> Vec<String> {
        let log = &self.players[0].log;
        let at = log
            .iter()
            .rposition(|l| *l == format!("-- {line}"))
            .expect("the marker");
        log[at + 1..].to_vec()
    }
}

fn pos(log: &[String], what: &str) -> usize {
    log.iter()
        .position(|l| l == what || l.starts_with(&format!("{what} ")))
        .unwrap_or_else(|| panic!("no {what:?} in {log:#?}"))
}

/// cod11-map-cycle.md 11; the second player holds the trigger.
#[test]
fn an_idle_cod2_player_is_warned_then_dropped() {
    let Some(mut rig) = Rig::new("mp_toujane", "dm", &[("g_inactivity", "12")]) else {
        return;
    };
    rig.players[1].buttons = 1;
    let (mut warned, mut dropped) = (None, None);
    for at in 0..30 * 20 {
        rig.run(0.05);
        let log = &rig.players[0].log;
        let says = |line: &str| log.iter().any(|l| l == line).then_some(at);
        warned = warned.or_else(|| says("c \"GAME_INACTIVEDROPWARNING\""));
        dropped = dropped.or_else(|| says("w \"GAME_DROPPEDFORINACTIVITY\""));
    }
    let (warned, dropped) = (warned.expect("no warning"), dropped.expect("no drop"));
    assert_eq!(dropped - warned, 10 * 20, "{warned} {dropped}");
    let log = &rig.players[1].log;
    assert!(!log.iter().any(|l| l.contains("DROPWARNING")), "{log:#?}");
    assert_eq!(rig.sv.client_count(), 1);
}

/// cod2-protocol.md 3.4.3: dm sets `auto_change`, sd `manual_change`, which
/// holds a name until the next level.
#[test]
fn a_cod2_rename_reaches_every_reader_or_none() {
    for (gametype, held) in [("dm", false), ("sd", true)] {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().display().to_string();
        let sets = [("fs_homepath", home.as_str()), ("g_logSync", "1")];
        let Some(mut rig) = Rig::new("mp_toujane", gametype, &sets) else {
            return;
        };
        // Past sd's match start, whose restart connects everybody again.
        rig.run(12.0);
        let rename = |rig: &mut Rig, name: &str| {
            let ui = format!("userinfo \"\\name\\{name}\\rate\\25000\\snaps\\20\"");
            rig.players[0].cl.add_reliable(&ui);
            rig.run(1.0);
            rig.players[0].cl.add_reliable("say hello");
            rig.run(1.0);
        };
        rename(&mut rig, "x\nsay;1;0");
        let status = rig.sv.svc_status("x");
        assert!(status.contains(" \"xsay;1;0\"\n"), "{status}");
        assert_eq!(status.lines().count(), 4, "{status}");
        rename(&mut rig, "  Bob");
        let (name, other) = if held { ("p0", "Bob") } else { ("Bob", "p0") };
        assert_eq!(rig.sv.client_states()[0].name(), name, "{gametype}");
        for (who, found) in [(other, false), (name, true)] {
            rig.players[1].log.clear();
            let vote = format!("callvote kick {who}");
            rig.players[1].cl.add_reliable(&vote);
            rig.run(0.5);
            let log = &rig.players[1].log;
            let refused = log.iter().any(|l| l.contains("GAME_CLIENTNOTONSERVER"));
            assert_ne!(refused, found, "{gametype} {who}: {log:#?}");
        }
        rig.console("map_restart");
        rig.run(3.0);
        assert_eq!(rig.sv.client_states()[0].name(), "Bob");
        let log = std::fs::read_to_string(tmp.path().join("main/games_mp.log")).unwrap();
        let lines: Vec<&str> = log.lines().map(|l| &l[7..]).collect();
        let has = |l: &str| lines.contains(&l);
        assert!(has("J;0;0;p0") && has("J;0;0;Bob"), "{log}");
        assert!(has(&format!("say;0;0;{name};hello")), "{log}");
        assert!(!lines.iter().any(|l| l.starts_with("say;1")), "{log}");
    }
}

/// `fast_restart` sends `B` and the new id as `d 1`; the others `loadingnewmap`
/// and a gamestate under an id 16 higher. The ids walk as retail's did.
#[test]
fn the_console_cycles_the_level_and_the_clients_follow() {
    let Some(mut rig) = Rig::new("mp_toujane", "dm", &[]) else {
        return;
    };
    // A dedicated server keeps nothing of the map that only a renderer reads.
    let world = &rig.sv.game.level.as_ref().unwrap().carried_parts().world;
    assert!(world.lightmap_basis.is_empty() && world.verts.is_empty());
    rig.run(4.0);
    rig.assert_playing("joined");
    assert_eq!(rig.sv.server_id(), 16);
    assert_eq!(rig.hold(), 0x400_8000);
    let time = rig.sv.time_ms();

    rig.console("fast_restart");
    rig.run(3.0);
    rig.assert_playing("fast_restart");
    assert_eq!(rig.held(), 0, "a restart frees him");
    assert_eq!(rig.sv.server_id(), 17);
    // Three 100 ms frames on top of the 60 a 3 s run steps.
    assert_eq!(rig.sv.time_ms(), time + 3000 + 300);
    let log = rig.since("fast_restart");
    assert!(!log.iter().any(|l| l.starts_with("gamestate")), "{log:#?}");
    let b = pos(&log, "B");
    let d1 = log
        .iter()
        .position(|l| l.starts_with("d 1 ") && l.contains("\\sv_serverid\\17"))
        .expect("d 1");
    assert!(b < d1, "{log:#?}");

    assert_eq!(rig.hold(), 0x400_8000);
    rig.console("map_restart");
    rig.run(3.0);
    rig.assert_playing("map_restart");
    assert_eq!(rig.held(), 0, "a restart frees him");
    assert_eq!(rig.sv.server_id(), 33);
    let log = rig.since("map_restart");
    assert_eq!(log[0], "oob loadingnewmap mp_toujane dm", "{log:#?}");
    assert!(pos(&log, "gamestate 33") > 0);

    rig.console("map mp_carentan");
    rig.run(3.0);
    rig.assert_playing("map mp_carentan");
    assert_eq!(rig.sv.server_id(), 49);
    assert_eq!(rig.sv.game.cfg.map, "mp_carentan");
    let log = rig.since("map mp_carentan");
    assert_eq!(log[0], "oob loadingnewmap mp_carentan dm");

    rig.console("sv_mapRotation \"gametype tdm map mp_toujane\"");
    rig.console("map_rotate");
    rig.run(3.0);
    rig.assert_playing("map_rotate");
    assert_eq!(rig.sv.server_id(), 65);
    assert_eq!(
        (
            rig.sv.game.cfg.map.as_str(),
            rig.sv.game.cfg.gametype.as_str()
        ),
        ("mp_toujane", "tdm")
    );
    let log = rig.since("map_rotate");
    assert_eq!(log[0], "oob loadingnewmap mp_toujane tdm");
    for p in &rig.players {
        assert_eq!(
            p.log.iter().filter(|l| l.starts_with("gamestate")).count(),
            4
        );
    }
}

/// `endMap`, the intermission, `exitLevel(false)` 10 s later, `map_rotate`.
#[test]
fn a_tdm_time_limit_ends_in_the_next_map_of_the_rotation() {
    let Some(mut rig) = Rig::new(
        "mp_toujane",
        "tdm",
        &[
            ("scr_tdm_timelimit", "0.25"),
            ("sv_mapRotation", "gametype dm map mp_carentan"),
        ],
    ) else {
        return;
    };
    rig.run(4.0);
    rig.assert_playing("joined");
    rig.run(13.0);
    let game = rig.sv.game.level.as_mut().unwrap();
    assert_eq!(game.rt.level_field_str("mapended"), "1");
    assert_eq!(
        game.rt.client_field(0, "sessionstate").as_deref(),
        Some("intermission")
    );
    rig.run(12.0);
    assert_eq!(
        (
            rig.sv.game.cfg.map.as_str(),
            rig.sv.game.cfg.gametype.as_str()
        ),
        ("mp_carentan", "dm")
    );
    rig.run(4.0);
    rig.assert_playing("next map");
    let log = &rig.players[0].log;
    assert!(log.iter().any(|l| l == "oob loadingnewmap mp_carentan dm"));
}

/// `savePersist` 1 and no gamestate; both clients and two bots keep their team
/// through `pers[]`, an admin's `fast_restart` in the same frame or not.
#[test]
fn an_sd_match_start_restarts_in_place_with_n() {
    let Some(mut rig) = Rig::new("mp_toujane", "sd", &[]) else {
        return;
    };
    let bots = rig.sv.add_peaceful_bots(2);
    rig.run(4.0);
    rig.assert_playing("joined");
    let id = rig.sv.server_id();
    let mut both = 0;
    for _ in 0..12 * 20 {
        rig.run(0.05);
        if rig.sv.core.console.iter().any(|l| l == "fast_restart") {
            rig.sv.push_console("fast_restart");
            both += 1;
        }
    }
    assert_eq!(both, 1, "the script's own restart");
    let log = &rig.players[0].log;
    assert!(log.iter().any(|l| l == "n"), "{log:#?}");
    assert!(!log.iter().any(|l| l == "B"));
    assert_eq!(rig.sv.server_id(), id + 1);
    rig.run(4.0);
    rig.assert_playing("round");
    rig.bots_playing(&bots, "round");
    let game = rig.sv.game.level.as_mut().unwrap();
    assert_eq!(
        game.rt.client_field(0, "sessionteam").as_deref(),
        Some("allies")
    );
    assert_eq!(
        game.rt.client_field(1, "sessionteam").as_deref(),
        Some("axis")
    );
}

/// `trigger_use_touch` with `setTeamForTrigger`: five seconds to plant, ten to
/// defuse, and the round ends in a `map_restart(true)`.
#[test]
fn an_sd_bomb_is_planted_and_defused() {
    let Some(mut rig) = Rig::new("mp_toujane", "sd", &[]) else {
        return;
    };
    rig.run(16.0);
    rig.assert_playing("round");
    let zones: Vec<_> = rig
        .use_triggers()
        .into_iter()
        .filter(|z| z.0 != 0)
        .collect();
    assert_eq!(zones.len(), 2, "two bomb zones with the attackers' team");
    // `setTeamForTrigger`: 2 allies, 1 axis; slot 0 is allies.
    let (team, at, _) = zones[0];
    let (planter, defender) = if team == 2 { (0, 1) } else { (1, 0) };
    rig.teleport(planter, at);
    rig.run(1.0);
    rig.players[planter].buttons = 0x28;
    rig.run(2.0);
    // His gun is away on his own wire, trigger or not, until it is planted.
    let gun = |rig: &Rig| {
        let ps = &rig.players[planter].cl.parser.snapshot().unwrap().ps;
        let clips: i32 = ps.ammoclip.iter().sum();
        (ps.i32("pm_flags") & 0x400_0000, ps.i32("weapon"), clips)
    };
    let away = gun(&rig);
    assert_eq!((away.0, away.1), (0x400_0000, 0));
    rig.players[planter].buttons = 0x28 | 1;
    rig.run(1.0);
    assert_eq!(gun(&rig), away);
    rig.players[planter].buttons = 0x28;
    rig.run(3.0);
    rig.players[planter].buttons = 0;
    assert_eq!(rig.level_str("bombplanted"), "1");
    assert_eq!(gun(&rig).0, 0);
    let restarts = rig.players[0].log.iter().filter(|l| *l == "n").count();
    // The defuse trigger stands at the bomb (`bombtrigger.origin`).
    let game = rig.sv.game.level.as_ref().unwrap();
    let bomb = game.players[planter].as_ref().unwrap().ps.origin;
    rig.teleport(defender, bomb + Vec3::new(24.0, 0.0, 0.0));
    rig.run(1.0);
    rig.players[defender].buttons = 0x28;
    rig.run(11.0);
    rig.players[defender].buttons = 0;
    assert_eq!(rig.level_str("bombexploded"), "0");
    rig.run(10.0);
    let after = rig.players[0].log.iter().filter(|l| *l == "n").count();
    assert_eq!(after, restarts + 1, "the round's restart");
}

#[test]
fn a_ctf_flag_is_taken_carried_and_captured() {
    let Some(mut rig) = Rig::new("mp_toujane", "ctf", &[]) else {
        return;
    };
    rig.run(6.0);
    rig.assert_playing("joined");
    let (axis_flag, allied_flag) = (
        rig.trigger_named("axis_flag"),
        rig.trigger_named("allied_flag"),
    );
    rig.teleport(0, axis_flag);
    rig.run(1.0);
    let game = rig.sv.game.level.as_mut().unwrap();
    assert_eq!(
        game.rt.client_field(0, "statusicon").as_deref(),
        Some("compass_flag_german"),
        "the flag's carrier icon"
    );
    rig.teleport(0, allied_flag);
    rig.run(1.0);
    // [axis, allies]
    assert_eq!(rig.team_scores(), [0, 1]);
}

/// It shows 15 s after both teams exist.
#[test]
fn an_hq_radio_is_captured_and_scores() {
    let Some(mut rig) = Rig::new("mp_toujane", "hq", &[]) else {
        return;
    };
    rig.run(25.0);
    rig.assert_playing("joined");
    let game = rig.sv.game.level.as_mut().unwrap();
    let radio = game.rt.with_host(|host, cx| {
        let hidden = cx.intern_folded("hidden");
        let origin = cx.intern_folded("origin");
        let ids: Vec<_> = host.ents.iter_inuse().map(|(id, _)| id).collect();
        ids.into_iter().find_map(|id| {
            matches!(
                vcod_gsc::Host::get_field(host, cx, id, hidden),
                vcod_gsc::Value::Int(0)
            )
            .then(|| match vcod_gsc::Host::get_field(host, cx, id, origin) {
                vcod_gsc::Value::Vector(v) => Vec3::from(v),
                _ => Vec3::ZERO,
            })
        })
    });
    let radio = radio.expect("a shown radio");
    rig.teleport(0, radio + Vec3::new(40.0, 0.0, 0.0));
    rig.run(15.0);
    assert!(rig.team_scores()[1] > 0, "{:?}", rig.team_scores());
}

/// `--gametype-script` (`Cod2Config::gametype_script`), and again after a map
/// change.
#[test]
fn a_gametype_script_from_disk_runs() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let fs = Rc::new(fs);
    let mut cfg = super::tests::cfg("mp_toujane");
    cfg.gametype = "probe_disk".into();
    cfg.gametype_script = Some((
        "maps/mp/gametypes/probe_disk".into(),
        "main() { maps\\mp\\gametypes\\_callbacksetup::SetupCallbacks(); \
         level.callbackStartGameType = ::start; }\n\
         start() { level.probe = getcvar(\"mapname\"); }\n"
            .into(),
    ));
    let mut sv = Cod2Server::new(cfg, 7, Instant::now());
    sv.load(Some(fs)).unwrap();
    let probe = |sv: &mut Cod2Server| {
        let game = sv.game.level.as_mut().unwrap();
        game.rt.level_field_str("probe")
    };
    assert_eq!(probe(&mut sv), "mp_toujane");
    sv.map_command("mp_carentan", false, &mut Default::default())
        .unwrap();
    assert_eq!(sv.game.cfg.gametype, "probe_disk");
    assert_eq!(probe(&mut sv), "mp_carentan");
}

/// mp_toujane under a gametype whose `StartGameType` waits a moment, then
/// runs `body`, run for a second of frames.
fn scripted(body: &str, set: &[(&str, &str)]) -> Option<(Cod2Server, Instant)> {
    let fs = Rc::new(vcod_common::testing::cod2_fs()?);
    let mut cfg = super::tests::cfg("mp_toujane");
    cfg.gametype = "probe_sets".into();
    cfg.gametype_script = Some((
        "maps/mp/gametypes/probe_sets".into(),
        format!(
            "main() {{ maps\\mp\\gametypes\\_callbacksetup::SetupCallbacks(); \
             level.callbackStartGameType = ::start; }}\n\
             start() {{ wait 0.5; {body} }}\n"
        ),
    ));
    let mut now = Instant::now();
    let mut sv = Cod2Server::new(cfg, 7, now);
    for (k, v) in set {
        sv.set_cvar(k, v);
    }
    sv.load(Some(fs)).unwrap();
    for _ in 0..20 {
        now += Duration::from_millis(50);
        sv.drain_console();
        sv.tick_frames(now, 1);
    }
    Some((sv, now))
}

/// `sv_mapRotationCurrent`, not `sv_mapRotation`.
#[test]
fn a_script_picks_the_next_map_through_the_rotation() {
    let Some((sv, _)) = scripted(
        "setCvar(\"sv_mapRotationCurrent\", \" gametype dm map mp_carentan\"); exitLevel(false);",
        &[("sv_mapRotation", "gametype tdm map mp_toujane")],
    ) else {
        return;
    };
    assert_eq!(
        (sv.game.cfg.map.as_str(), sv.game.cfg.gametype.as_str()),
        ("mp_carentan", "dm")
    );
    assert_eq!(sv.cvar("sv_mapRotationCurrent"), "");
}

/// `g_password` for the next connect, `sv_hostname` in both info replies.
#[test]
fn the_engine_reads_the_dvars_a_script_sets() {
    let Some((mut sv, now)) = scripted(
        "setCvar(\"g_password\", \"x\"); setCvar(\"sv_hostname\", \"voted\");",
        &[],
    ) else {
        return;
    };
    let from = SocketAddr::from(([127, 0, 0, 1], 28961));
    let mut ask = |packet: &[u8]| {
        sv.take_outgoing();
        sv.handle_packet(from, packet, now);
        oob::parse_reply(oob::payload(&sv.take_outgoing()[0].1).unwrap())
    };
    for packet in [oob::getinfo("a"), oob::packet("getstatus a")] {
        let reply = format!("{:?}", ask(&packet));
        assert!(reply.contains("voted"), "{reply}");
    }
    let Reply::Challenge(c) = ask(&oob::getchallenge(None)) else {
        panic!("no challenge");
    };
    let reply = format!("{:?}", ask(&oob::connect("\\name\\p", c, 4660)));
    assert!(reply.contains("INVALIDPASSWORD"), "{reply}");
}

/// Under `fs_game mods/t`: one no file was read from is on the pure lists too,
/// and each referenced name is a file a download finds.
#[test]
fn a_mod_folder_s_iwds_run_on_the_server_and_are_offered() {
    let Some(stock) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let main = stock.dirs()[0].path.clone();
    let root = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&main, root.path().join("main")).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_dir(&main, root.path().join("main")).unwrap();
    let dm = "maps/mp/gametypes/dm.gsc";
    let script = vcod_common::text::latin1(&stock.read(dm).unwrap()).replacen(
        "{",
        "{ logPrint(\"the mod's dm\\n\");",
        1,
    );
    let game = root.path().join("mods/t");
    std::fs::create_dir_all(&game).unwrap();
    for (name, entry) in [
        ("z_t.iwd", (dm, script.as_bytes())),
        ("a_unread.iwd", ("readme.txt", b"hi".as_slice())),
    ] {
        std::fs::write(game.join(name), vcod_common::testing::pk3_with(&[entry])).unwrap();
    }
    let base = root.path().to_str().unwrap();
    let start = |fs_game: Option<&str>| {
        let mut sv = Cod2Server::new(super::tests::cfg("mp_toujane"), 7, Instant::now());
        if let Some(g) = fs_game {
            sv.set_cvar("fs_game", g);
        }
        let game = fs_game.map(|g| root.path().join(g));
        let fs = Pk3Fs::open_iwd(&root.path().join("main"), game.as_deref()).unwrap();
        sv.load(Some(Rc::new(fs))).unwrap();
        let log = sv.game.level.as_ref().unwrap().rt.script_log().join("");
        for i in [0, 1] {
            let named = vcod_common::net::info_value_for_key(sv.configstring(i), "fs_game");
            assert_eq!(named, fs_game, "configstring {i}");
        }
        let cs = sv.configstring(1);
        let list = |key| {
            let v = vcod_common::net::info_value_for_key(cs, key).unwrap();
            v.split(' ').map(str::to_string).collect::<Vec<_>>()
        };
        (
            log.contains("the mod's dm"),
            list("sv_iwdNames"),
            list("sv_referencedIwdNames"),
        )
    };
    let (ran, loaded, referenced) = start(Some("mods/t"));
    assert!(ran);
    assert_eq!(loaded[..2], ["z_t", "a_unread"]);
    assert_eq!(referenced[..2], ["mods/t/z_t", "mods/t/a_unread"]);
    for name in &referenced {
        let name = format!("{name}.iwd");
        assert!(house::open_download(base, base, &name).is_some(), "{name}");
    }
    let (ran, loaded, referenced) = start(None);
    assert!(!ran);
    assert!(!loaded.iter().any(|n| n == "z_t"));
    assert!(referenced.iter().all(|n| n.starts_with("main/")));
}

/// Another map reads its own ahead of the teardown.
#[test]
fn a_reload_of_the_map_reuses_its_parts_and_references_the_same_iwds() {
    let Some(mut rig) = Rig::new("mp_toujane", "dm", &[]) else {
        return;
    };
    let parts = |rig: &Rig| rig.sv.game.level.as_ref().unwrap().carried_parts();
    let first = parts(&rig);
    let fresh = rig.sv.game.iwds.referenced.clone();
    assert!(!fresh.is_empty());
    for cmd in ["map_restart", "fast_restart", "map mp_toujane"] {
        rig.console(cmd);
        rig.run(1.0);
        assert!(Rc::ptr_eq(&first, &parts(&rig)), "{cmd}");
        assert_eq!(rig.sv.game.iwds.referenced, fresh, "{cmd}");
    }
    rig.console("map mp_carentan");
    rig.run(1.0);
    assert!(!Rc::ptr_eq(&first, &parts(&rig)));
    assert!(Rc::ptr_eq(&first.paks, &parts(&rig).paks));
    let alone = Rig::new("mp_carentan", "dm", &[]).unwrap();
    assert_eq!(rig.sv.game.iwds.referenced, alone.sv.game.iwds.referenced);

    // The stock load flags the tables' iwds by other reads too.
    let fs = rig.sv.game.fs.clone().unwrap();
    let flagged = |carried| {
        fs.clear_references();
        crate::game::cod2::Cod2Level::map_parts(&fs, "mp_carentan", carried).unwrap();
        fs.referenced_paks().len()
    };
    assert!(flagged(Some(first)) > flagged(None));
}

/// The configstrings and baselines too. A changed gametype script is compiled
/// afresh.
#[test]
fn a_map_change_resumes_the_gametype_compile_where_a_fresh_one_lands() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let fs = Rc::new(fs);
    let compiled = |sv: &Cod2Server| {
        sv.game
            .level
            .as_ref()
            .unwrap()
            .rt
            .compiled()
            .unwrap()
            .clone()
    };
    let now = Instant::now();
    let mut sv = Cod2Server::new(super::tests::cfg("mp_toujane"), 7, now);
    sv.load(Some(fs.clone())).unwrap();
    let first = compiled(&sv);
    sv.map_command("mp_carentan", false, &mut Default::default())
        .unwrap();
    let changed = compiled(&sv);
    assert!(Rc::ptr_eq(first.gametype(), changed.gametype()));

    let mut fresh = Cod2Server::new(super::tests::cfg("mp_carentan"), 7, now);
    fresh.load(Some(fs.clone())).unwrap();
    let fresh_compile = compiled(&fresh);
    assert!(!Rc::ptr_eq(fresh_compile.gametype(), changed.gametype()));
    assert!(changed.same_compile(&fresh_compile));

    // The same map change with no compile to carry.
    let mut uncached = Cod2Server::new(super::tests::cfg("mp_toujane"), 7, now);
    uncached.load(Some(fs.clone())).unwrap();
    uncached.game.level.as_mut().unwrap().rt.forget_compiled();
    uncached
        .map_command("mp_carentan", false, &mut Default::default())
        .unwrap();
    assert!(!Rc::ptr_eq(
        compiled(&uncached).gametype(),
        changed.gametype()
    ));
    let level_cs = |sv: &Cod2Server| sv.game.level.as_ref().unwrap().rt.configstrings().to_vec();
    assert_eq!(level_cs(&sv), level_cs(&uncached));
    assert_eq!(sv.core.configstrings, uncached.core.configstrings);
    assert_eq!(sv.game.baselines, uncached.game.baselines);

    // The same gametype from a script whose text changed: compiled again.
    let mut cfg = super::tests::cfg("mp_toujane");
    cfg.gametype_script = Some((
        "maps/mp/gametypes/dm".into(),
        "main() { maps\\mp\\gametypes\\_callbacksetup::SetupCallbacks(); }\n".into(),
    ));
    let mut over = Cod2Server::new(cfg, 7, Instant::now());
    over.load(Some(fs)).unwrap();
    let overlaid = compiled(&over);
    over.game.retire_level();
    over.game.cfg.gametype_script = None;
    over.load_with(
        over.game.fs.clone(),
        crate::game::cod2::Cod2Init {
            carry: crate::game::script::Carry {
                gametype: Some(overlaid.gametype().clone()),
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .unwrap();
    let reloaded = compiled(&over);
    assert!(!Rc::ptr_eq(overlaid.gametype(), reloaded.gametype()));
    assert!(reloaded.same_compile(&first));
}

/// The letters and indexes of `log`'s commands from `first` on, `n` of
/// them: `d 13`, `B`, `H`.
fn heads(log: &[String], first: usize, n: usize) -> Vec<String> {
    log[first..first + n]
        .iter()
        .map(|l| match l.strip_prefix("d ") {
            Some(rest) => format!("d {}", rest.split(' ').next().unwrap()),
            None => l.split(' ').next().unwrap().to_string(),
        })
        .collect()
}

/// cod2-map-cycle.md 2: the fog goes out though its value is the old one, then the level's
/// own commands, `B` or `n`, and `d 1` ahead of the connect callbacks'. No `d 7`.
#[test]
fn a_restart_sends_retail_s_burst_in_write_order() {
    let Some(mut rig) = Rig::new("mp_toujane", "dm", &[]) else {
        return;
    };
    rig.run(4.0);
    rig.console("fast_restart");
    rig.run(3.0);
    let log = rig.since("fast_restart");
    assert_eq!(
        heads(&log, 0, 5),
        ["d 13", "d 3", "d 12", "B", "d 1"],
        "{log:#?}"
    );
    assert!(log[6].contains("MP_CONNECTED"), "{log:#?}");

    let Some(mut rig) = Rig::new("mp_toujane", "sd", &[]) else {
        return;
    };
    rig.run(16.0);
    let log = &rig.players[0].log;
    let n = pos(log, "n");
    assert_eq!(
        heads(log, n - 5, 7),
        ["d 13", "d 3", "d 12", "H", "G", "n", "d 1"],
        "{log:#?}"
    );
    let gamestate = pos(log, "gamestate");
    assert!(
        !log[gamestate..].iter().any(|l| l.starts_with("d 7 ")),
        "{log:#?}"
    );
}

/// cod2-map-cycle.md 2.
#[test]
fn the_intermission_scores_follow_the_level_end_s_lines() {
    let Some(mut rig) = Rig::new("mp_toujane", "tdm", &[("scr_tdm_timelimit", "0.25")]) else {
        return;
    };
    rig.run(17.0);
    let log = &rig.players[0].log;
    let limit = pos(log, "f \"MP_TIME_LIMIT_REACHED\"");
    let tie = pos(log, "v cg_objectiveText \"MP_THE_GAME_IS_A_TIE\"");
    let (d5, d6) = (pos(log, "d 5 0"), pos(log, "d 6 0"));
    assert!(limit < tie && tie < d5 && d5 < d6, "{log:#?}");
}

/// 0x8093520: 250 ms.
#[test]
fn a_map_change_sends_loadingnewmap_then_sleeps() {
    use std::cell::RefCell;
    let Some(mut rig) = Rig::new("mp_toujane", "dm", &[]) else {
        return;
    };
    rig.run(4.0);
    let events = Rc::new(RefCell::new(Vec::<String>::new()));
    let (sent, slept) = (events.clone(), events.clone());
    rig.sv.core.net_now = Some(crate::engine::NetNow {
        send: Box::new(move |_, pkt| {
            let text = latin1(oob::payload(pkt).unwrap_or_default());
            sent.borrow_mut().push(text.replace('\n', " "));
        }),
        sleep: Box::new(move |d| slept.borrow_mut().push(format!("sleep {}", d.as_millis()))),
    });
    rig.sv
        .map_command("mp_carentan", false, &mut Default::default())
        .unwrap();
    assert_eq!(
        *events.borrow(),
        [
            "loadingnewmap mp_carentan dm",
            "loadingnewmap mp_carentan dm",
            "sleep 250"
        ]
    );
    assert!(
        rig.sv
            .take_outgoing()
            .iter()
            .all(|(_, p)| oob::payload(p).is_none())
    );
}

/// Every new level reopens the stock menus under the indices the last one used.
#[test]
fn bots_play_again_after_every_level_change() {
    let Some(mut rig) = Rig::new("mp_toujane", "tdm", &[]) else {
        return;
    };
    let bots = rig.sv.add_peaceful_bots(2);
    assert_eq!(bots.len(), 2);
    rig.run(4.0);
    rig.assert_playing("joined");
    rig.bots_playing(&bots, "joined");
    for line in [
        "map mp_carentan",
        "map_restart",
        "fast_restart",
        "sv_mapRotation \"gametype dm map mp_toujane\"",
        "map_rotate",
    ] {
        rig.console(line);
        rig.run(4.0);
        if line.starts_with("sv_") {
            continue;
        }
        rig.assert_playing(line);
        rig.bots_playing(&bots, line);
    }
    // A vote one human calls and both pass.
    rig.players[0].cl.add_reliable("callvote map mp_carentan");
    rig.run(1.0);
    rig.players[1].cl.add_reliable("vote yes");
    rig.run(8.0);
    assert_eq!(rig.sv.game.cfg.map, "mp_carentan");
    rig.assert_playing("callvote map");
    rig.bots_playing(&bots, "callvote map");
}

/// What the connect callback leaves for the frame's end runs ahead of a bot's `begin`, as ahead of
/// a player's.
#[test]
fn a_bot_begins_a_frame_after_it_connects() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let mut cfg = super::tests::cfg("mp_toujane");
    cfg.gametype = "probe_begin".into();
    cfg.gametype_script = Some((
        "maps/mp/gametypes/probe_begin".into(),
        "main() { maps\\mp\\gametypes\\_callbacksetup::SetupCallbacks(); \
         level.callbackStartGameType = ::start; level.callbackPlayerConnect = ::connect; \
         level.callbackPlayerDisconnect = ::start; }\n\
         start() {}\n\
         connect() { self.began = \"alone\"; self thread listen(); \
         self waittill(\"begin\"); self notify(\"go\"); }\n\
         listen() { waittillframeend; self waittill(\"go\"); self.began = \"heard\"; }\n"
            .into(),
    ));
    let mut now = Instant::now();
    let mut sv = Cod2Server::new(cfg, 7, now);
    sv.load(Some(Rc::new(fs))).unwrap();
    sv.add_peaceful_bots(1);
    for (line, bots) in [("", 1), ("addbot 1", 2), ("map mp_carentan", 2)] {
        sv.push_console(line);
        sv.drain_console();
        for _ in 0..3 {
            now += Duration::from_millis(50);
            sv.tick_frames(now, 1);
        }
        let level = sv.game.level.as_mut().unwrap();
        for bot in 0..bots {
            let began = level.rt.client_field(bot, "began");
            assert_eq!(began.as_deref(), Some("heard"), "{line}: bot {bot}");
        }
    }
}

/// A loading client acknowledges nothing: only type 1 commands are queued for one not `CS_ACTIVE`
/// (`SV_AddServerCommand` 0x8094750, cod2-protocol.md 3.4), so the bots' prints do not pile up.
#[test]
fn a_voted_map_change_keeps_a_slow_loading_client() {
    let Some(mut rig) = Rig::with_slots("mp_toujane", "tdm", &[], 52) else {
        return;
    };
    rig.run(4.0);
    rig.assert_playing("joined");
    let bots = rig.sv.add_peaceful_bots(50);
    assert_eq!(bots.len(), 50);
    rig.run(4.0);
    rig.assert_playing("bots joined");
    for p in &mut rig.players {
        p.load_frames = 15 * 20;
    }
    rig.players[0].cl.add_reliable("callvote map mp_carentan");
    rig.run(1.0);
    rig.players[1].cl.add_reliable("vote yes");
    rig.run(25.0);
    assert_eq!(rig.sv.game.cfg.map, "mp_carentan");
    for p in &rig.players {
        assert_eq!(
            p.log.iter().filter(|l| l.starts_with("gamestate")).count(),
            2
        );
    }
    rig.assert_playing("callvote map");
}

/// `SV_SetGametype` (cod2-protocol.md 15.4.1.3). A broken one gives way to the
/// last one that ran.
#[test]
fn a_gametype_with_no_script_or_a_broken_one_loads_dm() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let fs = Rc::new(fs);
    let mut cfg = super::tests::cfg("mp_toujane");
    cfg.gametype = "tdm".into();
    let mut sv = Cod2Server::new(cfg, 7, Instant::now());
    sv.load(Some(fs)).unwrap();
    sv.tick_frames(Instant::now(), 1);
    // The console's set latches; the restart takes it.
    sv.push_console("g_gametype bogus");
    sv.push_console("fast_restart");
    sv.drain_console();
    assert_eq!(sv.game.server_id, 17, "not in place");
    assert_eq!(sv.game.cfg.gametype, "tdm");
    assert_eq!(sv.game.cvars().get("g_gametype"), "dm");
    // A script's set goes live; the spawn loads `dm`.
    sv.set_cvar("g_gametype", "bogus");
    sv.push_console("map_restart");
    sv.drain_console();
    assert_eq!(sv.game.server_id, 33);
    assert_eq!(sv.game.cfg.gametype, "dm");
    sv.game.cfg.gametype_script = Some((
        "maps/mp/gametypes/broken".into(),
        "main() { level.x = ; }\n".into(),
    ));
    sv.push_console("g_gametype broken");
    sv.push_console("map_restart");
    sv.drain_console();
    assert!(sv.game.level.is_some());
    assert_eq!(sv.game.cfg.gametype, "dm");
    assert!(sv.fatal().is_none());
}

/// One of only bad ones ends on the map that ran; with none left the client is
/// told (cod11-map-cycle.md 5.4.1).
#[test]
fn a_cod2_rotation_goes_past_bad_entries() {
    let Some(mut fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let mut bad = fs.read("maps/mp/mp_toujane.d3dbsp").unwrap();
    fs.overlay("maps/mp/mp_noscript.d3dbsp", bad.clone());
    bad.truncate(100);
    fs.overlay("maps/mp/mp_bad.d3dbsp", bad);
    fs.overlay("maps/mp/mp_bad.gsc", b"main() {}".to_vec());
    let home = tempfile::tempdir().unwrap();
    let now = Instant::now();
    let broken = "main() { level.x = ; }\n";
    let mut cfg = super::tests::cfg("mp_toujane");
    cfg.gametype_script = Some(("maps/mp/gametypes/broken".into(), broken.into()));
    let mut sv = Cod2Server::new(cfg, 7, now);
    sv.set_cvar("rcon_password", "hunter2");
    sv.set_cvar("fs_homepath", &home.path().display().to_string());
    sv.load(Some(Rc::new(fs))).unwrap();
    super::tests::connect(&mut sv, now);
    for (rotation, map, gametype, says) in [
        (
            "bogus map nosuch map mp_bad map mp_carentan",
            "mp_carentan",
            "dm",
            [
                "Unknown keyword 'bogus' in sv_mapRotation.\n",
                "no map \"nosuch\" on this server",
                "map mp_bad failed to load",
            ],
        ),
        (
            "gametype nosuch map nosuch",
            "mp_carentan",
            "dm",
            [
                "names no map this server has",
                "g_gametype nosuch is not a valid gametype, defaulting to dm\n",
                "",
            ],
        ),
        (
            "map mp_bad",
            "mp_carentan",
            "dm",
            ["map mp_bad failed to load", "restarting the map", ""],
        ),
        ("map mp_noscript", "mp_noscript", "dm", ["", "", ""]),
        (
            "gametype broken map mp_toujane gametype tdm map mp_toujane",
            "mp_toujane",
            "tdm",
            ["", "", ""],
        ),
        (
            "gametype broken map mp_carentan",
            "mp_toujane",
            "tdm",
            ["map mp_carentan failed to load", "", ""],
        ),
    ] {
        sv.tick_frames(now, 1);
        let id = sv.server_id();
        sv.set_cvar("sv_mapRotation", rotation);
        sv.set_cvar("sv_mapRotationCurrent", "");
        let mut out = Default::default();
        sv.run_line("map_rotate", &mut out);
        let out = out.finish().concat();
        assert!(says.iter().all(|s| out.contains(s)), "{rotation}: {out}");
        sv.exec_console(now);
        assert_eq!(sv.core.loads.checked, rotation, "its bad entries named");
        assert!(sv.fatal().is_none(), "{rotation}");
        assert!(sv.game.level.is_some(), "{rotation}");
        assert_ne!(sv.server_id(), id, "{rotation}: the old level sits on");
        assert_eq!(sv.game.cfg.map, map, "{rotation}");
        assert_eq!(sv.game.cfg.gametype, gametype, "{rotation}");
        assert_eq!(sv.client_count(), 1, "{rotation}");
        assert_eq!(sv.cvar("rcon_password"), "hunter2", "{rotation}");
    }

    sv.game.cfg.gametype_script = Some(("maps/mp/gametypes/tdm".into(), broken.into()));
    sv.push_console("map_restart");
    sv.drain_console();
    sv.take_outgoing();
    let why = sv.fatal().expect("no map is left");
    assert!(
        format!("{why:#}").contains("mp_toujane failed to load"),
        "{why:#}"
    );
    assert!(sv.quit_requested());
    let told = sv.take_outgoing();
    assert!(told.iter().any(|(to, _)| *to == super::tests::addr()));
    let log = std::fs::read_to_string(home.path().join("main/games_mp.log")).unwrap();
    let last = log.lines().rev().nth(1).unwrap();
    assert!(last.ends_with("ShutdownGame:"), "{log}");
}

/// The tick after the failed load runs no frame, or its configstrings would
/// overflow his ring and drop him for that.
#[test]
fn a_cod2_player_reads_why_the_server_ended() {
    let Some(mut rig) = Rig::new("mp_toujane", "dm", &[]) else {
        return;
    };
    rig.run(4.0);
    rig.sv.game.cfg.gametype_script = Some((
        "maps/mp/gametypes/dm".into(),
        "main() { level.x = ; }".into(),
    ));
    rig.sv.push_console("map_restart");
    rig.sv.exec_console(rig.now);
    rig.sv.tick_frames(rig.now, 1);
    assert!(rig.sv.fatal().is_some());
    let sent = rig.sv.take_outgoing();
    for p in &mut rig.players {
        for (_, pkt) in sent.iter().filter(|(to, _)| *to == p.addr) {
            if oob::payload(pkt).is_none() {
                p.cl.receive(pkt).unwrap();
            }
        }
        let last = p.cl.parser.server_command_sequence;
        assert_eq!(
            latin1(p.cl.parser.server_command(last)),
            "w \"EXE_SERVERQUIT\""
        );
    }
}
