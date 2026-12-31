//! Where `record` writes and `demo` reads, and the 1.5 and UO automatic
//! demo (docs/research/cod11-demos.md). The file format is
//! `vcod_common::net::demo`'s.

use super::clock::{DemoClock, ServerClock};
use crate::frame_clock::wall;
use std::path::{Path, PathBuf};
use std::time::Instant;
use vcod_common::net::demo;
use vcod_common::net::protocol::Cod1Wire;
use vcod_common::net::{NetClient, NetEvent, Transport};
use vcod_common::text::atoi_msvc;

/// The file under `dir` (the game's `demos/`) and the name `clc.demoName` keeps: `name` with the
/// protocol's `.dm_<n>`, or the first free `demoNNNN`. `None` for a name that leaves `dir`.
pub fn record_path(dir: &Path, name: Option<&str>, p: &Cod1Wire) -> Option<(PathBuf, String)> {
    let ext = demo::extension_number(p);
    let name = match name {
        Some(n) => n.to_string(),
        None => auto_name(dir, ext),
    };
    Some((demo_file(dir, &name, ext)?, name))
}

/// `None` when `name` is rooted, holds `..` or a drive.
pub fn demo_file(dir: &Path, name: &str, ext: impl std::fmt::Display) -> Option<PathBuf> {
    vcod_common::game_dir::confined(dir, &format!("{name}.dm_{ext}"))
}

/// CoD2's and CoD4's `CL_Record_f`: `start` gets the file and its name, cut to `clc.demoName`'s 63
/// characters, else the first free `demoNNNN`. The console line; a `start` that fails leaves no
/// file.
pub fn create_recording(
    dir: &Path,
    name: Option<&str>,
    ext: impl std::fmt::Display + Copy,
    start: impl FnOnce(Box<dyn std::io::Write + Send>, &str) -> Result<(), String>,
) -> Result<String, String> {
    let name = match name {
        Some(n) => n.chars().take(63).collect(),
        None => auto_name(dir, ext),
    };
    let refused = "ERROR: couldn't open.";
    let path = demo_file(dir, &name, ext).ok_or(refused)?;
    let file = std::fs::create_dir_all(dir)
        .and_then(|_| std::fs::File::create(&path))
        .map_err(|_| refused)?;
    start(Box::new(std::io::BufWriter::new(file)), &name)
        .map(|()| format!("recording to demos/{name}.dm_{ext}."))
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&path);
        })
}

/// The first `demoNNNN` with no `.dm_<ext>` in `dir`.
pub fn auto_name(dir: &Path, ext: impl std::fmt::Display) -> String {
    demo::auto_name(|n| dir.join(format!("{n}.dm_{ext}")).exists())
}

/// `clc.timeDemoFrames` (0x15ef014) and `clc.timeDemoStart` (0x15ef018): kept across the demo's
/// gamestates, reset by the next demo. The start is `Sys_Milliseconds`, which the frame clock's
/// steps do not move.
#[derive(Default)]
pub struct TimeDemo {
    frames: i32,
    start: Option<Instant>,
}

impl TimeDemo {
    /// One drawn frame; the count it draws at.
    pub fn step(&mut self) -> i32 {
        self.start.get_or_insert_with(wall);
        self.frames += 1;
        self.frames
    }

    /// The frames counted so far.
    pub fn frames(&self) -> i32 {
        self.frames
    }

    /// The ms since the first frame; `None` before it.
    fn ms(&self) -> Option<i32> {
        let start = self.start?;
        Some(wall().saturating_duration_since(start).as_millis() as i32)
    }

    /// `CL_DemoCompleted`'s line (CoDMP.exe 0x40e920) with `timedemo`
    /// set as the demo ends; nothing when no time has passed.
    pub fn report(&self) -> Option<String> {
        let ms = self.ms()?;
        (ms > 0).then(|| {
            format!(
                "{} frames, {:3.1} seconds: {:3.1} fps",
                self.frames,
                ms as f64 * 0.001,
                self.frames as f64 * 1000.0 / ms as f64
            )
        })
    }
}

