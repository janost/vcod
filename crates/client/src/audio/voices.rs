//! Live-voice bookkeeping, independent of kira
//! (docs/research/cod11-sound-system.md, sections 2 and 4).

use std::sync::Arc;
use std::time::Instant;
use vcod_common::fguard;

use glam::{Mat3, Vec3};

use crate::audio::alias::{ChannelRow, ChannelVolumes, MasterSlave};
use crate::audio::cod2::VfCurve;
use crate::audio::cues::Source;
use crate::audio::spatial::{Listener, Toward, falloff, toward};

pub type VoiceId = u64;

pub use vcod_common::net::protocol::ENTITYNUM_WORLD;

/// Retail's voice pools: 32 3D samples, 32 2D samples, 13 streams of which 0-4
/// are reserved (CoDMP.exe 0x44ba30, 0x44bb70; research doc, section 2).
pub const SPATIAL_POOL: usize = 32;
pub const FLAT_POOL: usize = 32;
pub const STREAM_POOL: usize = 8;
/// CoD2's and CoD4's 2D samples, and CoD2's streams, 13 less 3 (cod2-sound.md 5.3,
/// cod4-sound.md 3.1).
pub const SMALL_FLAT_POOL: usize = 8;
pub const COD2_STREAM_POOL: usize = 10;

/// Whose pools, and whose choice of the voice a full one gives up.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Pools {
    /// 1.1, 1.5 and United Offensive.
    #[default]
    Cod1,
    Cod2,
    Cod4,
}

/// Which retail pool a voice occupies: the type decides, then the channel
/// (research doc, sections 2 and 10).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Pool {
    Spatial,
    Flat,
    Stream,
}

impl Pools {
    fn places(self, pool: Pool) -> usize {
        match (pool, self) {
            (Pool::Spatial, _) => SPATIAL_POOL,
            (Pool::Flat, Pools::Cod1) => FLAT_POOL,
            (Pool::Flat, Pools::Cod2 | Pools::Cod4) => SMALL_FLAT_POOL,
            (Pool::Stream, Pools::Cod2) => COD2_STREAM_POOL,
            (Pool::Stream, Pools::Cod1 | Pools::Cod4) => STREAM_POOL,
        }
    }
}

fn pool_of(v: &NewVoice) -> Pool {
    if v.streamed {
        Pool::Stream
    } else if v.channel.spatial {
        Pool::Spatial
    } else {
        Pool::Flat
    }
}

/// A cue admitted to the table. `replaced` are the voices the channel rule ended, `stolen` the
/// capacity victim; the caller stops both.
#[derive(Debug)]
pub struct Admitted {
    pub id: VoiceId,
    pub replaced: Vec<VoiceId>,
    pub stolen: Option<VoiceId>,
}

/// The channel, not the source, says whether it is 3D. A 2D voice keeps the entity for
/// replacement.
#[derive(Debug)]
pub struct NewVoice {
    pub source: Source,
    pub channel: ChannelRow,
    /// Linear, already sampled from the row's `vol` range.
    pub volume: f32,
    pub dist: (f32, f32),
    /// CoD2's falloff curve; `None` is CoD 1's straight line.
    pub curve: Option<Arc<VfCurve>>,
    pub master_slave: MasterSlave,
    pub looping: bool,
    /// Streamed rows play through kira's streaming path and occupy the
    /// stream pool.
    pub streamed: bool,
    /// Expected playback length, 0 for a loop; `None` while unknown, which never wins the
    /// earliest-end tiebreak.
    pub duration_ms: Option<u32>,
    /// Music or an ambient, which has a stream of its own outside the pool.
    pub protected: bool,
    /// The row's alias and file.
    pub row: (String, String),
}

struct Voice {
    id: VoiceId,
    new: NewVoice,
    /// `started + duration_ms`; `None` when the length is unknown.
    ends_at: Option<Instant>,
    /// Its place in its pool, retail's order of the voices that end together.
    slot: usize,
    /// A `Source::Tag`'s start in its entity's drawn frame (forward, left,
    /// up), taken on the first update that knows the entity.
    offset: Option<Vec3>,
    /// The file's, known once it is open; mono before.
    stereo: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VoiceUpdate {
    pub id: VoiceId,
    /// The volume handed to Miles, may exceed 1.0 (alias volumes go to 1.5).
    pub gain: f32,
    /// `None` for a 2D voice.
    pub toward: Option<Toward>,
    pub streamed: bool,
    pub stereo: bool,
}

pub struct VoiceTable {
    voices: Vec<Voice>,
    /// The frame's time, from which every voice it starts counts its end, as in retail.
    now: Instant,
    next_id: VoiceId,
    /// `None` is all 1.
    channel_volume: Option<ChannelVolumes>,
    /// CoD2's slave duck, `SND_GetLerpedSlavePercentage`'s 0..1 lerp
    /// (`g_snd` +0x274, Mac 0x49c02); `None` is CoD 1's cap.
    slave_lerp: Option<f32>,
    pools: Pools,
}

/// Entity identity for the replacement rule; a fixed point is
/// [`ENTITYNUM_WORLD`].
fn entity_of(source: &Source) -> u32 {
    match source {
        Source::Entity { num, .. } | Source::Tag { num, .. } => *num,
        Source::Point(_) => ENTITYNUM_WORLD,
    }
}

impl VoiceTable {
    pub fn new() -> VoiceTable {
        VoiceTable {
            voices: Vec::new(),
            now: Instant::now(),
            next_id: 0,
            channel_volume: None,
            slave_lerp: None,
            pools: Pools::default(),
        }
    }

