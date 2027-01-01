//! Retail captures replayed through the client's per-frame event path, headless, each step called
//! as the frame in `live_frame.rs` calls it. Every shot has to play once: one fire event, one
//! flash, one fire sound, one kick.
//!
//! The own-body replays read a `--save-slope` capture, one frame per cmd, and need the paks of its
//! game; the UO autofire capture also plays on 1.1's mp_carentan and mp44, whose fire and kick keys
//! are UO's (coduo-movement.md 15). The follow replays need no install.

use std::collections::{BTreeMap, HashMap};
use vcod_common::net::Msec;

use glam::Vec3;
use vcod_common::collision::CollisionWorld;
use vcod_common::net::events::{EventTracker, GameEvent};
use vcod_common::net::msg::{EntityState, EsField};
use vcod_common::net::protocol::{Cod1Wire, PROTOCOL_V1, PROTOCOL_V6, PROTOCOL_V22};
use vcod_common::net::snapshot::{Snapshot, SnapshotRing, ViewOwner};
use vcod_common::patch::{Arith, TraceBuild};
use vcod_common::pk3::Pk3Fs;
use vcod_common::pmove::movers::SnapshotMovers;
use vcod_common::pmove::predict;
use vcod_common::testing::{SlopeLine, parse_slope};
use vcod_common::weapon::WeaponDef;

use super::cmds::CmdRing;
use super::events::{self, PredictedEvents, SnapshotEvents};
use super::predict::{Predictor, solid_bodies};
use super::walk::SnapshotWalk;
use crate::audio::cues::{self, CueCtx};
use crate::fx::registry::{self, ResolveCtx, Resolved};
use crate::fx::sim::TagPose;
use crate::hud::player::{DamageFeedback, DamageIndicators};
use crate::turret::{self, MsvcRand, TurretEye, UoArcs};

static SLOPE_DIR: vcod_common::manifest::ManifestPath =
    vcod_common::manifest_const!("/../server/tests/fixtures/playerstate");

#[derive(Default, Debug)]
struct Tally {
    /// Events played, by 1.1 id.
    played: BTreeMap<i32, usize>,
    /// Fire events played, and their flashes, fire sounds and kicks.
    fires: usize,
    flashes: usize,
    fire_sounds: usize,
    kicks: usize,
    /// Fire events that armed UO's fire loop (`cues::fire_loop`).
    fire_loops: usize,
    /// Fire events that flashed more than once or sounded more than once a
    /// barrel.
    doubled: usize,
    /// Events no effect handler knows, by id.
    unknown: BTreeMap<i32, usize>,
    /// Sound cues started, by the event id that started them.
    cues: BTreeMap<i32, usize>,
    /// Hits fed to the kick, the flash and the icons, and those taken on a mounted gun.
    hits: usize,
    mounted_hits: usize,
}

/// One frame's state, as `LivePhase` holds it.
struct Client<'a> {
    p: &'static Cod1Wire,
    client_num: i32,
    weapons: &'a [Option<WeaponDef>],
    configstrings: &'a [String],
    tracked: PredictedEvents,
    snaps: SnapshotEvents,
    ring: SnapshotRing,
    walk: SnapshotWalk,
    predictor: Predictor,
    damage: DamageIndicators,
    spawn: Option<(i32, i32)>,
    tally: Tally,
}

impl<'a> Client<'a> {
    fn new(
        p: &'static Cod1Wire,
        client_num: i32,
        weapons: &'a [Option<WeaponDef>],
        configstrings: &'a [String],
    ) -> Self {
        Client {
            p,
            client_num,
            weapons,
            configstrings,
            tracked: PredictedEvents::default(),
            snaps: SnapshotEvents::default(),
            ring: SnapshotRing::new(),
            walk: SnapshotWalk::default(),
            predictor: Predictor::default(),
            damage: DamageIndicators::default(),
            spawn: None,
            tally: Tally::default(),
        }
    }

