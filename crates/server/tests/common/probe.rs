use std::rc::Rc;
use std::time::Duration;
use vcod_common::net::NetClient;
use vcod_common::net::msg::UserCmd;

use super::*;

/// What `--probe-uo-weapon hold` sends (`vehicle_probe.rs`): a cmd every 16 ms, the first view
/// held and rebased on the newest `delta_angles`, so a frame's first cmd aims along what a gsc
/// `setPlayerAngles` left (coduo-vehicles.md 13). `aim` sends the newest snapshot's view.
#[derive(Default)]
pub struct ProbeHold {
    /// The held view, degrees; `None` until [`ProbeHold::cmds`] is first
    /// asked once spawned and not following.
    pub base: Option<[f32; 3]>,
    /// The last cmd's `serverTime`.
    pub last: i32,
    /// `--probe-vehicle`'s steps before the use tap: each cmd takes the
    /// newest snapshot's view instead of a held one.
    pub follow: bool,
    /// The forward key the cmds hold.
    pub forward: i8,
    /// `--probe-uo-weapon aim`: every cmd at the newest snapshot's view.
    pub aim: bool,
    /// Cmds 16, 16 and 18 ms apart, the last on a frame's time and sent after that frame
    /// has run, as the net probe's in the captures that log them: a drop's prone body is
    /// the one its last airborne cmd starts at (cod15-movement.md 4).
    pub framed: bool,
    /// Cmds on a 60 Hz grid of the server's clock, as the net probe's loop sends them: the
    /// thompson's 85 ms then fires every sixth one, 100 ms apart, which lets the 1.5 and UO
    /// gun kick settle between rounds (cod15-movement.md 6).
    pub sixty: bool,
    /// The `serverTime`s of a capture's `CMDS` lines, sorted: under
    /// [`ProbeHold::framed`] a frame's cmds are those in the 50 ms from its
    /// time. Where a drop lands rides their split (cod11-combat.md 3.6).
    pub times: Vec<i32>,
    /// Each captured snapshot's time and `commandTime` (`ct=`, sorted): under
    /// [`ProbeHold::framed`] a snapshot's cmds are those past its `commandTime` up to the
    /// next one's, in place of the 50 ms from its time (cod11-combat.md 15.1.1).
    pub ran: Vec<(i32, i32)>,
    /// The newest snapshot's time, view and `delta_angles` at the last
    /// [`ProbeHold::cmds`], and the one's before it: a cmd stamped before the
    /// newest went out on the older one.
    pub seen: [Option<SeenSnap>; 2],
}

/// `--probe-cmd-ms`'s default.
pub const PROBE_CMD_MS: i32 = 16;

impl ProbeHold {
    /// The cmds of one 50 ms frame, up to a frame past the newest
    /// snapshot's time, with `buttons` held.
    pub fn cmds(&mut self, cl: &NetClient<ClientEnd>, buttons: u8) -> Vec<UserCmd> {
        let p = cl.protocol();
        let Some(s) = cl.snapshots().newest() else {
            return Vec::new();
        };
        let v = match self.aim {
            true => s.ps.viewangles(p),
            false => *self.base.get_or_insert_with(|| s.ps.viewangles(p)),
        };
        let da =
            ["delta_angles[0]", "delta_angles[1]", "delta_angles[2]"].map(|n| s.ps.field_i32(p, n));
        let mut t = self.last.max(s.server_time.raw() - FRAME_MS as i32);
        let mut times = Vec::new();
        if self.framed {
            let f = s.server_time.raw();
            // The `commandTime` of the newest snapshot at or before `t`: a stall that kept
            // snapshots off the client kept its cmds off the server too.
            let ct = |t: i32| {
                let last = self.ran.last()?.0;
                let i = self.ran.partition_point(|e| e.0 <= t);
                (i > 0 && t <= last).then(|| self.ran[i - 1].1)
            };
            // A snapshot pair retail logged sends what retail ran between
            // the two, none included.
            let ran = ct(f).zip(ct(f + FRAME_MS as i32));
            let captured = match ran {
                Some((lo, hi)) => {
                    let lo = self.times.partition_point(|&c| c <= lo);
                    let hi = self.times.partition_point(|&c| c <= hi);
                    &self.times[lo..hi.max(lo)]
                }
                None => {
                    let lo = self.times.partition_point(|&c| c < f);
                    let hi = self.times.partition_point(|&c| c < (f + FRAME_MS as i32));
                    &self.times[lo..hi]
                }
            };
            if captured.is_empty() && ran.is_none() {
                times.extend([f, f + 16, f + 32].into_iter().filter(|&c| c > t));
            } else {
                // Cmds a stall held back go out late, older than a frame.
                if ran.is_some() {
                    t = self.last;
                }
                times.extend(captured.iter().copied().filter(|&c| c > t));
            }
        } else {
            let next = |t: i32| match self.sixty {
                true => {
                    let tick = |k: i32| (50 * k).div_euclid(3);
                    let mut k = (3 * t).div_euclid(50);
                    while tick(k) <= t {
                        k += 1;
                    }
                    tick(k)
                }
                false => t + PROBE_CMD_MS,
            };
            while next(t) <= (s.server_time.raw() + FRAME_MS as i32) {
                t = next(t);
                times.push(t);
            }
        }
        // A cmd stamped before the newest snapshot's time went out on the
        // snapshot before it, its view and `delta_angles`.
        if self.seen[0].is_none_or(|(st, _, _)| st != s.server_time.raw()) {
            self.seen = [Some((s.server_time.raw(), v, da)), self.seen[0]];
        }
        let mut out = Vec::new();
        for &t in &times {
            let (v, da) = match self.seen[1] {
                Some((_, ov, oda)) if !self.ran.is_empty() && t < s.server_time.raw() => (ov, oda),
                _ => (v, da),
            };
            out.push(UserCmd {
                server_time: t,
                angles: std::array::from_fn(|i| {
                    ((v[i] * 65536.0 / 360.0).round() as i32 - da[i]) & 0xffff
                }),
                buttons,
                weapon: s.ps.field_i32(p, "weapon") as u8,
                forward: self.forward,
                ..UserCmd::default()
            });
        }
        self.last = times.last().copied().unwrap_or(t);
        out
    }
}

