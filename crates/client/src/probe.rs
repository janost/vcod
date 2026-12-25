//! `--net-probe`, the headless spectate client. Lives in the client crate
//! because cue resolution needs the audio alias tables.

use net::flags::{PM_DEAD, PM_NORMAL};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};
use vcod_common::net::msg::{CsField, PsField};
use vcod_common::net::trajectory::Trajectory;
use vcod_common::net::{self, NetClient, NetEvent, NetState, SnapshotCapture, UdpTransport};

mod download;
mod fixture;
mod hit;
mod join;
mod observe;
mod scripts;
mod slope;
mod watch;

use download::DownloadProbe;
use fixture::{
    finish_probe, write_configstrings_fixture, write_playerstate_fixture, write_scripted_fixture,
};
use hit::{
    HitProbe, KILL_CMDS_QUIET, SWEEP_PITCH_OFFSETS, TARGET_SCORE_PERIOD, TargetProbe,
    write_shooter_fixture, write_target_fixture,
};
use join::JoinProbe;
use observe::{CompassProbe, FallProbe, FollowProbe, ItemsProbe, RideProbe};
use scripts::MovesScript;
use slope::{SlopeCapture, SlopeWalk, write_slope_fixture};
use watch::{CS_SOUNDS_COUNT, ProbeWatch, sound_cs_alias};

/// Committed fixtures are absolute (the common crate's parser tests read
/// them); scratch paths are cwd-relative.
static FIXTURE_PATH: vcod_common::manifest::ManifestPath =
    vcod_common::manifest_const!("/../common/tests/fixtures/net/gamestate.bin");
const SCRATCH_PATH: &str = "tmp/gamestate.bin";
static SNAP_FIXTURE_PATH: vcod_common::manifest::ManifestPath =
    vcod_common::manifest_const!("/../common/tests/fixtures/net/snapshots.bin");
const SNAP_SCRATCH_PATH: &str = "tmp/snapshots.bin";
/// How many snapshot-bearing messages to capture before a fixture run stops.
const SNAP_CAPTURE_TARGET: usize = 24;

thread_local! {
    static WIRE: std::cell::Cell<&'static net::protocol::Cod1Wire> =
        const { std::cell::Cell::new(&net::protocol::PROTOCOL_V1) };
}

/// The protocol the probe's connection speaks. [`probe`] sets it each frame
/// from [`NetClient::protocol`]; 1.1 until then, and in the unit tests.
pub(crate) fn wire() -> &'static net::protocol::Cod1Wire {
    WIRE.with(|w| w.get())
}

fn set_wire(p: &'static net::protocol::Cod1Wire) {
    WIRE.with(|w| w.set(p));
}

/// The untagged fixture names hold 1.1's evidence, which a capture off
/// another protocol must never replace: such a run needs `--capture-tag`.
fn check_capture_tag(
    p: &net::protocol::Cod1Wire,
    writes_fixture: bool,
    tag: Option<&str>,
) -> anyhow::Result<()> {
    if writes_fixture && tag.is_none() && !p.is_v1() {
        anyhow::bail!(
            "this is a protocol {} server; the untagged fixture names hold 1.1 evidence, \
             so pass --capture-tag to write this capture beside them",
            p.transport.version
        );
    }
    Ok(())
}

/// The serverinfo's `mapname` and `g_gametype`, which every fixture file
/// name is built from, refused unless they are letters, digits and `_` as
/// every stock name is: a hostile server's `../x` must not pick the file.
fn check_fixture_names(writes_fixture: bool, serverinfo: &str) -> anyhow::Result<()> {
    if !writes_fixture {
        return Ok(());
    }
    for key in ["mapname", "g_gametype"] {
        let v = net::info_value_for_key(serverinfo, key).unwrap_or("");
        if v.is_empty() || !v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            anyhow::bail!(
                "serverinfo {key} \"{}\" cannot name a fixture file",
                escape_ctl(v)
            );
        }
    }
    Ok(())
}

/// Refused when `name` would leave `dir`.
pub(crate) fn fixture_path(dir: &str, name: &str) -> anyhow::Result<String> {
    vcod_common::game_dir::confined_component(std::path::Path::new(dir), name)
        .map(|p| p.to_string_lossy().into_owned())
        .ok_or_else(|| anyhow::anyhow!("fixture name \"{}\" leaves {dir}", escape_ctl(name)))
}

/// The build a fixture header names, picked from the wire's protocol version
/// alone: a vcod-server on the same protocol gets the same "Retail" label.
pub(crate) fn retail_build() -> &'static str {
    match wire().transport.version {
        6 => "1.5b",
        22 => "UO 1.51b",
        _ => "1.1d",
    }
}

/// `EventTracker::drain` with an obituary's means of death (its parm with
/// bit 7 set) in 1.1's numbering too; one 1.1 has no id for stays raw.
fn drain_v1(
    tracker: &mut vcod_common::net::events::EventTracker,
    snap: &net::snapshot::Snapshot,
    p: &net::protocol::Cod1Wire,
) -> Vec<vcod_common::net::events::GameEvent> {
    let mut events = tracker.drain(snap, p);
    for ev in &mut events {
        ev.event = nearest_v1(ev.event);
        if ev.event == vcod_common::net::event_ids::EV_OBITUARY && ev.parm & 0x80 != 0 {
            let m = (p.mod_to_v1)(ev.parm & 0x7f);
            if m >= 0 {
                ev.parm = m | 0x80;
            }
        }
    }
    events
}

/// An event id off a raw `events[]` slot in vcod's (1.1's) numbering, the
/// one every probe line and capture prints, as `pm_flags` and `eFlags`
/// already are once decoded.
fn ev_v1(raw: i32) -> i32 {
    nearest_v1((wire().event_to_v1)(raw))
}

/// The 1.1 event a United Offensive one the client keeps apart stands
/// for in a probe line: its bullet hit as the small one, its projectile
/// explodes as the grenade's and the rocket's no-marks one.
fn nearest_v1(event: i32) -> i32 {
    use net::event_ids::*;
    match event {
        EV_UO_BULLET_HIT => EV_BULLET_HIT_SMALL,
        EV_UO_PROJECTILE_EXPLODE => EV_GRENADE_EXPLODE,
        EV_UO_PROJECTILE_EXPLODE_NOMARKS => EV_ROCKET_EXPLODE_NOMARKS,
        e => e,
    }
}