    /// One frame on `newest`, predicted through `ring` when a world is given.
    fn frame(
        &mut self,
        newest: &Snapshot,
        prediction: Option<(&CmdRing, &CollisionWorld)>,
        now_ms: f64,
    ) {
        let p = self.p;
        let ps_client = newest.ps.field_i32(p, "clientNum");
        let pm_type = newest.ps.field_i32(p, "pm_type");
        let own = ps_client == self.client_num;
        self.predictor.set_time(now_ms as i32);
        let predicted = match prediction.filter(|_| own) {
            Some((ring, world)) => {
                let bodies =
                    solid_bodies(p, &newest.entities, self.client_num as u32, &HashMap::new());
                let movers = (
                    SnapshotMovers::from_entities(p, &newest.entities),
                    newest.server_time.raw(),
                );
                self.predictor.predict(
                    p,
                    &newest.ps,
                    ring,
                    world,
                    &bodies,
                    &movers,
                    self.weapons,
                    now_ms,
                )
            }
            None => None,
        };
        // `live_frame.rs`'s `Hud::track_spawn` and `feed_damage`, the playerstate's
        // view standing in for the drawn one.
        let fb = DamageFeedback::from_ps(p, &newest.ps);
        let t = newest.server_time.raw();
        let spawn = (ps_client, newest.ps.arrays.stats[5]);
        if self.spawn.replace(spawn) != Some(spawn) {
            self.damage.clear();
        }
        if self.damage.feed(fb, newest.ps.viewangles(p), t, t) {
            self.tally.hits += 1;
            self.tally.mounted_hits +=
                usize::from(newest.ps.field_i32(p, "eFlags") & crate::turret::EF_MOUNTED != 0);
        }
        self.ring.insert(newest.clone());
        let evs = events::frame_events(
            &mut self.tracked,
            &mut self.snaps,
            &self.walk.frame(&self.ring, Some((newest, newest))),
            p,
            Some(self.client_num),
            own && predict::predictable(pm_type),
            predicted.as_ref().map(|v| &v.pred),
            ps_client,
        );
        // `view_ps` is drawn, and so kicked, only while predictable.
        if predict::on_foot(pm_type) {
            self.tally.kicks += events::view_kicks(&evs, ps_client);
        }
        // Every body has a muzzle: the model pass poses them all.
        let muzzle = TagPose::along(Vec3::ZERO, Vec3::X);
        let mut muzzles: HashMap<u32, TagPose> =
            newest.entities.keys().map(|&n| (n, muzzle)).collect();
        muzzles.insert(u32::MAX, muzzle);
        let ctx = ResolveCtx {
            muzzles: &muzzles,
            shot_fallbacks: &HashMap::new(),
            view_flash: Some(u32::MAX),
            view_body: registry::view_body(newest.ps.field_i32(p, "pm_flags"), ps_client),
            blood: true,
            brass: &HashMap::new(),
            weapons: self.weapons,
            eject_brass: true,
            configstrings: self.configstrings,
            cs: &p.cs,
        };
        let cue_ctx = CueCtx {
            configstrings: self.configstrings,
            sounds: p.cs.sounds(),
            weapons: self.weapons,
            muzzles: &muzzles,
            shot_fallbacks: &HashMap::new(),
            listener_pos: Vec3::ZERO,
            ps_entity: cues::ps_entity(ps_client),
            uo: p.is_uo(),
        };
        for ev in &evs {
            dispatch(&mut self.tally, ev, &ctx, &cue_ctx);
        }
    }
}

/// As the frame's event loop runs it.
fn dispatch(t: &mut Tally, ev: &GameEvent, ctx: &ResolveCtx, cue_ctx: &CueCtx) {
    *t.played.entry(ev.event).or_default() += 1;
    let resolved = registry::resolve(ev, ctx);
    if resolved.iter().any(|r| matches!(r, Resolved::Unknown)) {
        *t.unknown.entry(ev.event).or_default() += 1;
    }
    let sounds = cues::resolve(ev, cue_ctx).len();
    if sounds > 0 {
        *t.cues.entry(ev.event).or_default() += sounds;
    }
    if !cues::fires_weapon(ev.event) {
        return;
    }
    // A fire event resolves to its flash, its spent case and its sound alone.
    let flashes = resolved
        .iter()
        .filter(|r| match r {
            Resolved::Spawn { bolt, .. } => bolt.is_some(),
            Resolved::OnTag { .. } => true,
            _ => false,
        })
        .count();
    let calls = super::recoil::fire_calls(ev.event).max(1);
    t.fires += 1;
    t.fire_loops += usize::from(cues::fire_loop(ev, cue_ctx.uo, cue_ctx.weapons).is_some());
    t.flashes += flashes;
    t.fire_sounds += sounds;
    t.doubled += usize::from(flashes > 1 || sounds > calls);
}

