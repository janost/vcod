//! The frame archive the killcam replays: the engine's ring of every frame's
//! playerstates, entities and roster, the lookup that turns a client's
//! `archivetime` into a frame and trims it, and the time shift a replayed
//! frame carries (docs/research/cod11-spectator-follow.md, section 12).

use std::collections::BTreeMap;
use std::rc::Rc;

use vcod_common::mapworld::Visibility;
use vcod_common::net::msg::{self, EsField, PsField, hud_field};
use vcod_common::net::protocol::Cod1Wire;

use crate::engine::archive::FrameRing;
use crate::game::temp_entity::Scope;

pub use crate::engine::archive::MAX_FRAMES;
/// `sv_fps`, which turns an age into frames.
const SV_FPS: i32 = 1000 / crate::server::FRAME_MS;

/// One entity of a [`WorldFrame`]: as the cull reads it, in vcod's (1.1's)
/// numbering, and as the wire sends it, put into the protocol's once per
/// frame ([`crate::game::wire::entity_to_protocol`]). The two share one
/// allocation where they agree.
#[derive(Clone, Debug, PartialEq)]
pub struct FrameEntity {
    pub cull: Rc<msg::EntityState>,
    pub wire: Rc<msg::EntityState>,
}

impl FrameEntity {
    pub fn new(e: msg::EntityState, p: &Cod1Wire) -> Self {
        let cull = Rc::new(e);
        let wire = if p.et_events == vcod_common::net::events::ET_EVENTS {
            cull.clone()
        } else {
            let mut e = (*cull).clone();
            crate::game::wire::entity_to_protocol(p, &mut e);
            Rc::new(e)
        };
        FrameEntity { cull, wire }
    }
}

/// What one frame's snapshots take their entities and roster from, built once
/// per frame and kept by the archive as it was sent.
#[derive(Clone, Default)]
pub struct WorldFrame {
    /// Culled per client against its PVS: the map's entities, the bodies and
    /// every linked player.
    pub culled: BTreeMap<u32, FrameEntity>,
    /// The frame's temp entities, each with the snapshots it is scoped to.
    pub temps: Vec<(Scope, FrameEntity)>,
    /// `SVF_BROADCAST` entities outside the temp block, the missiles and
    /// whatever `playSound` touched: sent with no cull.
    pub broadcast: BTreeMap<u32, FrameEntity>,
    pub roster: Rc<BTreeMap<u32, msg::ClientState>>,
    /// Built while only bots were connected: the time alone, no entity and
    /// no roster, since nobody is sent them.
    pub unread: bool,
    /// The frame's level time, where the cull places a moving entity.
    pub time: i32,
    /// 1.5's and UO's fog cull, squared (`crate::world::fog_cull`).
    pub fog: Option<f32>,
    /// The doors, culled off their last link's `r.absmin`/`r.absmax`: a
    /// door keyed by `angles` sends them in `apos` before its first move
    /// turns it, and links unturned till then (movers doc 26.5).
    pub links: BTreeMap<u32, ([f32; 3], [f32; 3])>,
}

/// One entity's half of the snapshot cull, the same for every viewer.
enum Cull {
    Sent,
    Unsent,
    Link(crate::world::EntityLink),
}

/// Where a [`WorldFrame`]'s entities stand in the map, `SV_LinkEntity`'s
/// clusters: worked out for the first viewer of a snapshot round and read by
/// the rest. It lives for that round alone and belongs to that one frame, so
/// no move, free or map change can outdate it; the archive keeps none (1200
/// frames of them would take tens of MB).
pub struct FrameCull {
    /// By [`WorldFrame::culled`]'s order.
    culled: Vec<Cull>,
    /// By [`WorldFrame::temps`]' order.
    temps: Vec<Cull>,
}

