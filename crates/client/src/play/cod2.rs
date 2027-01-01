//! A CoD2 1.3 connection (protocol 118, docs/research/cod2-protocol.md): socket, handshake, wire
//! state ([`vcod_cod2::net::Client`]) and the snapshot view the client draws from. Everything is in
//! CoD2's own numbering (`vcod_cod2::net::{events, flags}`). A demo session has no socket and sends
//! nothing (docs/research/cod2-demos.md).

use std::net::UdpSocket;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use vcod_common::game_dir::Home;

use anyhow::{Context, bail};
use glam::Vec3;
use std::path::{Path, PathBuf};
use vcod_cod2::net::download::{DownloadEvent, Downloads, Progress};
use vcod_cod2::net::events::EV_NOAMMO;
use vcod_cod2::net::flags::{EF_TURRET_STANCE, PMF_FIRST_PERSON};
use vcod_cod2::net::oob::{self, Reply};
use vcod_cod2::net::protocol::CS_LAYOUT_118;
use vcod_cod2::net::{Client, Frame, NetView, UserCmd2};
use vcod_cod2::ps;
use vcod_common::asset_source::{Asset, AssetSource, PakCache};
use vcod_common::net::cdkey::{self, CdKey, KeyGame};
use vcod_common::net::download::DownloadBudget;
use vcod_common::net::meter::NetMeter;
use vcod_common::net::snapshot::ViewOwner;
use vcod_common::net::{JoinError, SilentFrames, Transport, UdpTransport};
use vcod_common::pk3::{Pk3Fs, ServerPaks};

use crate::audio::LoopSounds;
use crate::camera::FlyCamera;
use crate::console::shell::Effect;
use crate::play::clock::{self, ServerClock, SnapTimes};
use crate::play::cmds::{CmdClock, KEPT_CMDS};
use crate::play::cod2_events::{Event2, EventTracker};
use crate::play::cod2_fx::{Cod2Fx, FxPlay};
use crate::play::cod2_input::{self, Binds, Cod2Input, bit};
use crate::play::cod2_net::{Lagometer, LerpStats};
use crate::play::cod2_predict::{Cod2Predictor, PredictStats, Predicted2};
use crate::play::cod2_recoil::Cod2Recoil;
use crate::play::cod2_sound::{self, ShotCues, SoundCommand};
use crate::play::cod2_weapons::LevelWeapons;
use crate::play::input::Action;
use crate::play::third_person;
use std::collections::{HashMap, VecDeque};
use vcod_cod2::net::{PlayerView, SnapshotView};
use vcod_common::collision::{CollisionWorld, StaticModels};
use vcod_common::net::protocol::CsRange;

#[cfg(test)]
mod bad_link;
mod connect;
mod demo;
#[cfg(test)]
mod restart_tests;
use demo::DemoPlay;
mod probe;
pub use connect::{ConnectOpts, Connecting, Fetched, Join};
pub use probe::{demo_probe, probe};

/// A session's waits, send pacing and timeouts run on it.
pub(crate) use crate::frame_clock::wall as clock_now;

/// [`Instant::elapsed`] on [`clock_now`].
fn since(t: Instant) -> Duration {
    clock_now().saturating_duration_since(t)
}

/// A wait between two socket reads: `d` of the wall, or on a test's clock
/// a frame of it, which is what lets its server answer.
fn clock_sleep(d: Duration) {
    #[cfg(any(test, feature = "testing"))]
    if crate::harness::sim::sleep(Duration::from_millis(16)) {
        return;
    }
    if !d.is_zero() {
        std::thread::sleep(d);
    }
}

/// [`clock_now`] on the client's frame clock (`cls.realtime`, which
/// `cl_avidemo` steps) where no test clock runs.
fn frame_now() -> Instant {
    #[cfg(any(test, feature = "testing"))]
    if let Some(t) = crate::harness::sim::now() {
        return t;
    }
    crate::frame_clock::now()
}

/// `ANGLE2SHORT`.
fn angle_to_short(deg: f32) -> i32 {
    ((deg * (65536.0 / 360.0)) as i32) & 0xffff
}

/// `SHORT2ANGLE` of a difference, wrapped to [-180, 180).
fn short_to_angle(d: i32) -> f32 {
    f32::from(d as i16) * (360.0 / 65536.0)
}

/// Shortest gap between two of the pump's cmds ([`Cod2Session::pump`]).
const PUMP_CMD_MS: u64 = 16;
/// Retail's `CMD_BACKUP`, which [`Cod2Session::interrupted`] looks back over.
const CMD_BACKUP: i32 = 128;
/// `cl_maxpackets`' clamp (`CoD2MP_s.exe` 0x410c5a) and default: a packet
/// off the LAN every `1000 / cl_maxpackets` ms (0x408ccc).
const MAX_PACKETS: (i32, i32) = (10, 100);
const DEFAULT_MAX_PACKETS: i32 = 30;
/// The gap outside `CA_PRIMED` and `CA_ACTIVE` with no download: one
/// packet a second (`CL_ReadyToSendPacket`, cod2-protocol.md 18.4.2).
const CONNECTING_PACKET_MS: u64 = 1000;
/// The gap while a download runs (the same).
const DOWNLOAD_PACKET_MS: u64 = 50;
/// `cl_packetdup`'s clamp (`CoD2MP_s.exe` 0x410ca5) and default: each packet
/// carries the cmds of this many packets before it again (`CL_WritePacket`,
/// Mac 0x188154).
const MAX_PACKET_DUP: i32 = 5;
const DEFAULT_PACKET_DUP: usize = 1;
/// `cl_timeout`'s default, 200 s (`CL_InitOnceForAllClients`, Mac
/// 0x1485e2; cod2-protocol.md 1.10).
pub const TIMEOUT: Duration = Duration::from_secs(200);
/// The `new` cmds and those of the last `cl_packetdup` packets (`dup`), at most
/// `MAX_PACKET_USERCMDS` (`CL_WritePacket`, Mac 0x188154).
fn packet_cmds(new: usize, dup: &VecDeque<usize>, kept: usize) -> usize {
    (new + dup.iter().sum::<usize>())
        .min(vcod_cod2::net::usercmd::MAX_PACKET_USERCMDS)
        .min(kept)
}

/// `CL_ConnectionlessPacket` (Mac 0x14c4c4) honours an OOB `disconnect` only once this long passed
/// without a sequenced message.
const OOB_DISCONNECT_QUIET: Duration = Duration::from_millis(3000);

/// What the session counted; `--net-probe` prints it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Stats {
    pub messages: usize,
    pub snapshots: usize,
    pub deltas: usize,
    pub commands: usize,
    pub parse_errors: usize,
    pub packets_sent: usize,
    /// Gamestates after the first: map changes and full restarts.
    pub new_gamestates: usize,
    /// `B` / `n`: `fast_restart`s.
    pub restarts: usize,
    /// `mr` responses sent.
    pub menu_replies: usize,
}

pub struct Cod2Session {
    /// `None` while a demo plays.
    sock: Option<UdpTransport>,
    /// The demo playing instead of a server.
    demo: Option<Box<DemoPlay>>,
    client: Client,
    view: NetView,
    level: Level,
    /// When the newest snapshot came in; the render clock runs from it.
    snap_at: Instant,
    last_cmd: Instant,
    last_packet: Instant,
    /// `cl_packetdup` and `cl_maxpackets` ([`Self::set_packet_rates`]).
    packet_dup: usize,
    max_packets: i32,
    /// A gamestate came in whose `cp` is not queued yet: no cmd goes out
    /// until it is, or a pure server drops us at the first `clc_move`.
    cp_owed: bool,
    /// The iwds the server references and the install lacks, fetched before the map loads and the
    /// `cp` goes (`CL_InitDownloads`, cod2-protocol.md 17.5).
    downloads: Option<Downloads>,
    /// What the join downloaded so far; a rejoin takes it over.
    got: Fetched,
    /// `wwwdl bbl8r` went out (`sv_wwwDlDisconnected`): the server dropped us, and the join starts
    /// over once the fetch lands.
    left: bool,
    /// Where and whether downloads go.
    opts: ConnectOpts,
    /// The newest gamestate's systeminfo `fs_game`.
    fs_game: Option<String>,
    /// The connect screen's copy of the download's progress.
    progress: Option<Arc<std::sync::Mutex<Option<Progress>>>>,
    /// `donedl` or `loadingnewmap`: the `cp` and the cmds wait for the
    /// gamestate that comes next.
    await_gamestate: bool,
    /// The server dropped us: its reason.
    pub dropped: Option<String>,
    pub stats: Stats,
    /// Answer the script menus, and play; `None` spectates.
    pub join: Option<Join>,
    /// When the last sequenced packet came in, a fragment too.
    last_msg: Instant,
    /// `cl_timeout`: no message this long drops the session.
    pub timeout: Duration,
    /// Frames in a row past [`Self::timeout`] (`cl` +0x14).
    silent_frames: SilentFrames,
    /// Ping, rates, losses and fragments, for the overlay.
    pub meter: NetMeter,
    /// `cg_drawLagometer`'s two rings (cod2-protocol.md 18.6): a graph of the connection.
    pub lagometer: Lagometer,
    /// The connection's snapshot pairs, for the F3 `lerp` line.
    pub lerp: LerpStats,
    /// The map the caller has loaded.
    loaded_map: String,
    /// A `B` / `n` not yet taken by [`Self::take_restart`]: a gamestate for the same map right after
    /// it leaves its marks and sounds to clear.
    restart_pending: bool,
    /// Kept only while `Some` (the probe's `VCOD_PROBE_CMDS` log).
    pub command_log: Option<Vec<String>>,
    /// `h` / `i` chat lines: whether team chat, and the line's argument, still to localize. The
    /// queues here outlive a gamestate: the last words of a level are still shown.
    chat: Vec<(bool, String)>,
    /// `e`, `f`, and the bold `c`, `g`, since the HUD last took them.
    game_messages: Vec<(bool, String)>,
    /// OOB `print`s (rcon's answers).
    prints: Vec<String>,
    /// `t`, `u`, `K` and `v` for the player's UI, tokenized. A `v` sets a dvar for good.
    menu_commands: Vec<Vec<String>>,
    /// What the keys hold: buttons, stance, the weapon selection.
    pub input: Cod2Input,
    /// The console or a chat line is up: the cmd's talk bit.
    pub talking: bool,
    /// Voice chat (cod2-voice.md 4).
    pub voice: crate::voice::VoiceLink,
    /// `s_playerMute`: the clients whose frames `CL_VoicePacket` drops.
    pub muted: [bool; 64],
    /// The clocks' local ms run from here.
    epoch: Instant,
    /// The [`NetView::mirror_writes`] the predictor's rules were read at.
    rules_for: u32,
    /// Off under the probe's `VCOD_PROBE_NO_BODIES`, to measure what other bodies change.
    pub predict_bodies: bool,
    /// The map's world and its name: a gamestate for the same map keeps it.
    world: Option<(String, LevelWorld)>,
    /// The prediction counters since the last [`Self::take_predict_stats`].
    predict_log: PredictStats,
    /// Runs on over the levels, as retail's one `rand()` does.
    jitter_rng: crate::fx::sim::Rng,
}

/// What one level fills, replaced whole by the next gamestate: `CL_ClearState` empties `cl` (Mac
/// 0x1d5553) and `CG_Init` starts a new cgame.
#[derive(Default)]
struct Level {
    /// [`Cod2Session::take_map_change`] looked at this gamestate.
    taken: bool,
    clock: ServerClock,
    cmd_clock: CmdClock,
    /// This frame's `cg.time`, `CG_ProcessSnapshots`' once [`Cod2Session::fly`]
    /// ran it; `None` until then.
    cg_time: Option<i32>,
    /// Every cmd built, oldest first, at most [`KEPT_CMDS`].
    sent: VecDeque<UserCmd2>,
    /// Cmds not yet sent.
    pending: Vec<UserCmd2>,
    /// How many new cmds each of the last [`Cod2Session::packet_dup`] packets carried, newest last.
    dup: VecDeque<usize>,
    predictor: Cod2Predictor,
    /// This frame's prediction, and the newest snapshot with the predicted playerstate in it.
    predicted: Option<(Predicted2, SnapshotView)>,
    /// The prediction's events not yet taken.
    predicted_events: Vec<Event2>,
    /// The map whose collision failed to build.
    world_failed: Option<String>,
    weapons: PakCache<LevelWeapons>,
    /// The camera took its angles from the level's first view.
    aimed: bool,
    /// The newest snapshot's `delta_angles`, to turn the view by a change.
    last_delta: Option<(i32, [i32; 3])>,
    events: EventTracker,
    fx: Cod2Fx,
    sound_commands: Vec<SoundCommand>,
    /// The newest `b` (the scoreboard, the `score` reply), split into words.
    scores: Option<Vec<String>>,
    /// The last `v cg_drawHud` was 0 (cod2-hud.md 1.1).
    hud_off: bool,
    /// The script menu indices [`Cod2Session::join`] answered, since the last restart too: the next
    /// `t` for one is the player's.
    answered: Vec<usize>,
    /// Each ridden gun model's `tag_aim` and `tag_player` bind positions,
    /// the gunner's eye (`None`: the model or a tag did not load).
    gun_tags: PakCache<HashMap<String, Option<(Vec3, Vec3)>>>,
    /// This frame's view jitter on a firing gun, pitch and yaw degrees.
    jitter: [f32; 2],
    life: Life,
}

impl Level {
    fn new() -> Self {
        Level {
            clock: ServerClock::new(clock::Rules::Cod2),
            ..Level::default()
        }
    }
}

/// What the own view carries through one life, replaced whole by the next's
/// (`CG_Respawn`, Mac 0x1e3c56).
#[derive(Default)]
struct Life {
    /// The `cod2_input::spawn_key`.
    of: Option<ViewOwner>,
    /// The view kick and the gun spring.
    recoil: Cod2Recoil,
    /// The last landing and the last step.
    land: crate::play::cod2_view::Land,
    step: crate::play::cod2_view::Step,
    /// This frame's landing dips of the eye and the gun, and its step's
    /// offset of the eye.
    land_dips: (f32, f32),
    step_dip: f32,
}

impl Life {
    fn check_respawn(&mut self, of: ViewOwner) {
        if self.of != Some(of) {
            *self = Life {
                of: Some(of),
                ..Life::default()
            };
        }
    }
}

impl Cod2Session {
    fn new(sock: Option<UdpSocket>, client: Client) -> Self {
        let now = clock_now();
        Cod2Session {
            sock: sock.and_then(|s| {
                UdpTransport::from_socket(s, vcod_common::net::lan::is_lan_cod2).ok()
            }),
            demo: None,
            client,
            view: NetView::default(),
            level: Level::new(),
            snap_at: now,
            last_cmd: now,
            last_packet: now - Duration::from_secs(1),
            packet_dup: DEFAULT_PACKET_DUP,
            max_packets: DEFAULT_MAX_PACKETS,
            cp_owed: false,
            downloads: None,
            got: Fetched::default(),
            left: false,
            opts: ConnectOpts {
                allow_download: false,
                www_download: false,
                ..ConnectOpts::default()
            },
            fs_game: None,
            progress: None,
            await_gamestate: false,
            dropped: None,
            stats: Stats::default(),
            join: None,
            last_msg: now,
            timeout: TIMEOUT,
            silent_frames: SilentFrames::default(),
            meter: NetMeter::default(),
            lagometer: Lagometer::default(),
            lerp: LerpStats::default(),
            loaded_map: String::new(),
            restart_pending: false,
            command_log: None,
            chat: Vec::new(),
            game_messages: Vec::new(),
            prints: Vec::new(),
            menu_commands: Vec::new(),
            input: Cod2Input::default(),
            talking: false,
            voice: crate::voice::VoiceLink::cod2(),
            muted: [false; 64],
            epoch: frame_now(),
            rules_for: 0,
            predict_bodies: true,
            world: None,
            predict_log: PredictStats::default(),
            jitter_rng: crate::fx::sim::Rng::new(0x6a69_7474),
        }
    }

    /// The map of a gamestate that replaced the loaded one's map, once. A gamestate for the same
    /// map (`map_restart`) keeps it.
    pub fn take_map_change(&mut self) -> Option<String> {
        if self.level.taken || !self.settled() {
            return None;
        }
        self.level.taken = true;
        let map = self.map_name()?.to_string();
        if map == self.loaded_map {
            log::info!("cod2: new gamestate for {map}, the map stays loaded");
            return None;
        }
        log::info!("cod2: map change {} -> {map}", self.loaded_map);
        self.loaded_map = map.clone();
        Some(map)
    }

    /// The newest `b` reply since the last call.
    pub fn take_scores(&mut self) -> Option<Vec<String>> {
        self.level.scores.take()
    }

    /// The server hides the HUD for the rest of the level.
    pub fn hud_off(&self) -> bool {
        self.level.hud_off
    }

    /// The chat lines since the last call, oldest first.
    pub fn take_chat(&mut self) -> Vec<(bool, String)> {
        std::mem::take(&mut self.chat)
    }

