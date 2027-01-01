//! Committed captures' rounds: client-side and server-side bullets, their
//! marks, footstep surfaces and the shooter's aim.

use std::collections::BTreeMap;

use super::*;
use crate::cod4_fly::{Bodies, EntityAssets};
use crate::cod4_fx::LastFlash;

/// The captures opened, and the bodies of them all off one load of mp_crash.
pub(super) fn captures<const N: usize>(names: [&str; N]) -> Option<([Cod4Session; N], Bodies)> {
    let install = vcod_cod4::testing::cod4_install()?;
    let sessions = names.map(|name| {
        let text = std::fs::read_to_string(format!("{FIXTURES}/{name}")).unwrap();
        Cod4Session::open_capture(&text).unwrap()
    });
    let mut all = EntityAssets::default();
    for ents in sessions.iter().map(|s| s.entity_assets()) {
        all.models.extend(ents.models);
        all.weapons.extend(ents.weapons);
    }
    for names in [&mut all.models, &mut all.weapons] {
        names.sort_unstable();
        names.dedup();
    }
    let bodies = crate::cod4_fly::load_bodies(install.home(), "mp_crash", &all).unwrap();
    Some((sessions, bodies))
}

/// One capture's client-side bullets (cod4-effects.md 12), traced from the posed `tag_flash`: per
/// shot the hit's distance and surface, the impact names and the `whizby`s the drawn eye hears.
fn replay_bullets(
    mut s: Cod4Session,
    (_, models, src): &Bodies,
    (sounds, effects): &mut crate::cod4_fly::Av,
) -> Bullets {
    use crate::play::cod4_players::Cod4Players;
    let world = crash_world().unwrap();
    s.set_world(world.clone());
    let mut players = Cod4Players::default();
    let (mut shots, mut names, mut whizby) = (Vec::new(), BTreeMap::new(), 0);
    let mut ms = 0.0;
    let mut eye = None;
    while !s.finished() {
        ms += 1000.0 / 60.0;
        s.step(ms).unwrap();
        let fired = s.take_fired();
        let flash = LastFlash::of(&fired, &mut players, Some(src), &HashMap::new());
        let Some(scene) = s.scene() else { continue };
        let weapons = weapon_list(s.gamestate().unwrap());
        for f in &fired {
            let defs = sounds.weapons.clone();
            let Some(hit) = first_bullet(
                f,
                &weapons,
                &defs,
                &flash,
                None,
                &world.clip,
                &s.level.shot_solids,
            ) else {
                continue;
            };
            assert!(hit.hit, "{hit:?}");
            shots.push(((hit.end - hit.start).length(), hit.surf));
            for p in effects.bullet_plays(f, &weapons, &hit) {
                *names.entry(p.key).or_default() += 1;
            }
            for c in sounds.bullet_cues(f, &weapons, &hit, eye) {
                if c.alias == "whizby" {
                    whizby += 1;
                } else {
                    *names.entry(c.alias).or_default() += 1;
                }
            }
        }
        let views: Vec<(u32, &BodyView)> = scene
            .entities
            .iter()
            .filter_map(|d| Some((d.number, d.body.as_ref()?)))
            .collect();
        players.posed(
            src,
            models,
            &views,
            &[],
            scene.render_time,
            scene.server_time,
        );
        eye = Some(scene.eye);
    }
    assert!(sounds.missing.is_empty(), "{:?}", sounds.missing);
    assert!(effects.missing.is_empty(), "{:?}", effects.missing);
    println!("shots {shots:?}, {names:?}, {whizby} whizbys");
    (shots, names, whizby)
}

/// 1.7 plays a whizby only to an eye 64 clear of both ends; most of the shooter's rounds strike
/// under 90 units out (cod4-effects.md 12).
#[test]
fn client_side_bullets_strike_the_world() {
    let Some(([spec, target], bodies)) =
        captures(["play-1.7-spec.txt", "play-1.7-kill-target.txt"])
    else {
        return;
    };
    let install = vcod_cod4::testing::cod4_install().unwrap();
    let (mut av, _) = crate::cod4_fly::load_av(install.home(), "mp_crash").unwrap();
    let (shots, names, _) = replay_bullets(spec, &bodies, &mut av);
    assert_eq!(shots.len(), 18);
    let effects: usize = names
        .iter()
        .filter(|(k, _)| k.ends_with(".efx"))
        .map(|(_, n)| n)
        .sum();
    let large: usize = names
        .iter()
        .filter(|(k, _)| k.starts_with("bullet_large_"))
        .map(|(_, n)| n)
        .sum();
    // Three rounds pass a plaster wall and strike the wood behind: six more of each
    // (cod4-effects.md 12.1).
    assert_eq!((effects, large), (24, 24), "{names:?}");
    for k in [
        "impacts/large_plaster_1_exit.efx",
        "bullet_large_exit_plaster",
        "impacts/large_woodhit.efx",
        "bullet_large_wood",
    ] {
        assert_eq!(names.get(k), Some(&3), "{k} in {names:?}");
    }
    assert!(
        shots.iter().all(|&(d, _)| d > 16.0 && d < 4000.0),
        "{shots:?}"
    );
    let (target, _, whizby) = replay_bullets(target, &bodies, &mut av);
    assert!(!target.is_empty());
    assert_eq!(whizby, 0);
}