fn load_world(fs: &Pk3Fs, map: &str, build: TraceBuild) -> CollisionWorld {
    let bsp_path = fs.resolve_map(map).expect("map in the mounted paks");
    let bsp = vcod_common::bsp::parse(&fs.read(&bsp_path).expect("read the bsp")).expect("parse");
    let props = vcod_common::props::static_models(fs, &bsp.entities);
    CollisionWorld::with_statics(&bsp, &props, build)
}

/// One frame per cmd: what played, and the events the snapshots brought by id.
fn replay_own(
    p: &'static Cod1Wire,
    file: &str,
    fs: &Pk3Fs,
    map: &str,
) -> (Tally, BTreeMap<i32, usize>) {
    let world = load_world(fs, map, TraceBuild::client(p));
    let (t, brought, _) = replay_own_as(p, file, fs, &world);
    (t, brought)
}

/// With the predictor's `world`; also returns the predictor's corrections.
fn replay_own_as(
    p: &'static Cod1Wire,
    file: &str,
    fs: &Pk3Fs,
    world: &CollisionWorld,
) -> (Tally, BTreeMap<i32, usize>, (usize, usize)) {
    let text = std::fs::read_to_string(format!("{SLOPE_DIR}/{file}")).unwrap();
    // The 1.1 captures name none: retail's mp_carentan dm list.
    let cs7 = text
        .lines()
        .find_map(|l| l.strip_prefix("# cs7 "))
        .or_else(|| {
            include_str!("../../../server/tests/fixtures/configstrings/mp_carentan-dm.txt")
                .lines()
                .find_map(|l| l.strip_prefix("7 "))
        })
        .expect("a weapon list");
    let weapons = vcod_common::weapon_table::from_configstring(fs, cs7);
    let mut client = Client::new(p, 0, &weapons, &[]);
    let mut ring = CmdRing::default();
    let mut newest: Option<Snapshot> = None;
    let mut brought = BTreeMap::new();
    for line in parse_slope(p, &text) {
        match line {
            SlopeLine::Snap(s) => {
                // The first drain only marks the ring.
                if newest.is_some() {
                    for &(e, _) in &s.events {
                        *brought.entry(e).or_default() += 1;
                    }
                }
                newest = Some(Snapshot {
                    server_time: Msec::from_raw(s.server_time),
                    message_num: s.message_num,
                    delta_num: -1,
                    snap_flags: 0,
                    ps: s.ps,
                    entities: Default::default(),
                    clients: BTreeMap::new(),
                });
            }
            SlopeLine::Cmd(c) => {
                ring.push(c);
                if let Some(s) = &newest {
                    client.frame(s, Some((&ring, world)), f64::from(c.server_time));
                }
            }
        }
    }
    (client.tally, brought, client.predictor.corrections)
}

fn assert_each_shot_once(name: &str, t: &Tally, brought: &BTreeMap<i32, usize>, shots: usize) {
    println!("{name}: {t:?}");
    let fires: usize = brought
        .iter()
        .filter(|(e, _)| cues::fires_weapon(**e))
        .map(|(_, n)| n)
        .sum();
    assert_eq!(fires, shots, "{name}: the capture's shots");
    assert_eq!(&t.played, brought, "{name}: events played against brought");
    assert_eq!(t.fires, shots, "{name}: fire events");
    assert_eq!(t.flashes, shots, "{name}: flashes");
    assert_eq!(t.fire_sounds, shots, "{name}: fire sounds");
    assert_eq!(t.kicks, shots, "{name}: kicks");
    assert!(
        t.unknown.is_empty(),
        "{name}: unknown events {:?}",
        t.unknown
    );
}

/// Held from the hip, held down the sight, then tapped (`--probe-autofire`). Read in the wrong ids
/// the predicted ring plays every round twice (coduo-movement.md 15).
#[test]
fn a_uo_autofire_capture_plays_each_shot_once() {
    let Some(fs) = vcod_common::testing::uo_fs().or_else(vcod_common::testing::stock_fs) else {
        return;
    };
    let (t, brought) = replay_own(
        &PROTOCOL_V22,
        "mp_carentan-dm-slope-8ms-autofire-uo.txt",
        &fs,
        "mp_carentan",
    );
    assert_each_shot_once("autofire-uo", &t, &brought, 29);
}

