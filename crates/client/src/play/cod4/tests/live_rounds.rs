//! Our rounds and the bots' on a live server, against what the server
//! traces and bleeds.

use vcod_cod4::net::events::event_name;

use super::*;

/// The penetration walk (cod4-effects.md 12.1): the spawn's wall is 8 units of concrete, to the
/// east.
#[test]
fn cod4_live_own_rounds_pierce_the_wall_and_play_its_far_side() {
    use crate::cod4_fx::OwnView;
    use crate::play::input::Action;
    let Some(out) = live_join(|s, _, t0| {
        let install = vcod_cod4::testing::cod4_install().unwrap();
        let ((mut sounds, mut effects), _) =
            crate::cod4_fly::load_av(install.home(), "mp_crash").unwrap();
        let world = s.world().unwrap().clone();
        let frozen = |s: &Cod4Session| {
            s.client()
                .snapshots
                .last()
                .and_then(|x| x.ps.get("pm_flags"))
                .is_some_and(|f| f & 0x800 != 0)
        };
        let wait = clk_now();
        while frozen(s) && since(wait) < Duration::from_secs(30) {
            s.step(since(t0).as_secs_f64() * 1000.0).unwrap();
            s.take_commands();
            s.take_fired();
            clk_sleep(Duration::from_millis(16));
        }
        s.level.view = [0.0, 0.0];
        let (mut rounds, mut exits, mut names) = (0, 0, HashSet::new());
        let t1 = clk_now();
        while since(t1) < Duration::from_millis(1500) {
            let ms = since(t1).as_millis();
            s.input.key(Action::Attack, (300..900).contains(&ms));
            s.step(since(t0).as_secs_f64() * 1000.0).unwrap();
            s.take_commands();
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
            let defs = sounds.weapons.clone();
            for f in fired
                .iter()
                .filter(|f| f.name.starts_with("EV_FIRE_WEAPON"))
            {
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
                rounds += 1;
                exits += hit.pierced.iter().flatten().filter(|p| p.exit).count();
                names.extend(
                    effects
                        .bullet_plays(f, &weapons, &hit)
                        .into_iter()
                        .map(|p| p.key),
                );
                names.extend(
                    sounds
                        .bullet_cues(f, &weapons, &hit, None)
                        .into_iter()
                        .map(|c| c.alias),
                );
            }
            clk_sleep(Duration::from_millis(16));
        }
        s.input.key(Action::Attack, false);
        (
            rounds,
            exits,
            names,
            effects.missing.clone(),
            sounds.missing.clone(),
        )
    }) else {
        return;
    };
    let (rounds, exits, names, fx_missing, snd_missing) = out;
    println!("pierce: {rounds} rounds, {exits} exits, {names:?}");
    assert!(rounds >= 3, "{rounds}");
    assert_eq!(exits, rounds, "{names:?}");
    assert!(names.iter().any(|n| n.ends_with("_exit.efx")), "{names:?}");
    assert!(
        names.iter().any(|n| n.starts_with("bullet_large_exit")),
        "{names:?}"
    );
    assert!(
        fx_missing.is_empty() && snd_missing.is_empty(),
        "{fx_missing:?} {snd_missing:?}"
    );
}

/// cod4-effects.md 12.2: the client draws the spread off the seed of the server's `Bullet_Fire`;
/// the flesh hits are the server's `EV_BULLET_HIT`s.
#[test]
fn cod4_live_rounds_stop_on_the_bot_where_the_server_bleeds() {
    rounds_on_the_bot(false, false);
}

/// Up the sight, along the gun's angles with the gun spring's kick (cod4-combat.md 3.2).
#[test]
fn cod4_live_sighted_rounds_stop_on_the_bot_where_the_server_bleeds() {
    rounds_on_the_bot(true, false);
}

/// Hurt 280 ms before each burst, from ahead, from the right and from no direction: the kick comes
/// off the snapshot's `damageEvent` (cod4-combat.md 3.2).
#[test]
fn cod4_live_hurt_rounds_take_the_servers_damage_kick() {
    rounds_on_the_bot(false, true);
}

/// `play-1.7-lunge.txt` (cod4-pmove.md 19): the bot is 100 units ahead, past `player_meleeRange`
/// and inside `aim_automelee_range`.
#[test]
fn cod4_live_the_melee_key_lunges_at_a_bot_in_reach() {
    use crate::play::input::Action;
    let sets = [
        ("sv_cheats", "1"),
        ("scr_game_playerwaittime", "1"),
        ("scr_game_matchstarttime", "1"),
    ];
    let Some(out) = live_join_on("mp_crash", crash_world(), &sets, move |s, _, t0, tx| {
        let world = s.world().expect("world").clone();
        let step = |s: &mut Cod4Session, ms: u64| {
            let end = clk_now() + Duration::from_millis(ms);
            while clk_now() < end {
                s.step(since(t0).as_secs_f64() * 1000.0).unwrap();
                s.take_commands();
                // The frame's prediction, which the pick reads.
                s.scene();
                clk_sleep(Duration::from_millis(16));
            }
        };
        let flags = |s: &Cod4Session| {
            s.client()
                .snapshots
                .last()
                .and_then(|x| x.ps.get("pm_flags"))
                .unwrap_or(0)
        };
        let wait = clk_now();
        while flags(s) & 0x800 != 0 && since(wait) < Duration::from_secs(30) {
            step(s, 16);
        }
        let feet = |s: &Cod4Session| {
            let ps = &s.client().snapshots.last().unwrap().ps;
            Vec3::from(ps_word!(3 "origin").map(|w| ps.word_f32(w)))
        };
        let start = feet(s);
        let eye = start + Vec3::Z * 60.0;
        // A yaw along which a standing body's box crosses 150 units
        // of level floor (the bot stands at 100).
        let (lo, hi) = (Vec3::new(-16.0, -16.0, 0.0), Vec3::new(16.0, 16.0, 70.0));
        let yaw = (0..24).map(|k| k as f32 * 15.0).find(|y| {
            let d = Vec3::new(y.to_radians().cos(), y.to_radians().sin(), 0.0);
            let lift = Vec3::Z * 1.0;
            let t = world
                .clip
                .trace(start + lift, start + lift + d * 150.0, lo, hi, 0x281_0011);
            let level = [50.0, 100.0, 150.0].iter().all(|&r| {
                let p = start + d * r;
                let down = world.clip.trace(
                    p + Vec3::Z * 2.0,
                    p - Vec3::Z * 2.0,
                    Vec3::ZERO,
                    Vec3::ZERO,
                    1,
                );
                down.fraction < 1.0 && !down.startsolid
            });
            let sight = world
                .clip
                .trace(eye, eye + d * 200.0, Vec3::ZERO, Vec3::ZERO, 0x280_6831);
            t.fraction == 1.0 && !t.startsolid && level && sight.fraction == 1.0
        });
        let yaw = yaw.expect("an open yaw");
        let d = Vec3::new(yaw.to_radians().cos(), yaw.to_radians().sin(), 0.0);
        let at = start + d * 100.0;
        // Mortal, as retail's target is: the swing kills him and the
        // lunge runs on through where he stood.
        tx.send(Ctl::PinVictim(at.to_array())).unwrap();
        s.level.view = [0.0, yaw];
        step(s, 6000);
        let before = feet(s);
        // A script's longer reach asks for no lunge at him.
        s.own_rules.melee_range = 200.0;
        s.input.key(Action::Melee, true);
        step(s, 100);
        s.input.key(Action::Melee, false);
        step(s, 2000);
        let stood = feet(s).distance(before);
        s.own_rules = Default::default();
        s.input.key(Action::Melee, true);
        let (mut charged, mut path) = (false, Vec::new());
        let t1 = clk_now();
        while since(t1) < Duration::from_millis(1200) {
            step(s, 16);
            if since(t1) > Duration::from_millis(100) {
                s.input.key(Action::Melee, false);
            }
            charged |= flags(s) & vcod_cod4::pmove::pmf::MELEE_CHARGE != 0;
            path.push(feet(s));
        }
        let predicted = s.level.last_frame.as_ref().expect("a frame").ps.origin;
        (stood, before, at, charged, path, predicted, feet(s))
    }) else {
        return;
    };
    let (stood, before, bot, charged, path, predicted, server) = out;
    assert!(
        stood < 1.0,
        "lunged {stood} inside his own player_meleeRange"
    );
    println!("from {before} bot {bot} path {path:?}");
    assert!(charged, "the server never ran the charge");
    // At least the lunge's 100 units toward him (the forced forward
    // key walks on while the charge lasts).
    let toward = (server - before)
        .truncate()
        .dot((bot - before).truncate().normalize());
    assert!(toward > 100.0, "moved {toward} toward him");
    // The lunge's first snapshot moves at its speed, not the walk's.
    let first = path
        .windows(2)
        .map(|w| (w[1] - w[0]).truncate().length())
        .fold(0.0, f32::max);
    assert!(first > 15.0, "fastest snapshot step {first}");
    assert!(predicted.distance(server) < 0.5, "{predicted} {server}");
}