    /// The game messages since the last call, oldest first, each with whether it is bold.
    pub fn take_game_messages(&mut self) -> Vec<(bool, String)> {
        std::mem::take(&mut self.game_messages)
    }

    /// The OOB `print` texts since the last call, oldest first.
    pub fn take_prints(&mut self) -> Vec<String> {
        std::mem::take(&mut self.prints)
    }

    /// The server's address; a demo has none.
    pub fn server(&self) -> Option<std::net::SocketAddr> {
        self.sock.as_ref()?.peer()
    }

    /// `text` is the payload of an out-of-band packet, NUL included, with no 0xff header. A demo
    /// sends nothing.
    pub fn send_oob(&mut self, text: &[u8]) {
        if let Some(sock) = self.sock.as_mut() {
            let mut p = vec![0xff; 4];
            p.extend_from_slice(text);
            sock.send(&p);
        }
    }

    /// The systeminfo's `sv_voice` and `sv_voiceQuality` (`SV_Init`, Mac 0x141d62); off and 1
    /// before a gamestate.
    pub fn voice_settings(&self) -> (bool, i32) {
        use vcod_cod2::net::voice::SV_VOICE_QUALITY;
        let si = self.view.configstrings.get(1);
        let int =
            |k: &str| vcod_common::net::info_value_for_key(si, k).map(vcod_common::text::atoi);
        (
            int("sv_voice").unwrap_or(0) != 0,
            int("sv_voiceQuality").unwrap_or(SV_VOICE_QUALITY),
        )
    }

    /// The talker list's clients (`UI_OwnerDraw` 267..270, `CL_IsPlayerTalking` Mac 0x1479dc):
    /// heard in the last 300 ms; our own only under the server's `voice_localEcho`.
    pub fn talkers(&self) -> Vec<u32> {
        self.voice.talkers(None, self.real_ms())
    }

    /// `CL_MutePlayer` (Mac 0x161d2e): flips `client`'s mute and tells the
    /// server, `muteplayer <n>` or `unmuteplayer <n>`.
    pub fn toggle_mute(&mut self, client: u32) {
        let Some(m) = self.muted.get_mut(client as usize) else {
            return;
        };
        *m = !*m;
        let cmd = if *m { "muteplayer" } else { "unmuteplayer" };
        self.client.add_reliable(&format!("{cmd} {client}"));
    }

    /// `CL_VoiceTransmit` (Mac 0x147a9e) on the batch, sent out of band
    /// on our qport (`CL_WriteVoicePacket`, 0x187fac). A demo sends
    /// nothing.
    pub fn transmit_voice(&mut self) {
        let now = self.real_ms();
        let Some(batch) = self.voice.due(now) else {
            return;
        };
        if let Some(sock) = self.sock.as_mut() {
            let qport = self.client.netchan.qport;
            sock.send(&vcod_cod2::net::voice::client_packet(qport, &batch));
        }
    }

    /// On the reliable stream.
    pub fn send_command(&mut self, line: &str) {
        self.client.add_reliable(line);
    }

    /// Whether a `B` / `n` came in since the last call: the level restarted on the loaded map.
    pub fn take_restart(&mut self) -> bool {
        std::mem::take(&mut self.restart_pending)
    }

    /// Serverinfo's map, once the gamestate is in.
    pub fn map_name(&self) -> Option<&str> {
        self.view.configstrings.map_name()
    }

    /// Reads every waiting datagram. A message that fails to parse is logged and skipped. A
    /// gamestate's `cp` is queued once a call gives `fs`.
    pub fn poll(&mut self, fs: Option<&Pk3Fs>) {
        self.poll_at_most(fs, vcod_common::net::MAX_PACKETS_PER_PUMP);
    }

    /// [`Self::poll`] reading at most `max` datagrams, so a flood cannot
    /// hold the frame.
    fn poll_at_most(&mut self, fs: Option<&Pk3Fs>, max: usize) {
        // Before the reads: a full ring has written over the key of what waits.
        if self.client.overflowed() {
            self.dropped
                .get_or_insert_with(|| JoinError::Overflow.to_string());
            return;
        }
        let mut buf = vec![0u8; 0x10000];
        let mut read = 0;
        while read < max
            && let Some(n) = self.sock.as_mut().and_then(|s| s.try_recv(&mut buf))
        {
            read += 1;
            let d = &buf[..n];
            if let Some(pl) = oob::payload(d) {
                // `CL_ConnectionlessPacket`'s `v` (Mac 0x14c4c4) into
                // `CL_VoicePacket` (0x1478f2).
                if let Some(body) = vcod_cod2::net::voice::oob_body(pl) {
                    let heard = vcod_cod2::net::voice::parse_server(body);
                    let muted = self.muted;
                    let now = self.real_ms();
                    self.voice.hear(heard, now, |c| muted[c as usize]);
                    continue;
                }
                match oob::parse_reply(pl) {
                    Reply::Error(e) => self.dropped = Some(e),
                    Reply::Disconnect if since(self.last_msg) >= OOB_DISCONNECT_QUIET => {
                        self.dropped = Some("EXE_SERVER_DISCONNECTED".into())
                    }
                    // `CL_ConnectionlessPacket` prints a `print` from any
                    // sender in any state (Mac 0x14c4c4).
                    Reply::Print(text) => {
                        let text = text.trim_end_matches(['\n', '\0']);
                        if !text.is_empty() {
                            self.prints.push(text.to_string());
                        }
                    }
                    // `CL_ConnectionlessPacket` puts the client back in
                    // `CA_CONNECTED` (`CoD2MP_s.exe` 0x40f18f).
                    Reply::LoadingNewMap(_) => {
                        self.await_gamestate = true;
                    }
                    r => log::debug!("cod2 oob: {r:?}"),
                }
                continue;
            }
            self.last_msg = clock_now();
            let lost = self.client.netchan.total_dropped;
            let got = self.client.receive(d);
            let lost = self.client.netchan.total_dropped - lost;
            self.meter.packet(d, lost, clock_now());
            match got {
                Ok(Some(p)) => self.on_message(p),
                Ok(None) => {}
                Err(e) => {
                    self.stats.parse_errors += 1;
                    log::warn!("cod2: message parse failed: {e:#}");
                    self.drop_on_illegible(&e);
                }
            }
        }
        if self.demo.is_some() {
            return;
        }
        if let Some(dls) = self.downloads.as_mut() {
            let evs = dls.poll();
            self.download_events(evs);
        }
        if let Some(p) = &self.progress
            && let Ok(mut p) = p.lock()
        {
            *p = self.downloads.as_ref().and_then(|d| d.progress());
        }
        // `CL_Frame` (Mac 0x14b182): six frames in a row past `cl_timeout`
        // without a sequenced packet drop the connection.
        if self
            .silent_frames
            .timed_out(since(self.last_msg), self.timeout)
            && !self.left
            && self.dropped.is_none()
        {
            self.dropped = Some(JoinError::TimedOut.to_string());
        }
        if self.cp_owed
            && let Some(fs) = fs
        {
            self.queue_cp(fs);
        }
        if let Some(fs) = fs {
            self.ensure_gun_tags(fs);
        }
    }

    /// The ridden gun's `tag_aim` and `tag_player`, for [`Self::gunner_eye`].
    fn ensure_gun_tags(&mut self, fs: &Pk3Fs) {
        if let Some(model) = self.ridden_gun().map(|(m, _)| m)
            && !self.level.gun_tags.of(fs).contains_key(&model)
        {
            let path = format!("xmodel/{model}");
            let bones = vcod_common::model::load_bones(fs, &model);
            let tags = vcod_common::asset_source::warn_broken(fs, &path, bones).and_then(|b| {
                let tag = |n: &str| b.iter().find(|x| x.name == n).map(|x| x.pos);
                Some((tag("tag_aim")?, tag("tag_player")?))
            });
            self.level.gun_tags.of(fs).insert(model, tags);
        }
    }

    /// An illegible message is retail's `Com_Error` drop (cod2-protocol.md
    /// 2.2); vcod's own refusals only skip the message.
    fn drop_on_illegible(&mut self, e: &anyhow::Error) {
        if let Some(i) = e.downcast_ref::<vcod_cod2::net::parse::Illegible>()
            && self.dropped.is_none()
        {
            self.dropped = Some(i.to_string());
        }
    }

    /// What one parsed server message brings, off the socket or a demo.
    fn on_message(&mut self, p: vcod_cod2::net::Parsed) {
        self.stats.messages += 1;
        self.stats.commands += p.commands.len();
        if p.gamestate && self.view.gamestates > 0 {
            self.stats.new_gamestates += 1;
        }
        if p.gamestate {
            log::debug!("cod2 gamestate {:.0}", self.real_ms());
            let Cod2Predictor { rules, stats, .. } = self.level.predictor;
            self.level = Level::new();
            // The mantle anims among the rules come with the map, which can stay loaded; the
            // counters are the connection's.
            self.level.predictor.rules = rules;
            self.level.predictor.stats = stats;
            self.input.reset();
        }
        if let Some(n) = p.snapshot {
            self.stats.snapshots += 1;
            if self.client.parser.frame(n).is_some_and(|f| f.delta_num > 0) {
                self.stats.deltas += 1;
            }
            self.snap_at = clock_now();
        }
        self.view.update(&self.client.parser, &p);
        if self.rules_for != self.view.mirror_writes {
            self.rules_for = self.view.mirror_writes;
            self.level
                .predictor
                .read_mirror(|i| self.view.configstrings.get(i).as_bytes());
        }
        self.meter.message(clock_now());
        if p.snapshot.is_some()
            && let Some(s) = &self.view.snap
        {
            self.meter.snapshot(s.ps.command_time.raw(), clock_now());
            self.lagometer
                .parsed(s.message_num, self.meter.ping, s.snap_flags);
        }
        // A demo sends nothing, so it owes no `cp`.
        self.cp_owed |= p.gamestate && self.demo.is_none();
        if p.gamestate {
            self.on_gamestate();
        }
        if !p.commands.is_empty() {
            self.client.set_systeminfo(self.view.configstrings.get(1));
        }
        for (_, text) in &p.commands {
            self.server_command(text);
        }
        for m in &p.downloads {
            self.download_message(m);
        }
    }

    /// The gun the newest snapshot's playerstate rides (`eFlags & 0x300`): its model, `xmodel/`
    /// stripped, and number.
    fn ridden_gun(&self) -> Option<(String, u32)> {
        let f = self.frame()?;
        let ps = &f.snap.ps;
        if ps.eflags & EF_TURRET_STANCE == 0 {
            return None;
        }
        let n = ps.raw.i32_at(ps!("viewlocked_entNum")) as u32;
        let e = f.snap.entity(n)?;
        let model = f.configstrings.model(e.model_index)?;
        let model = model.strip_prefix("xmodel/").unwrap_or(model);
        Some((model.to_string(), n))
    }

    /// Runs after the message's configstrings applied: `w` drops, `B` / `n` restart
    /// (`CL_GetServerCommand`), `t` opens a script menu a [`Join`] answers.
    fn server_command(&mut self, text: &[u8]) {
        if let Some(log) = self.command_log.as_mut() {
            log.push(vcod_cod2::net::latin1(text));
        }
        // The map-cycle captures (cod2-map-cycle.md) read these.
        log::debug!(
            "cod2 cmd {:.0} {}",
            self.real_ms(),
            vcod_cod2::net::latin1(text)
        );
        if let Some(why) = text.strip_prefix(b"w ") {
            let why = vcod_cod2::net::latin1(why);
            self.dropped = Some(why.trim_matches('"').to_string());
            return;
        }
        // `b`: the scoreboard (cod2-protocol.md 5, 1.1's shape).
        if text == b"b" || text.starts_with(b"b ") {
            let words = vcod_cod2::net::latin1(text);
            self.level.scores = Some(words.split_whitespace().map(str::to_string).collect());
            return;
        }
        // `h` chat, `i` team chat (`CG_ServerCommand` Mac 0x1e2ea4):
        // localized, then `CG_AddToTeamChat` and the console.
        if let Some(team) = match text.get(..2) {
            Some(b"h ") => Some(false),
            Some(b"i ") => Some(true),
            _ => None,
        } {
            let words = vcod_common::text::cmd_tokenize(
                vcod_common::game::Game::Cod2,
                &vcod_cod2::net::latin1(text),
            );
            if let Some(line) = words.get(1) {
                self.chat.push((team, line.clone()));
            }
            return;
        }
        if let Some(c) =
            cod2_sound::sound_command(&vcod_cod2::net::latin1(text), &self.view.configstrings)
        {
            self.level.sound_commands.push(c);
            return;
        }
        // `a <index>` (`G_SelectWeaponIndex`, the use key's weapon swap): the next cmd asks for it
        // and pmove raises it (cod2-combat.md 6.3).
        if let Some(w) = text.strip_prefix(b"a ") {
            if let Ok(w) = vcod_cod2::net::latin1(w).trim().parse::<i32>() {
                self.input.select(w as u8);
            }
            return;
        }
        if text == b"B" || text == b"n" {
            self.stats.restarts += 1;
            self.restart_pending = true;
            self.level.answered.clear();
            // The level's entities spawn again: nothing lerps across.
            self.view.reset_lerp();
            return;
        }
        let words = vcod_common::text::cmd_tokenize(
            vcod_common::game::Game::Cod2,
            &vcod_cod2::net::latin1(text),
        );
        match words.first().map(String::as_str) {
            Some("t") => {}
            // `iPrintLn`, `iPrintLnBold` and `announcement` (`CG_ServerCommand` Mac 0x1e2ea4)
            Some(c @ ("c" | "e" | "f" | "g")) => {
                if let Some(line) = words.get(1) {
                    let bold = matches!(c, "c" | "g");
                    self.game_messages.push((bold, line.clone()));
                }
                return;
            }
            // `J <n>`: client `n` left, its mute goes
            // (`CL_ResetPlayerMuting`, Mac 0x161d1e).
            Some("J") => {
                let n = words.get(1).and_then(|w| w.parse::<u32>().ok());
                if let Some(n) = n.filter(|&n| self.muted.get(n as usize) == Some(&true)) {
                    self.toggle_mute(n);
                }
                return;
            }
            Some("v")
                if words
                    .get(1)
                    .is_some_and(|n| n.eq_ignore_ascii_case("cg_drawHud")) =>
            {
                let value = words.get(2).map_or("", String::as_str);
                self.level.hud_off = vcod_common::text::atoi_msvc(value) == 0;
                return;
            }
            // `u` closes the script popup, `K` the in-game menu (`CL_CloseInGameMenu`, Mac
            // 0x17afbe), `v` sets a client cvar (`CG_SetClientDvarFromServer`, Mac 0x1e2676).
            Some("u" | "K" | "v") => {
                self.menu_commands.push(words);
                return;
            }
            _ => return,
        }
        let Some(n) = words.get(1).and_then(|t| t.parse::<usize>().ok()) else {
            self.menu_commands.push(words);
            return;
        };
        let answer = self
            .view
            .configstrings
            .script_menu(n)
            .filter(|_| !self.level.answered.contains(&n))
            .and_then(|menu| self.join.as_ref()?.response(menu));
        let Some(response) = answer else {
            // Answered once already, or one no join answers: the player's.
            self.menu_commands.push(words);
            return;
        };
        self.level.answered.push(n);
        let mr = format!("mr {} {n} {response}", self.client.server_id());
        self.client.add_reliable(&mr);
        self.stats.menu_replies += 1;
    }

    /// The `t`, `u`, `K` and `v` server commands for the player's UI, tokenized; a `t` that a
    /// [`Join`] answered is left out.
    pub fn take_menu_commands(&mut self) -> Vec<Vec<String>> {
        std::mem::take(&mut self.menu_commands)
    }

    /// `mr <serverId> <index> <response>` (`Script_ScriptMenuResponse`, Mac 0x165c44;
    /// `CL_OpenScriptMenu_f`, 0x1484fe): `menu`'s slot in configstrings 1246..1277 without case, -1
    /// when none.
    pub fn menu_response(&mut self, menu: &str, response: &str) {
        let (first, last) = CS_LAYOUT_118.bounds(CsRange::Menu);
        let index = (first..=last)
            .position(|i| {
                let name = self.view.configstrings.get(i);
                !name.is_empty() && name.eq_ignore_ascii_case(menu)
            })
            .map_or(-1, |i| i as i32);
        let mr = format!("mr {} {index} {response}", self.client.server_id());
        self.client.add_reliable(&mr);
    }

    /// The gamestates parsed this connection.
    pub fn gamestates(&self) -> u32 {
        self.view.gamestates
    }

    /// The `sv_serverId` script menu responses carry.
    pub fn server_id(&self) -> i32 {
        i32::from(self.client.server_id())
    }

    pub fn configstrings(&self) -> &[String] {
        self.view.configstrings.all()
    }

    /// The `cp` a pure server checks before the first `clc_move` after a gamestate
    /// (cod2-protocol.md 11.4): the iwd the level's `.d3dbsp` came from, keyed with the gamestate's
    /// feed.
    fn queue_cp(&mut self, fs: &Pk3Fs) {
        if !self.settled() {
            return;
        }
        let Some(gs) = &self.client.parser.gamestate else {
            return;
        };
        fs.clear_references();
        if let Some(map) = self.view.configstrings.map_name() {
            fs.touch(&format!("maps/mp/{map}.d3dbsp"));
        }
        let cp = vcod_cod2::net::pure::pure_command(fs, gs.checksum_feed, gs.configstring(1));
        self.client.add_reliable(&cp);
        self.cp_owed = false;
    }

