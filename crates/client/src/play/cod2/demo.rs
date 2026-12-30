//! Playing a `.dm_1` and recording one (docs/research/cod2-demos.md).

use super::*;
use vcod_common::net::Msec;

/// `demo` / `timedemo` (docs/research/cod2-demos.md): `CL_PlayDemo_f`'s `clc` fields (Mac 0x14c288)
/// and `CL_SetCGameTime`'s clock (0x17ba76).
pub(super) struct DemoPlay {
    reader: vcod_common::net::demo::DemoReader,
    /// `clc.firstDemoFrameSkipped` (+0x40194), `timedemo` (+0x4018c), `clc.timeDemoBaseTime`
    /// (+0x401ac); active once a snapshot since the last gamestate seeded it.
    pub(super) clock: crate::play::demos::DemoTime,
    csv: Option<crate::play::demos::TimedemoCsv>,
    /// Also when the file is cut short.
    ended: bool,
}

impl Cod2Session {
    /// `CL_PlayDemo_f` (Mac 0x14c288): a session over the file's bytes, read up to its gamestate.
    pub fn play_demo(data: Vec<u8>, timedemo: bool) -> anyhow::Result<Box<Self>> {
        let mut s = Box::new(Cod2Session::new(None, Client::new(0, 0)));
        s.demo = Some(Box::new(DemoPlay {
            reader: vcod_cod2::net::demo::reader(data),
            clock: crate::play::demos::DemoTime::new(timedemo),
            csv: None,
            ended: false,
        }));
        while s.view.gamestates == 0 {
            if !s.read_demo_message() {
                if let Some(why) = s.dropped.take() {
                    bail!("{why}");
                }
                bail!("the demo ends before its gamestate");
            }
        }
        s.level_gamestates = s.view.gamestates;
        s.loaded_map = s.map_name().unwrap_or_default().to_string();
        Ok(s)
    }

    /// `dir` is the game's `demos/`; `r_mode`'s index goes into the file's name.
    pub fn write_timedemo_csv(&mut self, dir: PathBuf, r_mode: i32) {
        if let Some(d) = self.demo.as_mut().filter(|d| d.clock.timedemo.is_some()) {
            d.csv = Some(crate::play::demos::TimedemoCsv::new(dir, r_mode));
        }
    }

    /// Whether this session plays a demo.
    pub fn is_demo(&self) -> bool {
        self.demo.is_some()
    }

    /// `cl_freezeDemo` for the next frames.
    pub fn set_freeze_demo(&mut self, freeze: bool) {
        if let Some(d) = self.demo.as_mut() {
            d.clock.freeze = freeze;
        }
    }

    /// The caller then runs `CL_DemoCompleted` (Mac 0x14c096): [`Self::timedemo_report`], the
    /// disconnect, `nextdemo`.
    pub fn demo_over(&self) -> bool {
        self.demo.as_ref().is_some_and(|d| d.ended)
    }

    /// `CL_DemoCompleted`'s line under `timedemo`, when any time passed.
    pub fn timedemo_report(&self) -> Option<String> {
        self.demo
            .as_ref()?
            .clock
            .timedemo_report(self.real_ms() as i32)
    }

    /// `CL_ReadDemoMessage` (Mac 0x14c132): one record parsed, false once the file has none. A
    /// record past `MAX_MSGLEN` drops the session.
    fn read_demo_message(&mut self) -> bool {
        use vcod_common::net::demo::DemoEnd;
        let Some(d) = self.demo.as_mut() else {
            return false;
        };
        if d.ended {
            return false;
        }
        match d.reader.next_message() {
            Ok((seq, msg)) => {
                match self.client.demo_message(seq as i32, &msg) {
                    Ok(Some(p)) => self.on_message(p),
                    Ok(None) => {}
                    Err(e) => {
                        self.stats.parse_errors += 1;
                        log::warn!("cod2: demo message parse failed: {e:#}");
                        self.drop_on_illegible(&e);
                    }
                }
                true
            }
            Err(end) => {
                d.ended = true;
                // `CL_DemoCompleted` closes the csv (the drop flushes it).
                d.csv = None;
                match end {
                    DemoEnd::Completed => {}
                    DemoEnd::Truncated => crate::console::log::print("Demo file was truncated."),
                    DemoEnd::TooLong(_) => {
                        self.dropped = Some("CL_ReadDemoMessage: demoMsglen > MAX_MSGLEN".into())
                    }
                }
                false
            }
        }
    }