impl WorldFrame {
    /// Every entity's half of the cull ([`FrameCull`]), at the frame's time.
    fn cull(&self, vis: Option<&Visibility>, p: &Cod1Wire) -> FrameCull {
        let link = |e: &msg::EntityState| match vis {
            Some(vis) => Cull::Link(match self.links.get(&e.number) {
                Some(&(lo, hi)) => (vis.link_clusters(lo, hi), lo, hi),
                None => crate::world::entity_link(vis, e, self.time, p),
            }),
            None => Cull::Sent,
        };
        // A UO sound blend goes wherever its vehicle would.
        let of = |e: &msg::EntityState| match crate::game::wire::sound_blend_vehicle(p, e) {
            Some(v) if self.broadcast.contains_key(&v) => Cull::Sent,
            Some(v) => (self.culled.get(&v)).map_or(Cull::Unsent, |v| link(&v.cull)),
            None => link(e),
        };
        FrameCull {
            culled: self.culled.values().map(|e| of(&e.cull)).collect(),
            temps: (self.temps.iter())
                .map(|(scope, e)| match scope {
                    Scope::Broadcast => Cull::Sent,
                    _ => of(&e.cull),
                })
                .collect(),
        }
    }

    /// The entity list of a snapshot whose `ps.clientNum` is `client_num` and
    /// whose eye is `eye`: that client's own entity left out, the
    /// single-client scopes tested against it, the rest culled from the eye
    /// unless broadcast; nothing at all from an eye in a solid leaf. `shift`
    /// is added to every non-zero time a replayed entity carries
    /// (0x808f130's archive arm). `cull` is this frame's own, `None` until
    /// the round's first viewer fills it.
    pub fn entities_for(
        &self,
        cull: &mut Option<FrameCull>,
        client_num: usize,
        eye: [f32; 3],
        vis: Option<&Visibility>,
        shift: i32,
        p: &Cod1Wire,
    ) -> BTreeMap<u32, Rc<msg::EntityState>> {
        let viewer = vis.map(|v| (v, crate::world::Viewer::at(v, eye)));
        if viewer.is_some_and(|(_, v)| v.sees_nothing()) {
            return BTreeMap::new();
        }
        let cull = cull.get_or_insert_with(|| self.cull(vis, p));
        let seen = |c: &Cull| match (c, &viewer) {
            // An entity touching no cluster is not sent, on 1.1 too.
            (Cull::Link(l), Some((vis, v))) => {
                crate::world::link_in_view(vis, || *v, l, false, self.fog)
            }
            (Cull::Link(_), None) | (Cull::Sent, _) => true,
            (Cull::Unsent, _) => false,
        };
        let times = (shift != 0).then(|| entity_time_fields(p));
        // The shifted times and the fields the protocol renumbers are apart,
        // so shifting the wire form is shifting before the renumbering. A live
        // frame shares the frame's state.
        let take = |e: &FrameEntity| match &times {
            Some(times) => {
                let mut e = (*e.wire).clone();
                shift_times(&mut e.fields, times, shift);
                Rc::new(e)
            }
            None => e.wire.clone(),
        };
        let mut out = BTreeMap::new();
        for ((n, e), c) in self.culled.iter().zip(&cull.culled) {
            if *n != client_num as u32 && seen(c) {
                out.insert(*n, take(e));
            }
        }
        for ((scope, e), c) in self.temps.iter().zip(&cull.temps) {
            if scope.admits(client_num) && seen(c) {
                out.insert(e.cull.number, take(e));
            }
        }
        for (n, e) in self
            .broadcast
            .iter()
            .filter(|(n, _)| **n != client_num as u32)
        {
            out.insert(*n, take(e));
        }
        out
    }
}

/// One client's own view as `GetFollowPlayerState` answers it at the end of a
/// frame: its playerstate with the archived HUD half and the objectives, and
/// where the copy's eye, view and feet were.
#[derive(Clone, Debug, PartialEq)]
pub struct ArchivedView {
    pub ps: msg::PlayerState,
    pub eye: [f32; 3],
    /// Degrees, wire convention.
    pub angles: [f32; 3],
    pub origin: [f32; 3],
}

/// One archived frame.
pub struct Frame {
    /// `svs.time` when it was archived.
    pub time: i32,
    pub world: WorldFrame,
    /// By slot: the view of every client whose own view was on. A client not
    /// connected, spectating or at intermission has none, and a request for
    /// it fails (0x808ef7c).
    pub clients: Vec<Option<Rc<ArchivedView>>>,
}

