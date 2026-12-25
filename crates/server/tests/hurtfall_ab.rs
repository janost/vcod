//! A `trigger_hurt` kill in mid-air and the corpse's fall, against the
//! retail capture.
//!
//! Three captures in `triggers/` (`mp_carentan-dm-hurtfall.txt`, `-hurtlow`,
//! `-hurtland`, recipes in their headers), each the server's `games_mp.log`
//! under `client-probes/probe_hurtfall.gsc`, which lifts mp_carentan's kill
//! slab to a height of the run's and drops the player through it, then the
//! `--probe-ride` client's `CMDS` lines. Ours runs the same probe with one
//! allied client replaying those cmds (`ProbeHold::framed`), and every
//! `PROBE` line must match: the frame the slab kills on, the callback's
//! undefined point and direction, and the corpse's fall, landing and slide
//! (`docs/research/cod11-combat.md` 5.8). The same three on 1.5b (`-1.5`)
//! and UO (`-uo`).
//!
//! Three more, `-hurtrate`, `-hurtslow` and `-hurtonce`, each on 1.1d,
//! 1.5b (`-1.5`) and UO (`-uo`), hold the hurt's cadence (combat doc 5.9):
//! a `dmg` the script wrote, the slow spawnflag and the once flag on a
//! trigger the script spawned, and the sound's temp entity, which the
//! probe's own `spawn` numbers show.
//!
//! `-hurtuse` and `-hurtwrite` hold `hurt_use` and the read-only fields,
//! `-hurtfar` a spawned hurt touching through its model-0 world copy, and
//! the client-less `-useby` and `-hurtlife` runs of
//! `client-probes/probe_useby.gsc` the other entities' `use` and a map
//! hurt's `life`, its `-usesine` and `-usespawner` runs a sine mover's and
//! a `misc_spawner`'s, and its `-useturret` run, with a `--probe-ride`
//! client, a gun's (combat doc 5.9).
//!
//! Each test runs its captures of the versions `COD_DIR`'s install holds.

use crate::common;
use vcod_common::fguard;

use common::{ADDR, ClientEnd, FRAME_MS, Join, Queues, holding, step_at};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;
use vcod_common::net::{NetClient, NetEvent};
use vcod_common::pk3::Pk3Fs;

const MAP: &str = "mp_carentan";
/// A client probe gametype: its name and its source.
type Probe = (&'static str, &'static str);
const HURTFALL: Probe = (
    "probe_hurtfall",
    include_str!("../../gsc/tests/fixtures/semantics/client-probes/probe_hurtfall.gsc"),
);
const USEBY: Probe = (
    "probe_useby",
    include_str!("../../gsc/tests/fixtures/semantics/client-probes/probe_useby.gsc"),
);

type Mount = fn() -> Option<Pk3Fs>;

/// Each version's paks and what its captures' names end in.
const VERSIONS: [(Mount, &str); 3] = [
    (vcod_common::testing::game_fs_11, ""),
    (vcod_common::testing::game_fs_15, "-1.5"),
    (vcod_common::testing::uo_fs, "-uo"),
];

/// How long after its connect the client's first snapshot lands on ours.
const FIRST_SNAP_AFTER_JOIN_MS: i64 = 400;

/// Ours' script log, its runtime errors and the client's first snapshot
/// time.
struct Ours {
    log: Vec<String>,
    aborts: Vec<String>,
    first_snap: Option<i32>,
}