    pub fn begin_frame(&mut self, now: Instant) {
        self.now = now;
    }

    fn end_in(&self, ms: u32) -> Instant {
        self.now + std::time::Duration::from_millis(u64::from(ms))
    }

    /// The voices a new one of a restricted row ends: those of its row on its entity
    /// (CoDMP.exe 0x44c7e0, research doc, section 2; iw3mp.exe 0x5c3050, cod4-sound.md 3.1).
    pub fn ended_by(&self, source: &Source, row: ChannelRow) -> Vec<VoiceId> {
        let ent = entity_of(source);
        let same = |x: &&Voice| x.new.channel.index == row.index && entity_of(&x.new.source) == ent;
        let voices = self.voices.iter().filter(|_| row.restricted);
        voices.filter(same).map(|x| x.id).collect()
    }

    pub fn use_pools(&mut self, pools: Pools) {
        self.pools = pools;
    }

    /// Ends what [`Self::ended_by`] names. At its row's limit `v` is refused, then a full pool
    /// gives up a voice or refuses `v` too. `is_finished` reports voices that stopped but are
    /// not reaped yet.
    pub fn add(
        &mut self,
        v: NewVoice,
        listener: &Listener,
        is_finished: impl Fn(VoiceId) -> bool,
    ) -> Option<Admitted> {
        let replaced = self.ended_by(&v.source, v.channel);
        self.voices.retain(|x| !replaced.contains(&x.id));
        let held = self.voices.iter().filter(|x| !x.new.protected);
        let held: Vec<&Voice> = held.collect();
        let on_row = held
            .iter()
            .filter(|x| x.new.channel.index == v.channel.index);
        if on_row.count() >= usize::from(v.channel.max_voices) {
            return None;
        }
        let pool = pool_of(&v);
        let in_pool = held.iter().filter(|x| pool_of(&x.new) == pool);
        let taken: Vec<usize> = in_pool.map(|x| x.slot).collect();
        let stolen = match self.pools {
            _ if v.protected || taken.len() < self.pools.places(pool) => None,
            Pools::Cod1 | Pools::Cod2 => Some(self.earliest_to_end(&v, &is_finished)?),
            Pools::Cod4 => Some(self.farthest(&v, listener, &is_finished)?),
        };
        if stolen.is_some_and(|id| !is_finished(id) && self.keeps_its_stream(id, &v, listener)) {
            return None;
        }
        let gone = stolen.and_then(|id| Some(self.voice(id)?.slot));
        let slot = gone.or_else(|| (0..).find(|s| !taken.contains(s)));
        if let Some(id) = stolen {
            self.remove(id);
        }
        let id = self.next_id;
        self.next_id += 1;
        self.voices.push(Voice {
            id,
            ends_at: v.duration_ms.map(|ms| self.end_in(ms)),
            slot: slot.unwrap_or_default(),
            new: v,
            offset: None,
            stereo: false,
        });
        Some(Admitted {
            id,
            replaced,
            stolen,
        })
    }

    /// Whether stream `id` stays, and `v` is refused: the same row's, and no farther off than `v`
    /// (CoD2MP_s.exe 0x44d056, cod2-sound.md 5.3; iw3mp.exe 0x5c2f60, cod4-sound.md 3.1).
    fn keeps_its_stream(&self, id: VoiceId, v: &NewVoice, listener: &Listener) -> bool {
        let off = |x: &NewVoice| x.source.pos().distance(listener.pos);
        self.pools != Pools::Cod1
            && self
                .voice(id)
                .is_some_and(|x| x.new.streamed && x.new.row == v.row && off(&x.new) <= off(v))
    }

    /// 1.1's and CoD2's choice from a full pool (0x44c350, research doc, section 2;
    /// CoD2MP_s.exe 0x44cb10, cod2-sound.md 5.3).
    fn earliest_to_end(
        &self,
        v: &NewVoice,
        is_finished: impl Fn(VoiceId) -> bool,
    ) -> Option<VoiceId> {
        let ent = entity_of(&v.source);
        let eligible = |x: &&Voice| {
            pool_of(&x.new) == pool_of(v)
                && !x.new.protected
                && x.new.channel.priority <= v.channel.priority
        };
        let rank = |x: &&Voice| {
            (
                // Retail takes a finished voice before running the preference
                // scan at all (research doc, section 2).
                !is_finished(x.id),
                entity_of(&x.new.source) != ent,
                x.new.channel.priority,
                x.ends_at.is_none(),
                x.ends_at,
                x.slot,
            )
        };
        let scan = self.voices.iter().filter(eligible);
        scan.min_by_key(rank).map(|x| x.id)
    }