/// A script mover with no `solid`, traced by its model's collision (`CG_LocationalTraceDObj`,
/// cod4-combat.md 13.1). The laser's plain trace passes it (cod4-effects.md 23).
#[test]
fn cod4_live_own_rounds_stop_on_a_car_where_the_servers_do() {
    use crate::cod4_fx::OwnView;
    use crate::play::input::Action;
    let sets = [
        ("sv_cheats", "1"),
        ("scr_game_playerwaittime", "1"),
        ("scr_game_matchstarttime", "1"),
    ];
    let Some(out) = live_join_on("mp_crash", crash_world(), &sets, move |s, _, t0, tx| {
        let defs = crash_weapons().unwrap();
        let world = s.world().unwrap().clone();
        let step = |s: &mut Cod4Session, ms: u64| {
            let end = clk_now() + Duration::from_millis(ms);
            let mut fired = Vec::new();
            while clk_now() < end {
                s.step(since(t0).as_secs_f64() * 1000.0).unwrap();
                s.take_commands();
                fired.extend(s.take_fired());
                clk_sleep(Duration::from_millis(16));
            }
            fired
        };
        let frozen = |s: &Cod4Session| {
            s.client()
                .snapshots
                .last()
                .and_then(|x| x.ps.get("pm_flags"))
                .is_some_and(|f| f & 0x800 != 0)
        };
        let wait = clk_now();
        while frozen(s) && since(wait) < Duration::from_secs(30) {
            step(s, 16);
        }
        let (mtx, mrx) = std::sync::mpsc::channel();
        tx.send(Ctl::Models(mtx)).unwrap();
        let models: ModelList = loop {
            step(s, 16);
            if let Ok(v) = mrx.try_recv() {
                break v;
            }
        };
        let ps = &s.client().snapshots.last().unwrap().ps;
        let feet = Vec3::from(ps_word!(3 "origin").map(|w| ps.word_f32(w)));
        let mut cars: Vec<_> = models.iter().filter(|m| m.2).collect();
        cars.sort_by(|a, b| a.1.distance(feet).total_cmp(&b.1.distance(feet)));
        // A spot 160 units off a car, on the floor, whose eye sees
        // the car's doors over open air.
        let spot = cars.iter().find_map(|c| {
            (0..16).find_map(|k| {
                let y = (k as f32 * 22.5).to_radians();
                let d = Vec3::new(y.cos(), y.sin(), 0.0);
                let spot = c.1 + d * 160.0;
                let (top, bottom) = (spot + Vec3::Z * 64.0, spot - Vec3::Z * 128.0);
                let down = world
                    .clip
                    .trace(top, bottom, Vec3::ZERO, Vec3::ZERO, 0x281_0011);
                if down.startsolid || down.fraction >= 1.0 {
                    return None;
                }
                let floor = top.lerp(bottom, down.fraction) + Vec3::Z * 0.125;
                if (floor.z - c.1.z).abs() > 32.0 {
                    return None;
                }
                let (lo, hi) = (Vec3::new(-16.0, -16.0, 0.0), Vec3::new(16.0, 16.0, 70.0));
                let room = world.clip.trace(floor, floor, lo, hi, 0x281_0011);
                if room.startsolid {
                    return None;
                }
                let aim = c.1 + Vec3::Z * 22.0;
                let eye = floor + Vec3::Z * 60.0;
                let t = world
                    .clip
                    .trace(eye, aim, Vec3::ZERO, Vec3::ZERO, 0x280_6831);
                (t.fraction == 1.0).then_some((c.0, floor, aim))
            })
        });
        let (car, spot, aim) = spot.expect("no open spot 160 units off a car");
        let to = aim - (spot + Vec3::Z * 60.0);
        let yaw = to.y.atan2(to.x).to_degrees();
        // `setviewpos` places the eye.
        s.command(&format!(
            "setviewpos {} {} {} {yaw}",
            spot.x,
            spot.y,
            spot.z + 60.0
        ));
        step(s, 1500);
        let ps = &s.client().snapshots.last().unwrap().ps;
        let eye = Vec3::from(ps_word!(3 "origin").map(|w| ps.word_f32(w))) + Vec3::Z * 60.0;
        let off = eye.truncate().distance(spot.truncate());
        assert!(off <= 1.0, "knocked {off} off the spot by the car");
        let to = aim - eye;
        s.level.view = [
            -to.z.atan2(to.truncate().length()).to_degrees(),
            to.y.atan2(to.x).to_degrees(),
        ];
        step(s, 500);
        let weapons = weapon_list(s.gamestate().unwrap());
        let mut rounds = Vec::new();
        let t1 = clk_now();
        while since(t1) < Duration::from_millis(1600) {
            // Two short bursts: the car must not burn out.
            let ms = since(t1).as_millis() % 800;
            s.input.key(Action::Attack, ms < 100);
            s.step(since(t0).as_secs_f64() * 1000.0).unwrap();
            s.take_commands();
            let scene = s.scene();
            let fired = s.take_fired();
            let Some(scene) = scene else {
                clk_sleep(Duration::from_millis(16));
                continue;
            };
            let own = OwnView {
                client: Some(scene.view.client_num),
                eye: scene.eye,
                angles: scene.angles,
                flash: None,
                third_person: false,
            };
            for f in fired
                .iter()
                .filter(|f| f.name.starts_with("EV_FIRE_WEAPON"))
            {
                if let Some(h) = first_bullet(
                    f,
                    &weapons,
                    &defs,
                    &Default::default(),
                    Some(&own),
                    &world.clip,
                    &s.level.shot_solids,
                ) {
                    let dir = (h.end - h.start).normalize_or_zero();
                    let laser = crate::cod4_laser::Laser::new(
                        (h.start, glam::Quat::from_rotation_arc(Vec3::X, dir)),
                        scene.eye,
                        crate::cod4_fx::ShotWorld {
                            clip: &world.clip,
                            solids: &s.level.shot_solids,
                        },
                        scene.view.client_num,
                        false,
                    );
                    let past = laser.end.distance(h.start) - h.end.distance(h.start);
                    assert!(
                        past > 10.0,
                        "the laser {past} past the round's end on the car"
                    );
                    rounds.push((h.start, h.end));
                }
            }
            clk_sleep(Duration::from_millis(16));
        }
        s.input.key(Action::Attack, false);
        let lines = rounds
            .iter()
            .map(|&(a, b)| (a, a + (b - a).normalize_or_zero() * 8192.0))
            .collect();
        let (htx, hrx) = std::sync::mpsc::channel();
        tx.send(Ctl::ModelTrace(lines, htx)).unwrap();
        let server: ModelHits = loop {
            step(s, 16);
            if let Ok(v) = hrx.try_recv() {
                break v;
            }
        };
        (car, rounds, server)
    }) else {
        return;
    };
    let (car, rounds, server) = out;
    println!("car {car} rounds {rounds:?}\nserver {server:?}");
    assert!(rounds.len() >= 4, "{rounds:?}");
    // The wire carries the car's origin in whole units (`play-1.7-spec.txt`), so the client's car
    // is a tenth of a unit off the server's on each axis.
    for ((_, end), (sv_end, sv_car)) in rounds.iter().zip(&server) {
        assert_eq!(*sv_car, Some(car), "the server's round missed the car");
        assert!(
            end.distance(*sv_end) < 0.5,
            "ours {end} the server's {sv_end}"
        );
    }
}