/// Where a follow's copy comes from (`trap_GetArchivedPlayerState`,
/// 0x808ef7c).
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// The client as that frame archived it.
    Archived {
        frame: i32,
        view: Rc<ArchivedView>,
    },
    /// No frame for the age and an age below 1: the client's live state.
    Live,
    None,
}

/// The engine's archive: on only once script has called `setarchive(true)`,
/// cleared by every map load and restart (0x808b4ac, 0x808b2c8).
#[derive(Default)]
pub struct Archive {
    on: bool,
    ring: FrameRing<Frame>,
}

impl Archive {
    pub fn is_on(&self) -> bool {
        self.on
    }

    pub fn set_on(&mut self, on: bool) {
        self.on = on;
    }

    /// The level boundary's reset: off, and nothing kept.
    pub fn clear(&mut self) {
        *self = Archive::default();
    }

    /// Keeps `frame` as the newest, dropping the oldest past [`MAX_FRAMES`].
    /// An entity or roster identical to the last frame's shares its storage.
    pub fn push(&mut self, mut frame: Frame) {
        if let Some(last) = self.ring.last() {
            share_unchanged(&mut frame.world.culled, &last.world.culled);
            share_unchanged(&mut frame.world.broadcast, &last.world.broadcast);
            if frame.world.roster == last.world.roster {
                frame.world.roster = last.world.roster.clone();
            }
        }
        if frame.world.unread {
            self.ring.push_unread(frame);
        } else {
            self.ring.push(frame);
        }
    }

    /// The frame at an absolute index, while it is still kept.
    pub fn frame(&self, index: i32) -> Option<&Rc<Frame>> {
        self.ring.frame(index)
    }

    /// `0x808eeb8`: the frame `age_ms` back. An age reaching past the last
    /// [`MAX_FRAMES`] or before the first frame is trimmed to what is kept,
    /// and an age that finds no frame at all becomes 0; both are written back
    /// through `age_ms`, which is the script's `archivetime`. Off, or asked
    /// for an age below 1, it answers nothing and leaves the age alone.
    /// `reader` as [`FrameRing::lookup`]'s: the asker is no bot.
    pub fn lookup(&self, age_ms: &mut i32, reader: bool) -> Option<i32> {
        if !self.on || *age_ms < 1 {
            return None;
        }
        self.ring.lookup(age_ms, SV_FPS, reader)
    }

    /// `trap_GetArchivedPlayerState` (0x808ef7c) for `client` at `age_ms`,
    /// trimming the age as [`Self::lookup`] does. `live` is whether the
    /// client could be followed live, which is what an age below 1 with no
    /// frame falls back to.
    pub fn player_state(
        &self,
        client: usize,
        age_ms: &mut i32,
        live: bool,
        reader: bool,
    ) -> Source {
        match self.lookup(age_ms, reader) {
            Some(frame) => match self
                .frame(frame)
                .and_then(|f| f.clients.get(client).cloned().flatten())
            {
                Some(view) => Source::Archived { frame, view },
                None => Source::None,
            },
            None if *age_ms < 1 && live => Source::Live,
            None => Source::None,
        }
    }
}

fn share_unchanged(new: &mut BTreeMap<u32, FrameEntity>, old: &BTreeMap<u32, FrameEntity>) {
    for (n, e) in new.iter_mut() {
        if let Some(o) = old.get(n)
            && o.cull == e.cull
        {
            *e = o.clone();
        }
    }
}

/// The entity times a replay shifts: `pos.trTime`, `apos.trTime`, `time` and
/// `time2` (the four adds in 0x808f130's archive arm).
fn entity_time_fields(p: &Cod1Wire) -> Vec<usize> {
    [
        EsField::PosTrTime,
        EsField::AposTrTime,
        EsField::Time,
        EsField::Time2,
    ]
    .into_iter()
    .filter_map(|f| f.slot(p))
    .collect()
}

/// The playerstate times a replay shifts (0x808ef7c): `deltaTime` takes the
/// age whatever it held, and these only when non-zero.
const PS_TIMES: [PsField; 6] = [
    PsField::CommandTime,
    PsField::PmTime,
    PsField::IFoliageSoundTime,
    PsField::JumpTime,
    PsField::ViewHeightLerpTime,
    PsField::ShellshockTime,
];

