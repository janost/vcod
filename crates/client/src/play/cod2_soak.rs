//! The CoD2 live gates, on the soak's rig (`super::rig`).

use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use glam::Vec3;
use vcod_cod2::net::events::ET_EVENTS;

use super::input::Action;
use super::rig::{Rig, SIZE, warm_counts};
use crate::audio::{cues::Source, voices::VoiceId};
use crate::console::shell::Effect;
use crate::harness::{clk_now, since};

/// vcod-server `--game cod2` on `map`, no bots, on one test clock (`crate::harness::run_held`) with
/// a rig joined to it for `client`, whose lines on the channel run on the server's console.
/// `script` is the text of a gametype to run over dm. Needs an adapter; without one there is
/// nothing to measure.
fn play(
    map: &'static str,
    rotation: &str,
    script: Option<&str>,
    client: impl FnOnce(&mut Rig, std::sync::mpsc::Sender<String>) + Send + 'static,
) {
    use vcod_server::cod2::{Cod2Config, Cod2Server};
    let Some(fs) = vcod_common::testing::cod2_fs().map(Rc::new) else {
        return;
    };
    if crate::renderer::headless::test_adapter().is_none() {
        return;
    }
    let mut sv = Cod2Server::new(
        Cod2Config {
            map: map.into(),
            gametype: script.map_or("dm", |_| "probe").into(),
            hostname: "marks".into(),
            max_clients: 4,
            gametype_script: script.map(|s| ("maps/mp/gametypes/probe".into(), s.into())),
        },
        7,
        Instant::now(),
    );
    sv.exec_default_cfg(&*fs);
    sv.set_cvar("sv_pure", "0");
    sv.set_cvar("sv_mapRotation", rotation);
    sv.load(Some(fs)).unwrap();
    let (console, lines) = std::sync::mpsc::channel::<String>();
    crate::harness::run_held(
        &mut sv,
        move |addr| {
            let mut rig = Rig::cod2(map, addr, SIZE).unwrap();
            client(&mut rig, console);
            rig.sess.shutdown();
        },
        |sv, _, _| {
            while let Ok(line) = lines.try_recv() {
                sv.push_console(&line);
            }
            true
        },
    )
}