/// Strafing, then with the breath held.
#[test]
fn cod4_live_a_scoped_round_leaves_along_the_drawn_view() {
    scoped_rounds(None);
    scoped_rounds(Some("0.05 0.05"));
}

/// `bob` is the server's `bg_bobAmplitudeStanding`, 0.007 on a stock one.
fn scoped_rounds(bob: Option<&'static str>) {
    use crate::play::input::Action;
    let mut sets = vec![
        ("sv_cheats", "1"),
        ("scr_game_playerwaittime", "1"),
        ("scr_game_matchstarttime", "1"),
    ];
    sets.extend(bob.map(|v| ("bg_bobAmplitudeStanding", v)));
    let class = "sniper_mp,0";
    let Some((drawn, shots)) =
        live_join_as("mp_crash", crash_world(), &sets, class, |s, _, t0, tx| {
            let mut drawn = Vec::new();
            let mut frame = |s: &mut Cod4Session| {
                let scene = super::live_play::kick_frame(s, t0)?;
                let ps = &s.level.last_frame.as_ref()?.ps;
                let level_eye = ps.origin + Vec3::Z * ps.view_height_current;
                let bobbed = scene.eye.distance(level_eye);
                drawn.push((
                    ps.command_time,
                    scene.eye,
                    scene.drawn_angles,
                    scene.angles,
                    bobbed,
                ));
                Some(ps.weapon_pos_frac)
            };
            let end = since(t0) + Duration::from_secs(30);
            while since(t0) < end && frame(s) != Some(1.0) {
                s.input.key(Action::Ads, true);
            }
            let start = since(t0);
            while since(t0) - start < Duration::from_millis(9000) {
                let ms = (since(t0) - start).as_millis();
                let strafes = ms < 5000;
                s.input.key(Action::Left, strafes && ms % 1000 < 500);
                s.input.key(Action::Right, strafes && ms % 1000 >= 500);
                s.input.key(Action::HoldBreath, !strafes);
                s.input
                    .key(Action::Attack, (700..800).contains(&(ms % 2200)));
                frame(s);
            }
            let (stx, srx) = std::sync::mpsc::channel();
            tx.send(Ctl::Shots(stx)).unwrap();
            let shots = loop {
                frame(s);
                if let Ok(shots) = srx.try_recv() {
                    break shots;
                }
            };
            (drawn, shots)
        })
    else {
        return;
    };
    assert!(shots.len() >= 3, "{shots:?}");
    let forward = |a: Vec3| vcod_common::x87::angle_vectors(a)[0];
    let (mut swayed, mut bobbed) = (0.0f32, 0.0f32);
    for (t, start, aimed, _) in &shots {
        let k = drawn.partition_point(|d| d.0 < *t);
        let (_, _, view, still, _) = drawn[k - 1];
        let eye = drawn[k].1;
        bobbed = bobbed.max(drawn[k].4);
        let aim = (*aimed - *start).normalize();
        let off = aim.cross(forward(view)).length().to_degrees();
        let unswayed = aim.cross(forward(still)).length().to_degrees();
        assert!(off < 0.03, "round at {t}: {off} degrees off the drawn view");
        assert!(
            eye.distance(*start) < 0.1,
            "round at {t}: {start} from {eye}"
        );
        swayed = swayed.max(unswayed);
    }
    assert!(swayed > 0.1, "no round swayed: {swayed}");
    // The view's kick and the eye's, 0.46 each on a stock server.
    let changed = bob.is_some();
    assert_eq!(swayed > 1.5, changed, "bob {bob:?} turns by {swayed}");
    assert_eq!(bobbed > 1.5, changed, "bob {bob:?} moves the eye {bobbed}");
}