/// How long after its connect a client's first snapshot lands on ours.
pub const FIRST_SNAP_AFTER_JOIN_MS: i64 = 400;

/// How much longer our join takes on `p`'s wire than on 1.1's: the `late_ms` a gate guesses.
pub fn join_guess(p: &vcod_common::net::protocol::Cod1Wire) -> i64 {
    match p.transport.version {
        1 => 0,
        6 => 150,
        _ => 300,
    }
}

/// `run` at `guess`. A run that finds ours off retail's clock gives up with the right value
/// as `Err` and gets one more run, at that.
pub fn aligned<L: Copy + std::fmt::Debug, T>(guess: L, run: impl Fn(L) -> Result<T, L>) -> T {
    run(guess)
        .or_else(&run)
        .unwrap_or_else(|t| panic!("ours was still off on the second run: {t:?}"))
}

/// `client-probes/<probe>.gsc` on ours with one axis `--probe-uo-weapon direct` client
/// holding `weapon`, on `text`'s clock and cmd times, its buttons off the `PROBE_IN` lines.
/// It joins so that its first snapshot lands on the capture's. Returns the `PROBE` lines.
pub fn direct_replay(
    fs: fn() -> Option<vcod_common::pk3::Pk3Fs>,
    proto: &'static vcod_common::net::protocol::Cod1Wire,
    map: &str,
    probe: &str,
    weapon: &str,
    text: &str,
) -> Vec<String> {
    direct_replay_run(fs, proto, map, probe, weapon, text, DirectSpawn::Pick).0
}

/// Every snapshot the client took, by server time: its entities.
pub type SnapEntities = Vec<(
    i32,
    std::collections::BTreeMap<u32, vcod_common::net::msg::EntityState>,
)>;

/// [`direct_replay`] with the client spawned at the point nearest the capture's
/// `SPAWNED` origin, and every snapshot it took.
pub fn direct_replay_frames(
    fs: fn() -> Option<vcod_common::pk3::Pk3Fs>,
    proto: &'static vcod_common::net::protocol::Cod1Wire,
    map: &str,
    probe: &str,
    weapon: &str,
    text: &str,
) -> (Vec<String>, SnapEntities) {
    direct_replay_run(fs, proto, map, probe, weapon, text, DirectSpawn::Pin)
}

/// [`direct_replay`] with the capture's `SPAWNED` velocity after the spawn frame, and every
/// snapshot it took: a spawn the script moves in that frame keeps the velocity the cmds at
/// the spawn point left (cod11-combat.md 2.1.1.1).
pub fn direct_replay_spawned(
    fs: fn() -> Option<vcod_common::pk3::Pk3Fs>,
    proto: &'static vcod_common::net::protocol::Cod1Wire,
    map: &str,
    probe: &str,
    weapon: &str,
    text: &str,
) -> (Vec<String>, SnapEntities) {
    direct_replay_run(fs, proto, map, probe, weapon, text, DirectSpawn::Velocity)
}

