//! Demos: playing a recorded `.dm_1`, recording the live session to one, and the timedemo report.

use anyhow::{Result, bail};
use vcod_cod4::net::parse::{Client, Op};
use vcod_cod4::pmove as pm;

use super::{Cod4Session, Source, info_value};
use crate::play::demos::{DemoSource, Playback, TOO_LONG, create_recording};

/// `demo` / `timedemo`: `CL_PlayDemo_f`'s `clc` fields (`iw3mp.exe`
/// 0x469120).
pub(super) struct DemoPlay {
    reader: vcod_cod4::net::demo::DemoReader,
    /// Its `archive` holds the rows the demo carries (`cl.clientArchive`).
    pub(super) client: Client,
    pub(super) play: Playback,
    /// Why retail's `Com_Error` drops the playback.
    pub(super) dropped: Option<String>,
    /// Gamestates read (a map change inside the demo).
    pub(super) gamestates: u32,
    /// The newest server command applied to the table (`d`).
    pub(super) applied: i32,
    /// Records read, messages parsed and parse errors.
    pub(super) messages: usize,
    pub(super) errors: usize,
}

impl DemoSource for DemoPlay {
    fn play(&mut self) -> &mut Playback {
        &mut self.play
    }

    fn newest(&self) -> Option<(i32, u8)> {
        let s = self.client.snapshots.last()?;
        Some((s.server_time.raw(), s.snap_flags))
    }

    fn snapshots(&self) -> usize {
        self.client.snapshots.len()
    }

    fn gamestates(&self) -> u32 {
        self.gamestates
    }

    fn map(&self) -> String {
        (self.client.gamestate.as_ref())
            .and_then(|gs| info_value(gs.configstring(super::CS_SERVERINFO), "mapname"))
            .unwrap_or_default()
    }

    /// `CL_ReadDemoMessage` (0x4690c0): false once there is no record. A message that fails to
    /// parse is skipped, and so is one acknowledging more than 128 behind `reliableSequence`, which
    /// stays 0 on playback (0x469076..0x469099, cod4-demos.md 2).
    fn read(&mut self) -> bool {
        use vcod_cod4::net::demo::{DemoEnd, Record};
        if self.play.ended {
            return false;
        }
        match self.reader.next_record() {
            Ok(Record::Archive(i, a)) => {
                self.client.archive.rows[i] = a;
                self.client.archive.index = (i + 1) % vcod_cod4::net::demo::ARCHIVE_ROWS;
                true
            }
            Ok(Record::Message(seq, msg)) => {
                self.messages += 1;
                if msg.len() < 4 {
                    return true;
                }
                let ack = i32::from_le_bytes([msg[0], msg[1], msg[2], msg[3]]);
                if ack < -0x80 {
                    return true;
                }
                match self.client.parse(seq, &msg[4..]) {
                    Ok(p) => {
                        let n = p.ops.iter().filter(|o| matches!(o, Op::Gamestate)).count();
                        self.gamestates += n as u32;
                        vcod_cod4::net::conn::apply_configstrings(
                            &mut self.client,
                            &mut self.applied,
                            &p,
                        );
                    }
                    Err(e) => {
                        self.errors += 1;
                        log::warn!("cod4: demo message {seq}: {e:#}");
                    }
                }
                true
            }
            Err(end) => {
                match end {
                    DemoEnd::Completed => {}
                    DemoEnd::Truncated => crate::console::log::print("Demo file truncated."),
                    DemoEnd::Corrupt => crate::console::log::print("Demo file corrupt."),
                    DemoEnd::TooLong(_) => self.dropped = Some(TOO_LONG.into()),
                }
                self.play.end();
                false
            }
        }
    }
}

impl Cod4Session {
    /// What `CL_SetUserCmdOrigin` (0x45ad30) hands the client: the `predicted` body, else the
    /// newest snapshot's.
    pub(super) fn archive_row(
        &self,
        predicted: Option<&pm::PlayerState>,
    ) -> Option<vcod_cod4::net::demo::Archive> {
        let time = self.level.cg_time?;
        // Unpredicted, the view is the last cmd's over the newest
        // `delta_angles`, as the scene draws it.
        let Some(ps) = predicted else {
            let snap = &self.client().snapshots.last()?.ps;
            return Some(vcod_cod4::net::demo::Archive::unpredicted(
                snap,
                self.level.cmd_angles,
                time,
            ));
        };
        Some(vcod_cod4::net::demo::Archive {
            server_time: time,
            origin: ps.origin.to_array(),
            velocity: ps.velocity.to_array(),
            bob_cycle: ps.bob_cycle,
            movement_dir: ps.movement_dir,
            view_angles: ps.view_angles,
        })
    }