/// What a capture's frames give [`crate::cod4_fx::frame_rounds`], the
/// rounds the client's frame plays.
struct Replayed {
    /// `sv_clientSideBullets` off the systeminfo.
    client_side: bool,
    /// The shots that ran client-side rounds.
    pub(super) shots: usize,
    /// Per server bullet hit event: its round, whether the drawn eye hears its whizby and whether
    /// its shooter is the drawn view's client.
    pub(super) server: Vec<(crate::cod4_fx::ServerRound, bool, bool)>,
    /// The dynamic entities the server rounds' legs struck: the leg
    /// and where.
    struck: Vec<((Vec3, Vec3), Vec3)>,
}

/// The shooters are posed as the client poses them.
fn replay_rounds(mut s: Cod4Session, (_, models, src): &Bodies) -> Replayed {
    use crate::play::cod4_players::Cod4Players;
    let world = crash_world().unwrap();
    let defs = crash_weapons().unwrap();
    s.set_world(world.clone());
    let si = s
        .gamestate()
        .and_then(|g| g.systeminfo("sv_clientSideBullets"));
    let client_side = crate::cod4_fx::client_side_bullets(si.as_deref());
    let mut players = Cod4Players::default();
    let (mut shots, mut server, mut struck) = (0, Vec::new(), Vec::new());
    let mut ms = 0.0;
    while !s.finished() {
        ms += 1000.0 / 60.0;
        s.step(ms).unwrap();
        let fired = s.take_fired();
        let flash = LastFlash::of(&fired, &mut players, Some(src), &HashMap::new());
        let Some(scene) = s.scene() else { continue };
        let weapons = weapon_list(s.gamestate().unwrap());
        let own = crate::cod4_fx::OwnView {
            client: Some(scene.view.client_num),
            eye: scene.eye,
            angles: scene.angles,
            flash: None,
            third_person: false,
        };
        let w = crate::cod4_fx::ShotWorld {
            clip: &world.clip,
            solids: &s.level.shot_solids,
        };
        let (hits, rounds) = crate::cod4_fx::frame_rounds(
            &fired,
            &weapons,
            &defs,
            &players.tags,
            &flash,
            Some(&own),
            w,
            client_side,
            &s.client().snapshots.last().unwrap().entities,
        );
        shots += hits.iter().filter(|h| !h.is_empty()).count();
        // The legs on the map's dynamic entities, as the frame hands
        // them on.
        let legs: Vec<Vec<_>> = rounds
            .iter()
            .map(|r| r.and_then(|r| r.leg).into_iter().collect())
            .collect();
        if let Some(d) = s.dynents.as_mut() {
            let now = scene.render_time;
            let done = crate::play::cod4_dynents::on_fired(
                d, &world, &fired, &weapons, &legs, None, 64.0, now,
            );
            struck.extend(done.struck.iter().map(|(i, st)| (legs[*i][0], st.at)));
        }
        for r in rounds.into_iter().flatten() {
            let heard = crate::cod4_audio::whizby_cue(r.muzzle, r.end, scene.eye).is_some();
            server.push((r, heard, scene.view.client_num == r.shooter));
        }
        let views: Vec<(u32, &BodyView)> = scene
            .entities
            .iter()
            .filter_map(|d| Some((d.number, d.body.as_ref()?)))
            .collect();
        players.posed(
            src,
            models,
            &views,
            &[],
            scene.render_time,
            scene.server_time,
        );
    }
    Replayed {
        client_side,
        shots,
        server,
        struck,
    }
}