/// The sight key held through a hit: what the server's snapshots hold, and the prediction over
/// each cmd past them.
#[test]
fn cod4_live_a_hit_drops_the_scope_under_the_dvar() {
    use crate::play::input::Action;
    for dvar in ["0", "1"] {
        let sets = [
            ("sv_cheats", "1"),
            ("scr_game_playerwaittime", "1"),
            ("scr_game_matchstarttime", "1"),
            ("player_scopeExitOnDamage", dvar),
        ];
        let class = "sniper_mp,0";
        let Some(rows) = live_join_as("mp_crash", crash_world(), &sets, class, |s, _, t0, tx| {
            s.input.key(Action::Ads, true);
            let frame = |s: &mut Cod4Session| {
                super::live_play::kick_frame(s, t0)?;
                // `cg.nextSnap`, which the scene predicted from.
                let (snaps, now) = (&s.client().snapshots, s.level.cg_time?);
                let next = snaps.iter().find(|x| x.server_time.raw() > now);
                let snap = &next.or(snaps.last())?.ps;
                let ours = &s.level.last_frame.as_ref()?.ps;
                let ahead = ours.command_time > snap.get("commandTime")? as i32;
                let count = snap.get("damageCount")?;
                let theirs = snap.get_f32("fWeaponPosFrac")?;
                Some((count, ahead, theirs, ours.weapon_pos_frac))
            };
            let end = since(t0) + Duration::from_secs(30);
            while since(t0) < end && frame(s).is_none_or(|f| f.2 != 1.0) {}
            tx.send(Ctl::Hurt(40, None)).unwrap();
            let start = since(t0);
            let mut rows = Vec::new();
            while since(t0) - start < Duration::from_millis(2500) {
                rows.extend(frame(s));
            }
            rows
        }) else {
            return;
        };
        let hurt: Vec<_> = rows.iter().filter(|r| r.0 != 0 && r.1).collect();
        assert!(hurt.len() > 10, "{rows:?}");
        let want = if dvar == "1" { 0.0 } else { 1.0 };
        let server = rows.iter().map(|r| r.2).fold(1.0, f32::min);
        assert_eq!(server, want, "the server under {dvar}");
        assert!(
            hurt.iter().all(|r| r.3 == want),
            "ours under {dvar}: {hurt:?}"
        );
        assert_eq!(rows.last().unwrap().3, 1.0, "up again under {dvar}");
    }
}