/// CoD2's and CoD4's csv (`CL_SetCGameTime`, Mac 0x17ba76, `iw3mp.exe` 0x45c350): the file (CoD2
/// `clc` +0x4019c, CoD4 0x934e88) and the last timed frame's `Sys_Milliseconds` (+0x401a8,
/// 0x934e94).
pub struct TimedemoCsv {
    dir: PathBuf,
    r_mode: i32,
    out: Option<std::io::BufWriter<std::fs::File>>,
    last_ms: i32,
}

impl TimedemoCsv {
    /// `dir` is the game's `demos/`; `r_mode`'s index goes into the file's name.
    pub fn new(dir: PathBuf, r_mode: i32) -> Self {
        TimedemoCsv {
            dir,
            r_mode,
            out: None,
            last_ms: 0,
        }
    }

    /// Runs before the frame counts. Every frame tries `FS_FOpenFileWrite` until one opens the
    /// file; each later one writes `<frames counted>,<ms since the last>`.
    pub fn frame(&mut self, map: &str, td: &TimeDemo) {
        use std::io::Write;
        if self.out.is_none() {
            // the map is the demo's: a drive or stream colon opens nothing
            let name = timedemo_csv_name(map, self.r_mode);
            let file = vcod_common::game_dir::confined(&self.dir, &name)
                .ok_or_else(|| std::io::Error::other("not a file name"))
                .and_then(|path| {
                    std::fs::create_dir_all(&self.dir)?;
                    std::fs::File::create(path)
                });
            match file {
                Ok(f) => self.out = Some(std::io::BufWriter::new(f)),
                Err(e) => log::warn!("timedemo: {name}: {e}"),
            }
        }
        let now = td.ms();
        if let (Some(ms), Some(out)) = (now, self.out.as_mut()) {
            let _ = writeln!(out, "{},{}", td.frames(), ms - self.last_ms);
        }
        self.last_ms = now.unwrap_or(0);
    }
}

/// `cl.mapname` (`maps/mp/<mapname>.d3dbsp`, `CL_InitCGame`, Mac 0x17b412, `iw3mp.exe` 0x45bf87)
/// past its last slash and short of its last dot (`CL_SetCGameTime`, 0x17ba76; 0x45c2f0).
fn timedemo_csv_name(map: &str, r_mode: i32) -> String {
    let full = format!("maps/mp/{map}.d3dbsp");
    let base = full.rsplit(['/', '\\']).next().unwrap_or("");
    let base = base.rsplit_once('.').map_or(base, |(b, _)| b);
    format!("timedemo_{base}_mode_{r_mode}.csv")
}

/// CoD2's and CoD4's `CL_SetCGameTime` demo clock (Mac 0x17ba76, `iw3mp.exe` 0x45c440;
/// cod2-demos.md 5, cod4-demos.md 5). Each game reads its records and decides when a snapshot seeds
/// it.
#[derive(Default)]
pub struct DemoTime {
    /// `clc.firstDemoFrameSkipped`: only a new playback clears it.
    skipped: bool,
    /// `cl.serverTimeDelta` once a snapshot seeded it; `None` primed.
    delta: Option<i32>,
    /// `cl.serverTime` and `cl.oldServerTime`.
    time: i32,
    old: i32,
    /// `clc.timeDemoBaseTime`: the seeding snapshot's time.
    base: i32,
    /// `cl_freezeDemo`: the clock holds.
    pub freeze: bool,
    /// `timedemo` and its count, kept for the whole demo.
    pub timedemo: Option<TimeDemo>,
}

impl DemoTime {
    pub fn new(timedemo: bool) -> Self {
        DemoTime {
            timedemo: timedemo.then(Default::default),
            ..Default::default()
        }
    }

    /// `CA_ACTIVE`.
    pub fn started(&self) -> bool {
        self.delta.is_some()
    }

    /// Whether a frozen demo's time stands. CoD2's `cl.serverTime` is 0 until a frame ran, so its
    /// `cg.frametime` is 0 on every frame; CoD4's `CL_FirstSnapshot` sets it (cod2-demos.md 5).
    pub fn held(&self) -> bool {
        self.freeze && self.timedemo.is_none()
    }

    /// Whether a primed frame reads its record: the first of the playback reads none.
    pub fn primed_read(&mut self) -> bool {
        std::mem::replace(&mut self.skipped, true)
    }