/// `play-1.7-csb0-*` (cod4-combat.md 3.1, cod4-effects.md 12.4): an entry's leg runs from the
/// world's origin, the server leaving the events' `lerp.u` at 0.
#[test]
fn server_side_bullets_carry_every_round() {
    let files = [
        "play-1.7-csb0-target.txt",
        "play-1.7-csb0-shooter.txt",
        "play-1.7-kill-target.txt",
    ];
    let Some(([target, shooter, kill], bodies)) = captures(files) else {
        return;
    };
    for (name, s) in files.into_iter().zip([target, shooter]) {
        let Replayed {
            client_side,
            shots,
            server,
            struck,
        } = replay_rounds(s, &bodies);
        assert!(!client_side, "{name}");
        assert_eq!(shots, 0, "{name}: client-side shots");
        let n = server.len();
        let exits = server.iter().filter(|(r, ..)| r.leg.is_none()).count();
        assert!(
            n > 30 && exits > 0 && exits < n,
            "{name}: {exits} exits of {n}"
        );
        for (r, ..) in &server {
            assert_eq!(r.shooter, 1, "{name}");
            if let Some(leg) = r.leg {
                assert_eq!(leg, (Vec3::ZERO, r.end), "{name}");
            }
        }
        // The rounds that went on past the target to the cloth, 300
        // units and more past him (y 2380).
        let past = |own: bool| {
            let p = server
                .iter()
                .filter(|(r, _, o)| r.end.y > 2600.0 && *o == own);
            p.fold((0, 0), |(n, h), (_, w, _)| (n + 1, h + *w as usize))
        };
        let ((theirs, heard), (own, own_heard)) = (past(false), past(true));
        let short = server
            .iter()
            .filter(|(r, w, _)| r.end.y < 2600.0 && *w)
            .count();
        println!(
            "{name}: {n} rounds, {exits} exits; past: {heard} of {theirs} heard, \
                 {own_heard} of {own} with the shooter's view"
        );

        assert_eq!((short, own_heard), (0, 0), "{name}");
        if name.contains("target") {
            assert!(theirs > 0 && heard == theirs, "{name}");
        }
        // No prop lies on the lines from the world's origin to these
        // contacts.
        assert!(struck.is_empty(), "{name}: {struck:?}");
    }
    // Under 1 the shots run here and the events push nothing.
    let r = replay_rounds(kill, &bodies);
    assert!(r.client_side && r.shots > 0);
    assert!(!r.server.is_empty() && r.server.iter().all(|(r, ..)| r.leg.is_none()));
    assert!(r.struck.is_empty());
}

/// cod4-sound.md 4.
#[test]
fn footstep_surfaces_match_the_clip_map() {
    use vcod_cod4::collision::MASK_PLAYERSOLID;
    let Some(world) = crash_world() else { return };
    let mut by: BTreeMap<(u32, u32), usize> = BTreeMap::new();
    for name in [
        "play-1.7-walk.txt",
        "play-1.7-spec.txt",
        "play-1.7-kill-target.txt",
    ] {
        let text = std::fs::read_to_string(format!("{FIXTURES}/{name}")).unwrap();
        let mut s = Cod4Session::open_capture(&text).unwrap();
        let mut ms = 0.0;
        while !s.finished() {
            ms += 1000.0 / 60.0;
            s.step(ms).unwrap();
            for f in s.take_fired() {
                if !f.event.name().starts_with("EV_FOOTSTEP") {
                    continue;
                }
                let o = f.origin;
                let t = world.clip.trace(
                    o + glam::Vec3::Z,
                    o - glam::Vec3::Z * 16.0,
                    glam::Vec3::new(-15.0, -15.0, 0.0),
                    glam::Vec3::new(15.0, 15.0, 0.0),
                    MASK_PLAYERSOLID,
                );
                let ours = if t.surface_flags & 0x2000 != 0 {
                    0
                } else {
                    (t.surface_flags & 0x1f0_0000) >> 20
                };
                *by.entry((f.parm, ours)).or_default() += 1;
            }
        }
    }
    println!("(retail parm, our ground) {by:?}");
    // The event carries the snapshot's origin, not the cmd's: one asphalt step reads the caulk
    // under a curb's edge.
    let (right, wrong): (Vec<_>, Vec<_>) = by.iter().partition(|((a, b), _)| a == b);
    let n = |v: &[(&(u32, u32), &usize)]| v.iter().map(|(_, n)| **n).sum::<usize>();
    assert!(n(&right) >= 19 && n(&wrong) <= 1, "{by:?}");
    assert!(right.iter().any(|((a, _), _)| *a == 17) && right.iter().any(|((a, _), _)| *a == 22));
}