    /// CoD4's (0x5c2b90; cod4-sound.md 3.1): a finished voice, else one on `v`'s entity, else the
    /// lowest priority, and among equals the farthest, for a 2D `v` the quietest. One of `v`'s own
    /// priority has to be farther or quieter than `v`.
    fn farthest(
        &self,
        v: &NewVoice,
        listener: &Listener,
        is_finished: impl Fn(VoiceId) -> bool,
    ) -> Option<VoiceId> {
        let in_pool = |x: &&Voice| pool_of(&x.new) == pool_of(v) && !x.new.protected;
        let pool = || self.voices.iter().filter(in_pool);
        if let Some(x) = pool().find(|x| is_finished(x.id)) {
            return Some(x.id);
        }
        let ent = entity_of(&v.source);
        let worth = |x: &NewVoice| match v.channel.spatial {
            true => -x.source.pos().distance(listener.pos),
            false => x.volume,
        };
        let rank = |x: &Voice| (entity_of(&x.new.source) != ent, x.new.channel.priority);
        let (x, (other, priority)) = pool()
            .filter(|x| x.new.channel.priority <= v.channel.priority)
            .map(|x| (x, rank(x)))
            .min_by(|(a, ra), (b, rb)| ra.cmp(rb).then(worth(&a.new).total_cmp(&worth(&b.new))))?;
        let goes = !other || priority < v.channel.priority || worth(&x.new) < worth(v);
        goes.then_some(x.id)
    }

    fn voice(&self, id: VoiceId) -> Option<&Voice> {
        self.voices.iter().find(|v| v.id == id)
    }

    fn voice_mut(&mut self, id: VoiceId) -> Option<&mut Voice> {
        self.voices.iter_mut().find(|v| v.id == id)
    }

    /// `None` once `id` has left the table (reaped or replaced), which
    /// is how loop bookkeeping tells running from lost.
    pub fn looping(&self, id: VoiceId) -> Option<bool> {
        self.voice(id).map(|v| v.new.looping)
    }

    /// The entity a voice plays on, [`ENTITYNUM_WORLD`] for a point.
    pub fn entity(&self, id: VoiceId) -> Option<u32> {
        self.voice(id).map(|v| entity_of(&v.new.source))
    }

    /// What the frame leaves of the voice in ms, `None` for one of no known length.
    pub fn duration_ms(&self, id: VoiceId) -> Option<i32> {
        let v = self.voice(id)?;
        let end = v.ends_at?;
        Some(end.saturating_duration_since(self.now).as_millis() as i32)
    }

    /// The voice's master or slave part.
    #[cfg(test)]
    pub fn master_slave(&self, id: VoiceId) -> Option<MasterSlave> {
        self.voice(id).map(|v| v.new.master_slave)
    }

    /// The voice's linear volume before distance, ducking and master.
    pub fn volume(&self, id: VoiceId) -> Option<f32> {
        self.voice(id).map(|v| v.new.volume)
    }

    #[cfg(test)]
    pub fn source(&self, id: VoiceId) -> Option<Source> {
        self.voice(id).map(|v| v.new.source)
    }

    /// Moves an entity voice to `pos`; one at a fixed point stays put.
    pub fn set_entity_pos(&mut self, id: VoiceId, pos: Vec3) {
        if let Some(v) = self.voice_mut(id)
            && let Source::Entity { pos: p, .. } = &mut v.new.source
        {
            *p = pos;
        }
    }

    pub fn set_volume(&mut self, id: VoiceId, volume: f32) {
        if let Some(v) = self.voice_mut(id) {
            v.new.volume = volume;
        }
    }

    /// A stream's length, once its file is open.
    pub fn set_duration(&mut self, id: VoiceId, ms: u32) {
        let ends_at = self.end_in(ms);
        if let Some(v) = self.voice_mut(id) {
            v.ends_at = Some(ends_at);
        }
    }

    pub fn set_stereo(&mut self, id: VoiceId, stereo: bool) {
        if let Some(v) = self.voice_mut(id) {
            v.stereo = stereo;
        }
    }

    /// The engine's per-channel volumes (CoDMP.exe `0x8e079c`, set through
    /// cgame syscall 0xd8), multiplied into every voice after the duck.
    pub fn set_channel_volumes(&mut self, volumes: ChannelVolumes) {
        self.channel_volume = (volumes != [1.0; 33]).then_some(volumes);
    }