/// mg30cal has no `fireSound`, so each predicted shot is heard only through the fire loop it arms
/// (coduo-movement.md 7.1).
#[test]
fn a_uo_bipod_capture_arms_the_fire_loop_on_each_own_shot() {
    let Some(fs) = vcod_common::testing::uo_fs() else {
        return;
    };
    let (t, brought) = replay_own(
        &PROTOCOL_V22,
        "mp_carentan-dm-slope-8ms-sprint-uo.txt",
        &fs,
        "mp_carentan",
    );
    let shots: usize = brought
        .iter()
        .filter(|(e, _)| cues::fires_weapon(**e))
        .map(|(_, n)| n)
        .sum();
    assert_eq!((shots, t.fires), (5, 5), "{t:?}");
    assert_eq!(t.fire_loops, 5, "{t:?}");
}

/// moves_ab's `moves-1.1`: jumps, landings, stance changes and eight carbine shots.
#[test]
fn a_1_1_moves_capture_plays_each_event_once() {
    let Some(fs) = vcod_common::testing::game_fs_11() else {
        return;
    };
    let (t, brought) = replay_own(
        &PROTOCOL_V1,
        "mp_carentan-dm-slope-8ms-moves-1.1.txt",
        &fs,
        "mp_carentan",
    );
    assert_each_shot_once("moves-1.1", &t, &brought, 8);
}

/// The captures come off Linux servers, so `Arith::Msvc` corrects more often in the last bits, as
/// the retail client does (cod15-movement.md 8). No correction past `MISS_EPSILON` may be added.
#[test]
fn the_windows_build_draws_no_new_correction() {
    let Some(fs) = vcod_common::testing::game_fs() else {
        return;
    };
    let v1 = vcod_common::testing::game_fs_11();
    let mut runs: Vec<(&'static Cod1Wire, &Pk3Fs, &[&str])> = vec![
        (
            &PROTOCOL_V6,
            &fs,
            &[
                "mp_carentan-dm-slope-8ms-moves-1.5.txt",
                "mp_carentan-dm-slope-8ms-turns-1.5.txt",
            ],
        ),
        (
            &PROTOCOL_V22,
            &fs,
            &[
                "mp_carentan-dm-slope-8ms-autofire-uo.txt",
                "mp_carentan-dm-slope-8ms-sprint-uo.txt",
            ],
        ),
    ];
    if let Some(v1) = &v1 {
        runs.push((
            &PROTOCOL_V1,
            v1,
            &[
                "mp_carentan-dm-slope-8ms-moves-1.1.txt",
                "mp_carentan-dm-slope-8ms-turns-1.1.txt",
                "mp_carentan-dm-slope-8ms-springfield-1.1.txt",
            ],
        ));
    }
    let mut worse = Vec::new();
    for (p, fs, files) in runs {
        let server = TraceBuild::server(Arith::for_protocol(p));
        let [linux_world, msvc_world] =
            [server, TraceBuild::client(p)].map(|build| load_world(fs, "mp_carentan", build));
        for &file in files {
            let (_, _, linux) = replay_own_as(p, file, fs, &linux_world);
            let (_, _, msvc) = replay_own_as(p, file, fs, &msvc_world);
            println!("{file}: corrections, any and past 0.1: linux {linux:?}, msvc {msvc:?}");
            if msvc.1 > linux.1 {
                worse.push((file, linux, msvc));
            }
        }
    }
    assert!(worse.is_empty(), "{worse:?}");
}

/// `eventSequence` counts after the write.
fn new_slots(p: &Cod1Wire, prev: i32, cur: i32, slot: impl Fn(String) -> i32) -> Vec<i32> {
    (prev..prev + ((cur - prev) & 0xff).min(4))
        .map(|i| (p.event_to_v1)(slot(format!("events[{}]", i & 3))))
        .collect()
}