/// Every `--net-probe` flag, flattened into the client's `Args` under its own
/// help heading. The group needs `--net-probe`: a probe flag given alone is an
/// error rather than ignored. [`probe`] takes the whole struct.
#[derive(clap::Args, Clone, Debug)]
#[command(next_help_heading = "Probe flags (all need --net-probe)")]
#[group(id = "probe_args", requires = "net_probe")]
pub struct ProbeArgs {
    /// Overwrite the committed gamestate.bin fixture, which the parser tests
    /// pin, with the capture. Without it the probe writes to tmp/.
    #[arg(long)]
    save_fixture: bool,
    /// Overwrite the committed snapshots.bin fixture only; gamestate.bin stays pinned.
    #[arg(long)]
    save_snapshots: bool,
    /// Run `record` from the first snapshot into tmp/probe-<tag>.dm_<n> and
    /// write every server message past the gamestate as the --capture-tag pair
    /// (docs/dev/retail.md). Needs --capture-tag.
    #[arg(long)]
    save_demo: bool,
    /// Write the server's non-empty configstrings to
    /// crates/server/tests/fixtures/configstrings/<map>-<gametype>.txt.
    #[arg(long)]
    save_configstrings: bool,
    /// Join a team through the stock menu and write the playerstate to
    /// crates/server/tests/fixtures/playerstate/<map>-<gametype>.txt.
    #[arg(long)]
    save_playerstate: bool,
    /// The shooter half of the hit capture: walk to the --probe-target on the
    /// other team, shoot it, and write <map>-<gametype>-hit-shooter.txt.
    #[arg(long)]
    save_hit: bool,
    /// The target half of the hit capture: stand still, `kill` itself 10 s in,
    /// respawn, and write <map>-<gametype>-hit-target.txt.
    #[arg(long)]
    probe_target: bool,
    /// With --probe-target: send exactly N usercmds behind each `kill`, then
    /// none for 150 ms. The list is cycled (`1,3`), a kill every 8 s
    /// (docs/research/cod11-combat.md 9.2).
    #[arg(long, requires = "probe_target", value_delimiter = ',')]
    probe_kill_cmds: Vec<usize>,
    /// Stay a spectator, press the follow buttons and print every snapshot
    /// whose clientNum, pm_type, pm_flags or eFlags moved. Writes no fixture.
    #[arg(long)]
    probe_follow: bool,
    /// With --probe-team: stand still and print FALL, CMDS and SPAWNED lines
    /// (docs/dev/retail.md, "Probe timing modes"), beside
    /// client-probes/probe_fall. Writes no fixture.
    #[arg(long)]
    probe_fall: bool,
    /// With --probe-fall: hold forward on every cmd at this world yaw, so each
    /// landing's stun walks the player into what is in the way.
    #[arg(long, value_name = "YAW", requires = "probe_fall")]
    probe_fall_walk: Option<f32>,
    /// With --probe-fall: hold prone on every cmd at this world yaw, beside
    /// client-probes/probe_pronedrop.
    #[arg(
        long,
        value_name = "YAW",
        requires = "probe_fall",
        conflicts_with = "probe_fall_walk"
    )]
    probe_fall_prone: Option<f32>,
    /// Hold this world yaw on every cmd no other mode steers, not 0, so a
    /// script's turn holds.
    #[arg(long, value_name = "YAW")]
    probe_yaw: Option<f32>,
    /// With --probe-team: stand still and print a RIDE line per snapshot,
    /// RIDE_NEW lines and CMDS lines, beside client-probes/probe_ride or
    /// probe_worldcopy. Writes no fixture.
    #[arg(long)]
    probe_ride: bool,
    /// With --probe-team: stand still and print an ITEM line when an item
    /// entity appears, changes or leaves, and CMDS lines, beside
    /// client-probes/probe_itemdrop. Writes no fixture.
    #[arg(long)]
    probe_items: bool,
    /// With --probe-team: stand still and print a COMPASS line when
    /// iCompassFriendInfo, the eye or the player list changes; on United
    /// Offensive with the vehicles. Writes no fixture.
    #[arg(long)]
    probe_compass: bool,
    /// With --probe-team, on United Offensive: a flamethrower victim that
    /// reports its burns as the play client does and prints FLAME lines, beside
    /// client-probes/probe_flame. Writes no fixture.
    #[arg(long)]
    probe_flame: bool,
    /// With --probe-team: a United Offensive tank crew member, beside
    /// client-probes/probe_vehicle or the script its role names. Prints VEH
    /// lines; add --save-snapshots --capture-tag for a fixture.
    #[arg(long, value_enum, value_name = "ROLE")]
    probe_vehicle: Option<crate::vehicle_probe::VehicleRole>,
    /// With --probe-team: a weapon on foot, beside the client-probes script
    /// that aims it (docs/dev/retail.md, "Probe timing modes"). Writes no
    /// fixture; a following spectator records it.
    #[arg(
        long,
        value_enum,
        value_name = "SCRIPT",
        conflicts_with = "probe_vehicle"
    )]
    probe_uo_weapon: Option<crate::vehicle_probe::WeaponScript>,
    /// Stay a spectator and print a CLOCK line a second: the client clock's
    /// lag, overruns and unevenness, and the fixed 100 ms clock's as OLD.
    /// VCOD_NETSIM adds a bad link. Writes no fixture.
    #[arg(long)]
    pub probe_clock: bool,
    /// A spectator that keeps decoding where a client would stop, for the
    /// server's edge cases. Prints EDGE lines. Writes no fixture.
    #[arg(long, value_enum)]
    pub probe_edge: Option<crate::edge_probe::EdgeMode>,
    /// With --probe-team: the scripted gametype capture, beside client-probes/probe_re or
    /// probe_bel. Presses use as the script says and writes
    /// crates/server/tests/fixtures/gametypes/<map>-<gametype>-<ROLE>.txt.
    #[arg(long, value_name = "ROLE")]
    save_scripted: Option<String>,
    /// Take the download path a joining client takes into DIR/<game>/, a
    /// scratch directory, and print each pak's checksum. Under --vanilla it
    /// fetches nothing and searches only the stock paks. Writes no fixture.
    #[arg(long, value_name = "DIR")]
    probe_download: Option<std::path::PathBuf>,
    /// With --probe-moves, --probe-vehicle or --probe-uo-weapon: write every
    /// usercmd and every snapshot's movement fields to
    /// <map>-<gametype>-slope-<ms>ms.txt, a fixture predict_ab replays.
    #[arg(long)]
    pub save_slope: bool,
    /// With --save-slope: keep the snapshots of every pm_type (dead, spectator,
    /// intermission), not only a playing or linked body's.
    #[arg(long, requires = "save_slope")]
    slope_every_state: bool,
    /// With --save-slope: log from the first playing snapshot, not 3 s past the
    /// weapon pick, so a vehicle capture holds the spawn and the boarding.
    #[arg(long, requires = "save_slope")]
    slope_from_spawn: bool,
    /// The movement script on mp_carentan's street, beside client-probes/probe_prone with
    /// probe_teleport 1 and probe_spot street: jumps, stances, the dive, runs and shots.
    /// Tag it with --capture-tag (moves-1.1, moves-1.5).
    #[arg(long)]
    probe_moves: bool,
    /// Milliseconds between usercmds. A retail client at 125 fps sends one
    /// every 8 ms.
    #[arg(long, default_value_t = 16)]
    pub probe_cmd_ms: u64,
    /// With --save-hit: one tap per pitch offset around the target's eye,
    /// printed as !trace lines for tools/pair_sweep.py. Writes no fixture; give
    /// both probes a long --probe-secs.
    #[arg(long)]
    probe_sweep: bool,
    /// Suffix for a fixture's name: `players` writes <map>-<gametype>-players.txt, and
    /// with --save-snapshots gamestate-<tag>.bin and snapshots-<tag>.bin. An existing
    /// file is refused without --overwrite-fixture.
    #[arg(long)]
    capture_tag: Option<String>,
    /// Let a --capture-tag write replace a fixture that is already there.
    #[arg(long)]
    overwrite_fixture: bool,
    /// The answer to the stock team menu: allies, axis, autoassign or
    /// spectator. On its own the probe joins and prints the roster once a
    /// second.
    #[arg(long)]
    pub probe_team: Option<String>,
    /// The answer to the stock weapon menu, instead of the nationality's
    /// default rifle, e.g. kar98k_sniper_mp on axis. A weapon the menu refuses
    /// keeps the probe from spawning.
    #[arg(long)]
    pub probe_weapon: Option<String>,
    /// Seconds --net-probe stays connected; an SD round boundary needs a few minutes
    #[arg(long, default_value_t = 65)]
    pub probe_secs: u64,
    /// `SECS:COMMAND`, a client command sent SECS seconds after the gamestate,
    /// e.g. `5:say_team hello`. Repeatable, 800 ms apart or retail's flood
    /// window drops the later one. `{sid}` becomes the current serverId.
    #[arg(long, value_name = "SECS:COMMAND", value_parser = crate::parse_probe_say)]
    probe_say: Vec<(f32, String)>,
    /// With --net-probe: the userinfo `rate` the probe connects with instead
    /// of 25000. Off the LAN it paces every message (docs/research/
    /// cod11-server-handshake.md, "Message pacing").
    #[arg(long)]
    probe_rate: Option<String>,
    /// With --net-probe: the userinfo `snaps` instead of 20.
    #[arg(long)]
    probe_snaps: Option<String>,
    /// With --net-probe: the userinfo `name` instead of `vcod`, so two
    /// probes on one server tell apart (a kick vote names its target).
    #[arg(long)]
    probe_name: Option<String>,
}