    /// The map can load and the `cp` go (`CL_DownloadsComplete`). With the `cp` queued it is
    /// retail's `CA_PRIMED` or `CA_ACTIVE`, where cmds are made (cod2-protocol.md 18.4.2).
    pub fn settled(&self) -> bool {
        self.view.gamestates > 0 && self.downloads.is_none() && !self.await_gamestate
    }

    /// `CL_SystemInfoChanged`'s `fs_game` and `CL_InitDownloads` (Mac 0x14d84c). Without
    /// `cl_allowDownload` the join goes on and the console names what is missing.
    fn on_gamestate(&mut self) {
        use vcod_cod2::net::download::{fs_game, held_checksums, missing_iwds};
        self.await_gamestate = false;
        // `CL_SystemInfoChanged` returns past `sv_serverid` while a demo
        // plays (Mac 0x1d535a): no `fs_game`, no downloads.
        if self.demo.is_some() {
            return;
        }
        let si = self.view.configstrings.get(1).to_string();
        self.fs_game = fs_game(&si);
        if self.downloads.is_some() {
            return;
        }
        let Some(home) = self.opts.home.clone() else {
            return;
        };
        let held = held_checksums(&home, self.fs_game.as_deref());
        let missing = missing_iwds(&si, |sum| {
            self.got.sums.contains(&sum) || held.contains(&sum)
        });
        if missing.is_empty() {
            return;
        }
        if !self.opts.allow_download {
            log::warn!(
                "cod2: You are missing some files referenced by the server: {}. \
                 You might not be able to join the game (cl_allowDownload is 0)",
                missing.join(" ")
            );
            return;
        }
        log::info!("cod2: Need iwds: {}", missing.join(" "));
        let server = self.server();
        let mut dls = Downloads::new(home.root(), &si, missing)
            .with_budget(self.got.budget.clone())
            .with_list(crate::download_list(&home, server))
            .with_www(self.opts.www_download)
            .with_server(server.map(|a| a.ip()));
        let first = dls.next_download();
        self.downloads = Some(dls);
        self.download_events(first);
        // Nothing could be asked for: no `donedl` is owed.
        if self.downloads.as_ref().is_some_and(|d| d.is_done()) {
            self.downloads = None;
        }
    }

    /// `CL_ParseDownload` for one `svc_download`.
    fn download_message(&mut self, m: &vcod_cod2::net::download::DownloadMsg) {
        let Some(dls) = self.downloads.as_mut() else {
            return;
        };
        let evs = dls.on_message(m);
        self.download_events(evs);
    }

    fn download_events(&mut self, evs: Vec<DownloadEvent>) {
        for e in evs {
            match e {
                DownloadEvent::Command(c) => {
                    // `donedl` ends the queue, `wwwdl fail` has the server
                    // fall back: either way a gamestate comes next.
                    if ["donedl", "wwwdl fail", "wwwdl chkfail"].contains(&c.as_str()) {
                        self.downloads = None;
                        self.await_gamestate = true;
                    }
                    self.client.add_reliable(&c);
                    if c == "wwwdl bbl8r" {
                        self.leave_for_download();
                    }
                }
                DownloadEvent::Finished(path) => {
                    log::info!("cod2: downloaded {}", path.display());
                    if let Ok(s) = vcod_common::pak_checksum::pak_checksums(&path, 0) {
                        self.got.sums.push(s.checksum);
                    }
                    self.got.paths.push(path);
                }
                DownloadEvent::Skipped(why) => log::warn!("cod2: {why}"),
                // The refusal's `Com_Error` ends the connection with the
                // server's own text (Mac 0x1d59c8).
                DownloadEvent::Failed(why) => {
                    log::warn!("cod2: download failed: {why}");
                    self.downloads = None;
                    self.dropped = Some(why);
                }
            }
        }
        if self.left && self.downloads.as_ref().is_some_and(|d| d.is_done()) {
            self.downloads = None;
        }
        self.client.parser.download_due = self.downloads.as_ref().map_or(0, |d| d.block_due());
    }

    pub fn download_progress(&self) -> Option<Progress> {
        self.downloads.as_ref()?.progress()
    }

    /// Retail's disconnected mode (`CL_ParseWWWDownload`, Mac 0x1d57c8): `bbl8r` goes out three
    /// times, as a `disconnect` does, and nothing more is read or sent.
    fn leave_for_download(&mut self) {
        if let Some(mut sock) = self.sock.take() {
            for _ in 0..3 {
                for p in self.client.build_packets(&[]).into_iter().flatten() {
                    sock.send(&p);
                }
            }
            sock.drain();
        }
        self.left = true;
    }

    /// Once a disconnected fetch landed: what a new join takes over (`reconnect`).
    pub fn take_rejoin(&mut self) -> Option<Fetched> {
        let due = self.left && self.downloads.is_none() && self.dropped.is_none();
        due.then(|| {
            self.left = false;
            std::mem::take(&mut self.got)
        })
    }

    /// The systeminfo's `fs_game` of the newest gamestate.
    pub fn fs_game(&self) -> Option<&str> {
        self.fs_game.as_deref()
    }

    /// The files downloads landed since the last call: the caller opens its search path again.
    pub fn take_fetched(&mut self) -> Vec<std::path::PathBuf> {
        std::mem::take(&mut self.got.paths)
    }

    /// The server time the client draws at: the client clock once [`Self::fly`] runs it, else one
    /// snapshot interval behind the newest.
    fn render_time(&self) -> Option<i32> {
        let snap = self.view.snap.as_ref()?;
        if let Some(d) = &self.demo {
            return d.play.clock.time();
        }
        if self.level.clock.started() {
            return Some(
                self.level
                    .cg_time
                    .unwrap_or_else(|| self.level.clock.server_time()),
            );
        }
        let gap = self
            .view
            .prev
            .as_ref()
            .map_or(0, |p| snap.server_time - p.server_time);
        Some((snap.server_time - gap + since(self.snap_at).as_millis() as i32).raw())
    }

    /// 0 from a gamestate to the level's first snapshot: `cl.serverTime` after `CL_ClearState`
    /// (cod2-protocol.md 4.4).
    fn cmd_time(&self) -> i32 {
        let Some(snap) = self.view.snap.as_ref().map(|s| s.server_time.raw()) else {
            return 0;
        };
        if self.level.clock.started() {
            return self.level.clock.cmd_time(snap);
        }
        snap.wrapping_add(since(self.snap_at).as_millis() as i32)
    }

    /// Local ms since the session started, on the client's frame clock
    /// (`cls.realtime`, which `cl_avidemo` steps).
    fn real_ms(&self) -> f64 {
        frame_now()
            .saturating_duration_since(self.epoch)
            .as_secs_f64()
            * 1000.0
    }

    /// `CL_SetCGameTime`'s clock for this frame, off the newest snapshot.
    fn advance_clock(&mut self) {
        let real = self.real_ms() as i32;
        if let Some(s) = &self.view.snap {
            let snaps = SnapTimes {
                newest: s.server_time.raw(),
                prev: self.view.prev.as_ref().map(|p| p.server_time.raw()),
                num: s.message_num as u32,
            };
            self.level.clock.update(real, snaps, 0);
        }
    }

    /// `CG_DrawActiveFrame`'s start (Mac 0x1d4a50): the lagometer's frame, then
    /// `CG_ProcessSnapshots` picks the pair to draw between (cod2-protocol.md 18.5).
    fn process_snapshots(&mut self) {
        if self.demo.is_some() || !self.level.clock.started() {
            return;
        }
        let t = self.level.clock.server_time();
        self.lagometer.frame(t);
        let (time, read) = self.view.process(t);
        self.lagometer.read(&read);
        let Some(newest) = &self.view.snap else {
            return;
        };
        self.lagometer.latest = newest.server_time.raw();
        self.level.cg_time = Some(time);
        if let Some(c) = self.view.cursor()
            && let Some(f) = self.view.frame(time)
        {
            let next = f.snap.server_time;
            let cur = f.prev.map_or(next, |p| p.server_time);
            debug_assert_eq!(c.next == c.cur, f.prev.is_none());
            let prev = self
                .view
                .prev
                .as_ref()
                .map_or(newest.server_time, |p| p.server_time);
            self.lerp.frame(
                t,
                time,
                (cur.raw(), next.raw()),
                (prev.raw(), newest.server_time.raw()),
            );
        }
    }