/// Runs the probe on ours under `cvars` (the capture's `+set`s), the
/// client's join started `late_ms` earlier than [`FIRST_SNAP_AFTER_JOIN_MS`]
/// puts it, to `PROBE done`.
fn run_once(fs: Pk3Fs, probe: Probe, text: &str, cvars: &[(&str, &str)], late_ms: i64) -> Ours {
    let (name, source) = probe;
    let p = vcod_server::server::install_protocol(&fs);
    let (mut sv, mut now) = common::Boot {
        proto: Some(p),
        cvars,
        script: Some(source),
        ..common::Boot::new(MAP, name)
    }
    .start(fs);
    let mut hold = common::ProbeHold {
        base: Some([0.0; 3]),
        framed: true,
        times: common::cmds_times(text, ""),
        ran: common::cmds_ran(text, ""),
        ..Default::default()
    };
    let first = hold.ran.first().expect("the capture's CMDS lines").0;
    while (sv.game_time_ms() as i64) < first as i64 - FIRST_SNAP_AFTER_JOIN_MS - late_ms {
        now += Duration::from_millis(FRAME_MS as u64);
        sv.tick(now);
        sv.take_outgoing();
    }
    let q = Rc::new(RefCell::new(Queues::default()));
    let mut cl = NetClient::start_with_qport(ClientEnd(q.clone()), now, 0x2001);
    let mut join = Join::new("allies", "m1carbine_mp");
    let mut first_snap = None;
    for _ in 0..3000 {
        now += Duration::from_millis(FRAME_MS as u64);
        // Playing or dead (`pm_type` 6): the corpse falls on the cmds too.
        let live = cl
            .snapshots()
            .newest()
            .is_some_and(|s| matches!(s.ps.field_i32(p, "pm_type"), 0 | 1 | 6));
        if live {
            let cmds = hold.cmds(&cl, 0);
            cl.send_cmds(&cmds);
        } else if let Some(c) = cl.send_frame(&holding(&cl)) {
            hold.last = c.server_time;
        }
        for e in step_at(&mut sv, ADDR, &q, &mut cl, now) {
            match e {
                NetEvent::ServerCommand(tokens) => join.on_server_command(&tokens, &mut cl, now),
                NetEvent::Dropped(r) => panic!("dropped: {r}"),
                _ => {}
            }
        }
        if let Some(s) = cl.snapshots().newest() {
            first_snap.get_or_insert(s.server_time.raw());
        }
        if sv.script_log().iter().any(|l| l.contains("PROBE done")) {
            break;
        }
    }
    Ours {
        log: sv.script_log().to_vec(),
        aborts: sv.script_aborts(),
        first_snap,
    }
}

/// The `PROBE` lines of a log, from the tag on.
fn probe_lines<'a>(lines: impl Iterator<Item = &'a str>) -> Vec<String> {
    lines
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.find("PROBE ").map(|i| l[i..].trim_end().to_string()))
        .collect()
}

fn fixture(name: &str, tag: &str) -> String {
    format!("tests/fixtures/triggers/mp_carentan-dm-{name}{tag}.txt")
}

fn compare(fixture: &str, ours: &[String], retail: &[String]) {
    for (o, r) in ours.iter().zip(retail) {
        assert_eq!(o, r, "{fixture}");
    }
    assert_eq!(ours.len(), retail.len(), "{fixture}: line count");
}

/// Replays each version's `name` capture on ours under `cvars` and holds
/// every `PROBE` line to retail's.
fn replay(name: &str, cvars: &[(&str, &str)]) {
    replay_with(HURTFALL, name, cvars, 0);
}

/// [`replay`] where the probe raises `errors` runtime errors, each read
/// only entity field's.
fn replay_with(probe: Probe, name: &str, cvars: &[(&str, &str)], errors: usize) {
    for (mount, tag) in VERSIONS {
        let Some(fs) = mount() else { continue };
        let fixture = fixture(name, tag);
        let text = std::fs::read_to_string(&fixture).unwrap();
        let mut ours = run_once(fs, probe, &text, cvars, 0);
        // How long ours takes to join differs from retail: rerun once so the
        // client's first snapshot falls on retail's.
        let first = common::cmds_ran(&text, "")[0].0;
        if let Some(t) = ours.first_snap.filter(|&t| t != first) {
            ours = run_once(mount().unwrap(), probe, &text, cvars, (t - first) as i64);
        }
        assert_eq!(ours.aborts.len(), errors, "{fixture}: {:?}", ours.aborts);
        for a in &ours.aborts {
            assert!(a.contains("Tried to set a read only entity field"), "{a}");
        }
        let retail = probe_lines(text.lines());
        let mut ours = probe_lines(ours.log.iter().map(String::as_str));
        // UO's server process dies on the first refused write (SIGABRT, combat
        // doc 5.9); ours runs on, so only the lines before it are held.
        if errors > 0 && tag == "-uo" {
            ours.truncate(retail.len());
        }
        compare(&fixture, &ours, &retail);
    }
}