/// A committed snapshot capture played frame by frame with no prediction: a follower's view, or a
/// seated body's own ring as a prediction miss plays it. Checks the fire events played against the
/// rings' own count, less what a new followed player's ring comes with.
fn replay_capture(p: &'static Cod1Wire, tag: &str, weapons: &[Option<WeaponDef>]) -> Tally {
    let gs = vcod_common::testing::fixture_gamestate(p, &format!("net/gamestate{tag}.bin"));
    let mut client = Client::new(p, gs.client_num, weapons, &gs.configstrings);
    let (mut fires, mut kicks) = (0, 0);
    let mut ps_prev = None;
    let mut hits = 0;
    let mut seqs: HashMap<u32, i32> = HashMap::new();
    for f in vcod_common::testing::fixture_frames(
        p,
        &format!("net/gamestate{tag}.bin"),
        &format!("net/snapshots{tag}.bin"),
    ) {
        let s = &f.snapshot;
        let (owner, cur) = (ViewOwner::of(p, s), s.ps.field_i32(p, "eventSequence"));
        let event = s.ps.field_i32(p, "damageEvent");
        if let Some((was, prev, last_event)) = ps_prev.replace((owner, cur, event))
            && !owner.starts_over(was)
        {
            hits += usize::from(event != last_event && s.ps.field_i32(p, "damageCount") != 0);
            for e in new_slots(p, prev, cur, |n| s.ps.field_i32(p, &n)) {
                kicks += super::recoil::fire_calls(e);
                fires += usize::from(cues::fires_weapon(e));
            }
        }
        for (&num, e) in &s.entities {
            if p.event_of(e.field_i32(p, "eType")).is_some() {
                continue;
            }
            let cur = e.field_i32(p, "eventSequence");
            if let Some(prev) = seqs.insert(num, cur) {
                fires += new_slots(p, prev, cur, |n| e.field_i32(p, &n))
                    .into_iter()
                    .filter(|&ev| cues::fires_weapon(ev))
                    .count();
            }
        }
        seqs.retain(|n, _| s.entities.contains_key(n));
        client.frame(s, None, f64::from(s.server_time.raw()));
    }
    let t = client.tally;
    println!("{tag}: {fires} fires, {kicks} kicks and {hits} hits in the rings, {t:?}");
    assert_eq!(t.fires, fires, "{tag}: fire events");
    assert_eq!(t.hits, hits, "{tag}: hits");
    assert_eq!(t.kicks, kicks, "{tag}: kicks");
    t
}

/// The UO install's files, else the keys `registry::uo_captures` copied out of them.
fn uo_weapons(tag: &str) -> Vec<Option<WeaponDef>> {
    match vcod_common::testing::uo_fs() {
        Some(fs) => {
            let gs = vcod_common::testing::fixture_gamestate(
                &PROTOCOL_V22,
                &format!("net/gamestate{tag}.bin"),
            );
            vcod_common::weapon_table::from_configstring(&fs, &gs.configstrings[7])
        }
        None => registry::uo_captures::weapons(tag.trim_start_matches('-')),
    }
}

/// Each fire event flashes and sounds at most once, and no event is one the client cannot place.
fn check_uo_captures(tags: &[&str]) -> Vec<Tally> {
    let check = |tag: &&str| {
        let weapons = uo_weapons(tag);
        let t = replay_capture(&PROTOCOL_V22, tag, &weapons);
        assert!(
            t.unknown.is_empty(),
            "{tag}: unknown events {:?}",
            t.unknown
        );
        assert_eq!(t.doubled, 0, "{tag}: fire events flashed or sounded twice");
        t
    };
    tags.iter().map(check).collect()
}

// The committed UO captures, split so the harness decodes them in parallel.

#[test]
fn the_uo_tank_captures_play_each_shot_once() {
    check_uo_captures(&["-uo-tank", "-uo-overheat"]);
}

#[test]
fn the_uo_jeep_and_turret_captures_play_each_shot_once() {
    let t = check_uo_captures(&["-uo-jeep", "-uo-turret"]);
    // The followed gunner's rounds ride the turret's ring, and `CG_FireWeapon` kicks only for
    // the body the view rides (uo cgame 0x30047d20, 1.1's 0x30038bca).
    assert_eq!((t[1].fires, t[1].kicks), (148, 0), "followed gunner");
}

#[test]
fn the_uo_mg_arty_and_quake_captures_play_each_shot_once() {
    check_uo_captures(&["-uo-mg", "-uo-arty", "-uo-quake"]);
}

#[test]
fn the_uo_foot_captures_play_each_shot_once() {
    check_uo_captures(&["-uo", "-uo-flame", "-uo-satchel", "-uo-smoke"]);
}

/// What one mounted snapshot gives a gunner's eye.
struct Gunner<'a> {
    s: &'a Snapshot,
    gun: &'a EntityState,
    view: [f32; 3],
    base: [f32; 2],
    arcs: [f32; 4],
}