    /// [`Self::frame`] with the server's own playerstate.
    fn drawn(&self) -> Option<Frame<'_>> {
        self.view.frame(self.render_time()?)
    }

    /// `None` before the first snapshot. While the body is predicted `snap.ps` is the predicted
    /// playerstate.
    pub fn frame(&self) -> Option<Frame<'_>> {
        let mut f = self.drawn()?;
        if let Some((_, snap)) = &self.level.predicted {
            f.snap = snap;
        }
        Some(f)
    }

    /// `cg.predictedPlayerState`: the predicted one, else [`Self::frame`]'s two lerped.
    pub fn drawn_ps(&self, f: &Frame) -> vcod_cod2::pmove::PlayerState {
        match &self.level.predicted {
            Some((p, _)) => vcod_cod2::pmove::PlayerState {
                origin: p.origin,
                ..p.drawn.clone()
            },
            None => crate::play::cod2_predict::interpolated(f),
        }
    }

    /// Whether this frame's own playerstate is predicted.
    pub fn predicting(&self) -> bool {
        self.level.predicted.is_some()
    }

    /// The newest snapshot's `pm_flags` and `eFlags`, as `CL_MouseMove` reads them.
    pub fn view_flags(&self) -> (i32, i32) {
        let ps = self.view.snap.as_ref().map(|s| &s.ps);
        ps.map_or((0, 0), |ps| (ps.pm_flags, ps.eflags))
    }

    /// The view of a dead player, or of a follower of one, from outside. `cg.nextSnap`'s `pm_type`
    /// turns it on (Mac 0x1d4a50); the newest snapshot, which the prediction runs on, may have him
    /// alive again.
    fn death_view(&self) -> Option<(Vec3, [f32; 3])> {
        let next = self.drawn()?.snap;
        let f = self.frame()?;
        if next.ps.pm_type.min(f.snap.ps.pm_type) < vcod_cod2::pmove::pm_type::DEAD {
            return None;
        }
        let ps = self.drawn_ps(&f);
        // `CG_OffsetThirdPersonView`'s mask (Mac 0x1d3722).
        const MASK: u32 = 0x811;
        let (mins, maxs) = third_person::BOX;
        let trace = |a, b| {
            self.world()
                .map_or(1.0, |w| w.move_trace(a, b, mins, maxs, MASK).fraction)
        };
        let eye = ps.origin + Vec3::Z * ps.view_height_current;
        let yaw = f.snap.ps.raw.stats[1] as f32;
        let view = Vec3::from(ps.view_angles);
        let (at, angles) =
            third_person::camera(eye, view, Some(yaw), third_person::RANGE, 0.0, &trace);
        Some((at, angles.to_array()))
    }

    /// The [`death_view`](Self::death_view), else the predicted eye and view angles (degrees, pitch
    /// down-positive); `None` while the body is not predicted.
    pub fn view(&self) -> Option<(Vec3, [f32; 3])> {
        if let Some(view) = self.death_view() {
            return Some(view);
        }
        let (p, _) = self.level.predicted.as_ref()?;
        let dips = (self.level.life.land_dips.0, self.level.life.step_dip);
        let mut eye = crate::play::cod2_predict::first_person_eye(
            &p.drawn,
            p.origin,
            self.frame()?.time_ms,
            &self.rules().bob,
            dips,
        );
        if p.drawn.e_flags & EF_TURRET_STANCE as u32 != 0
            && let Some(at) = self.gunner_eye(p.drawn.view_angles)
        {
            eye = at;
        }
        let mut angles = p.drawn.view_angles;
        angles[0] += self.level.jitter[0];
        angles[1] += self.level.jitter[1];
        Some((eye, angles))
    }

    /// Whether the view is out of a body that nothing predicts: a followed player's, or a demo's
    /// recorder's (cod2-demos.md 5).
    pub fn lerped_body(&self, f: &Frame) -> bool {
        let ps = &f.snap.ps;
        ps.followed().is_some()
            || self.is_demo() && ps.pm_type != vcod_cod2::pmove::pm_type::SPECTATOR
    }

    /// Where the body the view rides stands.
    pub fn body_origin(&self) -> Option<Vec3> {
        if let Some((p, _)) = &self.level.predicted {
            return Some(p.origin);
        }
        let f = self.frame()?;
        Some(Vec3::from(f.eye()) - Vec3::Z * f.snap.ps.view_height)
    }

    /// The drawn eye and view, which ride the hands' `camera`: the refdef the HUD reads
    /// (cod2-hud.md 17.5).
    pub fn hud_view(&self, f: &Frame, camera: glam::Mat4) -> (Vec3, [f32; 3]) {
        let (mut eye, mut angles) = self
            .view()
            .unwrap_or_else(|| (self.snapshot_eye(f), crate::cod2_viewmodel::view_angles(f)));
        crate::play::view::ride_camera(&mut eye, &mut angles, camera);
        (eye, angles)
    }

    /// `CG_DrawCrosshairNames`' scan from the drawn eye and view (crate::cod2_names).
    pub fn crosshair_entity(&self, camera: glam::Mat4) -> Option<u32> {
        let f = self.frame()?;
        let (eye, angles) = self.hud_view(&f, camera);
        let forward = vcod_common::x87::angle_vectors(Vec3::from_array(angles))[0];
        crate::cod2_names::scan(&f, eye, forward, self.world()?)
    }

    /// `CG_CalcViewValues`' first person arm (Mac 0x1d3b28) over the lerped playerstate
    /// ([`cod2_predict::interpolated`]). An intermission's (`pm_type` 5) is the origin alone; a
    /// gunner's eye is his gun's.
    pub(crate) fn snapshot_eye(&self, f: &Frame) -> Vec3 {
        let ps = crate::play::cod2_predict::interpolated(f);
        if f.snap.ps.pm_type == vcod_cod2::pmove::pm_type::INTERMISSION {
            return ps.origin;
        }
        if let Some(at) = self.gunner_eye(ps.view_angles) {
            return at;
        }
        let dips = (self.level.life.land_dips.0, self.level.life.step_dip);
        crate::play::cod2_predict::first_person_eye(
            &ps,
            ps.origin,
            f.time_ms,
            &self.rules().bob,
            dips,
        )
    }

    /// The gun's `tag_player`, the barrel turned to `view` (`CG_CalcViewValues`, Mac 0x1d3b28,
    /// cod2-turrets.md 9). `None` off a gun or before its tags load.
    fn gunner_eye(&self, view: [f32; 3]) -> Option<Vec3> {
        let (model, n) = self.ridden_gun()?;
        let Some(Some((aim, player))) = self.level.gun_tags.get(&model) else {
            return None;
        };
        let f = self.frame()?;
        let (origin, angles) = f.entity_place(f.snap.entity(n)?);
        Some(crate::play::cod2_predict::gunner_eye(
            *aim, *player, origin, angles, view,
        ))
    }

    /// `CG_CalcViewValues`' firing gunner (Mac 0x1d3b28): `crandom()` times `vertViewJitter` and
    /// `horizViewJitter`, fresh each frame and never in the cmd (cod2-turrets.md 9).
    fn gun_jitter(&mut self) -> [f32; 2] {
        let weapon = {
            let Some(f) = self.frame() else {
                return [0.0; 2];
            };
            let ps = &f.snap.ps;
            if ps.eflags & EF_TURRET_STANCE == 0 || ps.raw.i32_at(ps!("viewlocked")) != 2 {
                return [0.0; 2];
            }
            let gun = f
                .snap
                .entity(ps.raw.i32_at(ps!("viewlocked_entNum")) as u32);
            match gun.filter(|e| f.configstrings.weapon_name(e.weapon).is_some()) {
                Some(e) => e.weapon,
                None => return [0.0; 2],
            }
        };
        let [v, h] = self.level.weapons.get(weapon).map_or([0.0; 2], |w| {
            [
                w.def.float("vertViewJitter"),
                w.def.float("horizViewJitter"),
            ]
        });
        let mut crandom = || 2.0 * self.jitter_rng.next_f32() - 1.0;
        [crandom() * v, crandom() * h]
    }

    /// The prediction counters since the last call.
    pub fn take_predict_stats(&mut self) -> PredictStats {
        let mut now = self.level.predictor.stats;
        now.max_correction = self.level.predictor.take_max();
        now.since(std::mem::replace(&mut self.predict_log, now))
    }

    /// `CG_DrawDisconnect` (Mac 0x1cd848, cod2-protocol.md 18.2) off `cg.nextSnap`, never
    /// in a demo. The cmds before the clock starts are stamped 0 and count for none.
    pub fn interrupted(&self) -> bool {
        let mut stamps = self.level.sent.iter().map(|c| c.server_time);
        let (None, Some(f), Some(first)) = (&self.demo, self.drawn(), stamps.find(|&t| t != 0))
        else {
            return false;
        };
        let ran = f.snap.ps.command_time.raw();
        crate::play::cmds::interrupted(CMD_BACKUP, first, ran, f.time_ms)
    }

    /// The F3 overlay's link lines.
    pub fn debug_lines(&self) -> Vec<String> {
        let lan = self.sock.as_ref().is_some_and(UdpTransport::is_lan);
        let mut lines = vec![format!(
            "{}  rate {} snaps {}",
            self.meter.line(clock_now(), lan),
            self.opts.rate,
            self.opts.snaps,
        )];
        if let (Some(snap), true) = (&self.view.snap, self.level.clock.started()) {
            lines.push(self.level.clock.line(snap.server_time));
        }
        if self.level.cg_time.is_some() {
            let l = self.lerp;
            lines.push(format!(
                "lerp: frames {}  held {}  extrap {}  (newest two: held {} extrap {})",
                l.frames, l.held, l.extrapolated, l.two_held, l.two_extrapolated
            ));
        }
        let p = self.level.predictor.stats;
        lines.push(format!(
            "pred {}  miss {}  corrected {}  missed {}",
            if self.level.predicted.is_some() {
                "on"
            } else {
                "off"
            },
            p.misses,
            p.corrected,
            p.missed
        ));
        lines
    }

    /// Builds the map's collision on first use unless the load handed it over
    /// ([`Self::install_world`]). A failed build waits for a new gamestate, a map change not yet
    /// taken for its load.
    fn ensure_world(&mut self, fs: &Pk3Fs) {
        let Some(map) = self.map_name().map(str::to_string) else {
            return;
        };
        if self.world.as_ref().is_some_and(|(m, _)| *m == map)
            || self.level.world_failed.as_ref() == Some(&map)
            || (!self.level.taken && map != self.loaded_map)
        {
            return;
        }
        let built = (|| -> anyhow::Result<LevelWorld> {
            let map = vcod_cod2::map::LoadedMap::find(fs, &map)?;
            Ok(LevelWorld::new(&map.world, map.clip))
        })();
        self.install_world(fs, &map, built);
    }

    pub fn world(&self) -> Option<&CollisionWorld> {
        self.world.as_ref().map(|(_, w)| &w.clip)
    }

    /// `map`'s world, which the load builds beside the renderer's upload (`cod2_front`).
    pub fn install_world(&mut self, fs: &Pk3Fs, map: &str, built: anyhow::Result<LevelWorld>) {
        // The mantle's anims, which the predictor climbs along.
        self.level.predictor.rules.mantle_anims = vcod_cod2::pmove::mantle::anims(fs);
        match built {
            Ok(w) => {
                self.world = Some((map.to_string(), w));
                self.level.world_failed = None;
            }
            Err(e) => {
                log::warn!("cod2: no collision for {map}, not predicting: {e:#}");
                self.world = None;
                self.level.world_failed = Some(map.to_string());
            }
        }
    }

    /// The view kick is added to `view` as `CL_CreateCmd` (Mac 0x189f0e) adds the cgame's aim
    /// values (`play::cod2_recoil`).
    fn play_cmd(&self, time: i32, view: [f32; 2]) -> UserCmd2 {
        let mut cmd = self.client.idle_cmd(time);
        let Some(snap) = &self.view.snap else {
            return cmd;
        };
        let kick = self.level.life.recoil.view_kick();
        for (i, v) in view.iter().enumerate() {
            cmd.angles[i] = (angle_to_short(*v + kick[i]) - snap.ps.delta_angles[i]) & 0xffff;
        }
        cmd.angles[2] = (cmd.angles[2] + angle_to_short(kick[2])) & 0xffff;
        (cmd.forward_move, cmd.right_move) = self.input.moves();
        cmd.buttons = self.input.buttons(snap.ps.pm_type, self.talking);
        let (weapon, offhand) = self.input.weapons();
        if weapon != 0 {
            cmd.weapon = weapon;
        }
        if offhand != 0 {
            cmd.off_hand_index = offhand;
        }
        cmd
    }

    /// Keeps a built cmd for the next packet and the prediction.
    fn keep(&mut self, cmd: UserCmd2) {
        self.input.keys.mouse_axes = [0; 2];
        self.level.pending.push(cmd);
        self.level.sent.push_back(cmd);
        while self.level.sent.len() > KEPT_CMDS {
            self.level.sent.pop_front();
        }
    }

    /// Whether one of the newest two cmds has a stance button (`CG_CheckTimedMenus`,
    /// `CoD2MP_s.exe` 0x4ca400).
    pub fn stance_button(&self) -> bool {
        const STANCE: i32 = bit::PRONE | bit::CROUCH | bit::STANCE_HELD;
        self.level
            .sent
            .iter()
            .rev()
            .take(2)
            .any(|c| c.buttons & STANCE != 0)
    }

    /// Queues a cmd looking along `view` (pitch down-positive, yaw, degrees; `None` holds the
    /// playerstate's), at most one each [`PUMP_CMD_MS`], and sends what is due. Nothing is queued
    /// while a gamestate's `cp` is owed.
    pub fn send_move(
        &mut self,
        view: Option<[f32; 2]>,
        forward: i8,
        right: i8,
        buttons: i32,
    ) -> anyhow::Result<()> {
        self.advance_clock();
        if self.settled()
            && !self.cp_owed
            && since(self.last_cmd) >= Duration::from_millis(PUMP_CMD_MS)
        {
            self.last_cmd = clock_now();
            let mut cmd = self.client.idle_cmd(self.cmd_time());
            if self
                .level
                .sent
                .back()
                .is_some_and(|c| c.server_time >= cmd.server_time)
            {
                return self.send_due();
            }
            // Before the first snapshot the base cmd's angles stand.
            if let Some(snap) = &self.view.snap
                && let Some(view) = view
            {
                for (i, v) in view.iter().enumerate() {
                    cmd.angles[i] = (angle_to_short(*v) - snap.ps.delta_angles[i]) & 0xffff;
                }
            }
            cmd.forward_move = forward;
            cmd.right_move = right;
            cmd.buttons |= buttons;
            self.keep(cmd);
        }
        self.send_due()
    }

    /// `CL_ReadyToSendPacket` (`CoD2MP_s.exe` 0x408c10, [`Self::packet_wait`]): the new cmds and,
    /// as `cl_packetdup` says, those of the packets before it again.
    fn send_due(&mut self) -> anyhow::Result<()> {
        if since(self.last_packet) < self.packet_wait() {
            return Ok(());
        }
        // No new cmd: the clock stands. Retail still makes and sends one a frame (`CL_CreateCmd`,
        // Mac 0x189f0e), so the newest goes again, at most at the off-LAN pace.
        if self.settled()
            && self.level.pending.is_empty()
            && !self.cp_owed
            && (self.level.sent.is_empty() || since(self.last_packet) < self.off_lan_gap())
        {
            return Ok(());
        }
        let Some(sock) = &mut self.sock else {
            self.level.pending.clear();
            return Ok(());
        };
        let new = self.level.pending.len();
        let n = packet_cmds(new, &self.level.dup, self.level.sent.len())
            .max(usize::from(!self.level.sent.is_empty()));
        let cmds: Vec<UserCmd2> = self
            .level
            .sent
            .iter()
            .skip(self.level.sent.len() - n)
            .copied()
            .collect();
        // Before anything is taken: an error loses no cmd.
        let pkts = self.client.build_packets(&cmds)?;
        self.level.pending.clear();
        self.last_packet = clock_now();
        self.level.dup.push_back(new);
        while self.level.dup.len() > self.packet_dup {
            self.level.dup.pop_front();
        }
        for pkt in &pkts {
            sock.send(pkt);
        }
        self.meter
            .sent(cmds.last().map(|c| c.server_time), self.last_packet);
        self.stats.packets_sent += 1;
        Ok(())
    }

    /// The least gap since the last packet (cod2-protocol.md 18.4.2).
    fn packet_wait(&self) -> Duration {
        let lan = self.sock.as_ref().is_some_and(UdpTransport::is_lan);
        if self.downloads.is_some() {
            Duration::from_millis(DOWNLOAD_PACKET_MS)
        } else if !self.settled() {
            Duration::from_millis(CONNECTING_PACKET_MS)
        } else if lan {
            Duration::ZERO
        } else {
            self.off_lan_gap()
        }
    }

    fn off_lan_gap(&self) -> Duration {
        Duration::from_millis(1000 / self.max_packets as u64)
    }

    /// `cl_packetdup` and `cl_maxpackets` for the next packets.
    pub fn set_packet_rates(&mut self, dup: i32, max_packets: i32) {
        self.packet_dup = dup.clamp(0, MAX_PACKET_DUP) as usize;
        self.max_packets = max_packets.clamp(MAX_PACKETS.0, MAX_PACKETS.1);
    }

    /// One frame: read, step the clock, build and send the cmds, predict, place the camera.
    pub fn fly(&mut self, cam: &mut FlyCamera, fs: &Pk3Fs) {
        if self.demo.is_some() {
            return self.demo_fly(cam, fs);
        }
        self.poll(Some(fs));
        self.level
            .weapons
            .of(fs)
            .ensure(fs, &self.view.configstrings);
        self.advance_clock();
        self.process_snapshots();
        self.turn_to_snapshot(cam);
        let view = [-cam.pitch.to_degrees(), cam.yaw.to_degrees()];
        let mut draw_cmd = None;
        if self.settled() && !self.cp_owed && self.view.snap.is_some() {
            self.got.budget = DownloadBudget::default();
            let now = self.cmd_time();
            let last = self.level.sent.back().map_or(i32::MIN, |c| c.server_time);
            // Past what the pump sent while the map loaded.
            for t in self
                .level
                .cmd_clock
                .due(now)
                .into_iter()
                .filter(|&t| t > last)
            {
                let c = self.play_cmd(t, view);
                self.keep(c);
            }
            if self.level.sent.back().is_none_or(|c| c.server_time < now) {
                draw_cmd = Some(self.play_cmd(now, view));
            }
        }
        // A primed client is sent no snapshot until it moves (cod2-protocol.md 17.2), so idle cmds
        // go out as the load pump's do.
        let primed = self.settled() && !self.cp_owed && self.view.snap.is_none();
        let sent = if primed {
            self.send_move(None, 0, 0, 0)
        } else {
            self.send_due()
        };
        if let Err(e) = sent {
            log::warn!("cod2: send failed: {e:#}");
        }
        self.predict(fs, draw_cmd);
        self.level.jitter = self.gun_jitter();
        if let Some((eye, _)) = self.view() {
            cam.pos = eye;
        } else if let Some(f) = self.frame() {
            cam.pos = self.snapshot_eye(&f);
        }
    }

    /// To the server's view on a level's first own playerstate, on the first after a followed one's,
    /// whose view turned the camera past the last cmd the server read, and all through an
    /// intermission; else by the change of `delta_angles` (a spawn, the pitch cap).
    fn turn_to_snapshot(&mut self, cam: &mut FlyCamera) {
        self.input.keys.time = self.render_time().unwrap_or(0);
        let Some(s) = &self.view.snap else {
            return;
        };
        let (num, delta) = (s.ps.client_num, s.ps.delta_angles);
        let own = s.ps.followed().is_none();
        let back = own && self.level.last_delta.is_some_and(|(n, _)| n != num);
        let over = own && s.ps.pm_type == vcod_cod2::pmove::pm_type::INTERMISSION;
        if !self.level.aimed || back || over {
            self.level.aimed = true;
            let [pitch, yaw, _] = s.ps.viewangles;
            cam.pitch = -pitch.to_radians();
            cam.yaw = yaw.to_radians();
        } else if let Some((_, old)) = self.level.last_delta
            && own
            && old != delta
        {
            cam.pitch -= short_to_angle(delta[0] - old[0]).to_radians();
            cam.yaw += short_to_angle(delta[1] - old[1]).to_radians();
        }
        self.level.last_delta = Some((num, delta));
        self.input.sync(&s.ps.raw);
    }

    /// The collision's brush models as the newest snapshot has them, for the prediction and the
    /// crosshair's trace.
    fn place_brush_models(&self) {
        if let Some(world) = self.world() {
            super::cod2_predict::place_brush_models(self.view.snap.as_ref(), world);
        }
    }

    /// `draw_cmd` is the cmd being built: drawn, not kept.
    fn predict(&mut self, fs: &Pk3Fs, draw_cmd: Option<UserCmd2>) {
        self.level.predicted = None;
        self.ensure_world(fs);
        if self.view.snap.is_none() {
            return;
        }
        let now = self.real_ms();
        self.place_brush_models();
        // `cg.nextSnap`'s solid entities where this frame draws them
        // (`CG_CalcEntityLerpPositions` runs before `CG_PredictPlayerState`).
        let frame = self.render_time().and_then(|t| self.view.frame(t));
        let bodies = match &frame {
            Some(f) if self.predict_bodies => {
                super::cod2_predict::solid_bodies(f, f.snap.ps.client_num)
            }
            _ => Vec::new(),
        };
        let (Some(snap), Some((_, LevelWorld { clip: world, .. }))) =
            (&self.view.snap, &self.world)
        else {
            return;
        };
        if snap.ps.followed().is_some() {
            self.level.predictor.reset();
            return;
        }
        let Some(p) = self.level.predictor.predict(
            &snap.ps.raw,
            &self.level.sent,
            draw_cmd.as_ref(),
            world,
            &bodies,
            frame.as_ref().map(|f| (f, snap.server_time.raw())),
            self.level.weapons.params(),
            now,
        ) else {
            return;
        };
        let time = self.level.clock.server_time();
        for &(event, parm) in &p.events {
            self.level.predicted_events.push(Event2 {
                entity: snap.ps.client_num as u32,
                event,
                parm,
                etype: vcod_cod2::net::events::ET_PLAYER,
                eflags: p.ps.e_flags as i32,
                weapon: i32::from(p.ws.weapon),
                surf: 0,
                other_entity: 0,
                attacker: 1022,
                time,
                scale: 0,
                angles2: [0.0; 2],
                pos: p.ps.origin,
                angles: Vec3::from(p.ps.view_angles),
                from_ps: true,
            });
        }
        // The playerstate drawn over `cg.nextSnap`'s entities.
        let mut shown = self
            .drawn()
            .map_or_else(|| snap.clone(), |f| f.snap.clone());
        let mut raw = p.drawn.to_wire(&snap.ps.raw);
        p.drawn_ws.write_wire(&mut raw);
        shown.ps = PlayerView::new(&raw, snap.ps.own_client_num);
        shown.ps.origin = p.origin.to_array();
        self.level.predicted = Some((p, shown));
    }

    /// Every effect the level registers, for the client to build ahead of their first play.
    pub fn level_effects(&mut self, fs: &dyn AssetSource) -> Vec<String> {
        let (cs, level) = (&self.view.configstrings, &mut self.level);
        level.fx.level_effects(cs, &level.weapons, fs)
    }

    /// The snapshots the frame went through, oldest first, until [`Self::take_events`] played them.
    pub fn passed(&self) -> impl Iterator<Item = &SnapshotView> {
        let next = self.drawn().map(|f| f.snap.message_num);
        next.into_iter()
            .flat_map(|n| self.view.passed(self.level.events.last, n))
    }

    /// Each event once, of every snapshot the frame went through.
    pub fn take_events(&mut self) -> Vec<Event2> {
        // The move's own events come off the prediction instead.
        self.level.events.predicting = self.level.predicted.is_some();
        // `CG_SetNextSnap` (Mac 0x1dee08) checks a snapshot's events as it
        // becomes `cg.nextSnap`.
        let next = self.drawn().map(|f| f.snap.message_num);
        let events = &mut self.level.events;
        let last = events.last;
        let mut out = Vec::new();
        for s in next.into_iter().flat_map(|n| self.view.passed(last, n)) {
            out.extend(events.transition(s));
        }
        out.append(&mut self.level.predicted_events);
        if let Some(f) = self.frame()
            && f.snap.ps.pm_flags & PMF_FIRST_PERSON != 0
            && out
                .iter()
                .any(|e| e.event == EV_NOAMMO && e.entity as i32 == f.snap.ps.client_num)
        {
            let held = cod2_input::held(&f.snap.ps.raw, self.level.weapons.params());
            if let Some(w) = held.out_of_ammo(self.input.weapons().0) {
                self.input.select(w);
            }
        }
        out
    }

    /// What the weapon keys read this frame; `cycle_delay_ms` is `cg_weaponCycleDelay`.
    pub fn binds(&self, cycle_delay_ms: i32) -> Option<Binds> {
        let f = self.frame()?;
        let defs = self.level.weapons.params();
        Some(Binds::of(&f.snap.ps.raw, defs, cycle_delay_ms))
    }

    /// After [`Self::take_events`]: own shots kick, own landings dip the eye and the gun, own
    /// `EV_STEP_VIEW` the eye, though not in a demo (`CG_EntityEvent`, Mac 0x1e4650, tests `cg +
    /// 8`).
    pub fn recoil_frame(&mut self, events: &[Event2]) {
        let Some(mut f) = self.render_time().and_then(|t| self.view.frame(t)) else {
            return;
        };
        if let Some((_, snap)) = &self.level.predicted {
            f.snap = snap;
        }
        let ps = &f.snap.ps;
        self.level
            .life
            .check_respawn(cod2_input::spawn_key(&ps.raw));
        let rules = &self.level.predictor.rules;
        let fall = (rules.fall_damage_min_height, rules.fall_damage_max_height);
        for e in events.iter().filter(|e| e.entity as i32 == ps.client_num) {
            if let Some(c) = crate::play::cod2_view::land_change(e.event, e.parm, fall) {
                self.level.life.land.land(c, f.time_ms);
            }
            if e.event == vcod_cod2::net::events::EV_STEP_VIEW && self.demo.is_none() {
                self.level.life.step.step(e.parm, f.time_ms);
            }
        }
        let eye = self.level.life.land.eye(f.time_ms);
        self.level.life.land_dips = (eye, self.level.life.land.gun(f.time_ms));
        self.level.life.step_dip = self.level.life.step.eye(f.time_ms);
        let weapon = crate::play::cod2_recoil::kick_weapon(ps);
        let def = self.level.weapons.get(weapon).map(|w| &w.kick);
        self.level.life.recoil.frame(events, ps, def, f.time_ms);
    }

    /// The movement dvars as the server set them.
    pub fn rules(&self) -> &vcod_cod2::pmove::Rules {
        &self.level.predictor.rules
    }

    /// The gun spring's pitch and yaw, degrees.
    pub fn gun_kick(&self) -> [f32; 2] {
        self.level.life.recoil.gun_kick()
    }

    /// This frame's landing drop of the view weapon on its world z.
    pub fn land_gun(&self) -> f32 {
        self.level.life.land_dips.1
    }

    /// What `events` play heard at `view`; fire sounds and whizbys start at `muzzles`, our own
    /// fire sounds at `view_flash`.
    pub fn sound_cues(
        &self,
        events: &[Event2],
        view: Vec3,
        muzzles: &HashMap<u32, Vec3>,
        view_flash: Option<Vec3>,
    ) -> (ShotCues, (String, Option<String>, i32)) {
        let cur = self.drawn().map(|f| f.snap);
        let text = self.view.configstrings.get(3);
        let now = cur.map_or(0, |s| s.server_time.raw());
        let (alias, fade) = cod2_sound::ambient(text, now);
        let ambient = (text.to_string(), alias, fade);
        let Some(cur) = cur else {
            return (Vec::new(), ambient);
        };
        let cues = events
            .iter()
            .flat_map(|e| {
                let shooter = e.is_player_shot().then_some(e.entity);
                let (cs, weapons) = (&self.view.configstrings, &self.level.weapons);
                let cues = cod2_sound::cues(e, cur, cs, weapons, muzzles, view_flash, view);
                cues.into_iter().map(move |c| (shooter, c))
            })
            .collect();
        (cues, ambient)
    }

    /// The loop sounds and the missiles' projectile sounds.
    pub fn loop_sounds(&self) -> (LoopSounds, LoopSounds) {
        let models = self.world.as_ref().map_or(&[][..], |(_, w)| &w.models);
        match self.drawn() {
            Some(f) => cod2_sound::loops(&f, &self.level.weapons, models),
            None => Default::default(),
        }
    }

    pub fn sound_blends(&self) -> Vec<crate::audio::blend::BlendSource> {
        self.drawn()
            .map_or_else(Vec::new, |f| cod2_sound::blends(&f))
    }

    /// The sound server commands since the last call, oldest first.
    pub fn take_sound_commands(&mut self) -> Vec<SoundCommand> {
        std::mem::take(&mut self.level.sound_commands)
    }

    /// The effects `events` play this frame and the looping fx entities due, seen from `view`;
    /// `scene` is the drawn bodies' tags.
    pub fn effects(
        &mut self,
        events: &[Event2],
        fs: &dyn AssetSource,
        view: Vec3,
        scene: crate::play::cod2_fx::FxScene,
    ) -> Vec<FxPlay> {
        match self.render_time().and_then(|t| self.view.frame(t)) {
            Some(f) => self
                .level
                .fx
                .frame(&f, events, view, Some(fs), &self.level.weapons, scene),
            None => Vec::new(),
        }
    }

    /// The `viewFlashEffect` of CS 7 weapon `weapon`.
    pub fn view_flash_effect(&self, weapon: i32) -> Option<String> {
        self.level.weapons.get(weapon)?.fx.view_flash.clone()
    }

    /// The level's weapon files as [`Self::fly`] last read them.
    pub fn weapons(&self) -> &LevelWeapons {
        &self.level.weapons
    }

    /// `CL_Frame` (Mac 0x14b182) sends the whole userinfo the frame after a userinfo dvar changed,
    /// once connected (cod2-protocol.md 18.3).
    pub fn set_userinfo(&mut self, info: &vcod_common::net::Userinfo) {
        let opts = self.opts.clone().with_userinfo(info);
        let ui = opts.userinfo();
        if ui == self.opts.userinfo() {
            return;
        }
        self.opts = opts;
        if self.sock.is_some() {
            self.client.add_reliable(&format!("userinfo \"{ui}\""));
        }
    }

    /// `cl_voice` is in the userinfo; while it is off heard frames are dropped (`CL_VoicePacket`).
    pub fn set_cl_voice(&mut self, on: bool) {
        self.voice.enabled = on;
        if self.opts.voice == on {
            return;
        }
        self.opts.voice = on;
        if self.sock.is_some() {
            let ui = self.opts.userinfo();
            self.client.add_reliable(&format!("userinfo \"{ui}\""));
        }
    }

    /// `CL_Disconnect` (Mac 0x14b8ea) stops a recording first and sends `disconnect` three times.
    pub fn disconnect(&mut self) {
        if self.is_recording() {
            crate::console::log::print(&self.stop_recording());
        }
        let Some(sock) = &mut self.sock else {
            return;
        };
        self.client.add_disconnect();
        for _ in 0..3 {
            for p in self.client.build_packets(&[]).into_iter().flatten() {
                sock.send(&p);
            }
        }
        // Under `VCOD_NETSIM` they would die in the simulator's queue.
        sock.drain();
    }
}