/// The slab kills 270 over the street.
#[test]
fn a_trigger_hurt_corpse_falls_like_retail() {
    replay("hurtfall", &[]);
}

/// The slab kills about 70 over the street: a knockback timer on the kill
/// (the `(0,0,0)` point and direction ours once passed) would slide the
/// corpse 17 further on its landing.
#[test]
fn a_trigger_hurt_kill_just_over_the_ground_lands_like_retail() {
    replay("hurtlow", &[("probe_late_lift", "203")]);
}

/// The slab's top is 3 over the street: the kill comes before the landing,
/// whose fall damage then lands on the corpse. A knockback timer on the
/// kill slides this corpse 5 too.
#[test]
fn a_trigger_hurt_kill_before_a_hard_landing_matches_retail() {
    replay("hurtland", &[("probe_lift", "120")]);
}

/// The slab with a script-written `dmg` 30 hurts every 100 ms, each touch
/// playing its sound on a temp entity, and the fourth kills.
#[test]
fn a_trigger_hurt_hurts_every_100_ms_with_its_written_dmg() {
    let cvars = [
        ("probe_lift", "120"),
        ("probe_dmg", "30"),
        ("probe_drop", "-30"),
    ];
    replay("hurtrate", &cvars);
}

/// A script-spawned `trigger_hurt` with the slow flag hurts once a second.
#[test]
fn a_slow_trigger_hurt_hurts_once_a_second() {
    let cvars = [
        ("probe_spawn", "16"),
        ("probe_dmg", "25"),
        ("probe_drop", "-30"),
    ];
    replay("hurtslow", &cvars);
}

/// Spawnflags 44: one silent touch with no protection, then never again.
#[test]
fn a_once_trigger_hurt_hurts_once_without_a_sound() {
    let cvars = [
        ("probe_spawn", "44"),
        ("probe_dmg", "10"),
        ("probe_drop", "-30"),
    ];
    replay("hurtonce", &cvars);
}

/// A `START_OFF` hurt hurts nothing until a `useBy` toggles its touch on,
/// and a second `useBy` turns it off; each use notifies `"trigger"` with
/// its user on the spot (combat doc 5.9).
#[test]
fn a_start_off_trigger_hurt_toggles_on_its_use() {
    let cvars = [
        ("probe_spawn", "17"),
        ("probe_dmg", "25"),
        ("probe_drop", "-30"),
        ("probe_use", "1000"),
    ];
    replay("hurtuse", &cvars);
}

/// A script write of `spawnflags`, `classname` or `model` is refused, and
/// below `developer 1` the writing thread runs on.
#[test]
fn a_trigger_hurt_refuses_a_write_of_its_read_only_fields() {
    let cvars = [
        ("probe_spawn", "17"),
        ("probe_drop", "-30"),
        ("probe_write", "1"),
    ];
    replay_with(HURTFALL, "hurtwrite", &cvars, 3);
}

/// A hurt spawned at (0 0 8), far from the body, hurts it as a slow hurt
/// next to it does: its inline model 0 is the world lifted 8, and the body
/// lands inside that copy's street (combat doc 5.9).
#[test]
fn a_script_spawned_trigger_hurt_touches_through_its_world_copy() {
    let cvars = [
        ("probe_spawn", "16"),
        ("probe_dmg", "25"),
        ("probe_drop", "-30"),
        ("probe_spawn_x", "0"),
        ("probe_spawn_y", "0"),
        ("probe_spawn_z", "8"),
    ];
    replay("hurtfar", &cvars);
}