fn rounds_on_the_bot(sighted: bool, hurt: bool) {
    use crate::cod4_fx::OwnView;
    use crate::play::input::Action;
    let sets = [
        ("sv_cheats", "1"),
        ("scr_game_playerwaittime", "1"),
        ("scr_game_matchstarttime", "1"),
    ];
    let Some(out) = live_join_on("mp_crash", crash_world(), &sets, move |s, _, t0, tx| {
        let install = vcod_cod4::testing::cod4_install().unwrap();
        let ((sounds, mut effects), _) =
            crate::cod4_fly::load_av(install.home(), "mp_crash").unwrap();
        let world = s.world().unwrap().clone();
        // The scene too: its prediction has to run the aim block on every cmd from the spawn on, as
        // the server's think does, or the idle drift's clock starts late.
        let step = |s: &mut Cod4Session, ms: u64| {
            let end = clk_now() + Duration::from_millis(ms);
            let mut fired = Vec::new();
            while clk_now() < end {
                s.step(since(t0).as_secs_f64() * 1000.0).unwrap();
                s.take_commands();
                s.scene();
                fired.extend(s.take_fired());
                clk_sleep(Duration::from_millis(16));
            }
            fired
        };
        let frozen = |s: &Cod4Session| {
            s.client()
                .snapshots
                .last()
                .and_then(|x| x.ps.get("pm_flags"))
                .is_some_and(|f| f & 0x800 != 0)
        };
        let wait = clk_now();
        while frozen(s) && since(wait) < Duration::from_secs(30) {
            step(s, 16);
        }
        // A yaw along which the eye sees 400 units of open floor.
        let ps = &s.client().snapshots.last().unwrap().ps;
        let feet = Vec3::from(ps_word!(3 "origin").map(|w| ps.word_f32(w)));
        let eye = feet + Vec3::Z * 60.0;
        let yaw = (0..24).map(|k| k as f32 * 15.0).find(|y| {
            let d = Vec3::new(y.to_radians().cos(), y.to_radians().sin(), 0.0);
            let t = world
                .clip
                .trace(eye, eye + d * 400.0, Vec3::ZERO, Vec3::ZERO, 0x280_6831);
            let down = world.clip.trace(
                feet + d * 200.0 + Vec3::Z * 8.0,
                feet + d * 200.0 - Vec3::Z * 8.0,
                Vec3::ZERO,
                Vec3::ZERO,
                1,
            );
            t.fraction == 1.0 && down.fraction < 1.0
        });
        let yaw = yaw.expect("no open 400 units round the spawn");
        let d = Vec3::new(yaw.to_radians().cos(), yaw.to_radians().sin(), 0.0);
        let at = feet + d * 200.0;
        tx.send(Ctl::PinBot(at.to_array())).unwrap();
        // At his chest, 15 under the eye: level, the hip spread puts rounds over his head.
        s.level.view = [15f32.atan2(200.0).to_degrees(), yaw];
        s.input.key(Action::Ads, sighted);
        step(s, 6000);
        let weapons = weapon_list(s.gamestate().unwrap());
        let defs = sounds.weapons.clone();
        let (mut rounds, mut bleeds, mut own_plays) = (Vec::new(), Vec::new(), 0);
        let mut flesh = Vec::new();
        let mut body = None;
        let mut hurts = 0;
        let t1 = clk_now();
        while since(t1) < Duration::from_millis(4700) {
            // Bursts a second and more apart, the spread settled between them, the last strafing.
            let ms = since(t1).as_millis() % 1300;
            let burst = since(t1).as_millis() / 1300;
            if hurt && hurts <= burst && ms >= 20 {
                let view = Vec3::new(0.0, yaw, 0.0);
                let [f, r, _] = vcod_common::x87::angle_vectors(view);
                let dir = [Some(f.to_array()), Some(r.to_array()), None];
                tx.send(Ctl::Hurt(40, dir[hurts as usize % 3])).unwrap();
                hurts += 1;
            }
            s.input.key(Action::Ads, sighted);
            // Hurt, the burst waits 280 ms: the snapshot with the hit has to reach the predictor
            // first, and the kick (out by 500 ms) still turns the rounds.
            let burst_at = if hurt { 300..450 } else { 0..150 };
            s.input.key(Action::Attack, burst_at.contains(&ms));
            s.input
                .key(Action::Left, since(t1) > Duration::from_millis(3700));
            s.step(since(t0).as_secs_f64() * 1000.0).unwrap();
            s.take_commands();
            // The scene first, as the client's frame takes it: our own shots leave along this
            // frame's view, before the recoil moves it.
            let scene = s.scene();
            let fired = s.take_fired();
            let Some(scene) = scene else {
                clk_sleep(Duration::from_millis(16));
                continue;
            };
            let own = OwnView {
                client: Some(scene.view.client_num),
                eye: scene.eye,
                angles: scene.angles,
                flash: None,
                third_person: false,
            };
            for f in &fired {
                if f.name == "EV_BULLET_HIT" {
                    let surf = f
                        .state
                        .as_ref()
                        .map_or(0, |e| e.0[es_word!(ET_EVENTS, "surfType")]);
                    if surf == 7 {
                        bleeds.push(f.origin);
                        flesh.extend(
                            effects
                                .plays(f, &weapons, &|_| String::new(), &HashMap::new(), None)
                                .into_iter()
                                .map(|p| p.key),
                        );
                    }
                    continue;
                }
                if !f.name.starts_with("EV_FIRE_WEAPON") {
                    continue;
                }
                let world = crate::cod4_fx::ShotWorld {
                    clip: &world.clip,
                    solids: &s.level.shot_solids,
                };
                for hit in crate::cod4_fx::client_bullets(
                    f,
                    &weapons,
                    &defs,
                    &Default::default(),
                    Some(&own),
                    world,
                ) {
                    body = body.or(hit.body);
                    // Past the body the round goes on, and what it
                    // meets beyond plays; the body itself never.
                    if hit.body.is_some() {
                        let plays = effects.bullet_plays(f, &weapons, &hit).len();
                        own_plays += plays.saturating_sub(hit.pierced.iter().flatten().count());
                    }
                    let (seed, spread) = f.aim.map_or((-1, 0.0), |a| (a.seed, a.spread));
                    rounds.push((seed, hit.start, hit.end, hit.body, spread));
                }
            }
            clk_sleep(Duration::from_millis(16));
        }
        s.input.key(Action::Attack, false);
        s.input.key(Action::Left, false);
        step(s, 300);
        let (stx, srx) = std::sync::mpsc::channel();
        tx.send(Ctl::Shots(stx)).unwrap();
        let mut shots = None;
        while shots.is_none() {
            step(s, 16);
            shots = srx.try_recv().ok();
        }
        (rounds, bleeds, flesh, own_plays, body, at, shots.unwrap())
    }) else {
        return;
    };
    let (rounds, bleeds, flesh, own_plays, body, at, shots) = out;
    println!(
        "rounds {rounds:?}\nbleeds {bleeds:?}\nflesh {flesh:?}\nbody {body:?} at {at}\nserver {shots:?}"
    );
    assert!(rounds.len() >= 6, "{rounds:?}");
    // Most rounds stop on the bot's box and play nothing of their own
    // (hurt, the kick throws the rounds about).
    let on_body = rounds.iter().filter(|r| r.3.is_some()).count();
    assert!(body.is_some(), "{rounds:?}");
    assert!(hurt || on_body * 2 >= rounds.len(), "{rounds:?}");
    assert_eq!(own_plays, 0, "a round into a bot played an impact on him");
    // The spread's scale is the client's last frame's and the server's last end frame's, which part
    // during a burst: compare at the client's own spread.
    let dir = |a: Vec3, b: Vec3| (b - a).normalize();
    let tan = |deg: f32| (deg * 0.017_453_292).tan();
    // `Vec3::angle_between`'s f32 `acos` reads in steps of 0.004 degrees near 0, so the angle comes
    // off the cross and dot in f64.
    let degrees = |a: Vec3, b: Vec3| {
        let (a, b) = (a.as_dvec3(), b.as_dvec3());
        a.cross(b).length().atan2(a.dot(b)).to_degrees()
    };
    let mut exact = 0;
    let stood = rounds[0].1;
    let strafed = rounds.iter().filter(|r| r.1.distance(stood) > 8.0).count();
    assert!(strafed >= 2, "{strafed} rounds strafing: {rounds:?}");
    for (t, start, end, _, spread) in &rounds {
        let sv = shots.iter().find(|s| s.0 == *t);
        let sv = sv.unwrap_or_else(|| panic!("no server round at {t}: {shots:?}"));
        let (aimed, sv_end) = (sv.2, sv.3);
        assert!(
            start.distance(sv.1) < 0.01,
            "round at {t}: starts at {start}, the server's at {}",
            sv.1
        );
        // The disc point off the seed (`Bullet_RandomDir`), at the
        // client's spread, along the server's offset's direction.
        let (x, y) = vcod_cod4::bullet::random_dir(*t);
        let range = aimed.distance(sv.1);
        let off = (sv_end - aimed).normalize_or_zero() * x.hypot(y) * range * tan(*spread);
        let deg = degrees(dir(*start, *end), dir(sv.1, aimed + off));
        // Hurt, a round's kick is the server's to a frame: which frame runs a cmd depends on when
        // its packet goes out, up to 1.3 degrees (cod4-combat.md 3.2).
        let bound = if hurt { 1.5 } else { 0.05 };
        assert!(
            deg < bound,
            "round at {t}: {deg} degrees off the server's disc point"
        );
        exact += usize::from(degrees(dir(*start, *end), dir(sv.1, sv_end)) < 0.05);
    }
    assert!(exact >= 2, "{exact} of {} exact", rounds.len());
    // The first burst's first round plays too, though the loop's first
    // frame is the session's first scene since the spawn.
    assert_eq!(rounds[0].0, shots[0].0, "{rounds:?}");
    // The server bled the axis bot where our rounds stopped on him.
    assert!(!bleeds.is_empty());
    for b in &bleeds {
        let near = rounds
            .iter()
            .filter(|r| r.3.is_some())
            .map(|r| r.2.distance(*b))
            .fold(f32::MAX, f32::min);
        assert!(near < 24.0, "bleed {b} {near} from our nearest round");
    }
    assert!(flesh.iter().any(|k| k.contains("flesh")), "{flesh:?}");
}