/// A first bullet mark, effect, entity and view weapon build nothing in their frame
/// (cod2-client-perf.md, "The view weapon's first draw"). Needs an adapter.
#[test]
#[ignore = "a headless renderer each; COD2_DIR and a Vulkan adapter"]
fn cod2_live_effects_models_and_view_weapons_build_nothing_in_play() {
    play("mp_toujane", "", None, |rig, _| {
        // (mark materials, fx images), HUD images and view rigs at the first spawn, and its time
        let mut warm: Option<((usize, usize), usize, usize, f64)> = None;
        let mut marks = 0;
        let mut drawn: Vec<String> = Vec::new();
        // the worst `view weapon` and `hud` parts past the first spawn
        let (mut worst_vw, mut worst_hud) = (0.0f32, 0.0f32);
        // the other slot at 1 s and 6 s, a frag at 3 s
        let mut switches = [1.0, 6.0].into_iter().peekable();
        rig.play(Duration::from_secs(120), |rig| {
            if rig.spawned() {
                let time = rig.time;
                if warm.is_none() {
                    let c = rig.sess.cod2().unwrap();
                    let s = c.session.as_deref().unwrap();
                    let f = s.frame().unwrap();
                    let named: Vec<&str> =
                        (1..256).map_while(|i| f.configstrings.model(i)).collect();
                    let missing: Vec<&&str> =
                        named.iter().filter(|n| !c.draw.model_loaded(n)).collect();
                    assert!(named.len() > 10, "{} configstring models", named.len());
                    assert!(missing.is_empty(), "not loaded by the spawn: {missing:?}");
                    let rigs = c.view.rigs_loaded();
                    warm = Some((warm_counts(&rig.r), rig.r.hud_images(), rigs, time));
                }
                let t = time - warm.unwrap().3;
                // Once the switches are done: the wheel scrolls a scoreboard that is up.
                if t >= 7.0 {
                    rig.sess.cod2_mut().unwrap().hud.scoreboard.press(time);
                }
                if switches.next_if(|&at| t >= at).is_some() {
                    rig.apply(Effect::Impulse(Action::NextWeapon));
                }
                rig.key(Action::Frag, (3.0..3.3).contains(&t));
                // Down at the ground ahead, in bursts, until a mark lands.
                let fire = marks == 0 && (time * 1000.0) as u32 % 800 < 200;
                rig.key(Action::Attack, fire);
                if marks == 0 {
                    rig.cam.pitch = -1.2;
                }
            }
            rig.frame().unwrap();
            if let Some(w) = rig.sess.cod2().unwrap().view.drawn()
                && drawn.last().is_none_or(|l| l != w)
            {
                drawn.push(w.to_string());
            }
            let Some((.., spawned_at)) = warm else {
                return true;
            };
            marks = rig.r.mark_count();
            worst_vw = worst_vw.max(rig.part("view weapon"));
            worst_hud = worst_hud.max(rig.part("hud"));
            marks == 0 || rig.time - spawned_at < 9.0
        });
        let (warm, hud, rigs_at_spawn, _) = warm.expect("the client never spawned");
        let rigs = rig.sess.cod2().unwrap().view.rigs_loaded();
        let first_uses = rig.r.viewmodel_first_uses();
        eprintln!(
            "view weapons drawn {drawn:?}: worst view weapon {worst_vw:.1} ms, hud {worst_hud:.1} ms; \
             rigs {rigs_at_spawn} at the spawn, {rigs} at the end; {first_uses} first uses in the draw"
        );
        assert!(marks > 0, "no impact mark landed");
        assert_eq!(rig.r.hud_images(), hud, "a HUD image loaded in play");
        assert_eq!(
            rig.r.mark_shaders(),
            warm.0,
            "a mark material built in play"
        );
        assert_eq!(rig.r.fx_images(), warm.1, "an fx image loaded in play");
        assert!(warm.0 > 0 && warm.1 > 0, "nothing built with the level");
        let mut kinds = drawn.clone();
        kinds.sort();
        kinds.dedup();
        assert!(kinds.len() >= 3, "three view weapons not drawn: {drawn:?}");
        assert_eq!(first_uses, 0, "a view model uploaded in the draw");
        rig.sess.reset_render();
        rig.frame().unwrap();
        let c = rig.sess.cod2_mut().unwrap();
        let effects = c.session.as_deref_mut().unwrap().level_effects(&rig.fs);
        let brass = (rig.fx)
            .preload(&rig.fs, effects.iter().map(String::as_str))
            .models;
        let missing: Vec<&String> = brass.iter().filter(|m| !c.draw.model_loaded(m)).collect();
        assert!(
            !brass.is_empty() && missing.is_empty(),
            "not loaded for a new renderer: {missing:?}"
        );
    });
}

/// `mp_tntbomb_obj` is the first model with a `SrcAlpha One` stage (cod2-client-perf.md, "The sd
/// level's first frame"). Needs an adapter.
#[test]
#[ignore = "a headless renderer each; COD2_DIR and a Vulkan adapter"]
fn cod2_live_same_map_gamestate_builds_no_model_pipeline() {
    let rotation = "gametype sd map mp_toujane";
    play("mp_toujane", rotation, None, |rig, console| {
        // pipelines at the first spawn; the sd gamestate's arrival
        let mut warm: Option<usize> = None;
        let mut sd_at: Option<Instant> = None;
        let mut worst = 0.0f32;
        rig.play(Duration::from_secs(150), |rig| {
            if warm.is_none() && rig.spawned() {
                warm = Some(rig.r.entity_pipelines());
                console.send("map_rotate".into()).unwrap();
            }
            let gamestates = rig
                .sess
                .cod2()
                .and_then(|c| c.session.as_deref())
                .map_or(0, |s| s.gamestates());
            rig.frame().unwrap();
            if gamestates >= 2 {
                sd_at.get_or_insert(clk_now());
                worst = worst.max(rig.parts.iter().map(|p| p.1).sum());
            }
            sd_at.is_none_or(|t| since(t) < Duration::from_secs(3))
        });
        let c = rig.sess.cod2().unwrap();
        let bomb = c.draw.model_loaded("xmodel/mp_tntbomb_obj");
        let built = rig.r.entity_pipelines();
        let warm = warm.expect("the client never spawned");
        assert!(sd_at.is_some(), "no sd gamestate");
        assert!(bomb, "the sd level's mp_tntbomb_obj never loaded");
        eprintln!("sd gamestate: worst frame {worst:.1} ms");
        assert_eq!(built, warm, "a model pipeline built after the spawn");
    });
}