/// Runs `probe_useby` on ours with no client, its bsp through `patch`, on
/// each version's paks and holds every `PROBE` line to the `name` capture's:
/// one of 1.1d, whose lines the other two wrote too, but for the spawner's.
fn replay_alone(name: &str, cvar: Option<&str>, patch: Option<fn(&mut [u8])>) {
    for (mount, tag) in VERSIONS {
        let Some(mut fs) = mount() else { continue };
        if let Some(patch) = patch {
            let bsp_path = fs.resolve_map(MAP).expect("map in the mounted paks");
            let mut bytes = fs.read(&bsp_path).unwrap();
            patch(&mut bytes);
            fs.overlay(&bsp_path, bytes);
        }
        // run_probe.sh's `developer`.
        let mut cvars = vec![("developer", "1")];
        cvars.extend(cvar.map(|c| (c, "1")));
        let (mut sv, mut now) = common::Boot {
            cvars: &cvars,
            script: Some(USEBY.1),
            ..common::Boot::new(MAP, USEBY.0)
        }
        .start(fs);
        let spawner = name == "usespawner";
        let fixture = fixture(name, if spawner { tag } else { "" });
        let text = std::fs::read_to_string(&fixture).unwrap();
        let retail = probe_lines(text.lines());
        if spawner {
            pin_spawner(&mut sv, &retail, tag.is_empty());
        }
        common::run_alone(&mut sv, &mut now, 8000);
        assert!(sv.script_aborts().is_empty(), "{:?}", sv.script_aborts());
        let ours = probe_lines(sv.script_log().iter().map(String::as_str));
        compare(&fixture, &ours, &retail);
    }
}

/// `useBy` on a `trigger_once` spends it (`Use_Multi`, freed 150 ms on to
/// the script), on a `trigger_multiple` or a `trigger_damage` notifies
/// alone, and on a `func_static` toggles its link, which a `bulletTrace`
/// sees (combat doc 5.9.3).
#[test]
fn use_by_runs_each_entity_s_use_like_retail() {
    replay_alone("useby", None, None);
}

/// Writes `new`, padded with spaces, over the one `old` in `bytes`.
fn replace_once(bytes: &mut [u8], old: &str, new: &str) {
    let at: Vec<usize> = (0..=bytes.len() - old.len())
        .filter(|&i| bytes[i..].starts_with(old.as_bytes()))
        .collect();
    assert_eq!(at.len(), 1);
    let new = format!("{new:<0$}", old.len());
    bytes[at[0]..][..old.len()].copy_from_slice(new.as_bytes());
}

