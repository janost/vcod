//! The frame archive's ring and its age lookup, what a killcam replays
//! and CoD2's rewind reads (docs/research/cod11-spectator-follow.md 12,
//! docs/research/cod2-killcam.md). Each game keeps its own frame type and
//! time shift: `crate::archive` (CoD1), `crate::game::cod2_archive`.

use std::collections::VecDeque;
use std::rc::Rc;

/// How far back a request reaches, in frames (cod_lnxded 0x808ef09, the
/// `-0x4b0` in cod2's 0x195a06 and 0x195f84).
pub const MAX_FRAMES: i32 = 0x4b0;

/// Every frame archived since the level loaded, the newest last, the last
/// [`MAX_FRAMES`] kept.
pub struct FrameRing<F> {
    frames: VecDeque<Rc<F>>,
    /// Frames archived since the level loaded.
    count: i32,
    /// `count` as the last frame archived with no client to read it left
    /// it ([`Self::push_unread`]).
    unread: i32,
}

impl<F> Default for FrameRing<F> {
    fn default() -> Self {
        FrameRing {
            frames: VecDeque::new(),
            count: 0,
            unread: 0,
        }
    }
}

impl<F> FrameRing<F> {
    /// The newest frame, which a push shares unchanged storage with.
    pub fn last(&self) -> Option<&Rc<F>> {
        self.frames.back()
    }

    /// Keeps `frame` as the newest, dropping the oldest past [`MAX_FRAMES`].
    pub fn push(&mut self, frame: F) {
        if self.frames.len() >= MAX_FRAMES as usize {
            self.frames.pop_front();
        }
        self.frames.push_back(Rc::new(frame));
        self.count += 1;
    }

    /// [`Self::push`] of a frame built while only bots were connected, which
    /// holds no entity.
    pub fn push_unread(&mut self, frame: F) {
        self.push(frame);
        self.unread = self.count;
    }

    /// The frame at an absolute index, while it is still kept.
    pub fn frame(&self, index: i32) -> Option<&Rc<F>> {
        let first = self.count - self.frames.len() as i32;
        usize::try_from(index.checked_sub(first)?)
            .ok()
            .and_then(|i| self.frames.get(i))
    }

    /// The lookup both engines make of a positive age with the archive on
    /// (cod_lnxded 0x808eeb8, cod2 0x195a06 and 0x195f84): the frame
    /// `sv_fps * age / 1000` back, clamped to the last [`MAX_FRAMES`] and to
    /// the first frame with the age rewritten to match, then the first
    /// kept frame from there; none sets the age to 0. `reader` is whether
    /// the asker is sent the frame's entities: the first frame is then the
    /// one after the last unread, so a killcam reaching past it is trimmed as
    /// one past the level's start is. A bot's killcam and the antilag's
    /// rewind read the clients' views alone, which every frame holds.
    pub fn lookup(&self, age_ms: &mut i32, sv_fps: i32, reader: bool) -> Option<i32> {
        let first = if reader { self.unread } else { 0 };
        let cur = self.count;
        let back = (i64::from(*age_ms) * i64::from(sv_fps) / 1000).min(i64::from(i32::MAX));
        let mut index = cur.saturating_sub(back as i32);
        let floor = cur - MAX_FRAMES;
        if index < floor {
            *age_ms = (cur - floor) * 1000 / sv_fps;
            index = floor;
        }
        if index < first {
            *age_ms = (cur - first) * 1000 / sv_fps;
            index = first;
        }
        let found = (index..cur).find(|&i| self.frame(i).is_some());
        if found.is_none() {
            *age_ms = 0;
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reader_s_replay_starts_after_the_last_unread_frame() {
        let mut r = FrameRing::default();
        for _ in 0..40 {
            r.push_unread(());
        }
        let look = |r: &FrameRing<()>, mut age: i32, reader| (r.lookup(&mut age, 20, reader), age);
        assert_eq!(look(&r, 9000, false), (Some(0), 2000));
        assert_eq!(look(&r, 9000, true), (None, 0));
        for _ in 0..10 {
            r.push(());
        }
        assert_eq!(look(&r, 1000, false), (Some(30), 1000));
        assert_eq!(look(&r, 9000, true), (Some(40), 500));
        assert_eq!(look(&r, 250, true), (Some(45), 250));
    }
}