    /// `CL_FirstSnapshot`: `snap` is a server time, `realtime` local.
    pub fn seed(&mut self, snap: i32, realtime: i32) {
        self.delta = Some(snap.wrapping_sub(realtime));
        (self.time, self.old, self.base) = (snap, snap, snap);
    }

    /// A gamestate inside the demo: the skip and the `timedemo` count are kept.
    pub fn reprime(&mut self) {
        self.delta = None;
    }

    /// The server time an active frame draws at and reads up to; `None` primed.
    pub fn tick(&mut self, realtime: i32) -> Option<i32> {
        let delta = self.delta?;
        if !self.freeze {
            self.time = realtime.wrapping_add(delta).max(self.old);
            self.old = self.time;
        }
        if let Some(td) = self.timedemo.as_mut() {
            let past = td.step().wrapping_mul(super::clock::TIMEDEMO_MS);
            self.time = self.base.wrapping_add(past);
        }
        Some(self.time)
    }

    /// The last [`Self::tick`]'s time, `None` primed.
    pub fn time(&self) -> Option<i32> {
        self.started().then_some(self.time)
    }

    /// `CL_DemoCompleted`'s `%i frames, %3.1f seconds: %3.1f fps` under
    /// `timedemo`, when any time passed.
    pub fn timedemo_report(&self) -> Option<String> {
        self.timedemo.as_ref()?.report()
    }
}

/// `CL_ReadDemoMessage`'s `Com_Error` on a record past the limit (CoD2 Mac 0x14c132, `iw3mp.exe`
/// 0x468f90).
pub const TOO_LONG: &str = "CL_ReadDemoMessage: demoMsglen > MAX_MSGLEN";

/// CoD2's and CoD4's playback beside the records.
pub struct Playback {
    pub clock: DemoTime,
    pub csv: Option<TimedemoCsv>,
    /// The file has no record left.
    pub ended: bool,
}

impl Playback {
    pub fn new(timedemo: bool) -> Self {
        Playback {
            clock: DemoTime::new(timedemo),
            csv: None,
            ended: false,
        }
    }

    /// `timedemo`'s `<dir>/timedemo_<map>_mode_<r_mode>.csv`; a plain `demo` writes none.
    pub fn write_csv(&mut self, dir: PathBuf, r_mode: i32) {
        if self.clock.timedemo.is_some() {
            self.csv = Some(TimedemoCsv::new(dir, r_mode));
        }
    }

    /// `CL_DemoCompleted` closes the csv, which the drop flushes (`iw3mp.exe` 0x468e73).
    pub fn end(&mut self) {
        self.ended = true;
        self.csv = None;
    }

    /// Once the demo ended, `CL_DemoCompleted`'s line (`iw3mp.exe` 0x468e2b) if it has one. The caller
    /// then disconnects and runs `nextdemo`.
    pub fn over(&self) -> Option<Option<String>> {
        self.ended.then(|| self.clock.timedemo_report())
    }
}

/// What a CoD2 or CoD4 demo's records go into.
pub trait DemoSource {
    fn play(&mut self) -> &mut Playback;
    /// `CL_ReadDemoMessage`: one record; false once the file has none, the playback ended.
    fn read(&mut self) -> bool;
    /// The newest snapshot's time and flags.
    fn newest(&self) -> Option<(i32, u8)>;
    fn snapshots(&self) -> usize;
    /// Those read, the opening one included.
    fn gamestates(&self) -> u32;
    fn map(&self) -> String;
    /// The frame draws at `time`, set before its records are read.
    fn draws_at(&mut self, _time: i32) {}