/// A session kept alive on its own thread while the main thread loads: the map's materials can take
/// longer than `sv_timeout` on a software renderer.
pub struct Pump {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<Box<Cod2Session>>>,
}

impl Cod2Session {
    /// The thread reads every snapshot and sends a cmd holding the playerstate's view as often as a
    /// packet is due.
    pub fn pump(self: Box<Self>) -> Pump {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        // A live test's clock holds while the map loads: this thread reads
        // it but sleeps on the wall.
        #[cfg(any(test, feature = "testing"))]
        let clock = crate::harness::sim::current();
        let handle = std::thread::spawn(move || {
            #[cfg(any(test, feature = "testing"))]
            if clock.is_some() {
                crate::harness::sim::install(clock);
            }
            let mut s = self;
            while !flag.load(Ordering::Relaxed) {
                // A panic here would lose the session and take the main thread's join down with it:
                // end the game with an error.
                let step = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    s.poll(None);
                    s.send_move(None, 0, 0, 0)
                }));
                match step {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => log::warn!("cod2: send failed: {e:#}"),
                    Err(_) => {
                        s.dropped = Some("cod2: the connection failed while the map loaded".into());
                        break;
                    }
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            s
        });
        Pump {
            stop,
            handle: Some(handle),
        }
    }
}

impl Pump {
    pub fn finish(mut self) -> Box<Cod2Session> {
        self.stop.store(true, Ordering::Relaxed);
        let handle = self.handle.take().expect("finished once");
        handle.join().expect("the cod2 pump thread panicked")
    }
}

impl Drop for Pump {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// The search path over `home`'s `main/` and, when set, the `fs_game`
/// directory beside it, as `FS_Startup` builds it, under a server's `lists`.
pub fn open_search(
    home: &Home,
    fs_game: Option<&str>,
    lists: &ServerPaks,
) -> anyhow::Result<Pk3Fs> {
    use vcod_common::game::Game;
    let dirs = home.search(Game::Cod2, "main", fs_game);
    Pk3Fs::open_dirs(Game::Cod2, dirs, Some(lists), false)
}

impl Cod2Session {
    /// The newest gamestate's `sv_iwds` and `sv_referencedIwds`.
    pub fn server_paks(&self) -> ServerPaks {
        ServerPaks::of(
            self.view.configstrings.get(1),
            vcod_common::game::Game::Cod2,
        )
    }

    /// `FS_ConditionalRestart` and `CL_DownloadsComplete`'s `FS_Restart`: a download landed, the
    /// gamestate's `fs_game` is not `current` or its iwd lists read other files than `fs` does.
    pub fn take_reopen(&mut self, fs: &Pk3Fs, current: Option<&str>) -> bool {
        // A demo keeps the player's search path (`CL_SystemInfoChanged`).
        if self.demo.is_some() {
            return false;
        }
        let fetched = !self.take_fetched().is_empty();
        let same = match (self.fs_game.as_deref(), current) {
            (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
            (a, b) => a.is_none() && b.is_none(),
        };
        fetched || !same || !fs.reads_same_under(&self.server_paks())
    }
}

/// What a session reads of its map.
pub struct LevelWorld {
    /// What the prediction runs over.
    pub clip: CollisionWorld,
    /// `MapWorld::model_bounds`.
    pub models: Vec<(Vec3, Vec3)>,
}

impl LevelWorld {
    pub fn new(
        w: &vcod_common::mapworld::MapWorld,
        clip: Arc<vcod_cod2::collision::ClipMap>,
    ) -> LevelWorld {
        LevelWorld {
            clip: vcod_cod2::collision::collision_world(w, clip, &StaticModels::default()),
            models: w.model_bounds(),
        }
    }
}

/// What Enter on the `messagemode` / `messagemode2` field sends (`Con_ChatModePublic_f`,
/// `Con_ChatModeTeam_f`); `None` for an empty line.
pub fn chat_command(team: bool, line: &str) -> Option<String> {
    if line.is_empty() {
        return None;
    }
    let word = if team { "say_team" } else { "say" };
    Some(format!("{word} \"{line}\""))
}
#[cfg(test)]
impl Cod2Session {
    /// A session with no server behind it, joined on `map`.
    pub(crate) fn joined_on(map: &str) -> Self {
        let mut s = Cod2Session::new(None, Client::new(0, 0));
        s.name_map(map);
        s.level.taken = true;
        s.loaded_map = map.into();
        s
    }