    /// `CL_PlayDemo_f` (`iw3mp.exe` 0x469120): the file's records read up to its gamestate, then
    /// steps on the demo's clock with nothing predicted or sent (cod4-demos.md 5).
    pub fn play_demo(data: Vec<u8>, timedemo: bool) -> Result<Cod4Session> {
        let mut d = DemoPlay {
            reader: vcod_cod4::net::demo::DemoReader::new(data),
            client: Client::new(),
            play: Playback::new(timedemo),
            dropped: None,
            gamestates: 0,
            applied: 0,
            messages: 0,
            errors: 0,
        };
        // `CL_PlayDemo_f`'s loop: records while the state is 5 to 7, so
        // up to the gamestate's (`CL_ParseGamestate` moves it on).
        while d.client.gamestate.is_none() {
            if !d.read() {
                if let Some(why) = d.dropped {
                    bail!("{why}");
                }
                bail!("the demo ends before its gamestate");
            }
        }
        let n = d.gamestates;
        let mut s = Self::new(Source::Demo(Box::new(d)));
        s.gamestates = n;
        s.set_loaded();
        Ok(s)
    }

    /// The demo this session plays.
    pub fn playback(&self) -> Option<&Playback> {
        match &self.source {
            Source::Demo(d) => Some(&d.play),
            _ => None,
        }
    }

    pub fn playback_mut(&mut self) -> Option<&mut Playback> {
        match &mut self.source {
            Source::Demo(d) => Some(&mut d.play),
            _ => None,
        }
    }

    /// Whether this session plays a demo.
    pub fn is_demo(&self) -> bool {
        matches!(self.source, Source::Demo(_))
    }

    /// The records' messages read and how many failed to parse.
    #[cfg(test)]
    pub fn demo_counts(&self) -> Option<(usize, usize)> {
        match &self.source {
            Source::Demo(d) => Some((d.messages, d.errors)),
            _ => None,
        }
    }

    /// `CL_Record_f` (0x468960): `<name>.dm_1` or the first free `demoNNNN` in `dir`. Returns the
    /// console line, or why nothing records.
    pub fn start_recording(
        &mut self,
        dir: &std::path::Path,
        name: Option<&str>,
    ) -> Result<String, String> {
        use vcod_cod4::net::demo::{EXTENSION, Recording, gamestate_message};
        use vcod_cod4::net::wire::Dialect;
        if self.recording.is_some() {
            return Err("Already recording.".into());
        }
        let Source::Live { conn, .. } = &mut self.source else {
            return Err("You must be in level to record.".into());
        };
        // The file holds 1.7's form, which the server's messages are not in.
        if conn.client.dialect != Dialect::V17 {
            return Err("Demos cannot be recorded on a CoD4x server.".into());
        }
        // `cls.state` 9 (`CA_ACTIVE`): a snapshot is in.
        let Some(gs) = conn
            .client
            .gamestate
            .as_ref()
            .filter(|_| !conn.client.snapshots.is_empty())
        else {
            return Err("You must be in level to record.".into());
        };
        let msg = gamestate_message(
            &conn.client.huff,
            conn.reliable_sequence(),
            conn.client.server_command_sequence,
            gs,
        );
        create_recording(dir, name, EXTENSION, |out, name| {
            let (seq, archive) = (conn.message_sequence(), &conn.client.archive);
            let r = Recording::start(out, name, seq, &msg, archive)
                .map_err(|_| "ERROR: couldn't open.")?;
            self.recording = Some(r);
            conn.no_delta = true;
            Ok(())
        })
    }

    /// `stoprecord` (`CL_StopRecord_f`, 0x4688c0); the console line.
    pub fn stop_recording(&mut self) -> String {
        let Some(r) = self.recording.take() else {
            return "Not recording demo.".into();
        };
        if let Source::Live { conn, .. } = &mut self.source {
            conn.no_delta = false;
        }
        match r.finish() {
            Ok(_) => "Stopped demo.".into(),
            Err(e) => format!("ERROR: {e}"),
        }
    }

    /// The demo's name and its bytes so far, for the `RECORDING` line.
    pub fn recording_status(&self) -> Option<(&str, u64)> {
        self.recording
            .as_ref()
            .map(|r| (r.name.as_str(), r.written()))
    }
}