    /// `CL_SetCGameTime`'s demo arm (Mac 0x17ba76, `iw3mp.exe` 0x45c440) at local ms `realtime`: the
    /// time it draws at, `None` primed. A snapshot without `SNAPFLAG_NOT_ACTIVE` seeds the clock,
    /// which is never adjusted after (cod2-demos.md 5, cod4-demos.md 5).
    fn demo_frame(&mut self, realtime: i32) -> Option<i32> {
        let gamestates = self.gamestates();
        if !self.play().clock.started() {
            if !self.play().clock.primed_read() {
                return None;
            }
            let had = self.snapshots();
            self.read();
            let (time, flags) = self.newest()?;
            if self.snapshots() == had || flags & 2 != 0 || self.gamestates() != gamestates {
                return None;
            }
            self.play().clock.seed(time, realtime);
        }
        let map = self.map();
        let p = self.play();
        // the csv's row counts the frames before this one's (0x45c3dd)
        if let (Some(td), Some(csv)) = (p.clock.timedemo.as_ref(), p.csv.as_mut()) {
            csv.frame(&map, td);
        }
        let time = p.clock.tick(realtime)?;
        self.draws_at(time);
        while self.newest().is_none_or(|(t, _)| t <= time) && self.read() {
            if self.gamestates() != gamestates {
                self.play().clock.reprime();
                break;
            }
        }
        Some(time)
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct DemoKnobs {
    pub freeze: bool,
    pub timedemo: bool,
    pub nudge: i32,
}

/// One frame of `CL_SetCGameTime`'s demo read (CoDMP.exe 0x404d60), `realtime` in local ms. The
/// caller runs [`ServerClock::update_demo`] with the returned clock once the events are handled. A
/// snapshot that seeds the clock (0x404d00) goes on as `CA_ACTIVE` in the same frame.
pub fn read_frame<T: Transport>(
    net: &mut NetClient<T>,
    clock: &mut ServerClock,
    td: &mut TimeDemo,
    now: Instant,
    realtime: i32,
    knobs: DemoKnobs,
) -> (Vec<NetEvent>, DemoClock) {
    let held = DemoClock {
        freeze: knobs.freeze,
        timedemo_frames: None,
    };
    let mut events = Vec::new();
    if !clock.started() {
        events = net.pump_demo_primed(now);
        let stop = events
            .iter()
            .any(|e| matches!(e, NetEvent::GamestateReady | NetEvent::DemoEnded(_)));
        let Some(snap) = net.snapshots().newest().map(|s| s.server_time) else {
            return (events, held);
        };
        if stop {
            return (events, held);
        }
        clock.update_demo(realtime, snap.raw(), knobs.nudge, held);
    }
    let how = DemoClock {
        freeze: knobs.freeze,
        timedemo_frames: knobs.timedemo.then(|| td.step()),
    };
    let until = clock.time_at(realtime, knobs.nudge, how);
    events.extend(net.pump_demo(now, until));
    (events, how)
}

/// `demo <name>`'s file and its protocol. Retail reads only its own `.dm_<n>`; vcod plays all
/// three, so a bare name takes the first of `.dm_1`, `.dm_2` and `.dm_3` in `dirs`' order. A name
/// that leaves its directory finds nothing.
pub fn find(dirs: &[PathBuf], name: &str) -> Option<(PathBuf, &'static Cod1Wire)> {
    let candidates: Vec<(String, &'static Cod1Wire)> = match demo::extension_of(name) {
        Some(n) => vec![(name.to_string(), demo::protocol_of_extension(n)?)],
        None => (1..=3)
            .filter_map(|n| Some((format!("{name}.dm_{n}"), demo::protocol_of_extension(n)?)))
            .collect(),
    };
    for dir in dirs {
        for (file, p) in &candidates {
            let path = vcod_common::game_dir::confined(dir, file)?;
            if path.is_file() {
                return Some((path, p));
            }
        }
    }
    None
}

#[derive(Debug, PartialEq, Eq)]
pub enum AutoRecord {
    Start(String),
    Stop,
}

/// 1.5's and UO's `CG_ServerCommand` for `C` and `D` (cgame_mp15.dll 0x3002f660) while
/// `cg_autodemo` is 1: `record <name>-<yyyyMMdd-HHmmss>` (0x3002f470, engine trap 0xf4 at
/// CoDMP15.exe 0x46af40) and `stoprecord`. 1.1 knows neither.
pub fn auto_command(
    cmd: &str,
    p: &Cod1Wire,
    autodemo: &str,
    name: &str,
    stamp: impl FnOnce() -> String,
) -> Option<AutoRecord> {
    if p.is_v1() || atoi_msvc(autodemo) != 1 {
        return None;
    }
    match cmd {
        "C" => {
            let clean: String = name.chars().filter(char::is_ascii_alphanumeric).collect();
            Some(AutoRecord::Start(format!("{clean}-{}", stamp())))
        }
        "D" => Some(AutoRecord::Stop),
        _ => None,
    }
}

/// Trap 0xf4's string, `yyyyMMdd-HHmmss` in local time.
pub fn stamp_now() -> String {
    jiff::ZonedDateTime::now()
        .strftime("%Y%m%d-%H%M%S")
        .to_string()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use vcod_common::net::Msec;
    use vcod_common::net::protocol::PROTOCOL_V1;

    /// Runs `f` on a clock that its argument moves on by ms.
    pub(crate) fn on_sim(f: impl FnOnce(&dyn Fn(u64)) + Send + 'static) {
        use crate::harness::sim;
        use std::time::Duration;
        let clock = sim::Clock::new();
        // no server runs beside it
        clock.served(Instant::now() + Duration::from_secs(3600));
        let run = sim::spawn(&clock, move || {
            f(&|ms| {
                sim::sleep(Duration::from_millis(ms));
            })
        });
        run.join().unwrap();
    }

    #[test]
    fn a_recording_that_does_not_start_leaves_no_file() {
        let dir = tempfile::tempdir().unwrap();
        let record = |start: Result<(), String>| {
            let line = create_recording(dir.path(), Some("x"), 1, |_, _| start);
            (line, dir.path().join("x.dm_1").exists())
        };
        let full = Err("no space left".to_string());
        assert_eq!(record(full), (Err("no space left".into()), false));
        assert_eq!(
            record(Ok(())),
            (Ok("recording to demos/x.dm_1.".into()), true)
        );
    }

    #[test]
    fn the_timedemo_csv_is_named_for_the_map_and_mode() {
        assert_eq!(
            timedemo_csv_name("mp_toujane", 3),
            "timedemo_mp_toujane_mode_3.csv"
        );
        assert_eq!(timedemo_csv_name("a.b", -1), "timedemo_a.b_mode_-1.csv");
        assert_eq!(timedemo_csv_name("x/y", 0), "timedemo_y_mode_0.csv");
        assert_eq!(timedemo_csv_name("", 0), "timedemo__mode_0.csv");
    }

    #[test]
    fn the_demo_time_skips_a_frame_seeds_off_a_snapshot_and_holds_frozen() {
        let mut c = DemoTime::new(false);
        assert!(!c.primed_read(), "the first frame reads nothing");
        assert!(c.primed_read());
        assert_eq!(c.tick(100), None);
        c.seed(5000, 100);
        assert_eq!(c.tick(130), Some(5030));
        c.freeze = true;
        assert_eq!(c.tick(400), Some(5030));
        c.freeze = false;
        // the delta stands through the hold, and the clock never goes back
        assert_eq!((c.tick(120), c.tick(450)), (Some(5030), Some(5350)));
        c.reprime();
        assert_eq!((c.time(), c.tick(500)), (None, None));
        assert!(c.primed_read(), "a gamestate's prime reads at once");
    }

    #[test]
    fn a_timedemo_steps_fifty_ms_a_frame_off_the_seeding_snapshot() {
        let mut c = DemoTime::new(true);
        c.seed(7000, 10);
        c.freeze = true;
        let times: Vec<_> = (0..3).map(|i| c.tick(20 + i).unwrap()).collect();
        assert_eq!(times, [7050, 7100, 7150]);
        assert_eq!(c.timedemo.as_ref().map(TimeDemo::frames), Some(3));
    }
    use vcod_common::net::protocol::{PROTOCOL_V6, PROTOCOL_V22};
    use vcod_common::net::{NetEvent, UdpTransport};

    #[test]
    fn auto_demo_runs_on_1_5_and_uo_only_and_only_at_1() {
        let c = |p, v| auto_command("C", p, v, "^1Big Joe!", || "20261017-120000".into());
        let start = || Some(AutoRecord::Start("1BigJoe-20261017-120000".into()));
        assert_eq!(c(&PROTOCOL_V6, "1"), start());
        assert_eq!(c(&PROTOCOL_V22, "1"), start());
        assert_eq!(c(&PROTOCOL_V1, "1"), None);
        assert_eq!(c(&PROTOCOL_V6, "0"), None);
        assert_eq!(c(&PROTOCOL_V6, "2"), None);
        assert_eq!(
            auto_command("D", &PROTOCOL_V6, "1", "a", String::new),
            Some(AutoRecord::Stop)
        );
    }

    #[test]
    fn timedemo_reports_frames_seconds_and_rate() {
        on_sim(|sleep| {
            let mut t = TimeDemo::default();
            assert_eq!(t.step(), 1);
            assert_eq!(t.report(), None);
            for _ in 0..99 {
                t.step();
            }
            sleep(2000);
            assert_eq!(
                t.report().as_deref(),
                Some("100 frames, 2.0 seconds: 50.0 fps")
            );
        });
    }

    #[test]
    fn record_names_count_up_and_demo_finds_any_protocol() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().to_path_buf();
        let path = |name, p| record_path(&d, name, p).unwrap().0;
        assert_eq!(
            record_path(&d, None, &PROTOCOL_V1),
            Some((d.join("demo0000.dm_1"), "demo0000".to_string()))
        );
        std::fs::write(d.join("demo0000.dm_1"), b"").unwrap();
        assert_eq!(path(None, &PROTOCOL_V1), d.join("demo0001.dm_1"));
        // The count is per extension, as the file name is.
        assert_eq!(path(None, &PROTOCOL_V22), d.join("demo0000.dm_3"));
        assert_eq!(
            record_path(&d, Some("x"), &PROTOCOL_V6),
            Some((d.join("x.dm_2"), "x".to_string()))
        );

        std::fs::write(d.join("x.dm_3"), b"").unwrap();
        let found = find(std::slice::from_ref(&d), "x").unwrap();
        assert_eq!((found.0, found.1.transport.version), (d.join("x.dm_3"), 22));
        let found = find(std::slice::from_ref(&d), "demo0000.dm_1").unwrap();
        assert_eq!(found.1.transport.version, 1);
        assert!(find(&[d], "nope").is_none());
    }

    #[test]
    fn record_and_demo_refuse_names_that_leave_demos() {
        let root = tempfile::tempdir().unwrap();
        let d = root.path().join("demos");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(root.path().join("x.dm_1"), b"").unwrap();
        let abs = root.path().join("x");
        for bad in ["../x", "a/../../x", "C:x", abs.to_str().unwrap()] {
            assert_eq!(record_path(&d, Some(bad), &PROTOCOL_V1), None, "{bad}");
            assert!(find(std::slice::from_ref(&d), bad).is_none(), "{bad}");
        }
        std::fs::write(d.join("plain.dm_1"), b"").unwrap();
        assert_eq!(
            record_path(&d, Some("plain"), &PROTOCOL_V1).unwrap().0,
            d.join("plain.dm_1")
        );
        assert_eq!(
            find(std::slice::from_ref(&d), "plain").unwrap().0,
            d.join("plain.dm_1")
        );
    }

    /// The retail 400-frame capture as a demo, its gamestate read.
    fn retail_demo(now: std::time::Instant) -> vcod_common::net::NetClient<UdpTransport> {
        let gs = vcod_common::testing::fixture("net/gamestate-delta.bin");
        let snaps = vcod_common::testing::fixture("net/snapshots-delta.bin");
        let first = u32::from_le_bytes(snaps[..4].try_into().unwrap());
        let mut w = demo::DemoWriter::new(Vec::new());
        w.write_message(first - 1, &gs).unwrap();
        let mut data = w.finish().unwrap();
        data.truncate(data.len() - 8);
        data.extend_from_slice(&snaps);
        data.extend_from_slice(&[0xff; 8]);
        let mut net =
            vcod_common::net::NetClient::play_demo(UdpTransport::none(), now, &PROTOCOL_V1, data);
        assert!(net.pump_demo(now, None).contains(&NetEvent::GamestateReady));
        net
    }

    #[test]
    fn a_gamestate_inside_a_demo_skips_no_frame() {
        let now = Instant::now();
        let gs = vcod_common::testing::fixture("net/gamestate-delta.bin");
        let snaps = vcod_common::testing::fixture("net/snapshots-delta.bin");
        let first = u32::from_le_bytes(snaps[..4].try_into().unwrap());
        let len = u32::from_le_bytes(snaps[4..8].try_into().unwrap()) as usize;
        let mut w = demo::DemoWriter::new(Vec::new());
        w.write_message(first - 1, &gs).unwrap();
        w.write_message(first, &snaps[8..8 + len]).unwrap();
        w.write_message(first + 1, &gs).unwrap();
        let data = w.finish().unwrap();
        let mut net = NetClient::play_demo(UdpTransport::none(), now, &PROTOCOL_V1, data);
        assert!(net.pump_demo(now, None).contains(&NetEvent::GamestateReady));
        assert!(net.pump_demo_primed(now).is_empty());
        assert!(net.snapshots().newest().is_none());
        net.pump_demo_primed(now);
        assert!(net.snapshots().newest().is_some());
        assert!(
            net.pump_demo(now, Some(i32::MAX))
                .contains(&NetEvent::GamestateReady)
        );
        // The next record is the trailer, read on the first frame.
        let events = net.pump_demo_primed(now);
        assert!(events.iter().any(|e| matches!(e, NetEvent::DemoEnded(_))));
    }

    const TIMEDEMO: DemoKnobs = DemoKnobs {
        freeze: false,
        timedemo: true,
        nudge: 0,
    };

    /// The first map-up frame reads nothing.
    #[test]
    fn timedemo_reads_a_snapshot_a_frame() {
        let now = Instant::now();
        let mut net = retail_demo(now);
        let mut clock = ServerClock::default();
        let mut td = TimeDemo::default();
        // The demo's first snapshot: what `CL_FirstSnapshot` bases on.
        let base = {
            let mut n = retail_demo(now);
            n.pump_demo_primed(now);
            assert!(n.snapshots().newest().is_none());
            n.pump_demo_primed(now);
            n.snapshots().newest().unwrap().server_time
        };
        let mut frames = 0;
        for frame in 0.. {
            let realtime = 1000 + frame;
            let (events, how) = read_frame(&mut net, &mut clock, &mut td, now, realtime, TIMEDEMO);
            if events.iter().any(|e| matches!(e, NetEvent::DemoEnded(_))) {
                assert_eq!(how.timedemo_frames, Some(frames + 1));
                break;
            }
            let Some(newest) = net.snapshots().newest().map(|s| s.server_time) else {
                // `clc.firstDemoFrameSkipped`: nothing read, nothing counted.
                assert_eq!((frame, how.timedemo_frames), (0, None));
                continue;
            };
            let t = clock.update_demo(realtime, newest.raw(), 0, how);
            frames += 1;
            assert_eq!(how.timedemo_frames, Some(frames));
            assert_eq!(t, (base + 50 * frames).raw(), "frame {frame}");
            // Read one snapshot past the frame's time.
            assert_eq!(newest, Msec::from_raw(t + 50), "frame {frame}");
        }
        let span = net.snapshots().newest().unwrap().server_time - base;
        // The frame that finds the trailer is counted but not drawn.
        assert_eq!(frames + 1, span / 50);
        assert_eq!(td.frames(), frames + 1);
    }

    #[test]
    fn a_demo_reads_one_snapshot_ahead_of_the_clock() {
        let now = Instant::now();
        let mut net = retail_demo(now);
        let mut clock = ServerClock::default();
        let mut td = TimeDemo::default();
        let mut seen = std::collections::BTreeSet::new();
        let mut ended = false;
        for frame in 0..10_000 {
            let realtime = 1000 + frame * 16;
            let knobs = DemoKnobs::default();
            let (events, run) = read_frame(&mut net, &mut clock, &mut td, now, realtime, knobs);
            if events.iter().any(|e| matches!(e, NetEvent::DemoEnded(_))) {
                ended = true;
                break;
            }
            let Some(newest) = net.snapshots().newest() else {
                assert_eq!(frame, 0, "only the first frame is skipped");
                continue;
            };
            seen.insert(newest.message_num);
            let t = clock.update_demo(realtime, newest.server_time.raw(), 0, run);
            assert!(
                newest.server_time > Msec::from_raw(t),
                "frame {frame}: drawn past the newest"
            );
            let (a, b) = net.snapshots().two_for_time(t).unwrap();
            assert!(
                a.server_time <= Msec::from_raw(t) && t <= b.server_time.raw(),
                "frame {frame}"
            );
        }
        assert!(ended, "the demo never ended");
        // Every snapshot is newest on some frame but the first: the frame
        // that seeds the clock on it reads on to the next.
        assert_eq!(seen.len(), 399);
        assert_eq!(clock.stats.resets + clock.stats.fast, 0);
    }
}