/// cod4-effects.md 12.2: the pellet's seed is the cmd's time plus its index; `DrawBulletImpacts`
/// (iw3mp.exe 0x4567f2) rolls the tracer once a shot.
#[test]
fn cod4_live_own_shotgun_pellets_share_one_tracer_roll() {
    use crate::cod4_fx::OwnView;
    use crate::play::input::Action;
    let sets = [
        ("scr_game_playerwaittime", "1"),
        ("scr_game_matchstarttime", "1"),
    ];
    let Some(out) = live_join_as(
        "mp_crash",
        crash_world(),
        &sets,
        "demolitions_mp,0",
        |s, _, t0, tx| {
            let install = vcod_cod4::testing::cod4_install().unwrap();
            let ((sounds, mut effects), _) =
                crate::cod4_fly::load_av(install.home(), "mp_crash").unwrap();
            let world = s.world().unwrap().clone();
            let mut fx = crate::fx::sim::FxSystem::new();
            let step = |s: &mut Cod4Session, ms: u64| {
                let end = clk_now() + Duration::from_millis(ms);
                while clk_now() < end {
                    s.step(since(t0).as_secs_f64() * 1000.0).unwrap();
                    s.take_commands();
                    s.scene();
                    s.take_fired();
                    clk_sleep(Duration::from_millis(16));
                }
            };
            step(s, 3000);
            let weapons = weapon_list(s.gamestate().unwrap());
            let defs = sounds.weapons.clone();
            // (seed, spread, pellets' start and end, tracers drawn).
            let mut shots = Vec::new();
            for press in 0..8 {
                // The pump's rechamber done between two presses.
                let t1 = clk_now();
                while since(t1) < Duration::from_millis(1600) {
                    s.input
                        .key(Action::Attack, since(t1) < Duration::from_millis(100));
                    s.step(since(t0).as_secs_f64() * 1000.0).unwrap();
                    s.take_commands();
                    let scene = s.scene();
                    let fired = s.take_fired();
                    let Some(scene) = scene else {
                        clk_sleep(Duration::from_millis(16));
                        continue;
                    };
                    let own = OwnView {
                        client: Some(scene.view.client_num),
                        eye: scene.eye,
                        angles: scene.angles,
                        flash: None,
                        third_person: false,
                    };
                    for f in fired
                        .iter()
                        .filter(|f| f.entity.is_none() && f.name.starts_with("EV_FIRE_WEAPON"))
                    {
                        let shot_world = crate::cod4_fx::ShotWorld {
                            clip: &world.clip,
                            solids: &s.level.shot_solids,
                        };
                        let hits = crate::cod4_fx::client_bullets(
                            f,
                            &weapons,
                            &defs,
                            &Default::default(),
                            Some(&own),
                            shot_world,
                        );
                        let drawn = effects.tracers(&mut fx, &hits, f64::from(press), 16);
                        let aim = f.aim.expect("our shot's aim");
                        let rounds: Vec<_> = hits.iter().map(|h| (h.start, h.end)).collect();
                        shots.push((aim.seed, aim.spread, rounds, drawn));
                    }
                    clk_sleep(Duration::from_millis(16));
                }
            }
            s.input.key(Action::Attack, false);
            step(s, 300);
            let (stx, srx) = std::sync::mpsc::channel();
            tx.send(Ctl::Shots(stx)).unwrap();
            let mut server = None;
            while server.is_none() {
                step(s, 16);
                server = srx.try_recv().ok();
            }
            (shots, server.unwrap())
        },
    ) else {
        return;
    };
    let (shots, server) = out;
    println!("client {shots:?}\nserver {server:?}");
    assert!(shots.len() >= 6, "{} shots", shots.len());
    let tan = |deg: f32| (deg * 0.017_453_292).tan();
    let dir = |a: Vec3, b: Vec3| (b - a).normalize();
    let mut rolled = [0; 2];
    for (seed, spread, rounds, drawn) in &shots {
        assert!(rounds.len() > 1, "not a shotgun: {} rounds", rounds.len());
        assert!(
            *drawn == 0 || *drawn == rounds.len(),
            "{drawn} tracers for {} pellets",
            rounds.len()
        );
        rolled[usize::from(*drawn > 0)] += 1;
        let pellets: Vec<_> = server.iter().filter(|r| r.0 == *seed).collect();
        assert_eq!(pellets.len(), rounds.len(), "server pellets at {seed}");
        for (k, ((start, end), sv)) in rounds.iter().zip(&pellets).enumerate() {
            let (x, y) = vcod_cod4::bullet::random_dir(seed + k as i32);
            let (aimed, sv_end) = (sv.2, sv.3);
            let range = aimed.distance(sv.1);
            let off = (sv_end - aimed).normalize_or_zero() * x.hypot(y) * range * tan(*spread);
            let deg = dir(*start, *end)
                .angle_between(dir(sv.1, aimed + off))
                .to_degrees();
            assert!(deg < 0.05, "pellet {k} at {seed}: {deg} degrees off");
        }
    }
    assert!(rolled[0] > 0 && rolled[1] > 0, "rolls {rolled:?}");
}