/// The `-hurtlife` captures' entity lump edit: mp_carentan's one hurt
/// trades `"dmg" "1000"` for `"life" "2.5"`, the same length.
fn hurtlife_bsp(bytes: &mut [u8]) {
    replace_once(bytes, r#""dmg" "1000""#, r#""life" "2.5""#);
}

/// A map hurt with a `life` key is freed by `hurt_think` once its first
/// `useBy` is `life` seconds old, on the first 100 ms think past it.
#[test]
fn a_used_trigger_hurt_with_a_life_is_freed_like_retail() {
    replay_alone("hurtlife", Some("probe_life"), Some(hurtlife_bsp));
}

/// A script-spawned `func_bobbing` and `func_pendulum` used twice each:
/// `Use_BinaryMover` runs the bobbing to its `pos1`, the world origin, and
/// out and back in two 1 ms legs, and each `SetMoverState` restarts the
/// pendulum's swing off `apos.trTime` (combat doc 5.9).
#[test]
fn use_by_on_a_sine_mover_runs_use_binary_mover_like_retail() {
    replay_alone("usesine", Some("probe_sine"), None);
}

/// The `-usespawner` captures' entity lump edit: mp_carentan's
/// `mp_retrieval_spawn_axis` at (904 2896 100) made a `misc_spawner` of
/// `item_health`, padded to the same length.
fn spawner_bsp(bytes: &mut [u8]) {
    replace_once(
        bytes,
        "\"origin\" \"904 2896 100\"\n\"angles\" \"0 270 0\"\n\"classname\" \"mp_retrieval_spawn_axis\"",
        "\"origin\" \"904 2896 100\"\n\"classname\" \"misc_spawner\"\n\"spawnitem\" \"item_health\"",
    );
}

/// One item's path in retail's `PROBE item` lines: `(script time, origin)`
/// a frame from its first sight.
type ItemPath = Vec<(i32, [f32; 3])>;

/// Every item's path, by entity number, in order of first sight.
fn retail_items(retail: &[String]) -> Vec<(u32, ItemPath)> {
    let mut items: Vec<(u32, ItemPath)> = Vec::new();
    for l in retail {
        let Some(rest) = l.strip_prefix("PROBE item mapspawner ") else {
            continue;
        };
        let clean = rest.replace(['(', ')', ','], "");
        let words: Vec<&str> = clean.split_whitespace().collect();
        let time: i32 = words[0].parse().unwrap();
        for w in words[2..].chunks(4) {
            let num: u32 = w[0].parse().unwrap();
            let v = [1, 2, 3].map(|i| w[i].parse::<f32>().unwrap());
            match items.iter_mut().find(|(n, _)| *n == num) {
                Some((_, path)) => path.push((time, v)),
                None => items.push((num, vec![(time, v)])),
            }
        }
    }
    items
}

/// The `rand()` values retail's drops read back to, one climb each: the
/// middle of the climbs every frame still on the launch's line in x (150 a
/// second) allows, `z0 + vz t - 400 t^2` within the print's half
/// hundredth, `vz = 200 + 50 * crandom()` (items doc 8, 14.2).
fn spawner_draws(items: &[(u32, ItemPath)], negative: bool) -> Vec<i32> {
    items
        .iter()
        .map(|(_, path)| {
            let (t0, start) = path[0];
            let (mut lo, mut hi) = (f64::MIN, f64::MAX);
            for (t, at) in path
                .iter()
                .skip(1)
                .take_while(|(t, v)| (v[0] - start[0] - 0.15 * (t - t0) as f32).abs() < 0.01)
            {
                let secs = f64::from(t - t0) / 1000.0;
                let climb = |dz: f64| (dz + 400.0 * secs * secs) / secs;
                let dz = f64::from(at[2] - start[2]);
                lo = lo.max(climb(dz - 0.005));
                hi = hi.min(climb(dz + 0.005));
            }
            let vz = (lo + hi) / 2.0;
            let u = ((vz - 200.0) / 50.0 + 1.0) / 2.0;
            let u = if negative { -u } else { u };
            fguard::clamp64((u * 2_147_483_648.0).round(), 0.0, 2_147_483_647.0) as i32
        })
        .collect()
}

/// Pins ours' item draws and landing lifts to retail's: an item whose last
/// frame is off its launch's line has landed, and rests there.
fn pin_spawner(sv: &mut vcod_server::Server, retail: &[String], negative: bool) {
    let items = retail_items(retail);
    sv.pin_item_draws(spawner_draws(&items, negative));
    let rests: Vec<[f32; 3]> = items
        .iter()
        .filter_map(|(_, path)| {
            let (t0, start) = path[0];
            let (t, last) = *path.last()?;
            let line = start[0] + 0.15 * (t - t0) as f32;
            ((last[0] - line).abs() >= 0.01).then_some(last)
        })
        .collect();
    sv.test_item_lifts(Box::new(move |_, floor: [f32; 3]| {
        rests
            .iter()
            .find(|r| (r[0] - floor[0]).abs() < 0.01 && (r[1] - floor[1]).abs() < 0.01)
            .map_or(0.25, |r| r[2] - floor[2])
    }));
}

/// A `misc_spawner` with no `spawnitem` (a script `spawn`) has no use; the
/// map's drops an `item_health` off its origin on `misc_spawner_think`,
/// 100 ms after each `useBy`. The climbs and the landing lifts are pinned to
/// retail's draws (combat doc 5.9).
#[test]
fn use_by_on_a_misc_spawner_drops_its_item_like_retail() {
    replay_alone("usespawner", Some("probe_spawner"), Some(spawner_bsp));
}

/// A gun's `useBy` with a player mounts him as his use key would, with no
/// reach or arc test (`turret_use`): his yaw clamped into the arcs at once,
/// the mount point at his end frames (combat doc 5.9).
#[test]
fn use_by_on_a_turret_mounts_the_player_like_retail() {
    // run_probe.sh's `developer`.
    let cvars = [("developer", "1"), ("probe_turret", "1")];
    replay_with(USEBY, "useturret", &cvars, 0);
}