/// How [`direct_replay_run`] sets ours' client down against the capture's
/// `SPAWNED` line.
#[derive(Clone, Copy, PartialEq)]
enum DirectSpawn {
    /// The gametype's own pick.
    Pick,
    /// The spawn point nearest its origin.
    Pin,
    /// The gametype's pick, then its velocity after the spawn frame.
    Velocity,
}

fn direct_replay_run(
    fs: fn() -> Option<vcod_common::pk3::Pk3Fs>,
    proto: &'static vcod_common::net::protocol::Cod1Wire,
    map: &str,
    probe: &str,
    weapon: &str,
    text: &str,
    spawn: DirectSpawn,
) -> (Vec<String>, SnapEntities) {
    let fs = Rc::new(fs().unwrap());
    aligned(join_guess(proto), |late_ms| {
        direct_replay_once(fs.clone(), proto, map, probe, weapon, text, late_ms, spawn)
    })
}

/// The origin on a capture's `SPAWNED` line.
fn spawned_origin(text: &str) -> [f32; 3] {
    spawned_vec(text, "origin=")
}

/// The `key` vector of a capture's `SPAWNED` line.
fn spawned_vec(text: &str, key: &str) -> [f32; 3] {
    let o = spawned_token(text, key);
    let v: Vec<f32> = o.split(',').map(|x| x.parse().unwrap()).collect();
    [v[0], v[1], v[2]]
}

/// The `key` token of a capture's `SPAWNED` line, without the key.
fn spawned_token<'a>(text: &'a str, key: &str) -> &'a str {
    text.lines()
        .filter(|l| l.starts_with("SPAWNED "))
        .flat_map(str::split_whitespace)
        .find_map(|t| t.strip_prefix(key))
        .expect("the capture's SPAWNED line")
}

/// One run of [`direct_replay`], the client joined `late_ms` earlier: the `PROBE` lines
/// and the client's snapshots, or the `late_ms` that puts its first one on the capture's.
fn direct_replay_once(
    fs: Rc<vcod_common::pk3::Pk3Fs>,
    proto: &'static vcod_common::net::protocol::Cod1Wire,
    map: &str,
    probe: &str,
    weapon: &str,
    text: &str,
    late_ms: i64,
    how: DirectSpawn,
) -> Result<(Vec<String>, SnapEntities), i64> {
    let mut spawn_vel = (how == DirectSpawn::Velocity).then(|| {
        let t: i32 = spawned_token(text, "t=").parse().unwrap();
        (t, spawned_vec(text, "vel="))
    });
    let spawn = (how == DirectSpawn::Pin).then(|| {
        let at = spawned_origin(text);
        let d = |p: &[f32; 3]| (0..3).map(|i| (p[i] - at[i]).powi(2)).sum::<f32>();
        spawn_points(&fs, map)
            .into_iter()
            .min_by(|a, b| d(&a.0).total_cmp(&d(&b.0)))
            .expect("a spawn point")
    });
    let src = client_probe(probe);
    let (mut sv, mut now) = Boot {
        script: Some(&src),
        proto: Some(proto),
        ..Boot::new(map, probe)
    }
    .start(fs);
    if let Some(at) = spawn {
        pin_spawns_at(&mut sv, &[&[at]]);
    }
    let hold = ProbeHold {
        aim: true,
        framed: true,
        times: Cmds::parse(text, "").times(),
        ran: Cmds::parse(text, "").ran(),
        ..Default::default()
    };
    let first = hold.ran.first().expect("the capture's CMDS lines").0;
    let frame = Duration::from_millis(FRAME_MS as u64);
    while (sv.game_time_ms() as i64) < first as i64 - FIRST_SNAP_AFTER_JOIN_MS - late_ms {
        now += frame;
        sv.tick(now);
        sv.take_outgoing();
    }
    let mut l = Lobby::new(sv, now);
    l.add("axis", weapon);
    l.peers[0].hold = hold;
    let mut frames = SnapEntities::new();
    for _ in 0..3000 {
        if l.done() {
            break;
        }
        l.now += frame;
        l.peers[0].send_probe();
        l.step(None);
        if let Some((t, v)) = spawn_vel
            && l.sv.game_time_ms() >= t
        {
            l.sv.test_set_client_velocity(0, v);
            spawn_vel = None;
        }
        if let Some(s) = l.peers[0].cl.snapshots().newest() {
            if frames.is_empty() && s.server_time.raw() != first {
                return Err(late_ms + i64::from(s.server_time.raw() - first));
            }
            if frames.last().is_none_or(|(t, _)| *t != s.server_time.raw()) {
                frames.push((s.server_time.raw(), s.entities.clone()));
            }
        }
    }
    Ok((l.log(), frames))
}