impl ProbeArgs {
    /// The `--flags` the command line set explicitly (not a default) that the
    /// game's probe does not read, so the run can refuse them instead of
    /// ignoring them. `read` holds field names.
    pub fn unread(matches: &clap::ArgMatches, read: &[&str]) -> Vec<String> {
        use clap::{Args as _, parser::ValueSource};
        Self::augment_args(clap::Command::new(""))
            .get_arguments()
            .map(|a| a.get_id().as_str())
            .filter(|id| !read.contains(id))
            .filter(|id| matches.value_source(id) == Some(ValueSource::CommandLine))
            .map(|id| format!("--{}", id.replace('_', "-")))
            .collect()
    }
}

/// Prints a summary per second; the save modes write their fixture and exit. `fs`
/// resolves events into sound cues, but no weapon-file ones, as no weapon files load.
/// Only the plain probe nudges forward: a capture must stay on its spawn point.
pub fn probe(
    addr: &str,
    args: ProbeArgs,
    fs: Option<&vcod_common::pk3::Pk3Fs>,
) -> anyhow::Result<()> {
    let ProbeArgs {
        save_fixture,
        save_snapshots,
        save_demo,
        save_configstrings,
        save_playerstate,
        save_hit,
        probe_target: save_target,
        probe_kill_cmds: kill_cmds,
        probe_follow,
        probe_fall,
        probe_fall_walk: fall_walk,
        probe_fall_prone: fall_prone,
        probe_yaw,
        probe_ride,
        probe_items,
        probe_compass,
        probe_flame,
        probe_vehicle,
        probe_uo_weapon: uo_weapon,
        probe_clock: _,
        probe_edge: _,
        save_scripted: scripted_role,
        probe_download: download,
        save_slope,
        slope_every_state,
        slope_from_spawn,
        probe_moves,
        probe_cmd_ms: cmd_ms,
        probe_sweep,
        capture_tag: tag,
        overwrite_fixture: overwrite,
        probe_team: team,
        probe_weapon: weapon,
        probe_secs: secs,
        probe_say: say,
        probe_rate: rate,
        probe_snaps: snaps,
        probe_name: name,
    } = args;
    let (team, weapon) = (team.as_deref(), weapon.as_deref());
    let mut download = download.map(|dir| DownloadProbe::new(dir, fs));
    let mut vehicle = probe_vehicle
        .map(crate::vehicle_probe::VehicleProbe::new)
        .or(uo_weapon.map(crate::vehicle_probe::VehicleProbe::on_foot));
    anyhow::ensure!(
        !save_slope || probe_moves || vehicle.is_some(),
        "--save-slope records a walk: add --probe-moves, --probe-vehicle or --probe-uo-weapon"
    );
    let mut moves = MovesScript::default();
    let slope_walk = match (probe_moves, probe_vehicle) {
        (true, _) => SlopeWalk::Moves,
        (_, Some(_)) => SlopeWalk::Vehicle,
        _ => SlopeWalk::OnFoot,
    };
    let mut slope_capture = SlopeCapture {
        every_state: slope_every_state,
        ..SlopeCapture::default()
    };
    // Every mode that needs a spawned player drives the same stock-menu join;
    // `--probe-team` alone joins and then just watches the roster.
    let joining = save_playerstate
        || save_hit
        || save_target
        || probe_moves
        || probe_fall
        || probe_ride
        || probe_items
        || probe_compass
        || probe_flame
        || scripted_role.is_some()
        || probe_vehicle.is_some()
        || uo_weapon.is_some()
        || team.is_some();
    // A sweep is a measurement: it writes no fixture.
    let sweep = probe_sweep && save_hit;
    // The modes that write a capture into a committed fixture directory.
    let writes_fixture = save_fixture
        || save_snapshots
        || save_demo
        || save_configstrings
        || save_playerstate
        || save_slope
        || ((save_hit || save_target) && !sweep)
        || scripted_role.is_some();
    let mut client = Connected(NetClient::connect(addr)?);
    if rate.is_some() || snaps.is_some() || name.is_some() {
        let def = net::Userinfo::default();
        client.set_userinfo(net::Userinfo {
            rate: rate.unwrap_or(def.rate),
            snaps: snaps.unwrap_or(def.snaps),
            name: name.unwrap_or(def.name),
            ..def
        });
    }
    // The demo's pair holds every message, so it never replaces the
    // snapshot-only `gamestate.bin` and `snapshots.bin`.
    let save_snapshots = save_snapshots || save_demo;
    if save_demo {
        anyhow::ensure!(tag.is_some(), "--save-demo needs a --capture-tag");
        client.enable_capture_all();
    } else if save_fixture || save_snapshots {
        client.enable_capture();
    }
    let mut quick_chat = crate::quick_chat::QuickChat::new(0x51ee);
    // `--probe-say`: the first gamestate and how many commands went out.
    let mut say_from: Option<Instant> = None;
    let mut say_sent = 0;
    // The playerstate's vote bit (`eFlags` 0x20000) as last printed.
    let mut voted_bit = 0;
    let mut demo_started = false;

    let start = Instant::now();
    let mut last_summary = start;
    let mut reached_active: Option<Instant> = None;
    let mut baseline_origin: Option<[f32; 3]> = None;
    let mut watch = ProbeWatch::default();
    let mut join = JoinProbe::new(team, weapon);
    let mut wrote_playerstate = false;
    let mut hit = HitProbe::new(probe_sweep);
    let mut target_probe = TargetProbe::default();
    target_probe.bursts = kill_cmds;
    anyhow::ensure!(
        !target_probe.bursts.contains(&0),
        "--probe-kill-cmds counts start at 1"
    );
    // `--probe-kill-cmds`: the last cmd sent, which a burst stamps on from,
    // and the end of the quiet after one.
    let mut last_sent: Option<net::msg::UserCmd> = None;
    let mut quiet_until: Option<Instant> = None;
    let mut wrote_hit = false;
    // The hit capture waits for the first spawn before its script starts.
    let mut spawned = false;
    let mut follow = FollowProbe::default();
    let mut fall = FallProbe::default();
    let mut ride = RideProbe::default();
    let mut items = ItemsProbe::default();
    let mut compass = CompassProbe::default();
    let mut flame = crate::flame_probe::FlameProbe::default();
    let mut scripted = net::capture::ScriptedCapture::default();
    let mut scripted_seen: Option<u32> = None;
    // The fixture is named for the map the run started on, which is not the
    // map cs 0 holds once the rotation has moved on.
    let mut first_map = String::new();
    let mut gamestates = 0u32;
    let mut last_score: Option<Instant> = None;
    // The full table; the map's loadspec filters it at gamestate.
    let aliases_all = fs.map(crate::audio::alias::AliasTable::load);

    loop {
        // A signal skips `finish_probe`: a cut-short run writes no fixture.
        if crate::quit::requested() {
            client.disconnect();
            anyhow::bail!("interrupted; sent disconnect");
        }
        let now = Instant::now();
        let events = client.pump_at(now);
        set_wire(client.protocol());
        if let Some(d) = &mut download {
            d.step(&mut client, &events, now)?;
        }
        for e in events {
            match e {
                NetEvent::GamestateReady => {
                    gamestates += 1;
                    // The serverinfo as the client holds it (handshake doc,
                    // "The challenge key": what `Cvar_InfoString` strips).
                    println!(
                        "cs 0 (serverinfo): \"{}\"",
                        escape_ctl(client.configstrings().first().map_or("", String::as_str))
                    );
                    if let Err(e) =
                        check_capture_tag(client.protocol(), writes_fixture, tag.as_deref())
                            .and_then(|()| {
                                check_fixture_names(writes_fixture, client.configstring(0))
                            })
                    {
                        client.disconnect();
                        return Err(e);
                    }
                    // Retail reruns `ClientConnect` on the new map and offers
                    // the team menu again.
                    if gamestates > 1 {
                        println!("JOIN: gamestate {gamestates}, re-arming the menu answers");
                        join.rearm();
                    }
                    if scripted_role.is_some() {
                        scripted.protocol = client.protocol();
                        scripted.on_gamestate(
                            now.duration_since(start).as_millis() as i64,
                            client.server_id(),
                            net::info_value_for_key(client.configstring(0), "mapname")
                                .unwrap_or("?"),
                        );
                    }
                    // The `cp` a pure server waits for before the first cmd. Sent before
                    // the downloads are over it fails and gets the client dropped.
                    let cp_fs = download.as_ref().and_then(DownloadProbe::fs).or(fs);
                    if let Some(fs) = cp_fs
                        && download.as_ref().is_none_or(|d| !d.holds_cmds())
                    {
                        let map = net::info_value_for_key(client.configstring(0), "mapname")
                            .and_then(|m| fs.resolve_map(m));
                        if let Some(bsp) = map {
                            fs.touch(&bsp);
                        }
                        let feed = client.gamestate().map_or(0, |g| g.checksum_feed);
                        let cp = fs.pure_command(feed, client.protocol().pure_dlls);
                        println!("PURE: {cp}");
                        client.send_reliable(&cp);
                    }
                    let gs = client.gamestate().unwrap();
                    println!("systeminfo: {}", gs.configstrings[1]);
                    println!(
                        "gamestate ready: clientNum {}, serverId {}, {} configstrings, {} baselines",
                        gs.client_num,
                        net::server_id_from_gamestate(gs),
                        gs.configstrings.iter().filter(|s| !s.is_empty()).count(),
                        gs.baselines.len(),
                    );
                    // The research configstring tables were taken from this dump.
                    for (i, cs) in client.configstrings().iter().enumerate() {
                        if !cs.is_empty() {
                            log::debug!("cs[{i}] = {cs:?}");
                        }
                    }
                    if save_configstrings {
                        write_configstrings_fixture(
                            client.configstrings(),
                            tag.as_deref(),
                            overwrite,
                        )?;
                    }
                    let cs = client.protocol().cs;
                    let (first, last) = cs.bounds(net::protocol::CsRange::Model);
                    for (i, m) in gs
                        .configstrings
                        .iter()
                        .enumerate()
                        .take(last + 1)
                        .skip(first)
                    {
                        if !m.is_empty() {
                            println!("model {}: {m}", i - cs.models());
                        }
                    }
                    // docs/research/cod11-sound-system.md, section 9.
                    println!("cs 3 (ambient): {:?}", gs.configstrings.get(3));
                    let sounds = cs.sounds();
                    let aliases: Vec<(usize, &String)> = gs
                        .configstrings
                        .iter()
                        .enumerate()
                        .skip(sounds)
                        .take(CS_SOUNDS_COUNT)
                        .filter(|(_, s)| !s.is_empty())
                        .collect();
                    println!(
                        "sound alias configstrings ({sounds}..{}): {} set",
                        sounds + CS_SOUNDS_COUNT,
                        aliases.len()
                    );
                    for (i, s) in &aliases {
                        println!("  cs {i} (alias {}): {s}", i - sounds);
                    }
                    if let Some(all) = &aliases_all {
                        let map = net::info_value_for_key(&gs.configstrings[0], "mapname")
                            .unwrap_or_default()
                            .to_string();
                        watch.aliases = all.for_map(&map);
                        println!(
                            "sound aliases: {} of {} apply on {map:?}",
                            watch.aliases.len(),
                            all.len()
                        );
                    }
                    if first_map.is_empty() {
                        first_map = net::info_value_for_key(&gs.configstrings[0], "mapname")
                            .unwrap_or("unknown")
                            .to_string();
                    }
                    if probe_flame {
                        let cs7 = gs.configstrings.get(7).map_or("", String::as_str);
                        flame.load(fs, &gs.configstrings[0], cs7);
                    }
                    if save_hit {
                        // The shooter's line-of-sight test needs the map's collision, and
                        // the gamestate is where the map is named.
                        let map = net::info_value_for_key(&gs.configstrings[0], "mapname")
                            .unwrap_or_default()
                            .to_string();
                        hit.load_map(fs, &map);
                        if sweep {
                            println!(
                                "HIT: sweeping {} pitch offsets, no fixture is written",
                                SWEEP_PITCH_OFFSETS.len()
                            );
                        }
                    }
                    // The first usercmd below enters the world, as a retail
                    // client's does.
                    say_from.get_or_insert(now);
                }
                NetEvent::Chat { text, team } => {
                    println!(
                        "CHAT {} \"{}\"",
                        if team { 'i' } else { 'h' },
                        escape_ctl(&text)
                    )
                }
                NetEvent::Print(t) => print!("print: {t}"),
                NetEvent::Dropped(r) => {
                    println!("dropped: {}", escape_ctl(&r));
                    return finish_probe(
                        &mut client,
                        save_fixture,
                        save_snapshots,
                        tag.as_deref(),
                        overwrite,
                    );
                }
                NetEvent::ConfigstringChanged(i) => {
                    println!("configstring {i} changed");
                    let vote = client.protocol().cs.vote;
                    if (vote..vote + 4).contains(&i) {
                        // The vote's time, string, yes and no counts, with
                        // the newest snapshot's time for the countdown.
                        println!(
                            "cs {i} (vote): \"{}\" at serverTime {:?}",
                            escape_ctl(client.configstrings().get(i).map_or("", String::as_str)),
                            client.snapshots().newest().map(|s| s.server_time)
                        );
                    } else if i == 0 {
                        println!(
                            "cs 0 (serverinfo): \"{}\"",
                            escape_ctl(client.configstrings().first().map_or("", String::as_str))
                        );
                    } else if i == 3 {
                        // `n\\<alias>\\t\\<fade end time>`.
                        println!("cs 3 (ambient): {:?}", client.configstrings().get(3));
                    } else if let sounds = client.protocol().cs.sounds()
                        && (sounds..sounds + CS_SOUNDS_COUNT).contains(&i)
                    {
                        println!(
                            "cs {i} (alias {}): {:?}",
                            i - sounds,
                            client.configstrings().get(i)
                        );
                    }
                }
                NetEvent::DownloadComplete(n) => println!("downloaded {n}"),
                // The probe plays no demo.
                NetEvent::DemoEnded(_) => {}
                NetEvent::OutOfBand(text) => {
                    println!("oob: {text:?}");
                }
                NetEvent::ServerCommand(tokens) => {
                    // `b` is the scoreboard, one long line per second at round end.
                    if tokens.first().map(String::as_str) == Some("b") {
                        if save_target {
                            let ms = target_probe.elapsed_ms(now);
                            target_probe.scoreboards.push((ms, tokens.join(" ")));
                        }
                        if probe_follow {
                            follow.on_scoreboard(now, client.snapshots().newest(), &tokens);
                        }
                        continue;
                    }
                    println!("serverCommand: {tokens:?}");
                    if joining {
                        // `n` is retail's map restart (`B` on 1.5). It reruns
                        // `ClientConnect` too.
                        if matches!(tokens.first().map(String::as_str), Some("n" | "B")) {
                            join.reopen_menus();
                        }
                        join.on_server_command(&tokens, &mut client, now);
                    }
                    // `s <idx>` is playLocalSound (sound doc, section 9).
                    if tokens.first().map(String::as_str) == Some("s") {
                        match tokens.get(1).and_then(|t| t.parse::<i32>().ok()) {
                            Some(idx) => {
                                match sound_cs_alias(client.configstrings(), client.protocol(), idx)
                                {
                                    Some((cs, name)) => {
                                        println!("  playLocalSound: cs {cs} = {name:?}")
                                    }
                                    None => println!("  playLocalSound: index {idx}: no alias"),
                                }
                            }
                            None => {
                                println!("  playLocalSound: <unparsed index {:?}>", tokens.get(1))
                            }
                        }
                    }
                    // Quick chat (`j/k/l`): resolve the category against the
                    // `.voice` tables when they exist; stock installs ship none.
                    if let Some(fs) = fs {
                        let newest = client.snapshots().newest();
                        let protocol = client.protocol();
                        let handled = quick_chat.on_server_command(fs, &tokens, |num| {
                            newest
                                .and_then(|s| s.clients.get(&num))
                                .map(|c| c.get(protocol, CsField::Team))
                        });
                        if handled {
                            while let Some(line) = quick_chat.drain(f64::INFINITY) {
                                println!(
                                    "  quickchat: {:?} -> {:?} ({line_text})",
                                    line.cue.source,
                                    line.cue.alias,
                                    line_text = line.text
                                );
                            }
                        }
                    }
                }
            }
        }

        if joining {
            let cmds = client.take_server_commands();
            if scripted_role.is_some() {
                scripted.on_commands(
                    now.duration_since(start).as_millis() as i64,
                    &cmds,
                    client.configstrings(),
                );
            }
            for cmd in cmds {
                if let Some(v) = vehicle.as_mut() {
                    v.on_command(&cmd);
                }
                println!("JOIN cmd: {cmd}");
                join.commands.push(cmd);
            }
        }

        let mut cmd = net::msg::UserCmd::default();
        let ps_weapon = client
            .snapshots()
            .newest()
            .map_or(0, |s| s.ps.get(client.protocol(), PsField::Weapon) as u8);
        // An index that differs from `ps.weapon` is what retail reads as a
        // switch. It overrides the follow below until the switch lands.
        let mut weapon_switch: Option<u8> = None;
        if let Some(s) = client.snapshots().newest()
            && !say.is_empty()
        {
            let bit = s.ps.get(client.protocol(), PsField::EFlags) & 0x20000;
            if bit != voted_bit {
                println!(
                    "ps.eFlags vote bit {bit:#x} at serverTime {}",
                    s.server_time
                );
                voted_bit = bit;
            }
        }
        if let Some(from) = say_from {
            while let Some((secs, cmd)) = say.get(say_sent)
                && now.duration_since(from).as_secs_f32() >= *secs
            {
                let cmd = cmd.replace("{sid}", &client.server_id().to_string());
                println!("SAY {:.1} {cmd}", now.duration_since(from).as_secs_f32());
                client.send_reliable(&cmd);
                say_sent += 1;
            }
        }
        // 5 s after going active push forward for 2 s, again every 30 s, so a
        // long run shows whether moves still apply after a map_restart.
        if client.state() == NetState::Active && !joining && !probe_follow {
            let active_at = *reached_active.get_or_insert(now);
            let dt = now.duration_since(active_at).as_secs() % 30;
            if (5..7).contains(&dt) {
                cmd.forward = 127;
            }
        }
        if let Some(v) = vehicle.as_mut() {
            let newest = client.snapshots().newest();
            let p = client.protocol();
            let live = newest.is_some_and(|s| s.ps.get(p, PsField::PmType) == PM_NORMAL);
            if let Some(s) = newest {
                v.report(s, p);
            }
            cmd = v.cmd(now, live, newest, p);
            weapon_switch = v.weapon();
            if let Some(say) = v.take_say() {
                println!("VEH say {say}");
                client.send_reliable(say);
            }
        } else if scripted_role.is_some() {
            cmd = scripted.cmd(
                now.duration_since(start).as_millis() as i64,
                client.snapshots().newest(),
            );
        } else if save_hit && hit.running() {
            // The aim is absolute: the server takes the usercmd word as the
            // view.
            cmd = hit.cmd(now);
        } else if save_target && target_probe.running() {
            cmd = target_probe.cmd();
        } else if probe_flame && client.state() == NetState::Active {
            let flood = client.flood_window_open();
            let p = client.protocol();
            if let Some(fdc) = client
                .snapshots()
                .newest()
                .and_then(|s| flame.frame(now, p, s, flood, (fs, client.configstrings())))
            {
                client.send_reliable(&fdc);
            }
            cmd = flame.cmd();
        } else if probe_follow && client.state() == NetState::Active {
            cmd = follow.cmd(now);
        } else if probe_moves && moves.running() {
            cmd = moves.cmd(now);
        } else if let Some(yaw) = fall_prone.filter(|_| client.state() == NetState::Active) {
            // Held as a retail client holds `cl_stance` 2, whatever the
            // server forces: a refusal repeats on every cmd.
            cmd.wbuttons |= net::msg::WBUTTON_PRONE;
            cmd.up = -127;
            cmd.angles[1] = deg_to_short(yaw);
        } else if let Some(yaw) = fall_walk.filter(|_| client.state() == NetState::Active) {
            // Absolute: `send_frame` takes `delta_angles` off.
            cmd.forward = 127;
            cmd.angles[1] = deg_to_short(yaw);
        } else if let Some(yaw) = probe_yaw.filter(|_| client.state() == NetState::Active) {
            // Absolute: `send_frame` takes `delta_angles` off.
            cmd.angles[1] = deg_to_short(yaw);
        }
        // A `cmd.weapon` other than `ps.weapon` is a request to holster (combat
        // doc 1.8), so the held weapon rides every cmd.
        cmd.weapon = weapon_switch.unwrap_or(ps_weapon);
        // A retail client creates no usercmds before `CA_PRIMED`, so nothing
        // enters the world mid-download.
        let sent = if download.as_ref().is_some_and(DownloadProbe::holds_cmds)
            || quiet_until.is_some_and(|t| now < t)
        {
            None
        } else {
            client.send_frame(&cmd)
        };
        last_sent = sent.or(last_sent);
        if let Some(c) = sent {
            // These modes log their cmd times too, for the gates.
            if probe_fall || probe_ride || probe_items || vehicle.is_some() {
                fall.spawned(client.snapshots().newest());
                fall.record_cmd(
                    c.server_time,
                    fall_walk.map(|_| c.angles[1]),
                    (c.buttons, c.wbuttons, c.up),
                    (c.forward, c.right),
                    client.last_sent_sequence(),
                    client.snapshots(),
                );
            }
        }
        if save_slope && let Some(c) = sent {
            slope_capture.sent(c);
        }

        // Retail sends the `b` scoreboard only in answer to `score`, so the
        // one a map end produces is in the capture only if it is asked for.
        if scripted_role.is_some()
            && last_score.is_none_or(|t| now.duration_since(t) >= TARGET_SCORE_PERIOD)
        {
            last_score = Some(now);
            client.send_reliable("score");
        }

        // Every iteration, not once a second; the event rings hold four slots
        // and `loopSound` can come and go between summaries.
        if let Some(s) = client.snapshots().newest() {
            let open = if join.settled(now) {
                !probe_moves || moves.recording()
            } else {
                slope_from_spawn
            };
            if save_slope && open {
                slope_capture.observe(s);
            }
            if probe_follow {
                follow.observe(now, s);
            }
            if probe_fall {
                fall.observe(s);
            }
            if probe_ride {
                ride.observe(s);
            }
            if probe_items {
                items.observe(s);
            }
            if probe_compass {
                compass.observe(s);
            }
            watch.check_sounds(s, client.configstrings(), client.protocol());
            watch.check_movers(s, client.protocol());
            if scripted_role.is_some() && scripted_seen != Some(s.message_num) {
                scripted_seen = Some(s.message_num);
                scripted.sample(
                    now.duration_since(start).as_millis() as i64,
                    s,
                    client.configstrings(),
                );
            }
        }

        if now.duration_since(last_summary) >= Duration::from_secs(1) {
            last_summary = now;
            if let Some(s) = client.snapshots().newest() {
                let o = s.ps.origin(client.protocol());
                let base = *baseline_origin.get_or_insert(o);
                let moved = ((o[0] - base[0]).powi(2)
                    + (o[1] - base[1]).powi(2)
                    + (o[2] - base[2]).powi(2))
                .sqrt();
                // `cmdLag` is how far behind the server's execution of our
                // usercmds runs; a healthy connection stays under ~100 ms.
                println!(
                    "[{:>3}s] {:?} sid={} snap #{} delta={} t={} cmdLag={} ps.origin=[{:.0},{:.0},{:.0}] moved {:.0}u, {} entities",
                    now.duration_since(start).as_secs(),
                    client.state(),
                    client.server_id(),
                    s.message_num,
                    s.delta_num,
                    s.server_time,
                    s.server_time - s.ps.get(client.protocol(), PsField::CommandTime),
                    o[0],
                    o[1],
                    o[2],
                    moved,
                    s.entities.len(),
                );
                if !s.clients.is_empty() {
                    let p = client.protocol();
                    let roster: Vec<String> = s
                        .clients
                        .iter()
                        .map(|(num, c)| {
                            format!("{num}:team={} {:?}", c.get(p, CsField::Team), c.name(p))
                        })
                        .collect();
                    println!("  roster: {}", roster.join("  "));
                }
                watch.check(s, client.configstrings(), client.protocol());
            } else {
                println!(
                    "[{:>3}s] {:?}, no snapshot yet",
                    now.duration_since(start).as_secs(),
                    client.state()
                );
            }
        }

        // The hit capture runs across a death, so it is not gated on `pm_type`
        // as the settled captures below are.
        if (save_hit || save_target) && join.settled(now) && !wrote_hit {
            let done = match client.snapshots().newest() {
                Some(s) => {
                    spawned |= s.ps.get(client.protocol(), PsField::PmType) == PM_NORMAL;
                    if !spawned {
                        false
                    } else if save_target {
                        target_probe.step(now, s)
                    } else {
                        hit.use_weapon(fs, &join.weapon);
                        hit.step(now, s)
                    }
                }
                None => false,
            };
            for c in std::mem::take(&mut target_probe.pending) {
                client.send_reliable(&c);
            }
            // Each message carries the queued `kill`; the server runs it
            // once, ahead of the first message's cmd.
            if let Some(n) = target_probe.burst.take()
                && let Some(last) = last_sent
            {
                for k in 1..=n as i32 {
                    client.send_cmds(&[net::msg::UserCmd {
                        server_time: last.server_time + k,
                        ..last
                    }]);
                }
                quiet_until = Some(now + KILL_CMDS_QUIET);
            }
            if done {
                if save_target {
                    write_target_fixture(
                        client.configstrings(),
                        &join,
                        &target_probe,
                        now,
                        tag.as_deref(),
                        overwrite,
                    )?;
                } else if !sweep {
                    write_shooter_fixture(
                        client.configstrings(),
                        &join,
                        &hit,
                        now,
                        tag.as_deref(),
                        overwrite,
                    )?;
                }
                wrote_hit = true;
                break;
            }
        }

        // A sent answer is not an accepted one (a refused weapon reopens the
        // menu): only the playerstate tells a spawn.
        if join.settled(now)
            && let Some(s) = client.snapshots().newest()
            && s.ps.get(client.protocol(), PsField::PmType) == PM_NORMAL
        {
            if probe_moves {
                if moves.step(now, s) {
                    if save_slope {
                        write_slope_fixture(
                            client.configstrings(),
                            &join,
                            &slope_capture,
                            cmd_ms,
                            slope_walk,
                            client.protocol(),
                            tag.as_deref(),
                            overwrite,
                        )?;
                        wrote_playerstate = true;
                    }
                    break;
                }
            } else if save_playerstate {
                write_playerstate_fixture(
                    s,
                    client.configstrings(),
                    &join,
                    tag.as_deref(),
                    overwrite,
                )?;
                wrote_playerstate = true;
                break;
            }
            // `--probe-team` on its own stays on and reports the roster.
        }
        // `record` is refused until `CA_ACTIVE`, the first snapshot in
        // (CoDMP.exe 0x40e540); the earliest it can start is right after.
        if save_demo
            && !demo_started
            && client.state() == NetState::Active
            && client.snapshots().newest().is_some()
        {
            demo_started = true;
            let path = format!(
                "tmp/probe-{}.dm_{}",
                tag.as_deref().unwrap_or("demo"),
                net::demo::extension_number(client.protocol())
            );
            std::fs::create_dir_all("tmp")?;
            let file = std::io::BufWriter::new(std::fs::File::create(&path)?);
            client.start_recording(Box::new(file), "probe")?;
            println!("RECORD: {path} from message {}", client.incoming_sequence());
        }
        // A tagged capture runs for `--probe-secs`: the 1.5 pair
        // (`--capture-tag 1.5`) wants a spawned player's deltas.
        if let Some(count) = client.capture_count()
            && count >= SNAP_CAPTURE_TARGET
            && tag.is_none()
        {
            break;
        }
        if now.duration_since(start) >= Duration::from_secs(secs) {
            break;
        }
        std::thread::sleep(Duration::from_millis(cmd_ms));
    }
    if save_slope && !wrote_playerstate {
        println!("slope: the run ended before the script did, writing what it has");
        write_slope_fixture(
            client.configstrings(),
            &join,
            &slope_capture,
            cmd_ms,
            slope_walk,
            client.protocol(),
            tag.as_deref(),
            overwrite,
        )?;
    }

    // The run's clock can end before the script does; what it has by then is
    // still the capture, and the header says how long it ran.
    if (save_hit || save_target) && !wrote_hit && !sweep {
        let now = Instant::now();
        println!("hit: the run ended before the script did, writing what it has");
        if save_target {
            write_target_fixture(
                client.configstrings(),
                &join,
                &target_probe,
                now,
                tag.as_deref(),
                overwrite,
            )?;
        } else {
            write_shooter_fixture(
                client.configstrings(),
                &join,
                &hit,
                now,
                tag.as_deref(),
                overwrite,
            )?;
        }
    }
    if probe_fall || probe_ride || probe_items || vehicle.is_some() {
        fall.flush();
    }
    if let Some(role) = &scripted_role {
        write_scripted_fixture(
            role,
            client.configstrings(),
            &join,
            &scripted,
            &first_map,
            tag.as_deref(),
            overwrite,
        )?;
    }
    if save_playerstate && !wrote_playerstate {
        let pm_type = client
            .snapshots()
            .newest()
            .map(|s| s.ps.get(client.protocol(), PsField::PmType));
        println!(
            "no playerstate fixture: the join never completed (menus answered: {:?}, pm_type {pm_type:?}); \
             a spectator pm_type means the weapon answer was refused",
            join.answered
        );
    }
    finish_probe(
        &mut client,
        save_fixture,
        save_snapshots,
        tag.as_deref(),
        overwrite,
    )
}