    /// One more gamestate, which names `map`.
    pub(crate) fn name_map(&mut self, map: &str) {
        let gs = vcod_cod2::net::Gamestate2 {
            server_command_sequence: 0,
            configstrings: [(0u16, format!("\\mapname\\{map}"))].into_iter().collect(),
            baselines: Default::default(),
            client_num: 0,
            checksum_feed: 0,
        };
        self.view.configstrings = vcod_cod2::net::ConfigStrings::from_gamestate(&gs);
        self.view.gamestates += 1;
        self.level = Level::new();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use vcod_common::net::Msec;

    #[test]
    fn prediction_builds_a_maps_collision_once_per_gamestate() {
        let Some(stock) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let bsp = stock.read("maps/mp/mp_toujane.d3dbsp").unwrap();
        let mut s = Cod2Session::joined_on("mp_x");
        // Not in the search path: the build fails.
        let mut fs = Pk3Fs::empty();
        s.ensure_world(&fs);
        assert!(s.world.is_none());
        // There now, but the same gamestate does not read it again.
        fs.overlay("maps/mp/mp_x.d3dbsp", bsp);
        s.ensure_world(&fs);
        assert!(s.world.is_none());
        // A new gamestate for another map waits for the caller's load.
        s.name_map("mp_y");
        s.ensure_world(&fs);
        assert!(s.world.is_none());
        // Back on mp_x, a new gamestate builds it.
        s.name_map("mp_x");
        s.ensure_world(&fs);
        assert!(s.world.as_ref().is_some_and(|(m, _)| m == "mp_x"));
    }

    /// The spawn after a killcam: the camera turned with the followed player since the last cmd the
    /// server read.
    #[test]
    fn the_own_view_after_a_followed_one_faces_the_servers_way() {
        use vcod_cod2::net::view::PlayerView;
        let mut s = Cod2Session::new(None, Client::new(0, 0));
        let mut cam = FlyCamera::new(Vec3::ZERO, 0.0);
        let mut show = |num: i32, pm_type: i32, yaw: f32, delta: i32, turned: f32| {
            let ps = PlayerView {
                client_num: num,
                own_client_num: 0,
                pm_type,
                viewangles: [0.0, yaw, 0.0],
                delta_angles: [0, delta, 0],
                ..PlayerView::new(&Default::default(), 0)
            };
            s.view.snap = Some(vcod_cod2::net::SnapshotView {
                message_num: 0,
                server_time: vcod_common::net::Msec::ZERO,
                snap_flags: 0,
                ps,
                entities: Vec::new(),
                clients: Vec::new(),
            });
            s.view.gamestates = 1;
            cam.yaw += turned.to_radians();
            s.turn_to_snapshot(&mut cam);
            cam.yaw.to_degrees()
        };
        show(0, 0, 10.0, 0, 0.0);
        show(3, 0, 200.0, 4000, 0.0);
        let near = |a: f32, b: f32| assert!((a - b).abs() < 0.01, "{a} against {b}");
        near(show(0, 0, 90.0, 9000, 35.0), 90.0);
        near(show(0, 0, 90.0, 9000 + 0x2000, 1.0), 136.0);
        near(show(0, 5, 70.0, 9000 + 0x2000, 20.0), 70.0);
    }

    /// Between two snapshots, turned 90 degrees since the older.
    #[test]
    fn the_hud_turns_with_the_predicted_view() {
        use crate::play::cod2_predict::Predicted2;
        let mut s = Cod2Session::new(None, Client::new(0, 0));
        let snap = |time: i32| vcod_cod2::net::SnapshotView {
            message_num: time / 50,
            server_time: vcod_common::net::Msec::from_raw(time),
            snap_flags: 0,
            ps: PlayerView::new(&Default::default(), 0),
            entities: Vec::new(),
            clients: Vec::new(),
        };
        s.view.push(snap(1000), (0, 0));
        s.view.push(snap(1050), (0, 0));
        s.snap_at = clock_now();
        let turned = vcod_cod2::pmove::PlayerState {
            view_angles: [0.0, 90.0, 0.0],
            ..Default::default()
        };
        let mut shown = snap(1050);
        shown.ps = PlayerView::new(&turned.to_wire(&Default::default()), 0);
        let predicted = Predicted2 {
            ps: turned.clone(),
            ws: Default::default(),
            drawn: turned,
            drawn_ws: Default::default(),
            origin: Vec3::ZERO,
            events: Vec::new(),
        };
        s.level.predicted = Some((predicted, shown));
        let f = s.frame().unwrap();
        assert!(f.prev.is_some() && f.frac < 1.0, "{f:?}");
        assert_eq!(s.hud_view(&f, glam::Mat4::IDENTITY).1[1], 90.0);
    }

    /// `CG_ProcessSnapshots` (Mac 0x1df762).
    #[test]
    fn a_long_frame_plays_the_events_of_each_snapshot() {
        use vcod_cod2::net::events::{ET_EVENTS, EV_PLAY_FX};
        let mut s = Cod2Session::new(None, Client::new(0, 0));
        let mut frame = |effects: &[i32]| -> usize {
            for &n in effects {
                let time = n.abs() * 50;
                let mut fx = vcod_cod2::net::EntityState2::null(80);
                fx.f[vcod_cod2::es!("eType")] = (ET_EVENTS + EV_PLAY_FX) as u32;
                let snap = vcod_cod2::net::SnapshotView {
                    message_num: n.abs(),
                    server_time: vcod_common::net::Msec::from_raw(time),
                    snap_flags: 0,
                    ps: PlayerView::new(&Default::default(), 0),
                    entities: [vcod_cod2::net::EntityView::new(&fx)][..usize::from(n > 0)].to_vec(),
                    clients: Vec::new(),
                };
                s.view.push(snap, (0, 0));
            }
            s.snap_at = clock_now();
            s.take_events().len()
        };
        assert_eq!(frame(&[1]), 1);
        assert_eq!(frame(&[]), 0, "the same snapshot again");
        assert_eq!(frame(&[-2, 3]), 1, "gone and back at its number");
        assert_eq!(frame(&[-4, 5, -6]), 1, "come and gone");
    }

    #[test]
    fn a_respawn_starts_without_the_last_lifes_recoil() {
        let mut s = Cod2Session::new(None, Client::new(0, 0));
        s.level.life.check_respawn(ViewOwner::life(0, 1));
        s.level.life.recoil = crate::play::cod2_recoil::kicked();
        s.level.life.check_respawn(ViewOwner::life(0, 1));
        assert_ne!(s.level.life.recoil.view_kick(), [0.0; 3]);
        s.level.life.check_respawn(ViewOwner::life(0, 2));
        assert_eq!(s.gun_kick(), [0.0; 2]);
        assert_eq!(s.level.life.recoil.view_kick(), [0.0; 3]);
    }

    #[test]
    fn a_mirrored_movement_dvar_changes_the_prediction() {
        let mut s = Cod2Session::new(None, Client::new(0, 0));
        s.view.configstrings =
            vcod_cod2::net::ConfigStrings::from_gamestate(&vcod_cod2::net::Gamestate2 {
                server_command_sequence: 0,
                configstrings: Default::default(),
                baselines: Default::default(),
                client_num: 0,
                checksum_feed: 0,
            });
        let mut say = |line: &str| {
            s.on_message(vcod_cod2::net::Parsed {
                commands: vec![(1, line.as_bytes().to_vec())],
                ..Default::default()
            });
            s.rules().jump_height
        };
        assert_eq!(say("d 142 jump_height"), 39.0);
        assert_eq!(say("d 238 64"), 64.0);
        assert_eq!(say("d 238 39"), 39.0);
    }

    /// Dropped once vcod-server holds the slot and has sent the gamestate. A connect dropped before
    /// that carries no `sv_serverid`, and the server ignores its `disconnect`, as retail's does.
    #[test]
    fn cod2_live_a_dropped_connect_frees_the_server_slot() {
        use vcod_server::cod2::{Cod2Config, Cod2Server};
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let fs = std::rc::Rc::new(fs);
        let mut sv = Cod2Server::new(
            Cod2Config {
                map: "mp_toujane".into(),
                gametype: "dm".into(),
                hostname: "drop".into(),
                max_clients: 4,
                gametype_script: None,
            },
            7,
            Instant::now(),
        );
        sv.exec_default_cfg(&*fs);
        sv.set_cvar("sv_pure", "0");
        sv.load(Some(fs)).unwrap();
        let opts = ConnectOpts {
            name: "dropper".into(),
            allow_download: false,
            www_download: false,
            ..ConnectOpts::default()
        };
        // The server's client count at each frame.
        let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = count.clone();
        let (connected, freed) = crate::harness::run_held(
            &mut sv,
            move |addr| {
                let mut connecting = Some(Cod2Session::connect_in_background(
                    &addr.to_string(),
                    opts,
                    Duration::from_secs(15),
                    Fetched::default(),
                ));
                let t0 = clock_now();
                let mut joined = None;
                while since(t0) < Duration::from_secs(30) {
                    let n = seen.load(Ordering::Relaxed);
                    if joined.is_none() && n == 1 {
                        joined = Some(clock_now());
                    }

                    // The gamestate is a few frames out on loopback.
                    if joined.is_some_and(|t| since(t) > Duration::from_millis(500)) {
                        connecting = None;
                    }
                    if connecting.is_none() && n == 0 {
                        return (true, true);
                    }
                    // One thread moves the clock at a time: the join while
                    // it runs, this one after.
                    if connecting.as_ref().is_some_and(Connecting::running) {
                        std::thread::sleep(Duration::from_millis(1));
                    } else {
                        crate::harness::clk_sleep(Duration::from_millis(16));
                    }
                }
                (connecting.is_none(), false)
            },
            |sv, _, _| {
                count.store(sv.client_count(), Ordering::Relaxed);
                true
            },
        );
        assert!(connected, "the connect never took a slot");
        assert!(freed, "the server kept the dropped connect's slot");
    }

    #[test]
    fn cod2_live_a_background_connect_hands_over_its_session() {
        const CONNECT_SECS: Duration = Duration::from_secs(15);
        use vcod_server::cod2::{Cod2Config, Cod2Server, FRAME_MS};
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let fs = std::rc::Rc::new(fs);
        let mut sv = Cod2Server::new(
            Cod2Config {
                map: "mp_toujane".into(),
                gametype: "dm".into(),
                hostname: "bg".into(),
                max_clients: 4,
                gametype_script: None,
            },
            7,
            Instant::now(),
        );
        sv.exec_default_cfg(&*fs);
        sv.set_cvar("sv_pure", "0");
        sv.load(Some(fs)).unwrap();
        let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        sock.set_nonblocking(true).unwrap();
        let addr = sock.local_addr().unwrap().to_string();
        let opts = ConnectOpts {
            name: "joiner".into(),
            allow_download: false,
            www_download: false,
            ..ConnectOpts::default()
        };
        let mut next = Instant::now();
        // Serves the server until `done` holds, at most 30 s.
        let mut serve = |sv: &mut Cod2Server, done: &mut dyn FnMut(&Cod2Server) -> bool| {
            let mut buf = [0u8; 4096];
            let t0 = Instant::now();
            while !done(sv) {
                assert!(t0.elapsed() < Duration::from_secs(30), "served 30 s");
                vcod_common::net::recv_each(&sock, &mut buf, |d, from| {
                    sv.handle_packet(from, d, Instant::now());
                });
                let now = Instant::now();
                if now >= next {
                    next = now + Duration::from_millis(FRAME_MS as u64);
                    sv.tick_frames(now, 1);
                }
                for (to, p) in sv.take_outgoing() {
                    let _ = sock.send_to(&p, to);
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        let connecting =
            Cod2Session::connect_in_background(&addr, opts, CONNECT_SECS, Fetched::default());
        assert!(connecting.poll().is_none(), "the connect ran on the caller");
        let mut got = None;
        serve(&mut sv, &mut |_| {
            got = got.take().or_else(|| connecting.poll());
            got.is_some()
        });
        let mut s = got.unwrap().unwrap();
        let state = (s.settled(), s.map_name(), s.view.gamestates, s.level.taken);
        assert_eq!(state, (true, Some("mp_toujane"), 1, true));
        assert_eq!((s.loaded_map.as_str(), s.fs_game()), ("mp_toujane", None));
        s.disconnect();
    }

    /// cod2-voice.md 4, 5.
    #[test]
    fn cod2_voice_reaches_the_session_and_leaves_on_its_qport() {
        use vcod_cod2::net::voice;
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        server
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        sock.connect(server.local_addr().unwrap()).unwrap();
        let me = sock.local_addr().unwrap();
        let mut s = Cod2Session::new(Some(sock), Client::new(0x1234, 2));
        assert_eq!(s.voice_settings(), (false, 1), "no gamestate: off, 1");
        let gs = vcod_cod2::net::Gamestate2 {
            server_command_sequence: 0,
            configstrings: [(1u16, "\\sv_voice\\1\\sv_voiceQuality\\4".to_string())]
                .into_iter()
                .collect(),
            baselines: Default::default(),
            client_num: 0,
            checksum_feed: 0,
        };
        s.view.configstrings = vcod_cod2::net::ConfigStrings::from_gamestate(&gs);
        assert_eq!(s.voice_settings(), (true, 4));

        let seq = s.client.reliable_sequence;
        s.toggle_mute(5);
        assert_eq!(s.client.reliable_command(seq + 1), b"muteplayer 5");
        let heard = voice::server_packet(&[(3, vec![1, 2]), (5, vec![3])]);
        server.send_to(&heard, me).unwrap();
        let until = Instant::now() + Duration::from_secs(2);
        while s.talkers().is_empty() && Instant::now() < until {
            s.poll(None);
        }
        assert_eq!(s.talkers(), vec![3], "a muted talker's frame is dropped");
        assert_eq!(s.voice.take_heard(), vec![(3, vec![1, 2])]);
        s.toggle_mute(5);
        assert_eq!(s.client.reliable_command(seq + 2), b"unmuteplayer 5");
        assert!(!s.muted[5]);
        // The server's `J`: another client's slot, then the muted one's.
        s.toggle_mute(5);
        s.server_command(b"J 4");
        assert!(s.muted[5]);
        s.server_command(b"J 5");
        assert!(!s.muted[5]);
        assert_eq!(s.client.reliable_command(seq + 4), b"unmuteplayer 5");

        s.voice.queue(vec![9; 10]);
        s.transmit_voice();
        let mut buf = [0u8; 512];
        let n = vcod_common::net::recv_waiting(&server, &mut buf).unwrap().0;
        assert_eq!(&buf[..n], voice::client_packet(0x1234, &[vec![9; 10]]));
    }

    /// `si` is the gamestate's systeminfo, `home` the download target.
    fn session_on(si: &str, home: impl Into<Home>, allow: bool) -> Cod2Session {
        let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        let mut s = Cod2Session::new(Some(sock), Client::new(1, 2));
        s.opts = ConnectOpts {
            name: "t".into(),
            home: Some(home.into()),
            allow_download: allow,
            www_download: false,
            ..ConnectOpts::default()
        };
        gamestate_on(&mut s, si);
        s
    }

    fn gamestate_on(s: &mut Cod2Session, si: &str) {
        let gs = vcod_cod2::net::Gamestate2 {
            server_command_sequence: 0,
            configstrings: [(1u16, si.to_string())].into_iter().collect(),
            baselines: Default::default(),
            client_num: 0,
            checksum_feed: 0,
        };
        s.view.configstrings = vcod_cod2::net::ConfigStrings::from_gamestate(&gs);
        s.view.gamestates = 1;
        s.on_gamestate();
    }

    /// Each gamestate after `donedl` names another iwd.
    #[test]
    fn a_join_takes_64_files_and_the_world_starts_it_anew() {
        use vcod_cod2::net::download::DownloadMsg;
        let home = tempfile::tempdir().unwrap();
        let mut s = session_on("", home.path(), true);
        let round = |s: &mut Cod2Session, i: usize| {
            let name = format!("f{i}");
            // The checksum is of the entries' contents alone.
            let entry = [("a.txt", name.as_bytes())];
            let iwd = vcod_common::testing::pk3_with(&entry);
            let sum = write_iwd(&home.path().join("sum.iwd"), &entry);
            let si = format!("\\sv_referencedIwds\\{sum}\\sv_referencedIwdNames\\main/{name}");
            gamestate_on(s, &si);
            for (block, data) in [(0, iwd.clone()), (1, Vec::new())] {
                let size = (block == 0).then_some(iwd.len() as i32);
                s.download_message(&DownloadMsg::Block { block, size, data });
            }
            s.client.reliable_acknowledge = s.client.reliable_sequence;
            let landed = home.path().join(format!("main/{name}.iwd")).is_file();
            assert_eq!(landed, s.dropped.is_none(), "{name}");
            s.dropped.clone()
        };
        for i in 0..60 {
            assert_eq!(round(&mut s, i), None);
        }
        gamestate_on(&mut s, "");
        s.view.snap = Some(snapshot(0, 0));
        s.fly(&mut FlyCamera::new(Vec3::ZERO, 0.0), &Pk3Fs::empty());
        for i in 60..124 {
            assert_eq!(round(&mut s, i), None, "60 files, the world, then more");
        }
        let why = round(&mut s, 124).expect("a 65th file");
        assert!(why.contains("main/f124.iwd") && why.contains("64 files and 4 GiB"));
        assert!(!home.path().join("main/f124.iwd.tmp").exists());
    }

    fn write_iwd(path: &Path, entries: &[(&str, &[u8])]) -> i32 {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, vcod_common::testing::pk3_with(entries)).unwrap();
        vcod_common::pak_checksum::pak_checksums(path, 0)
            .unwrap()
            .checksum
    }

    /// `CL_InitDownloads`: the held iwd and the stock one are passed over.
    #[test]
    fn a_gamestate_downloads_what_the_homepath_lacks_before_the_map() {
        let home = tempfile::tempdir().unwrap();
        let held = write_iwd(&home.path().join("main/held.iwd"), &[("a.txt", b"a")]);
        let si = format!(
            "\\fs_game\\veteran\\sv_referencedIwds\\{held} 5 6 \\sv_referencedIwdNames\\main/held main/iw_03 veteran/rt"
        );
        let s = session_on(&si, home.path(), true);
        assert_eq!(s.fs_game(), Some("veteran"));
        assert!(!s.settled());
        let seq = s.client.reliable_sequence;
        assert_eq!(s.client.reliable_command(seq), b"download veteran/rt.iwd");
        assert!(home.path().join("veteran").is_dir());

        let s = session_on(&si, home.path(), false);
        assert!(s.settled());

        // An install that may not be written to, and names that would leave its home folder.
        let own = tempfile::tempdir().unwrap();
        let files = Home::new(home.path(), Some(&own.path().join("own")));
        let before = std::fs::read_dir(home.path()).unwrap().count();
        let si = format!(
            "\\fs_game\\mod\\sv_referencedIwds\\{held} 5 6 7 8 \\sv_referencedIwdNames\\main/held mod/../../x \
             ../x /x mod/new"
        );
        let s = session_on(&si, files, true);
        let seq = s.client.reliable_sequence;
        assert_eq!(s.client.reliable_command(seq), b"download mod/new.iwd");
        assert!(own.path().join("own/mod/new.iwd.tmp").is_file());
        assert_eq!(std::fs::read_dir(own.path()).unwrap().count(), 1);
        assert_eq!(std::fs::read_dir(home.path()).unwrap().count(), before);
    }

    /// cod2-protocol.md 18.4.2.
    #[test]
    fn the_packet_gap_follows_the_connection_state() {
        let home = tempfile::tempdir().unwrap();
        let si = "\\fs_game\\veteran\\sv_referencedIwds\\5 \\sv_referencedIwdNames\\veteran/rt";
        let mut s = session_on(si, home.path(), true);
        assert_eq!(s.packet_wait(), Duration::from_millis(50));
        s.download_events(vec![DownloadEvent::Command("donedl".into())]);
        assert_eq!(s.packet_wait(), Duration::from_millis(1000));
        // The gamestate `donedl` brings, the file no longer asked for.
        s.opts.allow_download = false;
        s.on_gamestate();
        assert_eq!(s.packet_wait(), Duration::ZERO, "a LAN server");
        s.sock = None;
        assert_eq!(s.packet_wait(), Duration::from_millis(33));
        // `cl_maxpackets`, clamped as retail registers it.
        for (rate, ms) in [(100, 10), (1000, 10), (1, 100)] {
            s.set_packet_rates(1, rate);
            assert_eq!(s.packet_wait(), Duration::from_millis(ms), "{rate}");
        }

        let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        let me = sock.local_addr().unwrap();
        s.sock = UdpTransport::from_socket(sock, vcod_common::net::lan::is_lan_cod2).ok();
        UdpSocket::bind("127.0.0.1:0")
            .unwrap()
            .send_to(b"\xff\xff\xff\xffloadingnewmap\nmp_toujane\ntdm", me)
            .unwrap();
        std::thread::sleep(Duration::from_millis(20));
        s.poll(None);
        assert_eq!(s.packet_wait(), Duration::from_millis(1000));
        let sent = s.level.sent.len();
        s.send_move(None, 0, 0, 0).unwrap();
        assert_eq!(s.level.sent.len(), sent, "no cmd in CA_CONNECTED");
        s.on_gamestate();
        assert!(s.settled());

        // `cl_packetdup`: how many packets' cmds go again, five at most.
        for (dup, kept) in [(3, 3), (9, 5), (0, 0)] {
            s.set_packet_rates(dup, 100);
            for _ in 0..8 {
                s.last_packet = clock_now() - Duration::from_secs(2);
                s.send_move(None, 0, 0, 0).unwrap();
            }
            assert_eq!(s.level.dup.len(), kept, "cl_packetdup {dup}");
        }
    }

    #[test]
    fn the_search_path_reopens_over_the_mod_and_its_download() {
        let home = tempfile::tempdir().unwrap();
        write_iwd(&home.path().join("main/iw_00.iwd"), &[("a.txt", b"a")]);
        let none = ServerPaks::default();
        let fs = open_search(&home.path().into(), None, &none).unwrap();
        assert!(fs.read("maps/mp/mp_dltest.d3dbsp").is_none());

        let mut s = session_on("\\sv_pure\\0", home.path(), true);
        assert!(!s.take_reopen(&fs, None));
        assert!(s.take_reopen(&fs, Some("veteran")));
        s.fs_game = Some("Veteran".into());
        assert!(!s.take_reopen(&fs, Some("veteran")));
        s.fs_game = Some("mods/vet".into());
        assert!(s.take_reopen(&fs, Some("vet")));
        let rt = home.path().join("mods/vet/rt.iwd");
        write_iwd(&rt, &[("maps/mp/mp_dltest.d3dbsp", b"IBSP")]);
        s.got.paths.push(rt);
        assert!(s.take_reopen(&fs, Some("mods/vet")));
        assert!(!s.take_reopen(&fs, Some("mods/vet")));

        let fs = open_search(&home.path().into(), s.fs_game(), &none).unwrap();
        assert_eq!(fs.dirs()[1].game, "mods/vet");
        assert_eq!(
            fs.read("maps/mp/mp_dltest.d3dbsp").as_deref(),
            Some(&b"IBSP"[..])
        );

        write_iwd(&home.path().join("main/z.iwd"), &[("b.txt", b"old")]);
        let new = home.path().join("main/z.0000beef.iwd");
        let new = write_iwd(&new, &[("b.txt", b"new")]);
        let fs = open_search(&home.path().into(), None, &none).unwrap();
        let mut s = session_on(&format!("\\sv_referencedIwds\\{new}"), home.path(), true);
        assert!(s.take_reopen(&fs, None), "the server's copy");
        let fs = open_search(&home.path().into(), None, &s.server_paks()).unwrap();
        assert_eq!(fs.read("b.txt").as_deref(), Some(&b"new"[..]));
        let next = format!("\\sv_referencedIwds\\{new} 5");
        let mut s = session_on(&next, home.path(), true);
        assert!(!s.take_reopen(&fs, None), "another level's list");
    }

    /// Two mods with one weapon list.
    #[test]
    fn another_search_path_brings_its_own_weapon_files() {
        let mut s = session(None);
        let slot = vcod_cod2::net::protocol::CS_WEAPONS;
        let line = format!("d {slot} kar98k_mp");
        s.view.configstrings.apply_command(line.as_bytes());
        let mut clip_size = |size: i32| {
            let mut fs = Pk3Fs::empty();
            let file = format!("WEAPONFILE\\clipSize\\{size}");
            fs.overlay("weapons/mp/kar98k_mp", file.into_bytes());
            s.fly(&mut FlyCamera::new(Vec3::ZERO, 0.0), &fs);
            s.weapons().get(1).unwrap().params.clip_size
        };
        assert_eq!([clip_size(5), clip_size(30)], [5, 30]);
    }

    /// The updated file lands beside the old iwd; a pure path leaves the mod's loose files off.
    #[test]
    fn cod2_live_an_updated_mod_iwd_wins_over_the_old_one() {
        use vcod_server::cod2::{Cod2Config, Cod2Server};
        let Some(stock) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let install = vcod_common::testing::home_of(&stock);
        let home = tempfile::tempdir().unwrap();
        // A folder of its own: the list of downloads lands in it.
        crate::harness::link_stock_iwds(install.install(), home.path());
        for (version, pure) in [("0", "0"), ("1", "0"), ("1", "1")] {
            let base = tempfile::tempdir().unwrap();
            crate::harness::link_stock_iwds(install.install(), base.path());
            let game = base.path().join("mods/test");
            write_iwd(
                &game.join("z_test.iwd"),
                &[
                    ("vcod/f.txt", version.as_bytes()),
                    ("ui_mp/ingame.txt", b"{ loadMenu { \"ui_mp/z.menu\" } }"),
                    ("ui_mp/z.menu", b"{ menuDef { name \"sent\" } }"),
                ],
            );
            let fs = Pk3Fs::open_iwd(&base.path().join("main"), Some(&game)).unwrap();
            let mut sv = Cod2Server::new(
                Cod2Config {
                    map: "mp_toujane".into(),
                    gametype: "dm".into(),
                    hostname: "mod".into(),
                    max_clients: 4,
                    gametype_script: None,
                },
                7,
                Instant::now(),
            );
            sv.exec_default_cfg(&fs);
            sv.set_cvar("sv_pure", pure);
            sv.set_cvar("fs_game", "mods/test");
            sv.set_cvar("fs_basepath", &base.path().to_string_lossy());
            sv.load(Some(std::rc::Rc::new(fs))).unwrap();
            let root = home.path().to_path_buf();
            let client = move |addr: std::net::SocketAddr| {
                let fs = open_search(&(&root).into(), None, &ServerPaks::default()).unwrap();
                let opts = ConnectOpts {
                    name: "joiner".into(),
                    home: Some((&root).into()),
                    allow_download: true,
                    www_download: false,
                    ..ConnectOpts::default()
                };
                let s = Cod2Session::connect(&addr.to_string(), &opts, Duration::from_secs(60))
                    .unwrap();
                let mut app = crate::tests::bare_app_on(fs);
                (app.home, app.mod_dir) = ((&root).into(), "main".into());
                std::fs::write(root.join("mods/test/loose.txt"), "").unwrap();
                let client = crate::cod2_client::Cod2Client::new(Some(Box::new(s).pump()));
                app.session = crate::session::Session::Cod2(Box::new(client));
                app.session.finish_pump();
                app.reopen_cod2_fs().unwrap();
                let read = app.fs.read("vcod/f.txt");
                let loose = app.fs.contains("loose.txt");
                assert!(app.ui.has_menu("sent"), "the server's list menus");
                app.leave_fs_game();
                assert!(app.fs.contains("vcod/f.txt"), "the server's mod stays");
                assert!(!app.ui.has_menu("sent"), "but not its menus");
                (read, loose)
            };
            let (read, loose) = crate::harness::run_held(&mut sv, client, |_, _, _| true);
            let case = format!("version {version}, sv_pure {pure}");
            assert_eq!(read.as_deref(), Some(version.as_bytes()), "{case}");
            assert_eq!(loose, pure == "0", "{case}");
        }
    }

    /// `sv_wwwDlDisconnected` (`CL_ParseWWWDownload`, Mac 0x1d57c8): `bbl8r`, then a new join
    /// once the file landed.
    #[test]
    fn cod2_live_a_disconnected_download_rejoins() {
        use std::io::{Read, Write};
        use vcod_server::cod2::{Cod2Config, Cod2Server};
        let Some(stock) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let install = vcod_common::testing::home_of(&stock);
        let base = tempfile::tempdir().unwrap();
        crate::harness::link_stock_iwds(install.install(), base.path());
        let game = base.path().join("mods/test");
        write_iwd(&game.join("z_test.iwd"), &[("vcod/f.txt", b"1")]);
        let body = std::fs::read(game.join("z_test.iwd")).unwrap();
        let web = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", web.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut c, _) = web.accept().unwrap();
            let _ = c.read(&mut [0u8; 1024]).unwrap();
            let head = format!("HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n", body.len());
            c.write_all(head.as_bytes()).unwrap();
            c.write_all(&body).unwrap();
        });
        let fs = Pk3Fs::open_iwd(&base.path().join("main"), Some(&game)).unwrap();
        let mut sv = Cod2Server::new(
            Cod2Config {
                map: "mp_toujane".into(),
                gametype: "dm".into(),
                hostname: "www".into(),
                max_clients: 4,
                gametype_script: None,
            },
            7,
            Instant::now(),
        );
        sv.exec_default_cfg(&fs);
        for (name, value) in [
            ("fs_game", "mods/test"),
            ("sv_wwwDownload", "1"),
            ("sv_wwwDlDisconnected", "1"),
            ("sv_wwwBaseURL", &url),
        ] {
            sv.set_cvar(name, value);
        }
        sv.set_cvar("fs_basepath", &base.path().to_string_lossy());
        sv.load(Some(std::rc::Rc::new(fs))).unwrap();
        let home = tempfile::tempdir().unwrap();
        let root = home.path().to_path_buf();
        let client = move |addr: std::net::SocketAddr| {
            let opts = ConnectOpts {
                name: "joiner".into(),
                home: Some((&root).into()),
                ..ConnectOpts::default()
            };
            let mut s =
                Cod2Session::connect(&addr.to_string(), &opts, Duration::from_secs(60)).unwrap();
            let got = (s.gamestates(), s.take_fetched());
            s.disconnect();
            got
        };
        let (gamestates, fetched) = crate::harness::run_held(&mut sv, client, |_, _, _| true);
        assert_eq!(fetched, [home.path().join("mods/test/z_test.iwd")]);
        assert_eq!(gamestates, 1, "a new join's own, none after a `donedl`");
    }

    /// The same mid-game: the front end joins the server again.
    #[test]
    fn a_disconnected_download_in_a_game_reconnects() {
        let mut app = crate::tests::bare_app(vcod_common::game::Game::Cod2);
        let mut s = session(None);
        s.left = true;
        let client = crate::cod2_client::Cod2Client::new(None);
        app.session = crate::session::Session::Cod2(Box::new(client));
        app.session.cod2_mut().unwrap().session = Some(Box::new(s));
        app.connect_addr = Some("127.0.0.1:1".into());
        app.cod2_level().unwrap();
        assert!(app.session.busy(), "no new connect");
    }

    #[test]
    fn a_poll_reads_a_bounded_number_of_datagrams() {
        let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        let me = sock.local_addr().unwrap();
        let mut s = Cod2Session::new(Some(sock), Client::new(1, 2));
        let flood = UdpSocket::bind("127.0.0.1:0").unwrap();
        for _ in 0..50 {
            flood.send_to(b"x", me).unwrap();
        }
        vcod_common::testing::loopback_delivered();
        s.poll_at_most(None, 8);
        let mut buf = [0u8; 16];
        let left = std::iter::from_fn(|| s.sock.as_mut().unwrap().try_recv(&mut buf)).count();
        assert_eq!(left, 42);
    }

    fn session(join: Option<Join>) -> Cod2Session {
        let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        let mut s = Cod2Session::new(Some(sock), Client::new(1, 2));
        s.join = join;
        s.client.set_systeminfo("\\sv_pure\\1\\sv_serverid\\32");
        let gs = vcod_cod2::net::Gamestate2 {
            server_command_sequence: 0,
            configstrings: Default::default(),
            baselines: Default::default(),
            client_num: 0,
            checksum_feed: 0,
        };
        s.view.configstrings = vcod_cod2::net::ConfigStrings::from_gamestate(&gs);
        for (slot, menu) in [
            (1247, "team_americangerman"),
            (1248, "weapon_american"),
            (1250, "serverinfo_dm"),
        ] {
            s.view
                .configstrings
                .apply_command(format!("d {slot} {menu}").as_bytes());
        }
        s
    }

    fn allies(weapon: Option<&str>) -> Option<Join> {
        Some(Join {
            team: "allies".into(),
            weapon: weapon.map(Into::into),
        })
    }

    fn snapshot(pm_flags: i32, eflags: i32) -> SnapshotView {
        SnapshotView {
            message_num: 1,
            server_time: Msec::from_raw(1000),
            snap_flags: 0,
            ps: PlayerView {
                pm_flags,
                eflags,
                ..PlayerView::new(&vcod_cod2::net::PlayerState2::default(), 0)
            },
            entities: Vec::new(),
            clients: Vec::new(),
        }
    }

    pub(crate) fn app_in_match() -> crate::App {
        let mut s = session(None);
        s.view.snap = Some(snapshot(0, 0));
        let mut app = crate::tests::bare_app(vcod_common::game::Game::Cod2);
        let client = crate::cod2_client::Cod2Client::new(Some(Box::new(s).pump()));
        app.session = crate::session::Session::Cod2(Box::new(client));
        app.session.finish_pump();
        app
    }

    /// Mac 0x1405ce, CoD2MP_s.exe 0x40ac89.
    #[test]
    fn a_console_line_without_a_slash_is_chat_in_a_match() {
        crate::tests::console_lines_are_chat(&mut app_in_match());
    }

    /// `CL_CreateCmd`, Mac 0x189f0e.
    #[test]
    fn the_cmd_carries_the_view_kick() {
        let mut s = session(None);
        s.view.snap = Some(snapshot(0, 0));
        let still = s.play_cmd(1000, [10.0, 20.0]);
        assert_eq!(
            still.angles,
            [angle_to_short(10.0), angle_to_short(20.0), 0]
        );
        s.level.life.recoil = crate::play::cod2_recoil::kicked();
        let kick = s.level.life.recoil.view_kick();
        assert!(kick[0] < -0.5, "the view kicked up, {kick:?}");
        let cmd = s.play_cmd(1000, [10.0, 20.0]);
        assert_eq!(
            cmd.angles,
            [
                angle_to_short(10.0 + kick[0]),
                angle_to_short(20.0 + kick[1]),
                angle_to_short(kick[2]),
            ]
        );
    }

    /// `CL_AdjustAngles`, `CL_KeyMove`, `CL_MouseMove` and `IN_MLookUp` (Mac 0x1895bc, 0x18996e,
    /// 0x18908e, 0x18957e), from the bind to the cmd.
    #[test]
    fn the_turn_keys_and_the_mouse_steer_the_cmd() {
        use crate::Mode;
        let mut app = app_in_match();
        app.mode = Mode::Session(FlyCamera::new(Vec3::ZERO, 0.0));
        app.grabbed = true;
        for bind in [
            "K +left",
            "L +lookdown",
            "S +strafe",
            "M +mlook",
            "Z +speed",
        ] {
            app.shell.execute(&format!("bind {bind}"));
        }
        let press = |app: &mut crate::App, key: &str, down: bool| {
            for e in app.shell.key_event(key, down) {
                assert!(app.session_effect(&e), "{key}: {e:?}");
            }
        };
        fn sess(app: &mut crate::App) -> &mut Cod2Session {
            let crate::session::Session::Cod2(c) = &mut app.session else {
                unreachable!()
            };
            c.session.as_deref_mut().unwrap()
        }
        // A 200 ms frame's cmd: pitch and yaw in degrees, the moves.
        let frame = |app: &mut crate::App, mouse: (f32, f32)| {
            app.mouse.add(mouse.0, mouse.1);
            app.last_frame = Instant::now() - Duration::from_secs(1);
            app.mouse_frame();
            let Mode::Session(cam) = &app.mode else {
                unreachable!()
            };
            let view = [-cam.pitch.to_degrees(), cam.yaw.to_degrees()];
            let c = sess(app).play_cmd(1000, view);
            sess(app).keep(c);
            let deg = |a: i32| (a as u16 as i16 as f32 * 360.0 / 65536.0).round();
            let moves = (c.forward_move, c.right_move);
            ([deg(c.angles[0]), deg(c.angles[1])], moves)
        };
        press(&mut app, "K", true);
        press(&mut app, "L", true);
        assert_eq!(frame(&mut app, (0.0, 0.0)), ([28.0, 28.0], (0, 0)));
        press(&mut app, "L", false);
        press(&mut app, "Z", true);
        assert_eq!(frame(&mut app, (0.0, 0.0)).0, [28.0, 70.0], "+speed");
        press(&mut app, "Z", false);
        press(&mut app, "S", true);
        let (view, moves) = frame(&mut app, (100.0, 20.0));
        assert_eq!((view, moves), ([28.0, 70.0], (-25, -2)), "+strafe");
        press(&mut app, "K", false);
        let (_, moves) = frame(&mut app, (0.0, 0.0));
        assert_eq!(moves, (0, 0), "the mouse's counts are one cmd's");
        press(&mut app, "S", false);

        app.shell.execute("cl_freelook 0");
        let (view, moves) = frame(&mut app, (0.0, 20.0));
        assert_eq!((view, moves), ([28.0, 70.0], (-25, 0)), "cl_freelook 0");
        press(&mut app, "M", true);
        let (view, moves) = frame(&mut app, (0.0, 100.0));
        assert_eq!((view, moves), ([39.0, 70.0], (0, 0)), "+mlook");
        press(&mut app, "M", false);
        assert_eq!(frame(&mut app, (0.0, 0.0)).0, [0.0, 70.0], "-mlook");

        sess(&mut app).view.snap = Some(snapshot(vcod_cod2::net::flags::PMF_FROZEN, 0));
        assert_eq!(frame(&mut app, (100.0, 20.0)), ([0.0, 70.0], (0, 0)));
        press(&mut app, "K", true);
        let (view, _) = frame(&mut app, (0.0, 0.0));
        assert_eq!(view, [0.0, 98.0], "a frozen player's keys still turn");
        press(&mut app, "K", false);
        for (eflags, yaw, why) in [(0, 87.0, "on foot"), (EF_TURRET_STANCE, 81.0, "mounted")] {
            sess(&mut app).view.snap = Some(snapshot(0, eflags));
            app.look_zoom.1 = app.session.cod2().unwrap().mounted();
            assert_eq!(frame(&mut app, (100.0, 0.0)).0[1], yaw, "{why}");
        }
    }

    #[test]
    fn a_join_answers_the_stock_menus_in_turn() {
        let mut s = session(allies(None));
        let seq = s.client.reliable_sequence;
        // serverinfo, team, weapon: the order _menus.gsc opens them in.
        for t in [&b"t 4"[..], b"t 1", b"t 2"] {
            s.server_command(t);
        }
        assert_eq!(s.stats.menu_replies, 3);
        assert_eq!(s.client.reliable_sequence, seq + 3);
        // A menu no join answers (quick chat) is left alone.
        s.view.configstrings.apply_command(b"d 1253 quickcommands");
        s.server_command(b"t 7");
        assert_eq!(s.stats.menu_replies, 3);
    }

    /// `vcod-cod2`'s `pickup/carentan-swap.txt`: a kar98k (4) in hand beside a thompson (5), the
    /// press takes an mp40 (6). The snapshot that carries `a 6` has the hand empty.
    #[test]
    fn the_swaps_a_selects_the_new_weapon() {
        use vcod_cod2::net::delta::field_index;
        use vcod_cod2::net::fields::PLAYER_STATE_FIELDS;
        let ps = |weapon: u32, held: u32, slots: u32| {
            let mut p = vcod_cod2::net::PlayerState2::default();
            let mut set = |n: &str, v: u32| p.f[field_index(&PLAYER_STATE_FIELDS, n)] = v;
            set("weapon", weapon);
            set("weapons[0]", held);
            set("weaponslots[0]", slots);
            p.stats[5] = 1;
            p
        };
        let mut s = session(None);
        s.input.sync(&ps(4, 0x30, 0x50400));
        assert_eq!(s.input.weapons().0, 4);
        s.server_command(b"a 6");
        s.input.sync(&ps(0, 0x60, 0x50600));
        assert_eq!(s.input.weapons().0, 6);
        s.input.sync(&ps(6, 0x60, 0x50600));
        assert_eq!(s.input.weapons().0, 6);
    }

    /// `CG_OutOfAmmoChange` (cod2-protocol.md 4.2).
    #[test]
    fn a_click_on_an_empty_gun_asks_for_a_loaded_one() {
        use vcod_cod2::net::PlayerState2;
        use vcod_cod2::net::delta::field_index;
        use vcod_cod2::net::fields::PLAYER_STATE_FIELDS;
        let file = |name: &'static str| {
            let class = if name == "frag" {
                "grenade\\offhandClass\\Frag Grenade"
            } else {
                "rifle"
            };
            let slot = if name == "frag" { "none" } else { "primary" };
            let keys = format!(
                "\\weaponClass\\{class}\\weaponSlot\\{slot}\\ammoName\\{name}\\clipName\\{name}"
            );
            (name, keys)
        };
        let files = ["frag", "rifle", "pistol"].map(file);
        let files: Vec<(&str, &str)> = files.iter().map(|(n, k)| (*n, k.as_str())).collect();
        // Our weapon and the weapons held, then the rounds of the frag, the rifle and the pistol.
        let pick = |held: u32, rounds: [i32; 3], entity: u32| {
            let mut s = session(None);
            *s.level.weapons.of(&Pk3Fs::empty()) = crate::play::cod2_weapons::tests::level(&files);
            let mut ps = PlayerState2::default();
            let mut set = |n: &str, v: u32| ps.f[field_index(&PLAYER_STATE_FIELDS, n)] = v;
            set("pm_flags", vcod_cod2::net::flags::PMF_OWN_VIEW as u32);
            set("weapon", 2);
            set("weapons[0]", held);
            set("weaponslots[0]", 2 << 8 | 3 << 16);
            for (def, n) in s.level.weapons.params().iter().flatten().zip(rounds) {
                ps.ammo[def.ammo_index] = n;
            }
            s.input.sync(&ps);
            s.view.snap = Some(SnapshotView {
                message_num: 1,
                server_time: Msec::from_raw(1000),
                snap_flags: 0,
                ps: PlayerView::new(&ps, 0),
                entities: Vec::new(),
                clients: Vec::new(),
            });
            s.level.predicted_events.push(Event2 {
                event: EV_NOAMMO,
                ..crate::play::cod2_recoil::tests::shot(entity)
            });
            s.take_events();
            s.input.weapons().0
        };
        assert_eq!(pick(0b1110, [1, 0, 7], 0), 3);
        assert_eq!(pick(0b1110, [1, 0, 7], 4), 2, "another player's click");
        assert_eq!(pick(0b1110, [1, 0, 0], 0), 2, "nothing loaded but a frag");
        assert_eq!(
            pick(0b1010, [1, 0, 7], 0),
            3,
            "a spent rocket launcher, taken"
        );
    }