/// Every mounted frame of `tag`'s capture: `eye`, which also says whether the gun is firing,
/// holds the view where the server holds the gun. Returns the frames mounted, held and firing.
fn gunner_sees_down_the_gun(
    p: &'static Cod1Wire,
    tag: &str,
    any_lock: bool,
    mut eye: impl FnMut(&Gunner) -> (TurretEye, bool),
) -> (usize, usize, usize) {
    let (mut mounted, mut held, mut firing) = (0, 0, 0);
    for f in vcod_common::testing::fixture_frames(
        p,
        &format!("net/gamestate{tag}.bin"),
        &format!("net/snapshots{tag}.bin"),
    ) {
        let s = &f.snapshot;
        let int = |n: &str| s.ps.field_i32(p, n);
        let (ef, vl, ent) = (int("eFlags"), int("viewlocked"), int("viewlocked_entNum"));
        let Some(num) = turret::ridden(ef, vl, ent, any_lock) else {
            continue;
        };
        mounted += 1;
        let gun = &s.entities[&num];
        let g = |f| gun.get_f32(p, f);
        let at = Gunner {
            s,
            gun,
            view: s.ps.viewangles(p),
            base: [g(EsField::AposTrBase0), g(EsField::AposTrBase1)],
            arcs: UoArcs::FIELDS.map(g),
        };
        let (eye, fires) = eye(&at);
        held += usize::from(eye.snap.is_some());
        firing += usize::from(fires);
        for (i, f) in [EsField::Angles2_0, EsField::Angles2_1]
            .into_iter()
            .enumerate()
        {
            let d = vcod_common::pmove::angle_normalize180(eye.angles[i] - at.base[i] - g(f));
            assert!(
                d.abs() < 0.02,
                "t {}: view {:?} held at {:?}, gun {:?} + {}",
                s.server_time,
                at.view,
                eye.angles,
                at.base,
                g(f)
            );
        }
    }
    println!("{tag}: {mounted} mounted, {held} held, {firing} firing");
    assert!(held > 0, "{tag}: the view never ran past an arc");
    (mounted, held, firing)
}

/// uo cgame 0x30041550. `viewlocked` is 0 here, so only UO's gate finds the gun; the playerstate's
/// own pitch runs 20 degrees past the top arc.
#[test]
fn a_followed_uo_gunner_sees_down_the_gun() {
    let p = &PROTOCOL_V22;
    let mut rng = MsvcRand::default();
    let tag = (Vec3::ZERO, [Vec3::X, Vec3::Y, Vec3::Z]);
    let (mounted, _, firing) = gunner_sees_down_the_gun(p, "-uo-turret", true, |at| {
        let int = |n: &str| at.s.ps.field_i32(p, n);
        let ef = int("eFlags");
        assert_eq!(
            turret::ridden(ef, int("viewlocked"), int("viewlocked_entNum"), false),
            None
        );
        let shakes = super::seat::gunner_shakes(ef, at.gun.field_i32(p, "animMovetype"));
        let eye = turret::uo_eye(
            tag,
            at.view,
            at.base,
            &UoArcs::lerp(at.arcs, at.arcs, 0.0),
            shakes.then(|| super::seat::shake_phase(at.s.server_time.raw())),
            [0.0; 2],
            &mut rng,
        );
        (eye, shakes)
    });
    assert!(mounted > 50, "{mounted}");
    assert!(firing > 20, "{firing}");
}

/// cod11-hud-protocol.md, "Weapon slots": the first spawned snapshot is at 14100, the driver's seat
/// from 16150.
#[test]
fn the_jeep_drivers_binds_wait_for_cg_snap() {
    use super::input::{Action, Held, PlayInput};
    let p = &PROTOCOL_V22;
    let frames: Vec<_> = vcod_common::testing::fixture_frames(
        p,
        "net/gamestate-uo-jeep.bin",
        "net/snapshots-uo-jeep.bin",
    )
    .into_iter()
    .map(|f| f.snapshot)
    .collect();
    let mut late = Vec::new();
    let mut seated = 0;
    for w in frames.windows(2) {
        let (snap, newest) = (&w[0], &w[1]);
        let mut held = Held::from_ps(&newest.ps, p, &[]);
        let ahead = held.own_view;
        held.cg_snap(&newest.ps, &snap.ps, p);
        let mut input = PlayInput::default();
        input.sync(&held);
        if ahead && !input.select_allowed(Action::NextWeapon) {
            late.push(newest.server_time.raw());
        }
        if newest.ps.field_i32(p, "vehPos") == 1 {
            seated += 1;
            assert!(!input.select_allowed(Action::Slot(1)));
            assert!(input.select_allowed(Action::NextWeapon));
        }
    }
    assert_eq!(late, [14100]);
    assert!(seated > 20, "{seated} seated pairs");
}