/// The probe's connection, which says `disconnect` however the run ends:
/// an error out of the loop would otherwise leave a ghost player on the
/// server until its timeout, and the next run would not be alone there.
struct Connected(NetClient<UdpTransport>);

impl std::ops::Deref for Connected {
    type Target = NetClient<UdpTransport>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for Connected {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl Drop for Connected {
    fn drop(&mut self) {
        self.0.disconnect();
    }
}

/// `buttons` bit 0, fire (docs/protocol-1.1.md, "Usercmd input bits").
const BUTTON_ATTACK: u8 = 0x01;

/// `buttons` bit 6, use (docs/protocol-1.1.md, "Usercmd input bits"): the
/// press the stock gametypes take as "respawn me".
const BUTTON_USE: u8 = 0x40;

/// The eye a shot is aimed at, and traced from, when the playerstate carries
/// no view height: retail's standing value.
const EYE_HEIGHT: f32 = 60.0;

/// ANGLE2SHORT: the wire's 16 bits over a full turn.
fn deg_to_short(deg: f32) -> i32 {
    (deg * 65536.0 / 360.0).round() as i32
}

/// The view angles that point from `eye` at `target`, as signed wire words.
/// Pitch is positive-down on the wire, which is why the sign flips.
fn aim_at(eye: [f32; 3], target: [f32; 3]) -> (i32, i32) {
    let d = [target[0] - eye[0], target[1] - eye[1], target[2] - eye[2]];
    let horiz = (d[0] * d[0] + d[1] * d[1]).sqrt();
    (
        deg_to_short(d[1].atan2(d[0]).to_degrees()),
        deg_to_short(-d[2].atan2(horiz).to_degrees()),
    )
}

/// Control bytes as `\xNN`, so a `GAME_PICKUP_AMMO\x14WEAPON_FG42` token
/// survives a text fixture. The gate escapes ours the same way.
fn escape_ctl(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_control() {
                format!("\\x{:02x}", c as u32)
            } else {
                c.to_string()
            }
        })
        .collect()
}