/// Own shots on the drawn gun's tags, the bots' on their bodies'; `cg_drawGun 0` hides the gun and
/// its flash, not its brass (cod2-efx.md 6.8). Needs an adapter.
#[test]
#[ignore = "a headless renderer each; COD2_DIR and a Vulkan adapter"]
fn cod2_live_shots_flash_and_eject_on_their_guns() {
    use crate::play::cod2_fx::ViewTag;
    play("mp_toujane", "", None, |rig, console| {
        let (mut own_flash, mut own_brass, mut bot_flash) = (0, 0, 0);
        // cases drawn, and the lowest near him off his eye
        let (mut cases, mut lowest) = (0, 0f32);
        // under `cg_drawGun 0`: the view flashes, the brass, frames the gun drew
        let mut hidden: Option<(u32, u32, u32)> = None;
        let mut bots = false;
        rig.play(Duration::from_secs(180), |rig| {
            if hidden.is_none() && own_flash > 0 && own_brass > 0 && bot_flash > 0 {
                rig.shell.force("cg_drawGun", "0");
                hidden = Some((0, 0, 0));
            }
            if rig.spawned() {
                if !bots {
                    console.send("addbot 3".into()).unwrap();
                    bots = true;
                }
                rig.key(Action::Attack, (rig.time * 1000.0) as u32 % 1200 < 300);
            }
            rig.frame().unwrap();
            let eye = rig.cam.pos;
            let forward = crate::camera::basis(rig.cam.yaw, rig.cam.pitch).0;
            for m in rig.fx.models(rig.time) {
                let d = m.origin - eye;
                if d.truncate().length() < 100.0 {
                    lowest = lowest.min(d.z);
                }
            }
            let c = rig.sess.cod2_mut().unwrap();
            cases += c.draw.effect_models();
            if let Some((flash, brass, drawn)) = hidden.as_mut() {
                *drawn += u32::from(c.gun_drawn(None));
                for (_, tag, _) in c.view_spawned.drain(..) {
                    match tag {
                        ViewTag::Flash => *flash += 1,
                        ViewTag::Brass => *brass += 1,
                    }
                }
            }
            for (path, tag, pose) in c.view_spawned.drain(..) {
                let d = pose.origin - eye;
                match tag {
                    ViewTag::Flash => {
                        assert!(
                            d.length() < 60.0 && d.dot(forward) > 5.0,
                            "{path}: the view flash {d} off the eye"
                        );
                        own_flash += 1;
                    }
                    ViewTag::Brass => {
                        assert!(d.length() < 40.0, "{path}: the view brass {d} off the eye");
                        own_brass += 1;
                    }
                }
            }
            let f = c.session.as_deref().and_then(|s| s.frame());
            for (path, bolt, pose) in c.tag_spawned.drain(..) {
                if bolt.slot != ViewTag::Flash.slot() {
                    continue;
                }
                let Some(e) = f
                    .as_ref()
                    .and_then(|f| f.snap.entities.iter().find(|e| e.number == bolt.entity))
                else {
                    continue;
                };
                let off = pose.origin - f.as_ref().unwrap().entity_origin(e);
                assert!(
                    off.truncate().length() < 80.0 && (5.0..75.0).contains(&off.z),
                    "{path}: entity {}'s flash {off} off his origin",
                    bolt.entity
                );
                bot_flash += 1;
            }
            hidden.is_none_or(|(_, brass, _)| brass < 3)
        });
        eprintln!(
            "own flashes {own_flash}, own brass {own_brass}, bot flashes {bot_flash}; \
         under cg_drawGun 0 (flashes, brass, frames drawn) {hidden:?}"
        );
        assert!(own_flash > 0, "no view flash");
        assert!(own_brass > 0, "no view brass");
        assert!(cases > 0, "no case drawn");
        assert!(lowest > -100.0, "a case fell through the ground, {lowest}");
        assert!(bot_flash > 0, "no bot's world flash");
        assert_eq!(hidden.map(|(f, b, d)| (f, b >= 3, d)), Some((0, true, 0)));
    });
}