/// A Panzer IV's three shells strike the driver of `*-uo-shellveh.bin`.
#[test]
fn a_seated_drivers_hits_each_feed_the_damage_once() {
    let t = replay_capture(&PROTOCOL_V22, "-uo-shellveh", &[]);
    assert_eq!(t.hits, 3);
}

/// `*-turret-hit.bin` (cod11-turrets.md 14.3): the round at 23150 lands on the mounted gunner, the
/// one at 23350 kills him off the gun and feeds no damage.
#[test]
fn a_mounted_gunners_hit_feeds_the_damage_once() {
    let t = replay_capture(&PROTOCOL_V1, "-turret-hit", &[]);
    assert_eq!((t.hits, t.mounted_hits), (1, 1));
}

/// `*-follow-1.1.bin` (cod11-spectator-follow.md 11.1): the shooter puts three rounds into a target
/// and kills him, then the view follows the target through his respawn.
#[test]
fn a_1_1_follow_capture_plays_each_shot_once() {
    let tag = "-follow-1.1";
    let weapons = vcod_common::testing::game_fs_11()
        .map(|fs| {
            let gs = vcod_common::testing::fixture_gamestate(
                &PROTOCOL_V1,
                &format!("net/gamestate{tag}.bin"),
            );
            vcod_common::weapon_table::from_configstring(&fs, &gs.configstrings[7])
        })
        .unwrap_or_default();
    let t = replay_capture(&PROTOCOL_V1, tag, &weapons);
    assert!(t.unknown.is_empty(), "unknown events {:?}", t.unknown);
    assert_eq!(t.doubled, 0, "fire events flashed or sounded twice");
    // 21 impacts, the kill's obituary, two pains with no sound (cod11-sound-system.md's `EV_PAIN`
    // row). The switch to the respawned target plays none of his empty slots.
    let expected = BTreeMap::from([(152, 1), (159, 17), (161, 1), (174, 21), (187, 2), (201, 1)]);
    assert_eq!(t.played, expected);
    assert_eq!((t.fires, t.kicks), (18, 18));
    if weapons.is_empty() {
        assert_eq!(t.cues, BTreeMap::from([(174, 21)]));
    } else {
        assert_eq!((t.flashes, t.fire_sounds), (18, 18));
        let cues = BTreeMap::from([(152, 1), (159, 17), (161, 1), (174, 21)]);
        assert_eq!(t.cues, cues);
    }
}

/// Six events a snapshot, wrapping 252 to 2 twice: retail's raw compare (cod11-spectator-follow.md
/// 11.1).
#[test]
fn a_followed_ring_plays_nothing_across_retails_wire_wrap() {
    let p = &PROTOCOL_V22;
    let text = std::fs::read_to_string(format!(
        "{SLOPE_DIR}/mp_carentan-dm-slope-8ms-sprint-uo.txt"
    ))
    .unwrap();
    let mut tracker = EventTracker::new();
    let (mut prev, mut wraps, mut full) = (None, Vec::new(), 0);
    for line in parse_slope(p, &text) {
        let SlopeLine::Snap(s) = line else { continue };
        let seq = s.ps.field_i32(p, "eventSequence");
        let snap = Snapshot {
            server_time: Msec::from_raw(s.server_time),
            message_num: s.message_num,
            delta_num: -1,
            snap_flags: 0,
            ps: s.ps,
            entities: Default::default(),
            clients: BTreeMap::new(),
        };
        let played = tracker.drain_seq(&snap, p).len();
        match prev {
            Some(prev) if seq < prev => wraps.push((prev, seq, played)),
            Some(prev) if seq >= prev + 4 => {
                assert_eq!(played, 4, "{prev} to {seq}");
                full += 1;
            }
            _ => {}
        }
        prev = Some(seq);
    }
    assert_eq!(wraps, [(252, 2, 0), (252, 2, 0)]);
    assert_eq!(full, 91, "frames that brought four or more");
}