    /// `CL_SetCGameTime`'s demo arm (Mac 0x17ba76, cod2-demos.md). A gamestate primes it; the first
    /// snapshot not flagged 2 seeds the clock, which is never adjusted after that.
    fn demo_frame(&mut self) {
        let real = self.real_ms() as i32;
        let gamestates = self.view.gamestates;
        let Some(d) = self.demo.as_mut() else {
            return;
        };
        if d.ended {
            return;
        }
        if !d.clock.started() {
            if !d.clock.primed_read() {
                return;
            }
            let snaps = self.stats.snapshots;
            if !self.read_demo_message() {
                return;
            }
            let fresh = self.stats.snapshots > snaps;
            let Some((time, flags)) = self
                .client
                .parser
                .snapshot()
                .map(|s| (s.server_time, s.snap_flags))
            else {
                return;
            };
            if !fresh || flags & 2 != 0 || self.view.gamestates != gamestates {
                return;
            }
            let d = self.demo.as_mut().expect("playing");
            d.clock.seed(time.raw(), real);
        }
        let d = self.demo.as_mut().expect("playing");
        // the csv's row counts the frames before this one's
        if let (Some(td), Some(csv)) = (d.clock.timedemo.as_ref(), d.csv.as_mut()) {
            let map = self.view.configstrings.map_name().unwrap_or_default();
            csv.frame(map, td, real);
        }
        let until = d.clock.tick(real).expect("seeded");
        self.input.keys.time = until;
        while self
            .client
            .parser
            .snapshot()
            .is_some_and(|s| s.server_time <= Msec::from_raw(until))
        {
            if !self.read_demo_message() {
                return;
            }
            if self.view.gamestates != gamestates {
                if let Some(d) = self.demo.as_mut() {
                    d.clock.reprime();
                }
                return;
            }
        }
    }

    /// A demo's frame on the recorder's eye. Nothing is predicted or sent (`cg.demoPlayback`, Mac
    /// 0x1ddafa).
    pub(super) fn demo_fly(&mut self, cam: &mut FlyCamera, fs: &Pk3Fs) {
        self.demo_frame();
        self.ensure_world(fs);
        self.ensure_gun_tags(fs);
        self.place_brush_models();
        if let Some(f) = self.frame() {
            cam.pos = match self.view() {
                Some((eye, _)) => eye,
                None => self.snapshot_eye(&f),
            };
            let [pitch, yaw, _] = f.snap.ps.viewangles;
            cam.pitch = -pitch.to_radians();
            cam.yaw = yaw.to_radians();
        }
    }

    /// `CL_Record_f` (Mac 0x149856): `<name>.dm_1` or the first free `demoNNNN` in `dir`. Returns
    /// the console line, or why nothing records.
    pub fn start_recording(&mut self, dir: &Path, name: Option<&str>) -> Result<String, String> {
        use vcod_cod2::net::demo::EXTENSION;
        if self.is_recording() {
            return Err("Already recording.".into());
        }
        // `cls.state` 8, `CA_ACTIVE`: a snapshot is in.
        if self.view.snap.is_none() {
            return Err("You must be in a level to record.".into());
        }
        let (name, qpath, out) = crate::play::demos::create_recording(dir, name, EXTENSION)?;
        self.client
            .start_recording(
                Box::new(std::io::BufWriter::new(out)),
                &name,
                self.view.configstrings.all(),
            )
            .map(|()| format!("recording to {qpath}."))
            .map_err(|e| format!("{e:#}"))
    }

    /// `stoprecord` (`CL_StopRecord_f`, Mac 0x14724e); the console line.
    pub fn stop_recording(&mut self) -> String {
        match self.client.stop_recording() {
            None => "Not recording a demo.".into(),
            Some(Ok(_)) => "Stopped demo.".into(),
            Some(Err(e)) => format!("ERROR: {e}"),
        }
    }

    pub fn is_recording(&self) -> bool {
        self.client.recording_status().is_some()
    }