/// cod4-effects.md 12.
#[test]
fn own_shots_strike_mark_and_trace() {
    use crate::cod4_fx::OwnView;
    use crate::fx::sim::FxSystem;
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    let text = std::fs::read_to_string(format!("{FIXTURES}/play-1.7-kill-shooter.txt")).unwrap();
    let mut s = Cod4Session::open_capture(&text).unwrap();
    let mut map =
        crate::cod4_fly::load(install.home(), None, "mp_crash", &s.entity_assets()).unwrap();
    let (mut sounds, mut effects) = map.level.av.take().unwrap();
    let world = map.level.world.clone().unwrap();
    let fs = vcod_common::pk3::Pk3Fs::empty();
    let mut fx = FxSystem::new();
    for (k, v) in effects.take_effects().unwrap() {
        fx.insert(&k, v);
    }
    let marks_world = crate::marks::MarkWorld::build(&map.bsp, |_| true);
    let (mut shots, mut impacts, mut cues, mut marks, mut placed) = (0, 0, 0, Vec::new(), 0);
    let mut pierced: BTreeMap<(bool, bool), usize> = BTreeMap::new();
    let mut bodies = 0;
    let mut last = None;
    let mut now = 0.0f64;
    let mut ms = 0.0;
    while !s.finished() {
        ms += 1000.0 / 60.0;
        now += 1.0 / 60.0;
        s.step(ms).unwrap();
        let fired = s.take_fired();
        let Some(scene) = s.scene() else { continue };
        let weapons = weapon_list(s.gamestate().unwrap());
        let own = OwnView {
            client: Some(scene.view.client_num),
            eye: scene.eye,
            angles: scene.angles,
            flash: None,
            third_person: false,
        };
        for f in fired.iter().filter(|f| f.entity.is_none()) {
            let defs = sounds.weapons.clone();
            let Some(hit) = first_bullet(
                f,
                &weapons,
                &defs,
                &Default::default(),
                Some(&own),
                &world.clip,
                &s.level.shot_solids,
            ) else {
                continue;
            };
            assert!(hit.own && hit.hit, "{hit:?}");
            // In third person the same round's tracer starts 30 along
            // its way from the eye (cod4-effects.md 12.3).
            let third = OwnView {
                third_person: true,
                ..own
            };
            let t = first_bullet(
                f,
                &weapons,
                &defs,
                &Default::default(),
                Some(&third),
                &world.clip,
                &s.level.shot_solids,
            )
            .unwrap();
            assert_eq!((t.start, t.end), (hit.start, hit.end));
            assert_eq!(hit.muzzle, hit.start);
            let lead = t.muzzle - t.start;
            assert!((lead.length() - 30.0).abs() < 1e-3, "{lead}");
            assert!(lead.normalize().dot((t.end - t.start).normalize()) > 0.97);
            shots += 1;
            // A round into the target's box plays nothing here.
            bodies += usize::from(hit.body.is_some());
            // A penetrating round's further contacts play too; one
            // into a caulk floor (surface 0) only its sound.
            for p in hit.pierced.iter().flatten() {
                *pierced.entry((p.exit, p.surf == 0)).or_default() += 1;
            }
            effects.tracers(&mut fx, std::slice::from_ref(&hit), now, 16);
            for p in effects.bullet_plays(f, &weapons, &hit) {
                impacts += 1;
                effects.start(&mut fx, &fs, &p, now, None);
            }
            cues += sounds.bullet_cues(f, &weapons, &hit, Some(scene.eye)).len();
            if hit.body.is_none() {
                last = Some((f.clone(), weapons.clone(), hit));
            }
        }
        fx.step(1.0 / 60.0, now, None);
        fx.spawn_chained(&fs, now);
        for m in fx.take_marks(now) {
            placed += usize::from(!crate::marks::place(&marks_world, &m, 0).is_empty());
            assert_eq!(m.life_ms, None, "{}: no end", m.shader);
            marks.push(m.shader);
        }
    }
    println!(
        "{shots} own shots ({bodies} into a body), {impacts} impacts, {cues} cues, {} tracers, marks {marks:?}, {placed} placed, pierced {pierced:?}",
        effects.tracers
    );
    assert!(shots >= 10, "{shots}");
    let further: usize = pierced.values().sum();
    let bare = pierced
        .iter()
        .filter(|((_, b), _)| *b)
        .map(|(_, n)| n)
        .sum::<usize>();
    assert_eq!(
        (impacts, cues),
        (shots - bodies + further - bare, shots - bodies + further)
    );
    assert_eq!(marks.len(), impacts, "{marks:?}");
    assert_eq!(placed, impacts);
    // cod4-effects.md 21.1, the last round as if a car had stopped it
    let (f, weapons, mut hit) = last.unwrap();
    hit.entity = Some(70);
    for p in effects.bullet_plays(&f, &weapons, &hit) {
        effects.start(&mut fx, &fs, &p, now, None);
    }
    now += 1.0 / 60.0;
    fx.step(1.0 / 60.0, now, None);
    fx.spawn_chained(&fs, now);
    let on: Vec<_> = fx.take_marks(now).iter().map(|m| m.entity).collect();
    assert!(on.contains(&Some(70)), "a hole names what it hit: {on:?}");
    // cod4-effects.md 21: the world's of a mark's two materials
    let on_the_world = |m: &String| {
        let lit = map.materials.get(m).and_then(|m| m.phong?.cod4);
        lit.is_some_and(|c| c.light == vcod_common::material::Cod4Light::Lightmap)
    };
    assert!(marks.iter().all(on_the_world), "{marks:?}");
    // cod4-effects.md 21
    let takes = |name: &str| {
        let on = |m: u16| map.bsp.materials[usize::from(m)].name == name;
        assert!((map.bsp.soups.iter()).any(|s| on(s.material)), "{name}");
        !crate::marks::MarkWorld::build(&map.bsp, on)
            .lights()
            .is_empty()
    };
    assert!(takes("wc/me_brickwall_01"), "no mark on a wall");
    assert!(!takes("wc/me_fence_chainlink"), "a mark on a fence");
    assert!(!takes("wc/ch_godray01"), "a mark on a light shaft");
    // `cg_firstPersonTracerChance` 0.5.
    assert!(
        effects.tracers * 4 > shots && effects.tracers * 4 < shots * 3,
        "{}",
        effects.tracers
    );
    assert!(
        map.materials
            .get(crate::fx::cod2_tracer::COD4.material)
            .is_some()
    );
}