/// Flares on every head, again and again, and on a gun that flies up and down, sounds and is then
/// deleted. A bot is put before the first player.
const FLARES: &str = r#"
main()
{
	maps\mp\gametypes\dm::main();
	level.dm = level.callbackStartGameType;
	level.callbackStartGameType = ::start;
}
start()
{
	// A killcam ends every effect (cod2-efx.md 6.10).
	setCvar("scr_killcam", 0);
	[[ level.dm ]]();
	precacheModel("xmodel/weapon_mg42");
	level.flare = loadFx("fx/misc/flare.efx");
	level thread flares();
}
flares()
{
	for (;;)
	{
		wait 4;
		players = getEntArray("player", "classname");
		for (i = 0; i < players.size; i++)
		{
			p = players[i];
			if (!isAlive(p))
				continue;
			if (!isDefined(level.first))
			{
				level.first = p;
				level thread gun(p.origin + maps\mp\_utility::vectorScale(anglesToForward(p.angles), 150));
			}
			else if (p != level.first)
				p setOrigin(level.first.origin + maps\mp\_utility::vectorScale(anglesToForward(level.first.angles), 100));
			p.health = 100000;
			p setChannelVolumes("snd_channelvolprio_holdbreath", "nosuch");
		}
		// The snapshot that moves a player drops his events (cod2-efx.md 6.1).
		wait 0.1;
		for (i = 0; i < players.size; i++)
			if (isDefined(players[i]) && isAlive(players[i]))
			{
				playFxOnTag(level.flare, players[i], "J_Head");
				players[i] setReverb("snd_enveffectsprio_level", "hall", 1, 0.3);
				players[i] setChannelVolumes("snd_channelvolprio_pain", "default");
			}
	}
}
gun(at)
{
	gun = spawn("script_model", at + (0, 0, 50));
	gun setModel("xmodel/weapon_mg42");
	wait 0.5;
	playFxOnTag(level.flare, gun, "tag_flash");
	gun playLoopSound("medfire");
	for (i = 0; i < 3; i++)
	{
		gun moveZ(40, 1);
		wait 1;
		gun moveZ(-40, 1);
		wait 1;
		gun playSound("weap_thompson_reload_npc");
	}
	gun delete();
}
"#;