    /// The demo's name and its bytes so far, for the `RECORDING` line.
    pub fn recording_status(&self) -> Option<(&str, u64)> {
        self.client.recording_status()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The frames before the first timed one are counted, one up a row; a plain `demo` writes no
    /// csv.
    #[test]
    fn timedemo_writes_a_row_a_frame_after_the_first() {
        let data = include_bytes!("../../../../cod2/tests/fixtures/demos/mp_toujane-retail.dm_1");
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_path_buf();
        let fs = Pk3Fs::empty();
        let mut cam = FlyCamera::new(Vec3::ZERO, 0.0);
        let mut plain = Cod2Session::play_demo(data.to_vec(), false).unwrap();
        plain.write_timedemo_csv(dir.clone(), 3);
        assert!(plain.demo.as_ref().unwrap().csv.is_none());
        let mut s = Cod2Session::play_demo(data.to_vec(), true).unwrap();
        s.write_timedemo_csv(dir.clone(), 3);
        // A fixed 16 ms frame on the frame clock (`cl_avidemo`'s step), so
        // no run packs several frames into the first millisecond.
        let step = Some(std::time::Duration::from_millis(16));
        let mut frames = 0;
        while !s.demo_over() && frames < 5000 {
            crate::frame_clock::tick(std::time::Instant::now(), step);
            s.fly(&mut cam, &fs);
            frames += 1;
        }
        crate::frame_clock::tick(std::time::Instant::now(), None);
        assert!(s.demo_over(), "the demo never ended");
        let counted = s
            .demo
            .as_ref()
            .unwrap()
            .clock
            .timedemo
            .as_ref()
            .unwrap()
            .frames();
        let text = std::fs::read_to_string(dir.join("timedemo_mp_toujane_mode_3.csv")).unwrap();
        let rows: Vec<(i32, i32)> = text
            .lines()
            .map(|l| {
                let (f, ms) = l.split_once(',').unwrap();
                (f.parse().unwrap(), ms.parse().unwrap())
            })
            .collect();
        // A start stamped at 0 ms reads as none, so a frame in the
        // session's first millisecond writes no row.
        assert!(counted > 800, "{counted} frames");
        assert!(rows.len() as i32 >= counted - 3, "{} rows", rows.len());
        assert_eq!(rows.last().map(|r| r.0), Some(counted - 1));
        for w in rows.windows(2) {
            assert_eq!(w[1].0, w[0].0 + 1);
        }
        assert!(rows.iter().all(|r| r.1 >= 0));
    }

    /// `CG_CalcViewValues` (Mac 0x1d3b28): a free spectator, `viewHeightCurrent` 0, sees from 8 over
    /// his origin, a dead player from outside.
    #[test]
    fn a_demo_eye_is_the_first_person_arms_until_a_death() {
        let data = include_bytes!("../../../../cod2/tests/fixtures/demos/mp_toujane-retail.dm_1");
        let fs = Pk3Fs::empty();
        let mut cam = FlyCamera::new(Vec3::ZERO, 0.0);
        let mut s = Cod2Session::play_demo(data.to_vec(), true).unwrap();
        let mut frames = 0;
        while !s.demo_over() && frames < 5000 {
            s.fly(&mut cam, &fs);
            let Some(f) = s.frame() else { continue };
            frames += 1;
            let ps = crate::play::cod2_predict::interpolated(&f);
            assert_eq!(ps.view_height_current, 0.0);
            assert_eq!(cam.pos, ps.origin + Vec3::Z * 8.0, "at {}", f.time_ms);
            assert_eq!(Vec3::from(f.eye()), ps.origin);
            assert_eq!(s.view(), None, "alive");
            assert!(!s.lerped_body(&f), "a free spectator");
        }
        assert!(frames > 800, "{frames} frames");
        s.view.snap.as_mut().unwrap().ps.pm_type = vcod_cod2::pmove::pm_type::NORMAL;
        assert!(s.lerped_body(&s.frame().unwrap()), "the recorder on foot");
        let snap = s.view.snap.as_mut().unwrap();
        snap.ps.pm_type = vcod_cod2::pmove::pm_type::INTERMISSION;
        snap.ps.view_height = 60.0;
        snap.ps.raw.f[vcod_cod2::ps!("viewHeightCurrent")] = 60f32.to_bits();
        let f = s.frame().unwrap();
        let ps = crate::play::cod2_predict::interpolated(&f);
        assert!(ps.view_height_current > 0.0);
        assert_eq!(s.snapshot_eye(&f), ps.origin, "the match is over");
        let snap = s.view.snap.as_mut().unwrap();
        snap.ps.pm_type = vcod_cod2::pmove::pm_type::DEAD;
        snap.ps.raw.stats[1] = 90;
        let feet = crate::play::cod2_predict::interpolated(&s.frame().unwrap()).origin;
        let (eye, [_, yaw, _]) = s.view().expect("dead");
        assert_eq!(yaw, 90.0, "to the killer");
        let back = eye - feet;
        assert!(back.x.abs() < 0.01 && back.y < -80.0, "{back}");

        // On a gun the eye is its `tag_player`, off the model a demo reads too.
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        vcod_cod2::model::register();
        let snap = s.view.snap.as_mut().unwrap();
        let mut guns = snap.entities.iter();
        let gun = guns.find(|e| e.etype == vcod_cod2::net::events::ET_TURRET);
        let (number, at) = gun.map(|e| (e.number, e.pos.base)).expect("a gun in view");
        snap.ps.pm_type = vcod_cod2::pmove::pm_type::NORMAL;
        snap.ps.eflags = vcod_cod2::net::flags::EF_TURRET_STANCE;
        snap.ps.raw.f[vcod_cod2::ps!("viewlocked_entNum")] = number;
        s.fly(&mut cam, &fs);
        assert!(cam.pos.distance(at) < 64.0, "{} off {at}", cam.pos);
    }
}