#[test]
fn kill_captures_play_their_hits() {
    let Some(shooter) = replay_av("play-1.7-kill-shooter.txt") else {
        return;
    };
    let target = replay_av("play-1.7-kill-target.txt").unwrap();
    for n in [&shooter, &target] {
        assert!(n.sounds_missing.is_empty(), "{:?}", n.sounds_missing);
        assert!(n.effects_missing.is_empty(), "{:?}", n.effects_missing);
    }
    // The shooter hears its own shots as the player.
    assert!(
        shooter.sounds.keys().any(|k| k.ends_with("_plr")),
        "{:?}",
        shooter.sounds
    );
    assert!(
        target
            .sounds
            .keys()
            .any(|k| k.starts_with("bullet_large_flesh")),
        "{:?}",
        target.sounds
    );
}

/// Snapshots leave the shooter's own view out.
#[test]
fn shooter_view_is_its_cmds_aim() {
    let text = std::fs::read_to_string(format!("{FIXTURES}/play-1.7-kill-shooter.txt")).unwrap();
    let mut s = Cod4Session::open_capture(&text).unwrap();
    let (mut on, mut off) = (0, 0);
    let mut ms = 0.0;
    while !s.finished() {
        ms += 1000.0 / 60.0;
        s.step(ms).unwrap();
        let Some(scene) = s.scene() else { continue };
        let own = s.gamestate().unwrap().client_num as u32;
        let Some(target) = scene
            .entities
            .iter()
            .find(|d| d.etype == ET_PLAYER && d.number != own)
        else {
            continue;
        };
        let d = target.origin + Vec3::Z * 40.0 - scene.eye;
        let yaw = d.y.atan2(d.x).to_degrees();
        let off_by = ((yaw - scene.angles.y + 540.0) % 360.0 - 180.0).abs();
        if off_by < 5.0 {
            on += 1;
        } else {
            off += 1;
        }
    }
    assert!(on > 3 * off, "on target {on} frames, off {off}");
}

/// mp_crash's brick rubble is a common_mp model (cod4-combat.md 10.2).
#[test]
fn a_round_meets_a_static_model_of_another_zone() {
    use vcod_common::contents::cod4::MASK_SHOT;
    let Some(world) = crash_world() else { return };
    let brick = world
        .clip
        .static_models
        .iter()
        .position(|m| (m.origin - Vec3::new(-529.1, 1447.7, 276.0)).length() < 0.2)
        .expect("the rubble piece");
    let m = &world.clip.static_models[brick];
    let mid = (m.absmin + m.absmax) * 0.5;
    let (start, end) = (mid.with_z(m.absmax.z + 1.0), mid.with_z(m.absmin.z - 1.0));
    let z = Vec3::ZERO;
    let mut tr = world.clip.trace(start, start, z, z, MASK_SHOT);
    assert_eq!(
        world
            .clip
            .trace_static_models(start, end, MASK_SHOT, &mut tr),
        Some(brick)
    );
}