/// The explodes the capture's entity rings carry, once per missile, the plays of the client's frame
/// and the effects those spawned.
fn explodes(p: &'static Cod1Wire, tag: &str, fs: Option<&Pk3Fs>) -> (usize, usize, usize) {
    use vcod_common::net::event_ids::{EV_GRENADE_EXPLODE, EV_ROCKET_EXPLODE};
    let explode = |e: i32| matches!(e, EV_GRENADE_EXPLODE | EV_ROCKET_EXPLODE);
    let gs = vcod_common::testing::fixture_gamestate(p, &format!("net/gamestate{tag}.bin"));
    let mut tracker = EventTracker::new();
    let ctx = ResolveCtx {
        muzzles: &HashMap::new(),
        shot_fallbacks: &HashMap::new(),
        view_flash: None,
        view_body: None,
        blood: true,
        brass: &HashMap::new(),
        weapons: &[],
        eject_brass: false,
        configstrings: &gs.configstrings,
        cs: &p.cs,
    };
    let mut exploded = std::collections::BTreeSet::new();
    let (mut played, mut spawns) = (0, 0);
    for f in vcod_common::testing::fixture_frames(
        p,
        &format!("net/gamestate{tag}.bin"),
        &format!("net/snapshots{tag}.bin"),
    ) {
        for (&num, e) in &f.snapshot.entities {
            if (0..4).any(|i| explode((p.event_to_v1)(e.field_i32(p, &format!("events[{i}]"))))) {
                exploded.insert(num);
            }
        }
        for ev in tracker.drain(&f.snapshot, p) {
            if explode(ev.event) {
                played += 1;
                if let Some(fs) = fs {
                    spawns += registry::resolve_in(fs, &ev, &ctx)
                        .iter()
                        .filter(|r| matches!(r, Resolved::Spawn { .. }))
                        .count();
                }
            }
        }
    }
    (exploded.len(), played, spawns)
}

/// cod11-events-and-fx.md, "One effect per explode".
#[test]
fn each_retail_explode_plays_one_effect() {
    let fs = vcod_common::testing::game_fs_11();
    for tag in ["-skyfrag", "-corpseblast", "-panzer", "-panzer-wall"] {
        let (missiles, played, spawns) = explodes(&PROTOCOL_V1, tag, fs.as_ref());
        println!("{tag}: {missiles} missiles exploded, {played} played, {spawns} effects");
        assert!(missiles > 0, "{tag}: no explode in the capture");
        assert_eq!(played, missiles, "{tag}: explodes played");
        if fs.is_some() {
            assert_eq!(spawns, missiles, "{tag}: effects spawned");
        }
    }
}

/// 1.5 cgame 0x300348c0. The gun sends its arcs from its first manned frame; the playerstate's
/// pitch is 20 degrees past the top arc on the mount.
#[test]
fn a_followed_1_5_gunner_sees_down_the_gun() {
    use vcod_common::net::protocol::PROTOCOL_V6;
    let p = &PROTOCOL_V6;
    let mut rng = MsvcRand::default();
    let (mounted, _, firing) = gunner_sees_down_the_gun(p, "-15-turret", false, |at| {
        assert_eq!(
            at.arcs,
            [45.0, -40.0, -45.0, 40.0],
            "t {}",
            at.s.server_time
        );
        let arcs = UoArcs::lerp(at.arcs, at.arcs, 0.0);
        let eye = turret::v15_eye(Vec3::ZERO, at.view, at.base, &arcs, None, &mut rng);
        (eye, at.s.ps.field_i32(p, "viewlocked") == 2)
    });
    assert!(mounted > 100, "{mounted}");
    assert!(firing > 50, "{firing}");
}

/// 298 impacts (cod11-turrets.md 6.3): a client watching from elsewhere draws the tracer off the
/// gun's own `tag_flash` (1.5 cgame 0x3003ab90).
#[test]
fn a_1_5_turret_rounds_impacts_name_the_gun() {
    use vcod_common::net::flags::ET_TURRET;
    use vcod_common::net::protocol::PROTOCOL_V6;
    let p = &PROTOCOL_V6;
    let mut tracker = EventTracker::new();
    let mut hits = 0;
    for f in vcod_common::testing::fixture_frames(
        p,
        "net/gamestate-15-turret.bin",
        "net/snapshots-15-turret.bin",
    ) {
        for ev in tracker.drain(&f.snapshot, p) {
            if matches!(
                ev.event,
                registry::EV_BULLET_HIT_SMALL | registry::EV_BULLET_HIT_LARGE
            ) {
                let gun = &f.snapshot.entities[&ev.other_entity_num];
                assert_eq!(
                    gun.field_i32(p, "eType"),
                    ET_TURRET,
                    "t {}",
                    f.snapshot.server_time
                );
                hits += 1;
            }
        }
    }
    assert!(hits > 100, "{hits}");
}