/// The four times of each archived HUD element a replay shifts.
const HUD_TIMES: [usize; 4] = [
    hud_field::FADE_START_TIME,
    hud_field::SCALE_START_TIME,
    hud_field::MOVE_START_TIME,
    hud_field::TIME,
];

fn shift_times(fields: &mut [i32], which: &[usize], shift: i32) {
    for &i in which {
        if fields[i] != 0 {
            fields[i] = fields[i].wrapping_add(shift);
        }
    }
}

/// The playerstate a replay of `view` puts on the wire, `shift` ms after it
/// was archived.
pub fn replayed_ps(view: &ArchivedView, shift: i32, p: &Cod1Wire) -> msg::PlayerState {
    let mut ps = view.ps.clone();
    let which: Vec<usize> = PS_TIMES.into_iter().filter_map(|f| f.slot(p)).collect();
    shift_times(&mut ps.fields, &which, shift);
    if let Some(i) = PsField::DeltaTime.slot(p) {
        ps.fields[i] = ps.fields[i].wrapping_add(shift);
    }
    for h in &mut ps.arrays.hud_archived {
        shift_times(&mut h.fields, &HUD_TIMES, shift);
    }
    ps
}

#[cfg(test)]
mod tests {
    use super::*;
    use vcod_common::net::protocol::PROTOCOL_V1;

    const P: &Cod1Wire = &PROTOCOL_V1;

    fn entity(n: u32, x: f32) -> FrameEntity {
        let mut e = msg::EntityState::null(P);
        e.number = n;
        e.fields[msg::EntityState::field_index(P, "pos.trBase[0]").unwrap()] = x.to_bits() as i32;
        FrameEntity::new(e, P)
    }

    fn view(slot: i32, command_time: i32) -> Rc<ArchivedView> {
        let mut ps = msg::PlayerState::null(P);
        ps.fields[msg::PlayerState::field_index(P, "clientNum").unwrap()] = slot;
        ps.fields[msg::PlayerState::field_index(P, "commandTime").unwrap()] = command_time;
        Rc::new(ArchivedView {
            ps,
            eye: [0.0; 3],
            angles: [0.0; 3],
            origin: [0.0; 3],
        })
    }

    /// `n` frames at 50 ms apart, the newest at `n * 50`, client 1 in each.
    fn archive(n: i32) -> Archive {
        let mut a = Archive::default();
        a.set_on(true);
        for i in 1..=n {
            a.push(Frame {
                time: i * 50,
                world: WorldFrame::default(),
                clients: vec![None, Some(view(1, i * 50))],
            });
        }
        a
    }

    #[test]
    fn an_age_is_that_many_frames_back() {
        let a = archive(400);
        let mut age = 9000;
        assert_eq!(a.lookup(&mut age, true), Some(400 - 180));
        assert_eq!(age, 9000);
    }

    /// The stock killcam asks for 9 s on a level younger than that and reads
    /// back what the archive could serve.
    #[test]
    fn an_age_before_the_first_frame_is_trimmed_to_the_level_s_length() {
        let a = archive(60);
        let mut age = 9000;
        assert_eq!(a.lookup(&mut age, true), Some(0));
        assert_eq!(age, 3000);
    }

    #[test]
    fn an_age_past_the_kept_frames_is_trimmed_to_them() {
        let a = archive(2000);
        let mut age = 100_000;
        assert_eq!(a.lookup(&mut age, true), Some(2000 - MAX_FRAMES));
        assert_eq!(age, 60_000);
        assert!(a.frame(2000 - MAX_FRAMES - 1).is_none());
        assert!(a.frame(1999).is_some());
    }

    #[test]
    fn off_or_no_age_answers_nothing_and_leaves_the_age() {
        let mut a = archive(400);
        let mut age = 0;
        assert_eq!(a.lookup(&mut age, true), None);
        assert_eq!(age, 0);
        a.set_on(false);
        let mut age = 9000;
        assert_eq!(a.lookup(&mut age, true), None);
        assert_eq!(age, 9000);
    }