/// On a script model that moves and is then deleted, on a bot and on us in first person
/// (cod2-efx.md 6.9, cod2-sound.md 5.2, 7.12, 7.13). Needs an adapter.
#[test]
#[ignore = "a headless renderer each; COD2_DIR and a Vulkan adapter"]
fn cod2_live_effects_and_sounds_ride_their_entities() {
    play("mp_toujane", "", Some(FLARES), |rig, console| {
        let mut bots = false;
        // The gun's number, its flare off its origin and the heights that was drawn at.
        let (mut gun, mut heights) = (None, Vec::new());
        let (mut left, mut bot, mut own) = (0, 0, 0);
        // Where each voice started and was last, and how far off its entity; the frames one was
        // off its start, or had no entity.
        let mut voices: HashMap<VoiceId, (Vec3, Vec3, Option<f32>)> = HashMap::new();
        let mut rode: HashMap<&str, u32> = HashMap::new();
        let record = super::cod2_shock::load(&rig.fs, "default").unwrap().volumes;
        let mut mixed = 0;
        rig.play(Duration::from_secs(60), |rig| {
            if !bots && rig.spawned() {
                console.send("addbot 1".into()).unwrap();
                bots = true;
            }
            let secs = rig.time as u32;
            rig.key(Action::Forward, secs.is_multiple_of(4));
            rig.key(Action::Back, secs % 4 == 2);
            rig.frame().unwrap();
            let (volumes, wet) = rig.audio.heard_levels();
            assert_ne!(volumes, [0.0; 33], "the gun's breath ends priority 1");
            mixed += u32::from((volumes, wet) == (record, 0.3));
            let c = rig.sess.cod2_mut().unwrap();
            let s = c.session.as_deref().unwrap();
            let Some(f) = s.frame() else {
                return true;
            };
            for (b, at) in rig.fx.ridden() {
                // A weapon's flash and brass.
                if b.slot < 0 {
                    continue;
                }
                let at = at.expect("a tag something rides has a pose");
                let e = f.snap.entity(b.entity);
                if b.entity as i32 == f.snap.ps.client_num {
                    let up = at - s.body_origin().unwrap();
                    assert!((40.0..80.0).contains(&up.length()), "our own flare: {up}");
                    own += 1;
                } else if b.entity < 64 {
                    if let Some(head) = c.draw.heads().get(&b.entity) {
                        assert!(at.distance(*head) < 0.1, "a bot's flare at {at}, {head}");
                        bot += 1;
                    }
                } else if let Some(e) = e {
                    let off = at - f.entity_origin(e);
                    let (_, first) = *gun.get_or_insert((b.entity, off));
                    assert!(off.distance(first) < 0.1, "the flare slid {first} to {off}");
                    heights.push(at.z);
                } else {
                    assert_eq!(gun.map(|(n, _)| n), Some(b.entity));
                    assert_eq!(heights.last(), Some(&at.z), "a deleted model's flare");
                    left += 1;
                }
            }
            for (id, source) in rig.audio.voice_sources() {
                let (Source::Entity { num, pos } | Source::Tag { num, pos }) = source else {
                    continue;
                };
                let e = f.snap.entity(num).filter(|e| e.etype < ET_EVENTS);
                let (who, at) = match e {
                    _ if num as i32 == f.snap.ps.client_num => ("us", s.body_origin()),
                    Some(e) if num < 64 => ("the bot", Some(f.entity_origin(e))),
                    Some(e) => ("the gun", Some(f.entity_origin(e))),
                    None => ("no entity", None),
                };
                let gap = at.map(|at| pos.distance(at));
                let (start, last, held) = *voices.entry(id).or_insert((pos, pos, gap));
                if let (Some(gap), Some(held)) = (gap, held) {
                    assert!(
                        (gap - held).abs() < 0.1,
                        "{who}: {held} from him, then {gap}"
                    );
                } else if at.is_none() {
                    assert_eq!(pos, last, "no entity to follow");
                }
                voices.insert(id, (start, pos, held.or(gap)));
                if at.is_none() || pos.distance(start) > 16.0 {
                    *rode.entry(who).or_default() += 1;
                }
            }
            left < 30 || bot < 30 || own < 30 || rode.len() < 4
        });
        let low = heights.iter().copied().fold(f32::MAX, f32::min);
        let high = heights.iter().copied().fold(f32::MIN, f32::max);
        assert!(high - low > 30.0, "the flare rode the gun {low}..{high}");
        assert!(left >= 30, "no flare stayed where the gun was deleted");
        assert!(bot >= 30, "no flare rode the bot's head");
        assert!(own >= 30, "no flare rode our own body");
        assert!(mixed >= 30, "the script's mix in {mixed} frames");
        assert_eq!(
            rode.len(),
            4,
            "a sound moved with each and one stayed: {rode:?}"
        );
    });
}