    #[cfg(test)]
    pub fn channel_volumes(&self) -> ChannelVolumes {
        self.channel_volume.unwrap_or([1.0; 33])
    }

    pub fn remove(&mut self, id: VoiceId) {
        self.voices.retain(|v| v.id != id);
    }

    pub fn retain(&mut self, mut keep: impl FnMut(VoiceId) -> bool) {
        self.voices.retain(|v| keep(v.id));
    }

    /// Ducks slaves as CoD2 does ([`Self::advance_slave_lerp`]) instead of
    /// CoD 1's cap.
    pub fn use_slave_lerp(&mut self) {
        self.slave_lerp = Some(0.0);
    }

    /// `SND_Update` (Mac 0x4df64)'s step of the slave lerp over `ms`: up
    /// toward 1 while a master plays, down toward 0 otherwise, a whole
    /// swing taking `fade_ms` (`snd_slaveFadeTime`, 500); at 0 it jumps.
    pub fn advance_slave_lerp(&mut self, ms: f32, fade_ms: i32) {
        let Some(lerp) = self.slave_lerp else {
            return;
        };
        let master = self.master_live();
        let next = match (fade_ms, master) {
            (0, m) => f32::from(u8::from(m)),
            (f, true) => lerp + ms / f as f32,
            (f, false) => lerp - ms / f as f32,
        };
        self.slave_lerp = Some(fguard::clamp(next, 0.0, 1.0));
    }

    pub fn clear(&mut self) {
        self.voices.clear();
    }

    pub fn len(&self) -> usize {
        self.voices.len()
    }

    pub fn is_empty(&self) -> bool {
        self.voices.is_empty()
    }

    pub fn ids(&self) -> Vec<VoiceId> {
        self.voices.iter().map(|v| v.id).collect()
    }

    /// `entity_axes` (forward, left, up) turn a `Tag` source's offset. A `Slave(level)`
    /// voice is capped at `level` while a `Master` is live, before `master_volume`
    /// (research doc, section 4).
    pub fn update(
        &mut self,
        listener: &Listener,
        entity_pos: &dyn Fn(u32) -> Option<Vec3>,
        entity_axes: &dyn Fn(u32) -> Option<Mat3>,
        master_volume: f32,
    ) -> Vec<VoiceUpdate> {
        let master_live = self.master_live();
        let mut out = Vec::with_capacity(self.voices.len());
        for v in &mut self.voices {
            // Unconditional so a 2D voice's tracked position stays current
            // too.
            match &mut v.new.source {
                Source::Entity { num, pos } => {
                    if let Some(p) = entity_pos(*num) {
                        *pos = p;
                    }
                }
                Source::Tag { num, pos } => {
                    if let Some(p) = entity_pos(*num) {
                        let axis = entity_axes(*num).unwrap_or(Mat3::IDENTITY);
                        *pos = p + axis * *v.offset.get_or_insert(axis.transpose() * (*pos - p));
                    }
                }
                Source::Point(_) => {}
            }
            let mix = Mix {
                listener,
                master_live,
                slave_lerp: self.slave_lerp,
                channel_volume: self.channel_volume,
                master_volume,
            };
            out.push(mix.gain(v));
        }
        out
    }

    /// A new voice's first placement, no entity position known.
    pub fn update_one(
        &self,
        id: VoiceId,
        listener: &Listener,
        master_volume: f32,
    ) -> Option<VoiceUpdate> {
        let mix = Mix {
            listener,
            master_live: self.master_live(),
            slave_lerp: self.slave_lerp,
            channel_volume: self.channel_volume,
            master_volume,
        };
        self.voice(id).map(|v| mix.gain(v))
    }

    fn master_live(&self) -> bool {
        self.voices
            .iter()
            .any(|v| v.new.master_slave == MasterSlave::Master)
    }
}

/// What a voice's gain reads beside the voice ([`VoiceTable::update`]).
struct Mix<'a> {
    listener: &'a Listener,
    master_live: bool,
    slave_lerp: Option<f32>,
    channel_volume: Option<ChannelVolumes>,
    master_volume: f32,
}