    #[test]
    fn a_chat_line_routes_to_say() {
        assert_eq!(
            chat_command(false, "hi all").as_deref(),
            Some("say \"hi all\"")
        );
        assert_eq!(
            chat_command(true, "go b").as_deref(),
            Some("say_team \"go b\"")
        );
        assert_eq!(chat_command(false, ""), None);
        let mut s = session(None);
        let seq = s.client.reliable_sequence;
        s.send_command(&chat_command(false, "hi all").unwrap());
        assert_eq!(s.client.reliable_sequence, seq + 1);
    }

    #[test]
    fn chat_and_game_message_commands_are_kept() {
        let mut s = session(None);
        s.server_command("h \"\u{15}p1^7: ^7hello there\"".as_bytes());
        s.server_command("i \"\u{15}(\u{14}GAME_ALLIES\u{15})p2^7: ^5go\"".as_bytes());
        s.server_command(b"b 0 0 0");
        assert_eq!(
            s.take_chat(),
            vec![
                (false, "\u{15}p1^7: ^7hello there".to_string()),
                (
                    true,
                    "\u{15}(\u{14}GAME_ALLIES\u{15})p2^7: ^5go".to_string()
                ),
            ]
        );
        assert!(s.take_chat().is_empty());

        s.server_command(b"f \"MP_JOINED\x15p1^7\"");
        s.server_command(b"g \"round\"");
        let messages = [(false, "MP_JOINED\u{15}p1^7"), (true, "round")];
        assert_eq!(
            s.take_game_messages(),
            messages.map(|(bold, line)| (bold, line.to_string()))
        );
    }