    /// An age under one frame lands on the frame not archived yet.
    #[test]
    fn an_age_that_finds_no_frame_becomes_zero() {
        let a = archive(400);
        let mut age = 30;
        assert_eq!(a.lookup(&mut age, true), None);
        assert_eq!(age, 0);
        let empty = archive(0);
        let mut age = 9000;
        assert_eq!(empty.lookup(&mut age, true), None);
        assert_eq!(age, 0);
    }

    #[test]
    fn a_client_the_frame_did_not_archive_fails_and_no_frame_falls_back_to_live() {
        let a = archive(400);
        let mut age = 9000;
        match a.player_state(1, &mut age, true, true) {
            Source::Archived { frame, view } => {
                assert_eq!(frame, 220);
                assert_eq!(view.ps.field_i32(P, "commandTime"), 221 * 50);
            }
            other => panic!("{other:?}"),
        }
        let mut age = 9000;
        assert_eq!(a.player_state(0, &mut age, true, true), Source::None);
        let mut age = 0;
        assert_eq!(a.player_state(0, &mut age, true, true), Source::Live);
        assert_eq!(a.player_state(0, &mut age, false, true), Source::None);
    }

    #[test]
    fn a_replay_shifts_the_times_that_are_set() {
        let mut v = (*view(1, 1000)).clone();
        let jump = msg::PlayerState::field_index(P, "jumpTime").unwrap();
        let foliage = msg::PlayerState::field_index(P, "iFoliageSoundTime").unwrap();
        v.ps.fields[jump] = 900;
        let mut h = msg::HudElem::default();
        h.set(hud_field::TIME, 5000);
        h.set(hud_field::FADE_TIME, 700);
        v.ps.arrays.hud_archived.push(h);
        v.ps.arrays.hud_current.push(h);
        let ps = replayed_ps(&v, 9000, P);
        assert_eq!(ps.field_i32(P, "commandTime"), 10_000);
        assert_eq!(ps.fields[jump], 9900);
        assert_eq!(ps.fields[foliage], 0);
        assert_eq!(ps.field_i32(P, "deltaTime"), 9000);
        assert_eq!(ps.arrays.hud_archived[0].get(hud_field::TIME), 14_000);
        assert_eq!(ps.arrays.hud_archived[0].get(hud_field::FADE_TIME), 700);
        assert_eq!(ps.arrays.hud_current[0].get(hud_field::TIME), 5000);
    }

    #[test]
    fn a_replayed_entity_s_times_shift_and_its_scope_follows_the_replayed_client() {
        let mut w = WorldFrame::default();
        let mut e = (*entity(80, 10.0).cull).clone();
        let tr = msg::EntityState::field_index(P, "pos.trTime").unwrap();
        e.fields[tr] = 1000;
        w.culled.insert(80, FrameEntity::new(e, P));
        w.culled.insert(1, entity(1, 0.0));
        w.culled.insert(2, entity(2, 0.0));
        w.temps.push((Scope::Only(1), entity(958, 0.0)));
        w.temps.push((Scope::AllBut(1), entity(959, 0.0)));
        let got = w.entities_for(&mut None, 1, [0.0; 3], None, 9000, P);
        assert_eq!(got.keys().copied().collect::<Vec<_>>(), [2, 80, 958]);
        assert_eq!(got[&80].fields[tr], 10_000);
        assert_eq!(got[&2].fields[tr], 0);
    }

    #[test]
    fn a_live_snapshot_shares_the_frame_s_entity_states() {
        let mut w = WorldFrame::default();
        w.culled.insert(80, entity(80, 1.0));
        w.temps.push((Scope::Broadcast, entity(958, 0.0)));
        let got = w.entities_for(&mut None, 1, [0.0; 3], None, 0, P);
        assert!(Rc::ptr_eq(&got[&80], &w.culled[&80].wire));
        assert!(Rc::ptr_eq(&got[&958], &w.temps[0].1.wire));
    }