fn dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;
    use vcod_common::net::Msec;

    /// Yaw is counter-clockwise from +x, pitch positive down.
    #[test]
    fn hit_aim_points_at_the_target() {
        let eye = [0.0, 0.0, 60.0];
        assert_eq!(aim_at(eye, [100.0, 0.0, 60.0]), (0, 0));
        assert_eq!(aim_at(eye, [0.0, 100.0, 60.0]).0, 16384);
        assert_eq!(aim_at(eye, [-100.0, 0.0, 60.0]).0.abs(), 32768);
        let (_, up) = aim_at(eye, [100.0, 0.0, 160.0]);
        assert!(
            up < 0,
            "a target above the eye needs a negative pitch, got {up}"
        );
        let (_, down) = aim_at(eye, [100.0, 0.0, 0.0]);
        assert!(
            down > 0,
            "a target below the eye needs a positive pitch, got {down}"
        );
    }

    /// A fixture-writing mode off 1.1 needs a tag; watching does not.
    #[test]
    fn another_protocol_needs_a_capture_tag_to_write() {
        use net::protocol::{PROTOCOL_V1, PROTOCOL_V6, PROTOCOL_V22};
        assert!(check_capture_tag(&PROTOCOL_V1, true, None).is_ok());
        assert!(check_capture_tag(&PROTOCOL_V6, true, None).is_err());
        assert!(check_capture_tag(&PROTOCOL_V22, true, None).is_err());
        assert!(check_capture_tag(&PROTOCOL_V22, true, Some("uo")).is_ok());
        assert!(check_capture_tag(&PROTOCOL_V22, false, None).is_ok());
    }

    /// A server's mapname or g_gametype names the fixture file; one that
    /// could leave the fixture directory ends the run.
    #[test]
    fn a_hostile_map_name_cannot_name_a_fixture() {
        let info = |map: &str, gt: &str| format!("\\mapname\\{map}\\g_gametype\\{gt}");
        assert!(check_fixture_names(true, &info("mp_carentan", "dm")).is_ok());
        for (map, gt) in [
            ("../x", "dm"),
            ("mp_x", "../../y"),
            ("a/b", "dm"),
            ("", "dm"),
        ] {
            assert!(
                check_fixture_names(true, &info(map, gt)).is_err(),
                "{map} {gt}"
            );
        }
        assert!(check_fixture_names(false, &info("../x", "dm")).is_ok());

        assert_eq!(
            std::path::PathBuf::from(
                fixture_path("fixtures/items", "mp_carentan-dm-pickup.txt").unwrap()
            ),
            std::path::Path::new("fixtures/items/mp_carentan-dm-pickup.txt")
        );
        for name in ["../x-dm-pickup.txt", "a/b-dm.txt", "..-dm.txt"] {
            assert!(fixture_path("fixtures/items", name).is_err(), "{name}");
        }
    }

    /// Under UO's protocol an event ring slot, an obituary's means of death
    /// and the header's build read as 1.1's ids and UO's name.
    #[test]
    fn a_uo_capture_prints_1_1_ids() {
        use net::event_ids::{EV_GRENADE_EXPLODE, EV_OBITUARY};
        use net::msg::{EntityState, PlayerState};
        let p = &net::protocol::PROTOCOL_V22;
        set_wire(p);
        assert_eq!(ev_v1(185), EV_GRENADE_EXPLODE);
        let mut obit = EntityState::null(p);
        obit.number = 70;
        for (name, v) in [("eType", p.et_events + 209), ("eventParm", 0x80 | 21)] {
            obit.fields[EntityState::field_index(p, name).unwrap()] = v;
        }
        let snap = net::snapshot::Snapshot {
            server_time: Msec::from_raw(1000),
            message_num: 1,
            delta_num: -1,
            snap_flags: 0,
            ps: PlayerState::null(p),
            entities: [(70, obit)].into(),
            clients: BTreeMap::new(),
            valid: true,
        };
        let mut tracker = vcod_common::net::events::EventTracker::new();
        let obits: Vec<i32> = drain_v1(&mut tracker, &snap, p)
            .iter()
            .filter(|e| e.event == EV_OBITUARY)
            .map(|e| e.parm)
            .collect();
        assert_eq!(obits, [0x80 | 22]);
        assert_eq!(retail_build(), "UO 1.51b");
    }
}