/// `CG_GuessSpreadForWeapon` and 0x456200 read the stance and sight off his legs anim's movetype
/// bits (cod4-effects.md 12.2). A crouched run reads standing.
#[test]
fn cod4_live_a_bots_rounds_spread_by_his_legs_anim() {
    use crate::play::cod4_players::Cod4Players;
    use vcod_cod4::pmove::anim::{ANIM_TOGGLEBIT, LegsPose};
    let sets = [
        ("scr_game_playerwaittime", "1"),
        ("scr_game_matchstarttime", "1"),
    ];
    let Some((shots, table, throws, names)) =
        live_join_on("mp_crash", crash_world(), &sets, |s, _, t0, tx| {
            let install = vcod_cod4::testing::cod4_install().unwrap();
            let (_, _, src) =
                crate::cod4_fly::load_bodies(install.home(), "mp_crash", &s.entity_assets())
                    .unwrap();
            let mut players = Cod4Players::default();
            let table = players.legs_movetypes(&src).unwrap();
            let throws = players.fire_event_legs(&src).unwrap();
            s.legs_movetypes = Some(table.clone());
            let world = s.world().unwrap().clone();
            // Past the prematch's freeze.
            let wait = clk_now();
            while since(wait) < Duration::from_secs(30)
                && s.client()
                    .snapshots
                    .last()
                    .and_then(|x| x.ps.get("pm_flags"))
                    .is_some_and(|f| f & 0x800 != 0)
            {
                s.step(since(t0).as_secs_f64() * 1000.0).unwrap();
                s.take_commands();
                s.take_fired();
                clk_sleep(Duration::from_millis(16));
            }
            let ps = &s.client().snapshots.last().unwrap().ps;
            let feet = Vec3::from(ps_word!(3 "origin").map(|w| ps.word_f32(w)));
            let eye = feet + Vec3::Z * 60.0;
            let yaw = (0..24).map(|k| k as f32 * 15.0).find(|y| {
                let d = Vec3::new(y.to_radians().cos(), y.to_radians().sin(), 0.0);
                let t = world
                    .clip
                    .trace(eye, eye + d * 400.0, Vec3::ZERO, Vec3::ZERO, 0x280_6831);
                let down = world.clip.trace(
                    feet + d * 200.0 + Vec3::Z * 8.0,
                    feet + d * 200.0 - Vec3::Z * 8.0,
                    Vec3::ZERO,
                    Vec3::ZERO,
                    1,
                );
                t.fraction == 1.0 && down.fraction < 1.0
            });
            let yaw = yaw.expect("no open 400 units round the spawn");
            let d = Vec3::new(yaw.to_radians().cos(), yaw.to_radians().sin(), 0.0);
            tx.send(Ctl::PinShooter((feet + d * 200.0).to_array()))
                .unwrap();
            s.level.view = [0.0, yaw];
            let mut shots = Vec::new();
            let t1 = clk_now();
            while since(t1) < Duration::from_secs(20) && shots.len() < 12 {
                s.step(since(t0).as_secs_f64() * 1000.0).unwrap();
                s.take_commands();
                // The window's frame: its scene loads the level's defs.
                s.scene();
                for f in s.take_fired() {
                    // Another's shot: our own carry no entity.
                    let (Some(_), Some(e), Some(aim)) = (f.entity, f.state.as_ref(), f.aim) else {
                        continue;
                    };
                    if !f.name.starts_with("EV_FIRE_WEAPON") {
                        continue;
                    }
                    let wire = e.0[es_word!(ET_PLAYER, "legsAnim")] & !ANIM_TOGGLEBIT;
                    let def = s.level_def(f.weapon).expect("his weapon's def").clone();
                    shots.push((wire, e.0[es_word!(ET_GENERAL, "lerp.eFlags")], aim, def));
                }
                clk_sleep(Duration::from_millis(16));
            }
            let names: Vec<_> = shots
                .iter()
                .map(|x| players.anim_name(&src, x.0 as i32).unwrap_or_default())
                .collect();
            (shots, table, throws, names)
        })
    else {
        return;
    };
    println!(
        "{:?}",
        shots
            .iter()
            .zip(&names)
            .map(|((w, f, a, _), n)| (w, n, f, table[*w as usize], a.spread))
            .collect::<Vec<_>>()
    );
    assert!(shots.len() >= 3, "the bot fired {} rounds", shots.len());
    for ((wire, flags, aim, def), name) in shots.iter().zip(&names) {
        let mask = table[*wire as usize];
        // A `fireweapon` clause's legs anim names no movetype and reads standing (cod4-effects.md
        // 12.2). Its timer holds it through a crouch (cod4-player-anims.md 7).
        if mask == 0 {
            assert!(
                throws.contains(wire),
                "legs anim {wire} {name} names no movetype and no fire event's"
            );
            assert!(flags & 8 == 0, "{wire} {name} on a prone body");
        }
        let legs = LegsPose::of(mask);
        if flags & 0xc == 0 {
            assert!(!legs.crouched && !legs.prone, "{wire} standing: {legs:?}");
        }
        if legs.crouched {
            assert!(flags & 4 != 0, "{wire} crouched on a body standing");
        }
        // The speed scale is the snapshots', not ours: the spread
        // lies between its stance's near end and its far end.
        let near = crate::cod4_fx::Aim::other(def, legs, 0.0, aim.seed).spread;
        let far = crate::cod4_fx::Aim::other(def, legs, 255.0, aim.seed).spread;
        assert!(
            aim.spread >= near.min(far) - 1e-4 && aim.spread <= near.max(far) + 1e-4,
            "{wire} {legs:?}: spread {} outside {near}..{far}",
            aim.spread
        );
    }
}

/// `class`'s primary, `weapon`, from the hip and then sighted, two presses each: every predicted
/// own `EV_FIRE_WEAPON`'s seed with whether it was sighted, and the times of the rounds the server
/// fired for us. The last cmd still carries the spawn's weapon as its own pick.
#[allow(clippy::type_complexity)]
fn own_rounds(
    class: &'static str,
    weapon: &'static str,
    hold: usize,
) -> Option<(Vec<(i32, bool)>, Vec<i32>)> {
    use crate::play::input::Action;
    let sets = [
        ("scr_game_playerwaittime", "1"),
        ("scr_game_matchstarttime", "1"),
    ];
    live_join_as(
        "mp_crash",
        crash_world(),
        &sets,
        class,
        move |s, spawned, t0, tx| {
            assert!(spawned.contains(weapon), "{class}: {spawned}");
            let mut seeds = Vec::new();
            let frame = |s: &mut Cod4Session, ads: bool, seeds: &mut Vec<(i32, bool)>| {
                s.step(since(t0).as_secs_f64() * 1000.0).unwrap();
                s.take_commands();
                s.scene();
                for f in s.take_fired() {
                    if f.entity.is_none() && f.name.starts_with("EV_FIRE_WEAPON") {
                        seeds.push((f.aim.map_or(-1, |a| a.seed), ads));
                    }
                }
                clk_sleep(Duration::from_millis(16));
            };
            let snap = |s: &Cod4Session, n: &str| {
                let ps = &s.client().snapshots.last().unwrap().ps;
                (ps.get(n).unwrap_or(0), ps.get_f32(n).unwrap_or(0.0))
            };
            // Our cmds have to be past the spawn's `commandTime`, which the spawn's think put ahead
            // of `cl.serverTime`.
            let ready = |s: &Cod4Session| {
                snap(s, "pm_flags").0 & 0x800 == 0
                    && snap(s, "weaponstate").0 == 0
                    && snap(s, "weaponTime").0 == 0
                    && s.cmd_time() > snap(s, "commandTime").0 as i32
            };
            for ads in [false, true] {
                s.input.key(Action::Ads, ads);
                for _ in 0..2 {
                    let wait = clk_now();
                    while since(wait) < Duration::from_secs(30)
                        && !(ready(s) && (!ads || snap(s, "fWeaponPosFrac").1 >= 1.0))
                    {
                        frame(s, ads, &mut seeds);
                    }
                    s.input.key(Action::Attack, true);
                    for _ in 0..hold {
                        frame(s, ads, &mut seeds);
                    }
                    s.input.key(Action::Attack, false);
                    for _ in 0..30 {
                        frame(s, ads, &mut seeds);
                    }
                }
            }
            s.input.key(Action::Ads, false);
            // The server's rounds once the last snapshot carrying ours is in.
            for _ in 0..30 {
                frame(s, false, &mut seeds);
            }
            let (stx, srx) = std::sync::mpsc::channel();
            tx.send(Ctl::Shots(stx)).unwrap();
            let mut shots = None;
            while shots.is_none() {
                frame(s, false, &mut seeds);
                shots = srx.try_recv().ok();
            }
            let sent = s.level.sent_cmds.back().map(|c| u32::from(c.weapon));
            assert_eq!(sent, Some(snap(s, "weapon").0), "{class}");
            let mut times: Vec<i32> = shots.unwrap().iter().map(|r| r.0).collect();
            times.dedup();
            (seeds, times)
        },
    )
}