    /// The links the first viewer worked out serve the ones after it: each
    /// reads the list it reads off links of its own, the door off its last
    /// link's box and the sound blend off its vehicle.
    #[test]
    fn every_viewer_of_a_round_reads_the_same_links() {
        use vcod_common::net::protocol::PROTOCOL_V22 as UO;
        let at = |n: u32, x: f32, etype: i32| {
            let mut e = msg::EntityState::null(&UO);
            e.number = n;
            e.set(&UO, EsField::POS_TR_BASE[0], x.to_bits() as i32);
            e.set(&UO, EsField::EType, etype);
            e
        };
        let mut w = WorldFrame::default();
        let mut put = |e: msg::EntityState| w.culled.insert(e.number, FrameEntity::new(e, &UO));
        put(at(1, 100.0, 1));
        put(at(2, -100.0, 1));
        // A door whose state stands in one half and whose link in the other.
        put(at(70, 100.0, 4));
        put(at(71, -100.0, 0));
        // `ET_SOUND_BLEND_V22` over [`crate::game::wire::ET_RAW`], in the
        // half its vehicle is not in.
        let blend = vcod_common::net::flags::ET_SOUND_BLEND_V22 | crate::game::wire::ET_RAW;
        let mut e = at(72, 100.0, blend);
        e.set(&UO, EsField::OtherEntityNum, 71);
        put(e);
        w.links
            .insert(70, ([-110.0, -10.0, -10.0], [-90.0, 10.0, 10.0]));
        w.temps
            .push((Scope::AllBut(2), FrameEntity::new(at(900, 100.0, 40), &UO)));
        w.temps
            .push((Scope::Broadcast, FrameEntity::new(at(901, 100.0, 40), &UO)));
        let vis = Visibility::two_halves();
        let mut round = None;
        let mut list = |client: usize, x: f32| {
            let eye = [x, 0.0, 0.0];
            let got = w.entities_for(&mut round, client, eye, Some(&vis), 0, &UO);
            let alone = w.entities_for(&mut None, client, eye, Some(&vis), 0, &UO);
            assert_eq!(got, alone);
            got.into_keys().collect::<Vec<_>>()
        };
        assert_eq!(list(1, 100.0), [900, 901]);
        assert_eq!(list(2, 100.0), [1, 901]);
        assert_eq!(list(2, -100.0), [70, 71, 72, 901]);
        assert_eq!(list(3, -100.0), [2, 70, 71, 72, 901]);
        assert_eq!(list(3, 100.0), [1, 900, 901]);
    }

    #[test]
    fn a_replayed_uo_entity_is_renumbered_once_and_shifted_the_same() {
        use vcod_common::net::protocol::PROTOCOL_V22 as UO;
        let field = |n: &str| msg::EntityState::field_index(&UO, n).unwrap();
        let mut e = msg::EntityState::null(&UO);
        e.number = 80;
        for (n, v) in [
            ("eType", vcod_common::net::events::ET_EVENTS + 5),
            ("eFlags", 0x3f),
            ("events[0]", 7),
            ("pos.trTime", 1000),
            ("time", 2000),
        ] {
            e.fields[field(n)] = v;
        }
        let mut w = WorldFrame::default();
        w.culled.insert(80, FrameEntity::new(e.clone(), &UO));
        let mut want = e;
        shift_times(&mut want.fields, &entity_time_fields(&UO), 9000);
        crate::game::wire::entity_to_protocol(&UO, &mut want);
        let got = w.entities_for(&mut None, 1, [0.0; 3], None, 9000, &UO);
        assert_eq!(got[&80].fields, want.fields);
        assert_ne!(w.culled[&80].cull, w.culled[&80].wire);
    }

    #[test]
    fn an_unchanged_entity_is_kept_once() {
        let mut a = archive(0);
        let frame = |x: f32| {
            let mut w = WorldFrame::default();
            w.culled.insert(80, entity(80, 1.0));
            w.culled.insert(81, entity(81, x));
            Frame {
                time: 0,
                world: w,
                clients: Vec::new(),
            }
        };
        a.push(frame(1.0));
        a.push(frame(2.0));
        let (f0, f1) = (a.frame(0).unwrap(), a.frame(1).unwrap());
        let (c0, c1) = (&f0.world.culled, &f1.world.culled);
        assert!(Rc::ptr_eq(&c0[&80].cull, &c1[&80].cull));
        assert!(!Rc::ptr_eq(&c0[&81].cull, &c1[&81].cull));
        assert!(Rc::ptr_eq(&f0.world.roster, &f1.world.roster));
    }
}