    #[test]
    fn a_menu_answered_once_goes_to_the_player_next_time() {
        let mut s = session(allies(None));
        s.server_command(b"t 2");
        assert_eq!(s.stats.menu_replies, 1);
        assert!(s.take_menu_commands().is_empty());
        s.server_command(b"t 2");
        s.server_command(b"u");
        s.server_command(b"K");
        s.server_command(b"v g_scriptMainMenu \"ingame\"");
        assert_eq!(s.stats.menu_replies, 1);
        assert_eq!(
            s.take_menu_commands(),
            [
                vec!["t".to_string(), "2".into()],
                vec!["u".to_string()],
                vec!["K".to_string()],
                vec!["v".to_string(), "g_scriptMainMenu".into(), "ingame".into()],
            ]
        );
        // A restart rearms the join.
        s.server_command(b"B");
        s.server_command(b"t 2");
        assert_eq!(s.stats.menu_replies, 2);
    }

    #[test]
    fn a_gamestate_leaves_nothing_of_the_last_level() {
        let gamestate = || vcod_cod2::net::Parsed {
            gamestate: true,
            ..Default::default()
        };
        for new_level in [false, true] {
            let mut s = session(None);
            s.server_command(b"b 1 0 0");
            s.server_command(b"o end_music");
            s.server_command(b"v CG_DRAWHUD \"0\"");
            s.server_command(b"B");
            let shot = crate::play::cod2_recoil::tests::shot(0);
            s.level.predicted_events.push(shot);
            if new_level {
                s.on_message(gamestate());
            }
            assert_eq!(s.take_scores().is_none(), new_level, "the scoreboard");
            let sounds = s.take_sound_commands();
            assert_eq!(sounds.is_empty(), new_level, "the music");
            assert_eq!(s.take_events().is_empty(), new_level, "our last shot");
            assert_eq!(s.hud_off(), !new_level, "`cg_drawHud` 0");
        }
        // The mantle anims come with the map, which stays over a `map_restart`.
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let mut s = session(None);
        s.install_world(&fs, "mp_x", Err(anyhow::anyhow!("no map")));
        s.on_message(gamestate());
        assert!(s.rules().mantle_anims.is_some(), "no mantle any more");
    }

    /// `CL_OpenScriptMenu_f`: slots count from 1246.
    #[test]
    fn a_menu_response_names_the_menus_slot() {
        let mut s = session(None);
        let seq = s.client.reliable_sequence;
        s.menu_response("WEAPON_american", "thompson_mp");
        s.menu_response("nosuch", "x");
        assert_eq!(s.client.reliable_sequence, seq + 2);
        let id = s.server_id();
        let sent: Vec<String> = [seq + 1, seq + 2]
            .map(|n| vcod_common::text::latin1(s.client.reliable_command(n)))
            .into();
        assert_eq!(
            sent,
            [format!("mr {id} 2 thompson_mp"), format!("mr {id} -1 x")]
        );
    }

    #[test]
    fn a_spectator_answers_no_menu() {
        let mut s = session(None);
        s.server_command(b"t 1");
        assert_eq!(s.stats.menu_replies, 0);
    }

    #[test]
    fn join_responses() {
        let j = allies(None).unwrap();
        assert_eq!(j.response("serverinfo_sd").as_deref(), Some("close"));
        assert_eq!(j.response("team_britishgerman").as_deref(), Some("allies"));
        assert_eq!(j.response("weapon_german").as_deref(), Some("kar98k_mp"));
        assert_eq!(
            j.response("weapon_russian").as_deref(),
            Some("mosin_nagant_mp")
        );
        assert_eq!(j.response("callvote"), None);
        let j = allies(Some("thompson_mp")).unwrap();
        assert_eq!(
            j.response("weapon_american").as_deref(),
            Some("thompson_mp")
        );
    }

    /// cod2-protocol.md 4.4.
    #[test]
    fn cmds_before_the_first_snapshot_are_stamped_zero() {
        let mut s = session(None);
        s.snap_at = clock_now()
            .checked_sub(Duration::from_millis(700))
            .expect("an instant 700 ms back");
        assert!(s.view.snap.is_none());
        assert_eq!(s.cmd_time(), 0);
        s.view.snap = Some(SnapshotView {
            message_num: 1,
            server_time: Msec::from_raw(40_000),
            snap_flags: 0,
            ps: PlayerView::new(&vcod_cod2::net::PlayerState2::default(), 0),
            entities: Vec::new(),
            clients: Vec::new(),
        });
        s.snap_at = clock_now();
        assert!(s.cmd_time() >= 40_000);
        s.view.snap.as_mut().unwrap().server_time = Msec::MAX;
        s.snap_at = clock_now()
            .checked_sub(Duration::from_millis(700))
            .expect("an instant 700 ms back");
        assert!(s.cmd_time() < 0, "it wraps as retail's");
    }

    #[test]
    fn fast_restart_and_drops() {
        let mut s = session(None);
        s.server_command(b"B");
        assert!(s.take_restart());
        assert!(!s.take_restart());
        s.server_command(b"n");
        assert_eq!(s.stats.restarts, 2);
        // A configstring that only starts with n is no restart.
        s.server_command(b"nx");
        assert_eq!(s.stats.restarts, 2);
        s.server_command(b"w \"EXE_PLAYERKICKED\"");
        assert_eq!(s.dropped.as_deref(), Some("EXE_PLAYERKICKED"));

        let mut s = session(None);
        for i in 1..=128 {
            s.send_command(&format!("say {i}"));
        }
        s.poll(None);
        assert_eq!(s.dropped, None, "the ring holds 128 commands");
        s.send_command("say 129");
        assert_eq!(s.client.reliable_command(1), b"say 1", "an unread command");
        s.poll(None);
        assert_eq!(s.dropped.as_deref(), Some("EXE_ERR_CLIENT_CMD_OVERFLOW"));
        s.disconnect();
        let last = s.client.reliable_command(s.client.reliable_sequence);
        assert_eq!(last, b"disconnect", "the slot is not freed");
    }

    /// cod2-protocol.md 2.2.
    #[test]
    fn an_illegible_server_message_drops_the_session() {
        use vcod_common::net::huffman::Huffman;
        use vcod_common::net::netchan::{NetchanParams, ServerNetchan};
        let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        let me = sock.local_addr().unwrap();
        let mut s = Cod2Session::new(Some(sock), Client::new(1, 2));
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        let mut nc = ServerNetchan::with_params(1, 2, NetchanParams::COD2);
        let h = Huffman::new();
        let mut send = |ops: &[u8]| {
            for p in nc.transmit_eof(0, ops, 7, &h) {
                server.send_to(&p, me).unwrap();
            }
        };
        let poll = |s: &mut Cod2Session, messages: usize, errors: usize| {
            let until = Instant::now() + Duration::from_secs(2);
            while (s.stats.messages, s.stats.parse_errors) < (messages, errors)
                && Instant::now() < until
            {
                s.poll(None);
            }
        };
        send(&[]);
        poll(&mut s, 1, 0);
        assert_eq!((s.stats.messages, s.dropped.as_deref()), (1, None));
        send(&[9]);
        poll(&mut s, 1, 1);
        assert_eq!(s.stats.parse_errors, 1);
        assert_eq!(
            s.dropped.as_deref(),
            Some("CL_ParseServerMessage: Illegible server message 9")
        );
        s.dropped = None;
        for i in 1..=129 {
            s.send_command(&format!("say {i}"));
        }
        send(&[]);
        s.poll(None);
        assert_eq!(
            s.dropped.as_deref(),
            Some("EXE_ERR_CLIENT_CMD_OVERFLOW"),
            "an overflow before a message whose key it wrote over"
        );
    }

    #[test]
    fn a_systeminfo_update_moves_the_server_id() {
        let mut s = session(None);
        assert_eq!(s.client.server_id(), 32);
        s.client.set_systeminfo("\\sv_serverid\\33\\sv_pure\\1");
        assert_eq!(s.client.server_id(), 33);
        // No sv_serverid key: the id stands.
        s.client.set_systeminfo("\\sv_pure\\1");
        assert_eq!(s.client.server_id(), 33);
    }

    #[test]
    fn short_differences_wrap() {
        assert_eq!(short_to_angle(0x4000), 90.0);
        assert_eq!(short_to_angle(-0x4000), -90.0);
        assert_eq!(short_to_angle(0xc000), -90.0);
    }

    #[test]
    fn a_packet_carries_the_last_packets_cmds_again() {
        let mut dup = VecDeque::new();
        assert_eq!(packet_cmds(2, &dup, 2), 2);
        dup.push_back(2);
        assert_eq!(packet_cmds(3, &dup, 5), 5);
        assert_eq!(packet_cmds(3, &dup, 4), 4, "only what is kept");
        dup[0] = 40;
        assert_eq!(packet_cmds(3, &dup, 128), 32);
    }

    /// `CG_CheckTimedMenus` compares the newest two cmds.
    #[test]
    fn a_stance_button_counts_in_the_newest_two_cmds() {
        use crate::play::input::Stance;
        let mut s = session(None);
        s.view.snap = Some(snapshot(0, 0));
        let cmd = |s: &mut Cod2Session, stance: Stance| {
            s.input.keys.stance = stance;
            let c = s.play_cmd(1000, [0.0; 2]);
            s.keep(c);
            s.stance_button()
        };
        assert!(!cmd(&mut s, Stance::Stand));
        assert!(cmd(&mut s, Stance::Crouch));
        assert!(cmd(&mut s, Stance::Stand), "the change back");
        assert!(!cmd(&mut s, Stance::Stand));
        assert!(cmd(&mut s, Stance::Prone));
    }

    #[test]
    fn a_message_too_long_to_go_keeps_its_cmds() {
        let mut s = session(None);
        // 16 KB and more that no acknowledge has come for.
        for i in 0..100u32 {
            let text = |n: u32| char::from(b'!' + (i * 31 + n * n) as u8 % 90);
            s.send_command(&(0..400).map(text).collect::<String>());
        }
        s.keep(s.client.idle_cmd(100));
        let at = s.last_packet;
        assert!(s.send_due().is_err());
        assert_eq!((s.level.pending.len(), s.last_packet), (1, at));
        assert!(s.level.dup.is_empty());

        s.client.reliable_acknowledge = 99;
        s.send_due().unwrap();
        assert_eq!((s.level.pending.len(), s.stats.packets_sent), (0, 1));
        assert_eq!(s.level.dup, [1]);
    }

    /// 0x4c7b26 reads `cg.nextSnap`. Retail's oldest cmd at 3001 is of 1604.
    #[test]
    fn interrupted_reads_the_newer_snapshot() {
        for (first, command_time, want, case) in [
            (1000, 1604, false, "it ran"),
            (1000, 1603, true, "unrun"),
            (1605, 1603, false, "too few cmds"),
        ] {
            let mut s = session(None);
            for t in [0, first] {
                s.keep(s.client.idle_cmd(t));
            }
            for (num, command_time) in [(60, 1500), (61, command_time)] {
                let mut ps = PlayerView::new(&vcod_cod2::net::PlayerState2::default(), 0);
                ps.command_time = Msec::from_raw(command_time);
                let snap = SnapshotView {
                    message_num: num,
                    server_time: Msec::from_raw(num * 50),
                    snap_flags: 0,
                    ps,
                    entities: Vec::new(),
                    clients: Vec::new(),
                };
                s.view.push(snap, (0, 0));
            }
            s.advance_clock();
            s.level.cg_time = Some(3001);
            assert_eq!(s.interrupted(), want, "{case}");
        }
    }

    #[test]
    fn a_userinfo_change_goes_out_once() {
        let mut s = session(None);
        let mut info = vcod_common::net::Userinfo {
            name: "a".into(),
            rate: "25000".into(),
            snaps: "20".into(),
            password: String::new(),
            www_download: "0".into(),
        };
        s.opts = s.opts.clone().with_userinfo(&info);
        let seq = s.client.reliable_sequence;
        s.set_userinfo(&info);
        assert_eq!(s.client.reliable_sequence, seq, "nothing changed");
        info.name = "b;\\\"c".into();
        info.rate = "5000".into();
        s.set_userinfo(&info);
        assert_eq!(s.client.reliable_sequence, seq + 1);
        assert_eq!(
            s.client.reliable_command(seq + 1),
            b"userinfo \"\\name\\bc\\rate\\5000\\snaps\\20\\cl_punkbuster\\0\\cl_voice\\1\\cl_wwwDownload\\0\""
        );
        // One byte a letter; 0x92 goes as the server's reader keeps it.
        info.name = "J\u{f6}rg\u{92}s".into();
        s.set_userinfo(&info);
        let sent = s.client.reliable_command(seq + 2);
        assert!(
            sent.starts_with(b"userinfo \"\\name\\J\xf6rg's\\"),
            "{sent:?}"
        );
    }
}