/// The M16's three-round bursts, the MP5 held, the M40A3's single shots (cod4-effects.md 12.2).
#[test]
fn cod4_live_every_server_round_fires_once() {
    for (class, weapon, hold) in [
        ("assault_mp,0", "m16_gl_mp", 8),
        ("specops_mp,0", "mp5_mp", 20),
        ("sniper_mp,0", "m40a3_mp", 4),
    ] {
        let Some((seeds, times)) = own_rounds(class, weapon, hold) else {
            return;
        };
        println!("{class}: client {seeds:?}\nserver {times:?}");
        for ads in [false, true] {
            let n = seeds.iter().filter(|s| s.1 == ads).count();
            assert!(n >= 2, "{class} ads {ads}: {seeds:?}");
        }
        let ours: Vec<i32> = seeds.iter().map(|s| s.0).collect();
        assert_eq!(ours, times, "{class}");
    }
}

/// `CG_CheckPlayerstateEvents` on the predicted state (cod4-effects.md 12): none fires again when
/// the snapshot's copy arrives.
#[test]
fn cod4_live_own_shots_fire_the_frame_they_press() {
    use crate::cod4_fx::OwnView;
    use crate::play::input::Action;
    let Some(out) = live_join(|s, _, t0| {
        let install = vcod_cod4::testing::cod4_install().unwrap();
        let ((sounds, mut effects), _) =
            crate::cod4_fly::load_av(install.home(), "mp_crash").unwrap();
        let world = s.world().unwrap().clone();
        let frozen = |s: &Cod4Session| {
            s.client()
                .snapshots
                .last()
                .and_then(|x| x.ps.get("pm_flags"))
                .is_some_and(|f| f & 0x800 != 0)
        };
        // `weaponstate` 0, no `weaponTime` left: a late spawn's raise can still run where a press
        // would land.
        let ready = |s: &Cod4Session| {
            s.client().snapshots.last().is_some_and(|x| {
                let u = |n: &str| x.ps.get(n).unwrap_or(0);
                u("weaponstate") == 0 && u("weaponTime") == 0
            })
        };
        let wait = clk_now();
        while (frozen(s) || !ready(s)) && since(wait) < Duration::from_secs(60) {
            s.step(since(t0).as_secs_f64() * 1000.0).unwrap();
            s.take_commands();
            s.scene();
            s.take_fired();
            clk_sleep(Duration::from_millis(16));
        }
        s.level.view[0] = 45.0;
        // The server's own count: fire events in our snapshot ring, by
        // the frame they arrived.
        let mut seen = s
            .client()
            .snapshots
            .last()
            .map(|x| x.ps.get("eventSequence").unwrap_or(0) & 0xff);
        let mut walked = s.client().total_snapshots();
        let (mut frame, mut held) = (0usize, false);
        let mut presses = Vec::new();
        let (mut ours, mut theirs) = (Vec::new(), Vec::new());
        let (mut flashes, mut impacts) = (0, 0);
        let t1 = clk_now();
        // Counted in frames, as a loaded machine stretches them; past the second burst until the
        // server's ring has every predicted round, which a starved server sends late.
        let mut bursts = [(18usize, 48usize), (78, 108)];
        while frame < bursts[1].1 + 72
            || (theirs.len() < ours.len() && since(t1) < Duration::from_secs(30))
        {
            if !held && bursts[1].0 == frame && presses.len() == 1 && !ready(s) {
                bursts[1].0 += 1;
                bursts[1].1 += 1;
            }
            let want = bursts.iter().any(|&(a, b)| (a..b).contains(&frame));
            if want != held {
                s.input.key(Action::Attack, want);
                held = want;
                if want {
                    presses.push((frame, since(t1)));
                }
            }
            s.step(since(t0).as_secs_f64() * 1000.0).unwrap();
            s.take_commands();
            let scene = s.scene();
            let fired = s.take_fired();
            let (snaps, total) = (&s.client().snapshots, s.client().total_snapshots());
            for x in &snaps[snaps.len() - (total - walked)..] {
                let seq = x.ps.get("eventSequence").unwrap_or(0) & 0xff;
                if let Some(prev) = seen {
                    let to = if seq < prev { seq + 256 } else { seq };
                    for q in prev.max(to.saturating_sub(4))..to {
                        let id = x.ps.get(&format!("events[{}]", q & 3)).unwrap_or(0);
                        if event_name(id).is_some_and(|n| n.starts_with("EV_FIRE_WEAPON")) {
                            theirs.push((frame, since(t1)));
                        }
                    }
                }
                seen = Some(seq);
            }
            walked = total;
            let weapons = weapon_list(s.gamestate().unwrap());
            let cs = |k: u16| s.gamestate().unwrap().text(k);
            for f in fired
                .iter()
                .filter(|f| f.name.starts_with("EV_FIRE_WEAPON"))
            {
                assert!(f.entity.is_none(), "{f:?}");
                ours.push((frame, since(t1)));
                flashes += effects
                    .plays(f, &weapons, &cs, &HashMap::new(), None)
                    .iter()
                    .filter(|p| p.key.starts_with("muzzleflashes/"))
                    .count();
                let Some(scene) = &scene else { continue };
                let own = OwnView {
                    client: Some(scene.view.client_num),
                    eye: scene.eye,
                    angles: scene.angles,
                    flash: None,
                    third_person: false,
                };
                let defs = sounds.weapons.clone();
                if let Some(hit) = first_bullet(
                    f,
                    &weapons,
                    &defs,
                    &Default::default(),
                    Some(&own),
                    &world.clip,
                    &s.level.shot_solids,
                ) {
                    impacts += effects.bullet_plays(f, &weapons, &hit).len();
                }
            }
            frame += 1;
            clk_sleep(Duration::from_millis(16));
        }
        s.input.key(Action::Attack, false);
        (presses, ours, theirs, flashes, impacts)
    }) else {
        return;
    };
    let (presses, ours, theirs, flashes, impacts) = out;
    let first = |v: &[(usize, Duration)], p: &(usize, Duration)| {
        v.iter().find(|x| x.0 >= p.0).copied().unwrap()
    };
    for p in &presses {
        let (o, t) = (first(&ours, p), first(&theirs, p));
        println!(
            "press at frame {}: predicted fire {} frames / {} ms later, the server's {} frames / {} ms",
            p.0,
            o.0 - p.0,
            (o.1 - p.1).as_millis(),
            t.0 - p.0,
            (t.1 - p.1).as_millis()
        );
        assert!(o.0 - p.0 <= 1, "{p:?} {o:?}");
    }
    println!(
        "{} predicted fire events, {} in the server's ring, {flashes} flashes, {impacts} impacts",
        ours.len(),
        theirs.len()
    );
    assert_eq!(presses.len(), 2);
    assert!(ours.len() >= 4, "{ours:?}");
    assert_eq!(ours.len(), theirs.len(), "{ours:?} {theirs:?}");
    assert_eq!((flashes, impacts), (ours.len(), ours.len()));
}