impl Mix<'_> {
    fn gain(&self, v: &Voice) -> VoiceUpdate {
        let listener = self.listener;
        let (id, stereo) = (v.id, v.stereo);
        let v = &v.new;
        let (spatial_scale, toward) = if v.channel.spatial {
            let p = v.source.pos();
            let d = p.distance(listener.pos);
            let fall = match &v.curve {
                Some(c) => c.attenuate(d, v.dist.0, v.dist.1),
                None => falloff(d, v.dist.0, v.dist.1),
            };
            (fall, Some(toward(listener, p)))
        } else {
            (1.0, None)
        };
        let scaled = v.volume * spatial_scale;
        let capped = match (v.master_slave, self.slave_lerp) {
            // `SND_GetLerpedSlavePercentage`: 1 - (1 - pct) * lerp.
            (MasterSlave::Slave(pct), Some(lerp)) if lerp != 0.0 => {
                scaled * (1.0 - (1.0 - pct) * lerp)
            }
            (MasterSlave::Slave(level), None) if self.master_live => scaled.min(level),
            _ => scaled,
        };
        let channel = self.channel_volume.map_or(1.0, |c| {
            c.get(usize::from(v.channel.index)).copied().unwrap_or(1.0)
        });
        VoiceUpdate {
            id,
            gain: capped * self.master_volume * channel,
            toward,
            streamed: v.streamed,
            stereo,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::alias::Channel;
    use std::collections::HashMap;

    fn nv(source: Source, channel: Channel) -> NewVoice {
        NewVoice {
            source,
            channel: channel.row(),
            volume: 1.0,
            dist: (100.0, 1100.0),
            curve: None,
            master_slave: MasterSlave::None,
            looping: false,
            streamed: false,
            duration_ms: Some(500),
            protected: false,
            row: Default::default(),
        }
    }

    /// A 2D voice; the source is a placeholder.
    fn nv2d(channel: Channel) -> NewVoice {
        assert!(!channel.row().spatial, "{channel:?}");
        nv(Source::Point(Vec3::ZERO), channel)
    }

    fn put(t: &mut VoiceTable, v: NewVoice) -> VoiceId {
        let a = t.add(v, &Listener::default(), |_| false).unwrap();
        assert!(a.replaced.is_empty() && a.stolen.is_none());
        a.id
    }

    #[test]
    fn same_entity_and_channel_replaces_except_auto() {
        let mut t = VoiceTable::new();
        let ent = Source::Entity {
            num: 3,
            pos: Vec3::ZERO,
        };
        let a = put(&mut t, nv(ent, Channel::Weapon));
        let again = t
            .add(nv(ent, Channel::Weapon), &Listener::default(), |_| false)
            .unwrap();
        assert_eq!((again.replaced, again.stolen), (vec![a], None));
        put(&mut t, nv(ent, Channel::Body));
        put(&mut t, nv(ent, Channel::Auto));
        put(&mut t, nv(ent, Channel::Auto));
        let other = Source::Entity {
            num: 4,
            pos: Vec3::ZERO,
        };
        put(&mut t, nv(other, Channel::Weapon));
        assert_eq!(t.len(), 5);
    }

    #[test]
    fn world_points_replace_on_non_auto_channel_but_not_on_auto() {
        let mut t = VoiceTable::new();
        let a = put(&mut t, nv(Source::Point(Vec3::ZERO), Channel::Voice));
        let far = nv(Source::Point(Vec3::new(10.0, 0.0, 0.0)), Channel::Voice);
        let again = t.add(far, &Listener::default(), |_| false).unwrap();
        assert_eq!((again.replaced, again.stolen), (vec![a], None));
        assert_eq!(t.len(), 1);

        put(&mut t, nv(Source::Point(Vec3::ZERO), Channel::Auto));
        put(&mut t, nv(Source::Point(Vec3::ZERO), Channel::Auto));
        assert_eq!(t.len(), 3);
    }

    #[test]
    fn update_spatializes_points_and_tracks_entities() {
        let mut t = VoiceTable::new();
        let l = Listener::default();
        let p = put(&mut t, nv(Source::Point(l.right * 600.0), Channel::Auto));
        let e = put(
            &mut t,
            nv(
                Source::Entity {
                    num: 3,
                    pos: Vec3::ZERO,
                },
                Channel::Auto,
            ),
        );
        let loc = put(&mut t, nv2d(Channel::Auto2d));
        let mut pos = HashMap::new();
        pos.insert(3u32, -l.right * 100.0);
        let ups = t.update(&l, &|n| pos.get(&n).copied(), &|_| None, 1.0);
        let get = |id| ups.iter().find(|u| u.id == id).unwrap();
        assert!((get(p).gain - 0.5).abs() < 1e-5); // 600 into a 100..1100 range
        let right = |u: &VoiceUpdate| u.toward.unwrap().right;
        assert!((right(get(p)) - 1.0).abs() < 1e-5);
        assert_eq!(get(e).gain, 1.0);
        assert!((right(get(e)) + 1.0).abs() < 1e-5);
        assert_eq!((get(loc).gain, get(loc).toward), (1.0, None));
        // Entity gone from the map: keeps its last position.
        let ups = t.update(&l, &|_| None, &|_| None, 1.0);
        assert!((right(get_from(&ups, e)) + 1.0).abs() < 1e-5);
    }

    #[test]
    fn a_cod2_curve_shapes_the_falloff() {
        let mut t = VoiceTable::new();
        let l = Listener::default();
        let curve = VfCurve::parse("tewsnd", "SNDCURVE 3 0 1 0.25 0.8 1 0").unwrap();
        let mut v = nv(Source::Point(l.right * 350.0), Channel::Auto);
        v.curve = Some(Arc::new(curve));
        let id = put(&mut t, v);
        let flat = put(&mut t, nv2d(Channel::Auto2d));
        let again = put(&mut t, nv2d(Channel::Auto2d));
        let ups = t.update(&l, &|_| None, &|_| None, 1.0);
        // 350 is a quarter of the way through 100..1100: the knot's 0.8.
        assert!((get_from(&ups, id).gain - 0.8).abs() < 1e-5);
        assert_eq!(get_from(&ups, flat).gain, 1.0);
        assert_eq!(get_from(&ups, again).gain, 1.0);
    }

    #[test]
    fn a_tag_voice_follows_its_entity_at_the_start_offset() {
        let mut t = VoiceTable::new();
        let l = Listener::default();
        let tag = Vec3::new(30.0, 0.0, 60.0);
        let id = put(&mut t, nv(Source::Tag { num: 4, pos: tag }, Channel::Auto));
        let mut pos = HashMap::from([(4u32, Vec3::new(10.0, 0.0, 0.0))]);
        t.update(&l, &|n| pos.get(&n).copied(), &|_| None, 1.0);
        assert_eq!(t.source(id).unwrap().pos(), tag);
        pos.insert(4, Vec3::new(110.0, 50.0, 0.0));
        t.update(&l, &|n| pos.get(&n).copied(), &|_| None, 1.0);
        assert_eq!(t.source(id).unwrap().pos(), Vec3::new(130.0, 50.0, 60.0));
        t.update(&l, &|_| None, &|_| None, 1.0);
        assert_eq!(t.source(id).unwrap().pos(), Vec3::new(130.0, 50.0, 60.0));
    }

    /// cgame `vmMain` 13.
    #[test]
    fn a_tag_voice_turns_with_its_entity() {
        let axis = |yaw: f32| {
            let [f, l, u] = vcod_common::pmove::aim::angles_to_axis_msvc([0.0, yaw, 0.0]);
            Mat3::from_cols(f.into(), l.into(), u.into())
        };
        let mut t = VoiceTable::new();
        let l = Listener::default();
        let origin = Vec3::new(10.0, 0.0, 0.0);
        let tag = Vec3::new(40.0, 0.0, 60.0);
        let id = put(&mut t, nv(Source::Tag { num: 4, pos: tag }, Channel::Auto));
        let pos = HashMap::from([(4u32, origin)]);
        let mut axes = HashMap::from([(4u32, axis(0.0))]);
        t.update(
            &l,
            &|n| pos.get(&n).copied(),
            &|n| axes.get(&n).copied(),
            1.0,
        );
        assert_eq!(t.source(id).unwrap().pos(), tag);
        axes.insert(4, axis(90.0));
        t.update(
            &l,
            &|n| pos.get(&n).copied(),
            &|n| axes.get(&n).copied(),
            1.0,
        );
        let got = t.source(id).unwrap().pos();
        assert!(got.abs_diff_eq(Vec3::new(10.0, 30.0, 60.0), 1e-4), "{got}");
        // Started while the entity faced 90: the offset is taken in that frame.
        let id = put(
            &mut t,
            nv(Source::Tag { num: 4, pos: got }, Channel::Weapon),
        );
        t.update(
            &l,
            &|n| pos.get(&n).copied(),
            &|n| axes.get(&n).copied(),
            1.0,
        );
        axes.insert(4, axis(180.0));
        t.update(
            &l,
            &|n| pos.get(&n).copied(),
            &|n| axes.get(&n).copied(),
            1.0,
        );
        let got = t.source(id).unwrap().pos();
        assert!(got.abs_diff_eq(Vec3::new(-20.0, 0.0, 60.0), 1e-4), "{got}");
    }

    fn get_from(ups: &[VoiceUpdate], id: VoiceId) -> &VoiceUpdate {
        ups.iter().find(|u| u.id == id).unwrap()
    }

    #[test]
    fn master_volume_and_row_volume_scale_gain() {
        let mut t = VoiceTable::new();
        let mut v = nv2d(Channel::Auto2d);
        v.volume = 1.5;
        let id = put(&mut t, v);
        let ups = t.update(&Listener::default(), &|_| None, &|_| None, 0.5);
        assert!((get_from(&ups, id).gain - 0.75).abs() < 1e-5);
    }

    #[test]
    fn channel_volumes_scale_their_channel() {
        let mut t = VoiceTable::new();
        let w = put(&mut t, nv(Source::Point(Vec3::ZERO), Channel::Weapon));
        let m = put(&mut t, nv2d(Channel::Menu));
        let mut vols = [1.0; 33];
        vols[Channel::Weapon as usize] = 0.1;
        t.set_channel_volumes(vols);
        let ups = t.update(&Listener::default(), &|_| None, &|_| None, 1.0);
        assert!((get_from(&ups, w).gain - 0.1).abs() < 1e-6);
        assert_eq!(get_from(&ups, m).gain, 1.0);
    }

    #[test]
    fn master_ducks_slaves_while_playing() {
        let mut t = VoiceTable::new();
        let mut slave = nv2d(Channel::Auto2d);
        slave.master_slave = MasterSlave::Slave(0.25);
        let s = put(&mut t, slave);
        let ups = t.update(&Listener::default(), &|_| None, &|_| None, 1.0);
        assert_eq!(get_from(&ups, s).gain, 1.0);
        let mut master = nv2d(Channel::Auto2d);
        master.master_slave = MasterSlave::Master;
        let m = put(&mut t, master);
        let ups = t.update(&Listener::default(), &|_| None, &|_| None, 1.0);
        assert!((get_from(&ups, s).gain - 0.25).abs() < 1e-5);
        assert_eq!(get_from(&ups, m).gain, 1.0);
        t.remove(m);
        let ups = t.update(&Listener::default(), &|_| None, &|_| None, 1.0);
        assert_eq!(get_from(&ups, s).gain, 1.0);
    }

    /// `1 - (1 - pct) * lerp`, over `snd_slaveFadeTime`.
    #[test]
    fn cod2_slaves_duck_along_the_lerp() {
        let mut t = VoiceTable::new();
        t.use_slave_lerp();
        let mut slave = nv2d(Channel::Auto2d);
        slave.volume = 0.2;
        slave.master_slave = MasterSlave::Slave(0.25);
        let s = put(&mut t, slave);
        let gain = |t: &mut VoiceTable| {
            let l = Listener::default();
            let ups = t.update(&l, &|_| None, &|_| None, 1.0);
            get_from(&ups, s).gain
        };
        assert_eq!(gain(&mut t), 0.2);
        let mut master = nv2d(Channel::Auto2d);
        master.master_slave = MasterSlave::Master;
        let m = put(&mut t, master);
        // Not yet stepped: the lerp is still 0.
        assert_eq!(gain(&mut t), 0.2);
        t.advance_slave_lerp(250.0, 500);
        // Half way: 1 - 0.75 * 0.5, below the cap CoD 1 would leave alone.
        assert!((gain(&mut t) - 0.2 * 0.625).abs() < 1e-6);
        t.advance_slave_lerp(400.0, 500);
        assert!((gain(&mut t) - 0.2 * 0.25).abs() < 1e-6);
        t.remove(m);
        t.advance_slave_lerp(100.0, 500);
        assert!((gain(&mut t) - 0.2 * (1.0 - 0.75 * 0.8)).abs() < 1e-6);
        // `snd_slaveFadeTime` 0 jumps.
        t.advance_slave_lerp(1.0, 0);
        assert_eq!(gain(&mut t), 0.2);
    }

    /// A 2D voice cannot tell `min(scale * v, level)` from `min(v, level) *
    /// scale`; a spatial one at falloff 0.5 can.
    #[test]
    fn duck_cap_applies_before_spatial_scale_and_master_volume() {
        let mut t = VoiceTable::new();
        let l = Listener::default();
        let mut slave = nv(Source::Point(l.right * 600.0), Channel::Auto);
        slave.volume = 1.0;
        slave.master_slave = MasterSlave::Slave(0.25);
        let s = put(&mut t, slave);
        let mut master = nv2d(Channel::Auto2d);
        master.master_slave = MasterSlave::Master;
        put(&mut t, master);
        // falloff(600, 100, 1100) = 0.5; min(0.5, 0.25) * 0.5 = 0.125.
        let ups = t.update(&l, &|_| None, &|_| None, 0.5);
        assert!((get_from(&ups, s).gain - 0.125).abs() < 1e-5);

        // Cap above scale*v; min(0.5, 0.75) * 0.5 = 0.25.
        let mut t = VoiceTable::new();
        let mut slave = nv(Source::Point(l.right * 600.0), Channel::Auto);
        slave.volume = 1.0;
        slave.master_slave = MasterSlave::Slave(0.75);
        let s = put(&mut t, slave);
        let mut master = nv2d(Channel::Auto2d);
        master.master_slave = MasterSlave::Master;
        put(&mut t, master);
        let ups = t.update(&l, &|_| None, &|_| None, 0.5);
        assert!((get_from(&ups, s).gain - 0.25).abs() < 1e-5);
    }

    /// Fills the spatial pool with `auto` voices on entity 9 and returns
    /// their ids in add order.
    fn fill_auto(t: &mut VoiceTable, n: usize) -> Vec<VoiceId> {
        (0..n)
            .map(|_| {
                put(
                    t,
                    nv(
                        Source::Entity {
                            num: 9,
                            pos: Vec3::ZERO,
                        },
                        Channel::Auto,
                    ),
                )
            })
            .collect()
    }

    #[test]
    fn full_pool_steals_the_earliest_ending_candidate() {
        let mut t = VoiceTable::new();
        let ids = fill_auto(&mut t, SPATIAL_POOL);
        let first = ids[0];
        // All candidates are auto and end at the same duration; the earliest
        // added ends earliest, so the first voice dies.
        let newcomer = Source::Entity {
            num: 10,
            pos: Vec3::ZERO,
        };
        let a = t
            .add(nv(newcomer, Channel::Auto), &Listener::default(), |_| false)
            .unwrap();
        assert!(a.replaced.is_empty(), "auto never replaces");
        assert_eq!(a.stolen, Some(first));
        assert!(t.ids().contains(&a.id));
        assert_eq!(t.len(), SPATIAL_POOL);
    }

    #[test]
    fn steal_prefers_the_newcomers_entity_then_lowest_channel_then_end() {
        let mut t = VoiceTable::new();
        // Same-entity voice but latest channel among candidates.
        let same_ent_low_channel = put(
            &mut t,
            nv(
                Source::Entity {
                    num: 7,
                    pos: Vec3::ZERO,
                },
                Channel::Weapon,
            ),
        );
        for i in 0..SPATIAL_POOL - 1 {
            put(
                &mut t,
                nv(
                    Source::Entity {
                        num: 100 + i as u32,
                        pos: Vec3::ZERO,
                    },
                    Channel::Auto,
                ),
            );
        }
        let newcomer = Source::Entity {
            num: 7,
            pos: Vec3::ZERO,
        };
        let a = t
            .add(nv(newcomer, Channel::Body), &Listener::default(), |_| false)
            .unwrap();
        assert_eq!(a.stolen, Some(same_ent_low_channel));
    }

    #[test]
    fn finished_voices_are_stolen_first() {
        let mut t = VoiceTable::new();
        let ids = fill_auto(&mut t, SPATIAL_POOL);
        let finished = ids[SPATIAL_POOL - 1];
        let victim = |id: VoiceId| id == finished;
        let a = t.add(
            nv(Source::Point(Vec3::ZERO), Channel::Auto),
            &Listener::default(),
            victim,
        );
        assert_eq!(a.unwrap().stolen, Some(finished));
    }

    #[test]
    fn a_higher_channel_cannot_steal_down_and_a_lower_pool_is_untouched() {
        // The flat pool is full of 2D auto voices.
        let mut t = VoiceTable::new();
        for _ in 0..FLAT_POOL {
            put(&mut t, nv2d(Channel::Auto2d));
        }
        // A spatial newcomer finds its own pool empty: no cross-pool stealing.
        let v = put(&mut t, nv(Source::Point(Vec3::ZERO), Channel::Body));
        assert_eq!(t.len(), FLAT_POOL + 1);

        // Fill the spatial pool with body voices only.
        let mut t2 = VoiceTable::new();
        for i in 0..SPATIAL_POOL {
            put(
                &mut t2,
                nv(
                    Source::Entity {
                        num: i as u32,
                        pos: Vec3::ZERO,
                    },
                    Channel::Body,
                ),
            );
        }
        // An auto sound may not touch them.
        assert!(
            t2.add(
                nv(Source::Point(Vec3::ZERO), Channel::Auto),
                &Listener::default(),
                |_| false
            )
            .is_none()
        );
        assert_eq!(t2.len(), SPATIAL_POOL);
        let _ = v;
    }

    #[test]
    fn streams_and_protected_voices() {
        let mut t = VoiceTable::new();
        let mut ambient = nv2d(Channel::Local);
        ambient.streamed = true;
        ambient.duration_ms = None;
        ambient.protected = true;
        let amb_id = put(&mut t, ambient);
        // Distinct entities: world-space same-channel sounds would replace
        // each other before capacity ever comes into play.
        for i in 0..STREAM_POOL {
            let mut s = nv(
                Source::Entity {
                    num: 100 + i as u32,
                    pos: Vec3::ZERO,
                },
                Channel::Voice,
            );
            s.streamed = true;
            s.duration_ms = None;
            put(&mut t, s);
        }
        assert_eq!(t.len(), STREAM_POOL + 1);
        // The pool is full of endless voices on other entities; the protected
        // ambient takes no place in it and survives every steal.
        let mut s = nv(Source::Point(Vec3::ZERO), Channel::Voice);
        s.streamed = true;
        s.duration_ms = None;
        assert!(
            t.add(s, &Listener::default(), |_| false)
                .unwrap()
                .stolen
                .is_some()
        );
        assert!(t.ids().contains(&amb_id));
        // A loaded 2D voice goes to the flat pool; its own channel keeps the
        // replacement rule off the world-space streams.
        let other = nv2d(Channel::Menu);
        put(&mut t, other);
        assert_eq!(t.ids().len(), STREAM_POOL + 2);
    }
}
