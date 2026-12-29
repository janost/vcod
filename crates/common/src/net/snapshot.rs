//! Contains routines ported from the RTCW-MP GPL source, Copyright (C) 1999-2010 id Software LLC, a ZeniMax Media company.
//! See NOTICE.
//!
//! `CL_ParseSnapshot` + `CL_ParsePacketEntities` (RTCW-MP cl_parse.c), and the
//! ring of recent snapshots a delta frame resolves its base from.

use super::msec::Msec;
use super::msg::{
    ClientState, EntityState, MsgReader, MsgWriter, PlayerState, read_delta_client,
    read_delta_entity, read_delta_playerstate, write_delta_entity,
};
use super::protocol::{CLIENTNUM_BITS, Cod1Wire, ENTITYNUM_NONE, ENTITYNUM_WORLD, GENTITYNUM_BITS};
use std::borrow::Borrow;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

pub use super::msg::{
    SVC_BAD, SVC_BASELINE, SVC_CONFIGSTRING, SVC_DOWNLOAD, SVC_EOF, SVC_GAMESTATE, SVC_NOP,
    SVC_SERVER_COMMAND, SVC_SNAPSHOT,
};

/// `PACKET_BACKUP`.
const RING_CAP: usize = 32;

/// One frame. `E` holds an entity and `C` the roster: owned in a client, shared where a server
/// sends one frame's states to every client ([`SentSnapshot`]).
#[derive(Clone, Debug)]
pub struct Snapshot<E = EntityState, C = BTreeMap<u32, ClientState>> {
    pub server_time: Msec,
    pub message_num: u32,
    /// Base message, or -1 when uncompressed.
    pub delta_num: i32,
    pub snap_flags: u32,
    pub ps: PlayerState,
    pub entities: EntityMap<E>,
    pub clients: C,
    /// False when the delta base was missing; such a frame is not kept as a
    /// base.
    pub valid: bool,
}

/// A frame's entities by number, ascending in one block: a server builds, walks and drops one for
/// each client's snapshot.
#[derive(Clone, Debug, PartialEq)]
pub struct EntityMap<E>(Vec<(u32, E)>);

impl<E> EntityMap<E> {
    pub const fn new() -> Self {
        EntityMap(Vec::new())
    }

    fn find(&self, num: u32) -> Result<usize, usize> {
        self.0.binary_search_by_key(&num, |e| e.0)
    }

    pub fn insert(&mut self, num: u32, e: E) {
        if self.0.last().is_none_or(|l| l.0 < num) {
            return self.0.push((num, e));
        }
        match self.find(num) {
            Ok(i) => self.0[i].1 = e,
            Err(i) => self.0.insert(i, (num, e)),
        }
    }

    pub fn get(&self, num: &u32) -> Option<&E> {
        self.find(*num).ok().map(|i| &self.0[i].1)
    }

    pub fn contains_key(&self, num: &u32) -> bool {
        self.find(*num).is_ok()
    }

    pub fn iter(&self) -> <&Self as IntoIterator>::IntoIter {
        self.into_iter()
    }

    pub fn keys(&self) -> impl Iterator<Item = &u32> {
        self.0.iter().map(|e| &e.0)
    }

    pub fn values(&self) -> impl Iterator<Item = &E> {
        self.0.iter().map(|e| &e.1)
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl<E> Default for EntityMap<E> {
    fn default() -> Self {
        Self::new()
    }
}

impl<'a, E> IntoIterator for &'a EntityMap<E> {
    type Item = (&'a u32, &'a E);
    type IntoIter = std::iter::Map<std::slice::Iter<'a, (u32, E)>, fn(&'a (u32, E)) -> Self::Item>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter().map(|(n, e)| (n, e))
    }
}

impl<E> FromIterator<(u32, E)> for EntityMap<E> {
    fn from_iter<I: IntoIterator<Item = (u32, E)>>(entities: I) -> Self {
        let mut map = Self::new();
        for (n, e) in entities {
            map.insert(n, e);
        }
        map
    }
}

impl<E> std::ops::Index<&u32> for EntityMap<E> {
    type Output = E;

    fn index(&self, num: &u32) -> &E {
        self.get(num).expect("an entity of the frame")
    }
}

/// A frame as a server sends it: its entity states and roster are the
/// world frame's, shared by every client's frame and the ring that keeps it.
pub type SentSnapshot = Snapshot<Rc<EntityState>, Rc<BTreeMap<u32, ClientState>>>;

impl<E, C: Default> Default for Snapshot<E, C> {
    fn default() -> Self {
        Snapshot {
            server_time: Msec::default(),
            message_num: 0,
            delta_num: 0,
            snap_flags: 0,
            ps: PlayerState::default(),
            entities: EntityMap::default(),
            clients: C::default(),
            valid: false,
        }
    }
}

impl<E, C> Snapshot<E, C> {
    /// The header this frame goes out with over `base`
    /// ([`crate::net::wire::WireGame::write_snapshot`]).
    pub fn head(&self, base: Option<&Self>) -> crate::net::wire::SnapshotHead {
        crate::net::wire::SnapshotHead {
            delta_num: base.map_or(0, |b| self.message_num.wrapping_sub(b.message_num) as u8),
            snap_flags: self.snap_flags,
        }
    }
}

/// Slots indexed by `message_num % RING_CAP`, plus the gamestate baselines for
/// entities with no base in the previous frame.
pub struct SnapshotRing {
    slots: Vec<Option<Snapshot>>,
    newest_num: Option<u32>,
    dropped: Option<Snapshot>,
    baselines: HashMap<u32, EntityState>,
}

impl Default for SnapshotRing {
    fn default() -> Self {
        Self::new()
    }
}

impl SnapshotRing {
    pub fn new() -> Self {
        SnapshotRing {
            slots: vec![None; RING_CAP],
            newest_num: None,
            dropped: None,
            baselines: HashMap::new(),
        }
    }

    /// Set once from the parsed gamestate.
    pub fn set_baselines(&mut self, baselines: HashMap<u32, EntityState>) {
        self.baselines = baselines;
    }

    /// A new gamestate: every frame deltas against dead baselines.
    pub fn clear(&mut self) {
        self.slots.iter_mut().for_each(|s| *s = None);
        self.newest_num = None;
        self.dropped = None;
    }

    fn slot(num: u32) -> usize {
        num as usize % RING_CAP
    }

    /// `None` for an evicted or invalid base.
    pub fn get(&self, num: u32) -> Option<&Snapshot> {
        self.slots[Self::slot(num)]
            .as_ref()
            .filter(|s| s.valid && s.message_num == num)
    }

    pub fn insert(&mut self, snap: Snapshot) {
        let num = snap.message_num;
        if self.newest_num.is_none_or(|n| num >= n) {
            self.newest_num = Some(num);
        }
        self.slots[Self::slot(num)] = Some(snap);
    }

    pub fn newest(&self) -> Option<&Snapshot> {
        self.newest_num
            .and_then(|n| self.slots[Self::slot(n)].as_ref())
            .filter(|s| s.valid)
    }

    /// The last frame parsed with an unresolved base, if any; a sender that
    /// deltas against a base the peer never acked produces one of these.
    pub fn last_invalid(&self) -> Option<&Snapshot> {
        self.dropped.as_ref()
    }

    /// Parse from after the `svc_snapshot` op. A frame whose base is missing
    /// parses to `valid = false` and is not kept.
    pub fn parse_into(
        &mut self,
        r: &mut MsgReader,
        p: &Cod1Wire,
        message_num: u32,
    ) -> anyhow::Result<&Snapshot> {
        let server_time = Msec::from_raw(r.read_long());
        let delta_byte = r.read_byte();
        // 0 means uncompressed; else the base is this many messages back, in retail's wrapping
        // `int` (CoDMP.exe 0x415c36).
        let delta_num = if delta_byte == 0 {
            -1
        } else {
            (message_num as i32).wrapping_sub(i32::from(delta_byte))
        };
        let snap_flags = r.read_byte() as u32;
        // No areamask on CoD1 (docs/protocol-1.1.md, divergence 6); reading one
        // desyncs the playerState.

        // Clone the base out of the ring so the borrow ends before re-insert.
        let (base_ps, base_entities, base_clients, valid) = if delta_num <= 0 {
            (PlayerState::null(p), None, None, true)
        } else if let Some(base) = self.get(delta_num as u32) {
            (
                base.ps.clone(),
                Some(base.entities.clone()),
                Some(base.clients.clone()),
                true,
            )
        } else {
            (PlayerState::null(p), None, None, false)
        };

        let ps = read_delta_playerstate(r, p, &base_ps);
        let entities = parse_packet_entities(r, p, base_entities.as_ref(), &self.baselines);
        let clients = parse_clients(r, p, base_clients);

        anyhow::ensure!(
            !r.is_overflowed(),
            "snapshot {message_num} overran the message"
        );

        let snap: Snapshot = Snapshot {
            server_time,
            message_num,
            delta_num,
            snap_flags,
            ps,
            entities,
            clients,
            valid,
        };

        if valid {
            self.insert(snap);
            Ok(self.slots[Self::slot(message_num)].as_ref().unwrap())
        } else {
            // Dropped: keep it only long enough to hand back a reference.
            self.dropped = Some(snap);
            Ok(self.dropped.as_ref().unwrap())
        }
    }

    /// `(a, b)` with `a.server_time <= t < b.server_time`. Outside the buffered range the nearest
    /// valid frame comes twice, so a late snapshot holds the scene. `None` only with no valid
    /// frame.
    pub fn two_for_time(&self, t: i32) -> Option<(&Snapshot, &Snapshot)> {
        let t = Msec::from_raw(t);
        // As a stable sort by time would pick: among equal times the first slot is a pair's lower
        // end, the last slot its upper.
        let (mut first, mut last): (Option<&Snapshot>, Option<&Snapshot>) = (None, None);
        let (mut below, mut above): (Option<&Snapshot>, Option<&Snapshot>) = (None, None);
        for s in self.slots.iter().flatten().filter(|s| s.valid) {
            let st = s.server_time;
            if first.is_none_or(|f| st < f.server_time) {
                first = Some(s);
            }
            if last.is_none_or(|l| st >= l.server_time) {
                last = Some(s);
            }
            if st <= t && below.is_none_or(|b| st >= b.server_time) {
                below = Some(s);
            }
            if st > t && above.is_none_or(|a| st < a.server_time) {
                above = Some(s);
            }
        }
        let (first, last) = (first?, last?);
        if t < first.server_time {
            return Some((first, first));
        }
        Some(match (below, above) {
            (Some(b), Some(a)) => (b, a),
            _ => (last, last),
        })
    }
}

/// `CL_ParsePacketEntities`: ascending numbers up to `ENTITYNUM_NONE`. An entity absent from the
/// base frame deltas from its baseline; one not mentioned carries forward.
fn parse_packet_entities(
    r: &mut MsgReader,
    p: &Cod1Wire,
    oldframe: Option<&EntityMap<EntityState>>,
    baselines: &HashMap<u32, EntityState>,
) -> EntityMap<EntityState> {
    let mut new = EntityMap::default();
    let empty = EntityMap::default();
    let mut old = oldframe.unwrap_or(&empty).iter().peekable();
    let null = EntityState::null(p);

    loop {
        let newnum = r.read_bits(GENTITYNUM_BITS as i32) as u32;
        if newnum == ENTITYNUM_NONE || r.is_overflowed() {
            break;
        }

        // Base-frame entities below newnum carry forward.
        while old.peek().is_some_and(|&(&oldnum, _)| oldnum < newnum) {
            let (&oldnum, oldstate) = old.next().unwrap();
            new.insert(oldnum, oldstate.clone());
        }

        // Base frame, else baseline, else null.
        let base = match old.peek() {
            Some(&(&oldnum, oldstate)) if oldnum == newnum => {
                old.next();
                oldstate
            }
            _ => baselines.get(&newnum).unwrap_or(&null),
        };

        if let Some(es) = read_delta_entity(r, p, base, newnum) {
            new.insert(newnum, es);
        }
    }

    // The rest of the base frame carries forward.
    for (&oldnum, oldstate) in old {
        new.insert(oldnum, oldstate.clone());
    }
    new
}

/// Repeated `[1 bit][CLIENTNUM_BITS index][delta]` up to a 0 bit (`SV_WriteSnapshotToClient`
/// 0x808e1fd; docs/research/clientstate-wire-format.md). Unmentioned clients carry forward; an
/// uncompressed frame has no oldframe, so its roster starts empty.
fn parse_clients(
    r: &mut MsgReader,
    p: &Cod1Wire,
    oldframe: Option<BTreeMap<u32, ClientState>>,
) -> BTreeMap<u32, ClientState> {
    let mut new = oldframe.unwrap_or_default();
    let null = ClientState::null(p);
    while r.read_bits(1) == 1 {
        if r.is_overflowed() {
            break;
        }
        let num = r.read_bits(CLIENTNUM_BITS as i32) as u32;
        let base = new.get(&num).unwrap_or(&null).clone();
        match read_delta_client(r, p, &base, num) {
            Some(cs) => {
                new.insert(num, cs);
            }
            None => {
                new.remove(&num);
            }
        }
    }
    new
}

/// `SV_WriteSnapshotToClient`; `from` is `None` for an uncompressed frame. CoD 1.1 has no areamask:
/// the header runs straight into the playerstate delta (docs/protocol-1.1.md, divergence 6).
pub fn write<E: Borrow<EntityState>, C: Borrow<BTreeMap<u32, ClientState>>>(
    w: &mut MsgWriter,
    p: &Cod1Wire,
    from: Option<&Snapshot<E, C>>,
    to: &Snapshot<E, C>,
    baselines: &HashMap<u32, EntityState>,
) {
    use super::msg::{write_delta_client, write_delta_playerstate};

    w.write_long(to.server_time.raw());
    // deltaNum rides the wire as the offset back to the base, not its number.
    let delta_byte = match from {
        Some(base) => {
            let back = to.message_num.wrapping_sub(base.message_num);
            // The offset has to fit the wire byte, and 0 reads as "uncompressed".
            debug_assert!(
                (1..=255).contains(&back),
                "delta offset {back} out of the u8 wire range (to {}, base {})",
                to.message_num,
                base.message_num
            );
            back as u8
        }
        None => 0,
    };
    w.write_byte(delta_byte);
    w.write_byte(to.snap_flags as u8);

    let null_ps = PlayerState::null(p);
    let base_ps = from.map_or(&null_ps, |b| &b.ps);
    write_delta_playerstate(w, p, base_ps, &to.ps);

    write_packet_entities(w, p, from.map(|b| &b.entities), &to.entities, baselines);

    let null_cs = ClientState::null(p);
    let to_clients: &BTreeMap<u32, ClientState> = to.clients.borrow();
    match from {
        // Every present client full from null; the reader restarts its roster
        // on an uncompressed frame, so departures need no removal bit.
        None => {
            for (&num, cs) in to_clients {
                w.write_bits(1, 1);
                w.write_bits(num as i32, CLIENTNUM_BITS as i32);
                write_delta_client(w, p, &null_cs, Some(cs));
            }
        }
        // A server's unchanged roster is the base's own.
        Some(base) if std::ptr::eq(base.clients.borrow(), to_clients) => {}
        Some(base) => {
            let base_clients: &BTreeMap<u32, ClientState> = base.clients.borrow();
            for (num, old, new) in merge(base_clients, to_clients) {
                if old == new {
                    continue;
                }
                w.write_bits(1, 1);
                w.write_bits(num as i32, CLIENTNUM_BITS as i32);
                write_delta_client(w, p, old.unwrap_or(&null_cs), new);
            }
        }
    }
    w.write_bits(0, 1);
}

/// Every number of two maps, ascending, with what each holds there.
fn merge<'a, T: 'a>(
    old: impl IntoIterator<Item = (&'a u32, &'a T)>,
    new: impl IntoIterator<Item = (&'a u32, &'a T)>,
) -> impl Iterator<Item = (u32, Option<&'a T>, Option<&'a T>)> {
    let (mut old, mut new) = (old.into_iter().peekable(), new.into_iter().peekable());
    std::iter::from_fn(move || {
        let num = match (old.peek(), new.peek()) {
            (Some((a, _)), Some((b, _))) => **a.min(b),
            (Some((n, _)), None) | (None, Some((n, _))) => **n,
            (None, None) => return None,
        };
        let o = old.next_if(|(n, _)| **n == num).map(|(_, v)| v);
        let n = new.next_if(|(n, _)| **n == num).map(|(_, v)| v);
        Some((num, o, n))
    })
}

/// `SV_EmitPacketEntities`: ascending numbers up to `ENTITYNUM_NONE`. An unchanged entity is
/// omitted; one absent from the base is written even when equal to its baseline, or the reader
/// never learns it exists.
fn write_packet_entities<E: Borrow<EntityState>>(
    w: &mut MsgWriter,
    p: &Cod1Wire,
    from: Option<&EntityMap<E>>,
    to: &EntityMap<E>,
    baselines: &HashMap<u32, EntityState>,
) {
    let empty = EntityMap::default();
    let base = from.unwrap_or(&empty);
    let null = EntityState::null(p);

    for (num, old, new) in merge(base, to) {
        // 1022 is the world, 1023 the terminator: either would cut the stream short for the reader.
        debug_assert!(
            num < ENTITYNUM_WORLD,
            "entity {num} not below ENTITYNUM_WORLD"
        );
        match (old.map(E::borrow), new.map(E::borrow)) {
            // Fields only, as retail's own test is `lc == 0`; `number` need not be set in `o`.
            (Some(o), Some(n)) if std::ptr::eq(o, n) || o.fields == n.fields => continue,
            (Some(o), Some(n)) => {
                w.write_bits(num as i32, GENTITYNUM_BITS as i32);
                write_delta_entity(w, p, o, Some(n));
            }
            (None, Some(n)) => {
                w.write_bits(num as i32, GENTITYNUM_BITS as i32);
                write_delta_entity(w, p, baselines.get(&num).unwrap_or(&null), Some(n));
            }
            (Some(o), None) => {
                w.write_bits(num as i32, GENTITYNUM_BITS as i32);
                write_delta_entity(w, p, o, None);
            }
            (None, None) => unreachable!("number came from one of the two maps"),
        }
    }
    w.write_bits(ENTITYNUM_NONE as i32, GENTITYNUM_BITS as i32);
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::net::huffman::Huffman;
    use crate::net::msg::MsgWriter;
    use crate::net::protocol::PROTOCOL_V1;
    use std::collections::{BTreeSet, HashMap};

    /// Write a changed integral-float entity/player field.
    fn wfloat(w: &mut MsgWriter, v: f32) {
        w.write_bits(1, 1); // changed
        w.write_bits(1, 1); // non-zero
        w.write_bits(0, 1); // integral
        w.write_packed_bits(v as i32 + 4096, 13);
    }

    /// playerState delta from null: origin, then empty arrays.
    fn write_playerstate(w: &mut MsgWriter, origin: [f32; 3]) {
        let p = &PROTOCOL_V1;
        let o0 = PlayerState::field_index(p, "origin[0]").unwrap();
        let o1 = PlayerState::field_index(p, "origin[1]").unwrap();
        let o2 = PlayerState::field_index(p, "origin[2]").unwrap();
        let lc = o0.max(o1).max(o2) + 1;
        w.write_byte(lc as u8);
        for i in 0..lc {
            if i == o0 {
                w.write_bits(1, 1);
                w.write_bits(0, 1);
                w.write_packed_bits(origin[0] as i32 + 4096, 13);
            } else if i == o1 {
                w.write_bits(1, 1);
                w.write_bits(0, 1);
                w.write_packed_bits(origin[1] as i32 + 4096, 13);
            } else if i == o2 {
                w.write_bits(1, 1);
                w.write_bits(0, 1);
                w.write_packed_bits(origin[2] as i32 + 4096, 13);
            } else {
                w.write_bits(0, 1);
            }
        }
        for _ in 0..8 {
            w.write_bits(0, 1); // empty array section
        }
    }

    /// Snapshot body after the op. `entities`: (number, Some(pos.trBase[0]) or
    /// None to keep the base). `clients`: (number, Some(modelindex) or None).
    fn write_snapshot(
        w: &mut MsgWriter,
        server_time: i32,
        delta_byte: u8,
        ps_origin: [f32; 3],
        entities: &[(u32, Option<f32>)],
        clients: &[(u32, Option<i32>)],
    ) {
        w.write_long(server_time);
        w.write_byte(delta_byte);
        w.write_byte(0); // snapFlags; no areamask on CoD1
        write_playerstate(w, ps_origin);
        for &(num, change) in entities {
            w.write_bits(num as i32, GENTITYNUM_BITS as i32);
            w.write_bits(0, 1); // not removed
            match change {
                Some(x) => {
                    w.write_bits(1, 1); // delta follows
                    let p = &PROTOCOL_V1;
                    let f0 = EntityState::field_index(p, "pos.trBase[0]").unwrap();
                    w.write_byte((f0 + 1) as u8); // lc
                    for i in 0..=f0 {
                        if i == f0 {
                            wfloat(w, x);
                        } else {
                            w.write_bits(0, 1);
                        }
                    }
                }
                None => {
                    w.write_bits(0, 1); // no delta: unchanged from base
                }
            }
        }
        w.write_bits(ENTITYNUM_NONE as i32, GENTITYNUM_BITS as i32);
        write_clients(w, clients);
    }

    /// Client section plus its terminating 0 bit.
    fn write_clients(w: &mut MsgWriter, clients: &[(u32, Option<i32>)]) {
        let p = &PROTOCOL_V1;
        for &(num, change) in clients {
            w.write_bits(1, 1); // another client follows
            w.write_bits(num as i32, CLIENTNUM_BITS as i32);
            w.write_bits(0, 1); // not removed
            match change {
                Some(mi) => {
                    w.write_bits(1, 1); // delta follows
                    let f = crate::net::msg::ClientState::field_index(p, "modelindex").unwrap();
                    w.write_byte((f + 1) as u8);
                    for i in 0..=f {
                        if i == f {
                            w.write_bits(1, 1);
                            w.write_bits(1, 1);
                            w.write_packed_bits(mi, p.client_fields[f].bits);
                        } else {
                            w.write_bits(0, 1);
                        }
                    }
                }
                None => w.write_bits(0, 1), // no delta
            }
        }
        w.write_bits(0, 1); // no more clients
    }

    fn baselines() -> HashMap<u32, EntityState> {
        let p = &PROTOCOL_V1;
        let mut b = HashMap::new();
        b.insert(5, EntityState::null(p));
        b.insert(9, EntityState::null(p));
        b
    }

    #[test]
    fn parses_client_section_and_carries_forward() {
        let p = &PROTOCOL_V1;
        let h = Huffman::new();
        let mut ring = SnapshotRing::new();
        ring.set_baselines(baselines());

        let mut w = MsgWriter::new(&h);
        write_snapshot(
            &mut w,
            48_000,
            0,
            [0.0; 3],
            &[],
            &[(0, Some(12)), (3, Some(37))],
        );
        let d = w.finish();
        let mut r = MsgReader::new(&d, &h);
        let s = ring.parse_into(&mut r, p, 10).unwrap();
        assert_eq!(s.clients.len(), 2);
        assert_eq!(s.clients[&3].field_i32(p, "modelindex"), 37);
        assert!(!r.is_overflowed());

        // delta frame touching only client 0
        let mut w = MsgWriter::new(&h);
        write_snapshot(&mut w, 48_050, 1, [0.0; 3], &[], &[(0, Some(13))]);
        let d = w.finish();
        let mut r = MsgReader::new(&d, &h);
        let s = ring.parse_into(&mut r, p, 11).unwrap();
        assert_eq!(s.clients[&0].field_i32(p, "modelindex"), 13);
        assert_eq!(s.clients[&3].field_i32(p, "modelindex"), 37);
    }

    #[test]
    fn parse_into_decodes_uncompressed_frame() {
        let p = &PROTOCOL_V1;
        let h = Huffman::new();
        let mut ring = SnapshotRing::new();
        ring.set_baselines(baselines());

        let mut w = MsgWriter::new(&h);
        write_snapshot(
            &mut w,
            48_000,
            0,
            [200.0, 100.0, 50.0],
            &[(5, Some(300.0)), (9, None)],
            &[],
        );
        let data = w.finish();

        let mut r = MsgReader::new(&data, &h);
        let s = ring.parse_into(&mut r, p, 10).unwrap();
        assert!(s.valid);
        assert_eq!(s.server_time, Msec::from_raw(48_000));
        assert_eq!(s.message_num, 10);
        assert_eq!(s.delta_num, -1); // uncompressed
        assert_eq!(s.ps.origin(p), [200.0, 100.0, 50.0]);
        assert_eq!(s.entities.keys().copied().collect::<Vec<_>>(), vec![5, 9]);
        assert_eq!(s.entities[&5].field_f32(p, "pos.trBase[0]"), 300.0);
        assert_eq!(s.entities[&9].field_f32(p, "pos.trBase[0]"), 0.0);
        assert!(!r.is_overflowed());
    }

    #[test]
    fn parse_into_resolves_delta_base() {
        let p = &PROTOCOL_V1;
        let h = Huffman::new();
        let mut ring = SnapshotRing::new();
        ring.set_baselines(baselines());

        // frame 10: uncompressed, entity 5 at x=300
        let mut w = MsgWriter::new(&h);
        write_snapshot(&mut w, 48_000, 0, [0.0, 0.0, 0.0], &[(5, Some(300.0))], &[]);
        let d = w.finish();
        let mut r = MsgReader::new(&d, &h);
        ring.parse_into(&mut r, p, 10).unwrap();

        // frame 11: delta from 10 (deltaByte 1), touching nothing
        let mut w = MsgWriter::new(&h);
        write_snapshot(&mut w, 48_050, 1, [0.0, 0.0, 0.0], &[], &[]);
        let d = w.finish();
        let mut r = MsgReader::new(&d, &h);
        let s = ring.parse_into(&mut r, p, 11).unwrap();
        assert!(s.valid);
        assert_eq!(s.delta_num, 10);
        assert_eq!(s.entities[&5].field_f32(p, "pos.trBase[0]"), 300.0);
        assert_eq!(ring.newest().unwrap().message_num, 11);
    }

    /// A demo's sequence is any word: frame 2^31 deltas from 2^31 - 1 as
    /// retail's `int` subtraction wraps (CoDMP.exe 0x415c36).
    #[test]
    fn a_delta_across_the_sign_bit_resolves_its_base() {
        let p = &PROTOCOL_V1;
        let h = Huffman::new();
        let mut ring = SnapshotRing::new();
        ring.set_baselines(baselines());

        let mut w = MsgWriter::new(&h);
        write_snapshot(&mut w, 48_000, 0, [0.0; 3], &[(5, Some(300.0))], &[]);
        let d = w.finish();
        ring.parse_into(&mut MsgReader::new(&d, &h), p, 0x7fff_ffff)
            .unwrap();

        let mut w = MsgWriter::new(&h);
        write_snapshot(&mut w, 48_050, 1, [0.0; 3], &[], &[]);
        let d = w.finish();
        let s = ring
            .parse_into(&mut MsgReader::new(&d, &h), p, 0x8000_0000)
            .unwrap();
        assert!(s.valid);
        assert_eq!(s.delta_num, i32::MAX);
        assert_eq!(s.entities[&5].field_f32(p, "pos.trBase[0]"), 300.0);
    }

    #[test]
    fn parse_into_drops_frame_with_missing_base() {
        let p = &PROTOCOL_V1;
        let h = Huffman::new();
        let mut ring = SnapshotRing::new();
        ring.set_baselines(baselines());

        // delta from 10, which was never parsed
        let mut w = MsgWriter::new(&h);
        write_snapshot(&mut w, 48_050, 1, [0.0, 0.0, 0.0], &[(5, Some(7.0))], &[]);
        let d = w.finish();
        let mut r = MsgReader::new(&d, &h);
        let s = ring.parse_into(&mut r, p, 11).unwrap();
        assert!(!s.valid, "missing base must invalidate the frame");
        assert!(ring.newest().is_none(), "a dropped frame is not kept");
        assert!(
            !r.is_overflowed(),
            "an invalid frame is still fully consumed"
        );
    }

    fn snap(message_num: u32, delta_num: i32, server_time: i32, valid: bool) -> Snapshot {
        Snapshot {
            server_time: Msec::from_raw(server_time),
            message_num,
            delta_num,
            valid,
            ..Default::default()
        }
    }

    #[test]
    fn delta_base_too_old_invalidates() {
        let mut ring = SnapshotRing::new();
        for n in 0..=40u32 {
            ring.insert(snap(n, n as i32 - 1, n as i32 * 50, true));
        }
        // slot 1 now holds 33
        assert!(ring.get(40).is_some());
        assert!(ring.get(1).is_none(), "evicted base must not resolve");
        assert_eq!(ring.get(33).map(|s| s.message_num), Some(33));
        // 9 == 40 - 31 is the oldest still in its own slot; 40 reused 8's
        assert!(ring.get(9).is_some(), "oldest still-live base resolves");
        assert!(ring.get(8).is_none(), "slot reused by a newer frame");
    }

    #[test]
    fn two_for_time_straddles() {
        let mut ring = SnapshotRing::new();
        ring.insert(snap(1, -1, 100, true));
        ring.insert(snap(2, 1, 150, true));
        ring.insert(snap(3, 2, 200, true));

        let (a, b) = ring.two_for_time(160).unwrap();
        assert_eq!((a.server_time.raw(), b.server_time.raw()), (150, 200));
        // on a boundary that frame is the earlier of the pair
        let (a, b) = ring.two_for_time(150).unwrap();
        assert_eq!((a.server_time.raw(), b.server_time.raw()), (150, 200));
        // outside the buffered range the nearest frame is held
        let held = |t| {
            let (a, b) = ring.two_for_time(t).unwrap();
            assert!(std::ptr::eq(a, b), "{t} holds one frame");
            a.server_time.raw()
        };
        assert_eq!(held(50), 100);
        assert_eq!(held(200), 200);
        assert_eq!(held(999), 200);
    }

    #[test]
    fn two_for_time_picks_tied_frames_as_the_sort_did() {
        let mut ring = SnapshotRing::new();
        for (num, time) in [(1, 100), (2, 150), (3, 150), (4, 200), (5, 200), (6, 250)] {
            ring.insert(snap(num, num as i32 - 1, time, true));
        }
        let sorted = |t: Msec| {
            let mut v: Vec<&Snapshot> = ring.slots.iter().flatten().filter(|s| s.valid).collect();
            v.sort_by_key(|s| s.server_time);
            let (first, last) = (v[0], v[v.len() - 1]);
            if t < first.server_time {
                return (first.message_num, first.message_num);
            }
            v.windows(2)
                .find(|w| w[0].server_time <= t && t < w[1].server_time)
                .map_or((last.message_num, last.message_num), |w| {
                    (w[0].message_num, w[1].message_num)
                })
        };
        for t in (50..300).step_by(25).map(Msec::from_raw) {
            let (a, b) = ring.two_for_time(t.raw()).unwrap();
            assert_eq!((a.message_num, b.message_num), sorted(t), "t {t}");
        }
    }

    #[test]
    fn invalid_frames_are_skipped() {
        let mut ring = SnapshotRing::new();
        ring.insert(snap(1, -1, 100, true));
        ring.insert(snap(2, 1, 150, true));
        // a dropped frame never reaches the ring via insert; plant one directly
        let mut bad = snap(3, 2, 200, false);
        bad.valid = false;
        ring.slots[super::SnapshotRing::slot(3)] = Some(bad);
        ring.newest_num = Some(3);

        assert!(ring.newest().is_none(), "newest must skip an invalid frame");
        let (a, b) = ring.two_for_time(175).unwrap();
        assert_eq!(
            (a.server_time.raw(), b.server_time.raw()),
            (150, 150),
            "an invalid upper bound is not a straddle"
        );
    }

    /// A run of `[u32 message_num][u32 len][len bytes]`, each `[u32 reliableAck][huffman block]`;
    /// the baselines come from the same map's gamestate fixture.
    #[test]
    fn parses_captured_snapshot_run() {
        use crate::net::gamestate;
        use crate::net::protocol::MAX_GENTITIES;
        let p = &PROTOCOL_V1;
        let h = Huffman::new();

        let gs_data = crate::testing::fixture("net/gamestate.bin");
        let mut gr = MsgReader::new(&gs_data[4..], &h);
        let gs = gamestate::parse(&mut gr, p).unwrap();
        let mut ring = SnapshotRing::new();
        ring.set_baselines(gs.baselines.clone());

        let data = crate::testing::fixture("net/snapshots.bin");
        let mut off = 0usize;
        let mut messages = 0usize;
        let mut valid_count = 0usize;
        let mut times: Vec<i32> = Vec::new();
        let mut max_entities = 0usize;
        let mut max_clients = 0usize;

        while off + 8 <= data.len() {
            let message_num = u32::from_le_bytes(data[off..off + 4].try_into().unwrap());
            let len = u32::from_le_bytes(data[off + 4..off + 8].try_into().unwrap()) as usize;
            off += 8;
            let msg = &data[off..off + len];
            off += len;
            messages += 1;

            // four plain reliableAcknowledge bytes, then the huffman block
            assert!(msg.len() >= 4, "message {message_num} shorter than the ack");
            let mut r = MsgReader::new(&msg[4..], &h);

            let mut saw_snapshot = false;
            loop {
                if r.is_overflowed() {
                    break;
                }
                match r.read_byte() {
                    SVC_NOP => {}
                    SVC_SERVER_COMMAND => {
                        r.read_long();
                        r.read_big_string();
                    }
                    SVC_SNAPSHOT => {
                        let s = ring.parse_into(&mut r, p, message_num).unwrap();
                        assert!(s.server_time > Msec::ZERO, "serverTime {}", s.server_time);
                        assert!(s.snap_flags <= 0xff, "snapFlags {}", s.snap_flags);
                        assert!(
                            s.delta_num == -1
                                || (s.delta_num > 0 && (s.delta_num as u32) < message_num),
                            "deltaNum {} for message {message_num}",
                            s.delta_num
                        );
                        assert!(
                            !r.is_overflowed(),
                            "snapshot {message_num} overran the message"
                        );

                        if s.valid {
                            for &num in s.entities.keys() {
                                assert!(
                                    num < ENTITYNUM_NONE,
                                    "entity {num} not below ENTITYNUM_NONE"
                                );
                            }
                            assert!(
                                s.entities.len() < MAX_GENTITIES,
                                "{} entities in snapshot {message_num}",
                                s.entities.len()
                            );
                            max_entities = max_entities.max(s.entities.len());
                            for &cn in s.clients.keys() {
                                assert!(cn < 64, "client index {cn}");
                            }
                            max_clients = max_clients.max(s.clients.len());
                            let o = s.ps.origin(p);
                            assert!(o.iter().all(|c| c.abs() < 65536.0), "origin {o:?}");
                            // The worked example of docs/protocol-1.1.md, "A decoded frame":
                            // stats[3] = 63 is "no teammate".
                            assert_eq!(s.ps.arrays.stats, [0, 0, 0, 63, 0, 1]);
                            assert!(s.ps.arrays.ammo.iter().all(|&v| v == 0));
                            assert!(s.ps.arrays.ammoclip.iter().all(|&v| v == 0));
                            // The server's own spectator wire rests on this (`ClientSim::to_wire`).
                            for f in [
                                "viewHeightCurrent",
                                "viewHeightTarget",
                                "groundEntityNum",
                                "gravity",
                                "pm_flags",
                                "legsAnim",
                                "serverCursorHintString",
                            ] {
                                assert_eq!(s.ps.field_i32(p, f), 0, "{f} in {message_num}");
                            }
                            valid_count += 1;
                            times.push(s.server_time.raw());
                        }
                        // The snapshot is the message's last op; huffman padding follows.
                        saw_snapshot = true;
                        break;
                    }
                    SVC_EOF => break,
                    // trailing huffman padding reads back as a stray op
                    _ => break,
                }
            }
            assert!(
                saw_snapshot,
                "captured message {message_num} had no svc_snapshot"
            );
        }

        assert!(messages >= 15, "only {messages} captured messages");
        assert!(
            valid_count >= 15,
            "only {valid_count} valid snapshots in the run"
        );
        for w in times.windows(2) {
            assert!(
                w[1] > w[0],
                "serverTime not strictly ascending: {} then {}",
                w[0],
                w[1]
            );
        }
        // guards against an empty list passing the checks above vacuously
        assert!(
            max_entities > 0,
            "no packet entities decoded across the run"
        );
        assert!(max_clients > 0, "no clientStates decoded across the run");
    }

    #[test]
    fn clear_forgets_every_frame_but_keeps_nothing_stale() {
        use crate::net::gamestate;
        let p = &PROTOCOL_V1;
        let h = Huffman::new();

        let gs_data = crate::testing::fixture("net/gamestate.bin");
        let mut gr = MsgReader::new(&gs_data[4..], &h);
        let gs = gamestate::parse(&mut gr, p).unwrap();
        let mut ring = SnapshotRing::new();
        ring.set_baselines(gs.baselines.clone());

        let data = crate::testing::fixture("net/snapshots.bin");
        let mut off = 0usize;

        while off + 8 <= data.len() {
            let message_num = u32::from_le_bytes(data[off..off + 4].try_into().unwrap());
            let len = u32::from_le_bytes(data[off + 4..off + 8].try_into().unwrap()) as usize;
            off += 8;
            let msg = &data[off..off + len];
            off += len;

            // four plain reliableAcknowledge bytes, then the huffman block
            assert!(msg.len() >= 4, "message {message_num} shorter than the ack");
            let mut r = MsgReader::new(&msg[4..], &h);

            loop {
                if r.is_overflowed() {
                    break;
                }
                match r.read_byte() {
                    SVC_NOP => {}
                    SVC_SERVER_COMMAND => {
                        r.read_long();
                        r.read_big_string();
                    }
                    SVC_SNAPSHOT => {
                        ring.parse_into(&mut r, p, message_num).unwrap();
                        break;
                    }
                    SVC_EOF => break,
                    _ => break,
                }
            }
        }

        let newest = ring.newest().expect("fixture ring has frames").message_num;
        ring.clear();
        assert!(ring.newest().is_none());
        assert!(ring.get(newest).is_none());
        assert!(ring.two_for_time(0).is_none());
    }

    #[test]
    fn server_time_at_the_ends_of_int_round_trips() {
        let p = &PROTOCOL_V1;
        let h = Huffman::new();
        for t in [i32::MAX, i32::MIN] {
            let a: Snapshot = Snapshot {
                message_num: 10,
                server_time: Msec::from_raw(t),
                valid: true,
                ps: PlayerState::null(p),
                ..Default::default()
            };
            let mut w = MsgWriter::new(&h);
            write(&mut w, p, None, &a, &HashMap::new());
            let d = w.finish();
            let mut ring = SnapshotRing::new();
            let s = ring
                .parse_into(&mut MsgReader::new(&d, &h), p, 10)
                .unwrap()
                .clone();
            assert_eq!(s.server_time.raw(), t);
            let mut w = MsgWriter::new(&h);
            write(&mut w, p, None, &s, &HashMap::new());
            assert_eq!(w.finish(), d);
        }
        let mut ring = SnapshotRing::new();
        ring.insert(snap(1, -1, i32::MAX - 20, true));
        ring.insert(snap(2, 1, i32::MIN + 29, true));
        let (old, new) = (ring.get(1).unwrap(), ring.get(2).unwrap());
        assert_eq!(new.server_time.since(old.server_time), 50);
        assert!(new.server_time < old.server_time);
        let (a, b) = ring.two_for_time(i32::MAX).unwrap();
        assert_eq!((a.message_num, b.message_num), (1, 1));
        let (a, b) = ring.two_for_time(0).unwrap();
        assert_eq!((a.message_num, b.message_num), (2, 1));
    }

    #[test]
    fn written_snapshot_client_lifecycle_round_trips() {
        let p = &PROTOCOL_V1;
        let h = Huffman::new();
        let mut ring = SnapshotRing::new();

        let mut ps = PlayerState::null(p);
        ps.fields[PlayerState::field_index(p, "pm_type").unwrap()] = 4;
        ps.fields[PlayerState::field_index(p, "origin[0]").unwrap()] = 384f32.to_bits() as i32;

        // Frame A: client 0 appears out of nothing.
        let mut a: Snapshot = Snapshot {
            message_num: 10,
            server_time: Msec::from_raw(48_000),
            valid: true,
            ps: ps.clone(),
            ..Default::default()
        };
        a.clients.insert(0, ClientState::named(p, 0, 3, "vcod"));
        let mut w = MsgWriter::new(&h);
        write(&mut w, p, None, &a, &HashMap::new());
        let bits = w.bits_written();
        let d = w.finish();
        let mut r = MsgReader::new(&d, &h);
        let s = ring.parse_into(&mut r, p, 10).unwrap();
        assert!(s.valid);
        assert_eq!(s.delta_num, -1);
        assert_eq!(s.server_time, Msec::from_raw(48_000));
        assert_eq!(s.ps.origin(p)[0], 384.0);
        assert_eq!(s.ps.field_i32(p, "pm_type"), 4);
        assert_eq!(s.clients[&0].name(p), "vcod");
        assert!(s.entities.is_empty());
        assert!(!r.is_overflowed());
        assert_eq!(r.bits_read(), bits);

        // Frame B: client 0 renamed shorter, client 3 joins. Slot indexes are
        // client numbers, so the gap stays absent.
        let mut b: Snapshot = Snapshot {
            message_num: 11,
            server_time: Msec::from_raw(48_050),
            valid: true,
            ps: ps.clone(),
            ..Default::default()
        };
        b.clients.insert(0, ClientState::named(p, 0, 3, "bob"));
        b.clients.insert(3, ClientState::named(p, 3, 1, "eve"));
        let mut w = MsgWriter::new(&h);
        write(&mut w, p, None, &b, &HashMap::new());
        let bits = w.bits_written();
        let d = w.finish();
        let mut r = MsgReader::new(&d, &h);
        let s = ring.parse_into(&mut r, p, 11).unwrap();
        assert!(s.valid);
        assert_eq!(s.clients[&0].name(p), "bob");
        assert_eq!(s.clients[&3].name(p), "eve");
        assert!(!r.is_overflowed());
        assert_eq!(r.bits_read(), bits);

        // Client 0 leaves by omission: an uncompressed frame restarts the reader's roster. The
        // survivor's cleared team must read zero, not the old value.
        let mut eve_cleared = ClientState::named(p, 3, 1, "eve");
        let ti = ClientState::field_index(p, "team").unwrap();
        eve_cleared.fields[ti] = 0;
        let mut c: Snapshot = Snapshot {
            message_num: 12,
            server_time: Msec::from_raw(48_100),
            valid: true,
            ps: ps.clone(),
            ..Default::default()
        };
        c.clients.insert(3, eve_cleared);
        let mut w = MsgWriter::new(&h);
        write(&mut w, p, None, &c, &HashMap::new());
        let bits = w.bits_written();
        let d = w.finish();
        let mut r = MsgReader::new(&d, &h);
        let s = ring.parse_into(&mut r, p, 12).unwrap();
        assert!(s.valid);
        assert_eq!(s.clients.keys().copied().collect::<Vec<_>>(), vec![3]);
        assert_eq!(s.clients[&3].name(p), "eve");
        assert_eq!(s.clients[&3].field_i32(p, "team"), 0);
        assert!(!r.is_overflowed());
        assert_eq!(r.bits_read(), bits);
    }

    #[test]
    fn delta_roster_omits_unchanged_and_removes_departed() {
        let p = &PROTOCOL_V1;
        let h = Huffman::new();

        let mut base: Snapshot = Snapshot {
            message_num: 10,
            server_time: Msec::from_raw(1000),
            valid: true,
            ps: PlayerState::null(p),
            ..Default::default()
        };
        base.clients.insert(0, ClientState::named(p, 0, 3, "alice"));
        base.clients.insert(1, ClientState::named(p, 1, 3, "bob"));
        base.clients.insert(2, ClientState::named(p, 2, 3, "carol"));

        // alice unchanged, bob renamed, carol gone, dave new.
        let mut to: Snapshot = Snapshot {
            message_num: 11,
            server_time: Msec::from_raw(1050),
            valid: true,
            ps: PlayerState::null(p),
            ..Default::default()
        };
        to.clients.insert(0, ClientState::named(p, 0, 3, "alice"));
        to.clients.insert(1, ClientState::named(p, 1, 3, "robert"));
        to.clients.insert(3, ClientState::named(p, 3, 3, "dave"));

        let mut w = MsgWriter::new(&h);
        write(&mut w, p, Some(&base), &to, &HashMap::new());

        let mut ring = SnapshotRing::new();
        ring.insert(base.clone());
        // finish(), not into_ops(): MsgReader::new always block-decompresses,
        // so the reader needs huffman-coded bytes, not the plain wire bits.
        let bytes = w.finish();
        let mut r = MsgReader::new(&bytes, &h);
        let got = ring.parse_into(&mut r, p, 11).unwrap().clone();

        assert!(got.valid, "delta frame resolved its base");
        assert_eq!(got.delta_num, 10);
        assert_eq!(
            got.clients.keys().copied().collect::<Vec<_>>(),
            vec![0, 1, 3]
        );
        assert_eq!(got.clients[&1], to.clients[&1], "renamed client");
        assert_eq!(
            got.clients[&0], base.clients[&0],
            "unchanged carries forward"
        );
        assert_eq!(got.clients[&3], to.clients[&3], "new client from null");
    }

    #[test]
    fn delta_entities_cover_new_changed_unchanged_and_removed() {
        let p = &PROTOCOL_V1;
        let h = Huffman::new();
        let o0 = EntityState::field_index(p, "pos.trBase[0]").unwrap();
        let o1 = EntityState::field_index(p, "pos.trBase[1]").unwrap();

        let ent = |x: i32| {
            let mut e = EntityState::null(p);
            e.fields[o0] = x;
            e
        };

        // Entity 7 has a baseline and is new to this frame at its baseline value.
        let mut baselines = HashMap::new();
        baselines.insert(7u32, ent(700));

        let mut base: Snapshot = Snapshot {
            message_num: 20,
            server_time: Msec::from_raw(2000),
            valid: true,
            ps: PlayerState::null(p),
            ..Default::default()
        };
        base.entities.insert(4, ent(400)); // unchanged
        // The second field (o1: 42 -> 0) is written only when the delta runs against the base
        // frame's entity.
        let mut e5 = ent(500);
        e5.fields[o1] = 42;
        base.entities.insert(5, e5);
        base.entities.insert(6, ent(600)); // removed

        let mut to: Snapshot = Snapshot {
            message_num: 21,
            server_time: Msec::from_raw(2050),
            valid: true,
            ps: PlayerState::null(p),
            ..Default::default()
        };
        to.entities.insert(4, ent(400));
        to.entities.insert(5, ent(555));
        to.entities.insert(7, ent(700));

        let mut w = MsgWriter::new(&h);
        write(&mut w, p, Some(&base), &to, &baselines);
        let bits = w.bits_written();

        let mut ring = SnapshotRing::new();
        ring.set_baselines(baselines.clone());
        ring.insert(base.clone());
        // finish(), not into_ops(): MsgReader::new always block-decompresses,
        // so the reader needs huffman-coded bytes, not the plain wire bits.
        let bytes = w.finish();
        let mut r = MsgReader::new(&bytes, &h);
        let got = ring.parse_into(&mut r, p, 21).unwrap().clone();

        assert!(got.valid);
        assert_eq!(
            got.entities.keys().copied().collect::<Vec<_>>(),
            vec![4, 5, 7]
        );
        assert_eq!(
            got.entities[&4].fields[o0], 400,
            "unchanged carried forward"
        );
        assert_eq!(got.entities[&5].fields[o0], 555, "changed deltas from base");
        assert_eq!(
            got.entities[&5].fields[o1], 0,
            "changed deltas from the base-frame entity, not the baseline or null \
             (a wrong base would stop lc short of this field and leave 42)"
        );
        assert_eq!(
            got.entities[&7].fields[o0], 700,
            "new entity from its baseline"
        );
        assert!(!r.is_overflowed());
        assert_eq!(r.bits_read(), bits);

        // Against a writer of the terminator alone, not a bit count: bits_written() rounds a
        // pure-bits write up to the next byte.
        let mut w2 = MsgWriter::new(&h);
        write_packet_entities(&mut w2, p, Some(&base.entities), &base.entities, &baselines);
        let mut w_ref = MsgWriter::new(&h);
        w_ref.write_bits(ENTITYNUM_NONE as i32, GENTITYNUM_BITS as i32);
        assert_eq!(
            w2.into_ops(),
            w_ref.into_ops(),
            "identical frames emit only the terminator"
        );
    }

    #[test]
    #[should_panic(expected = "not below ENTITYNUM_WORLD")]
    fn write_packet_entities_rejects_a_number_at_entitynum_world() {
        let p = &PROTOCOL_V1;
        let h = Huffman::new();
        let ent = |x: i32| {
            let mut e = EntityState::null(p);
            let o0 = EntityState::field_index(p, "pos.trBase[0]").unwrap();
            e.fields[o0] = x;
            e
        };
        let mut to = EntityMap::new();
        for &num in &[
            32u32,
            ENTITYNUM_WORLD - 1,
            ENTITYNUM_WORLD,
            ENTITYNUM_NONE,
            ENTITYNUM_NONE + 32,
        ] {
            to.insert(num, ent(num as i32));
        }

        let mut w = MsgWriter::new(&h);
        write_packet_entities(&mut w, p, None, &to, &HashMap::new());
    }

    #[test]
    #[should_panic(expected = "out of the u8 wire range")]
    fn write_rejects_a_zero_delta_offset() {
        let p = &PROTOCOL_V1;
        let h = Huffman::new();
        let base: Snapshot = Snapshot {
            message_num: 5,
            valid: true,
            ps: PlayerState::null(p),
            ..Default::default()
        };
        let to: Snapshot = Snapshot {
            message_num: 5,
            valid: true,
            ps: PlayerState::null(p),
            ..Default::default()
        };

        let mut w = MsgWriter::new(&h);
        write(&mut w, p, Some(&base), &to, &HashMap::new());
    }

    #[test]
    fn reencoded_capture_snapshot_round_trips() {
        use crate::net::gamestate;
        let p = &PROTOCOL_V1;
        let h = Huffman::new();

        let gs_data = crate::testing::fixture("net/gamestate.bin");
        let mut gr = MsgReader::new(&gs_data[4..], &h);
        let gs = gamestate::parse(&mut gr, p).unwrap();
        let mut ring = SnapshotRing::new();
        ring.set_baselines(gs.baselines.clone());

        let data = crate::testing::fixture("net/snapshots.bin");
        let mut off = 0usize;
        let mut found: Option<Snapshot> = None;
        while found.is_none() && off + 8 <= data.len() {
            let message_num = u32::from_le_bytes(data[off..off + 4].try_into().unwrap());
            let len = u32::from_le_bytes(data[off + 4..off + 8].try_into().unwrap()) as usize;
            off += 8;
            let msg = &data[off..off + len];
            off += len;

            let mut r = MsgReader::new(&msg[4..], &h);
            while !r.is_overflowed() {
                match r.read_byte() {
                    SVC_NOP => {}
                    SVC_SERVER_COMMAND => {
                        r.read_long();
                        r.read_big_string();
                    }
                    SVC_SNAPSHOT => {
                        let s = ring.parse_into(&mut r, p, message_num).unwrap();
                        if s.valid {
                            found = Some(s.clone());
                        }
                        break;
                    }
                    _ => break,
                }
            }
        }
        let cap = found.expect("capture holds no valid snapshot");
        assert!(!cap.clients.is_empty(), "no clientStates in the snapshot");

        let mut w = MsgWriter::new(&h);
        write(&mut w, p, None, &cap, &HashMap::new());
        let d = w.finish();
        let mut out_ring = SnapshotRing::new();
        let mut r = MsgReader::new(&d, &h);
        let back = out_ring.parse_into(&mut r, p, cap.message_num).unwrap();
        assert!(back.valid);
        assert!(!r.is_overflowed());

        assert_eq!(back.server_time, cap.server_time);
        assert_eq!(back.ps, cap.ps);
        assert_eq!(
            back.clients.keys().copied().collect::<Vec<_>>(),
            cap.clients.keys().copied().collect::<Vec<_>>()
        );
        for (&num, cs) in &cap.clients {
            assert_eq!(back.clients[&num].fields, cs.fields, "client {num}");
        }
    }

    /// Re-encodes every snapshot in one captured run against the base the
    /// parse resolved, and returns `(frames, delta frames)`.
    fn regate(gs_fixture: &str, snap_fixture: &str) -> (usize, usize) {
        regate_as(&PROTOCOL_V1, gs_fixture, snap_fixture, true, |_| {})
    }

    /// [`regate`] in protocol `p`, handing every parsed frame to `each`;
    /// without `reencode` it only parses.
    pub(crate) fn regate_as(
        p: &Cod1Wire,
        gs_fixture: &str,
        snap_fixture: &str,
        reencode: bool,
        mut each: impl FnMut(&Snapshot),
    ) -> (usize, usize) {
        use crate::net::gamestate;
        let h = Huffman::new();

        let gs_data = crate::testing::fixture(gs_fixture);
        let mut gr = MsgReader::new(&gs_data[4..], &h);
        let gs = gamestate::parse(&mut gr, p).unwrap();

        let mut ring = SnapshotRing::new();
        ring.set_baselines(gs.baselines.clone());

        let data = crate::testing::fixture(snap_fixture);
        let mut off = 0usize;
        let mut checked = 0usize;
        let mut delta_frames = 0usize;

        while off + 8 <= data.len() {
            let message_num = u32::from_le_bytes(data[off..off + 4].try_into().unwrap());
            let len = u32::from_le_bytes(data[off + 4..off + 8].try_into().unwrap()) as usize;
            off += 8;
            let msg = &data[off..off + len];
            off += len;

            let mut r = MsgReader::new(&msg[4..], &h);
            loop {
                assert!(
                    !r.is_overflowed(),
                    "message {message_num} ran out before svc_EOF"
                );
                let op = r.read_byte();
                if op == SVC_EOF {
                    break;
                }
                match op {
                    SVC_NOP => {}
                    SVC_SERVER_COMMAND => {
                        r.read_long();
                        r.read_big_string();
                    }
                    SVC_SNAPSHOT => {
                        let start_bits = r.bits_read();
                        assert_eq!(start_bits % 8, 0, "frame body starts byte-aligned");

                        let snap = ring.parse_into(&mut r, p, message_num).unwrap().clone();
                        let end_bits = r.bits_read();
                        each(&snap);

                        // The terminator's unused high bits are zero on both sides, so the span
                        // compares as whole bytes.
                        let original = r.plain()[start_bits / 8..end_bits.div_ceil(8)].to_vec();

                        let base = if snap.delta_num > 0 {
                            ring.get(snap.delta_num as u32).cloned()
                        } else {
                            None
                        };

                        let mut w = MsgWriter::new(&h);
                        write(&mut w, p, base.as_ref(), &snap, &gs.baselines);
                        let re = w.into_ops();

                        assert!(
                            !reencode || re == original,
                            "frame {message_num} (delta_num {}) re-encoded differently",
                            snap.delta_num
                        );
                        checked += 1;
                        if snap.delta_num > 0 {
                            delta_frames += 1;
                        }
                    }
                    // A capture carrying an op this walk cannot follow would
                    // silently drop every frame behind it.
                    _ => panic!("unhandled svc op {op} in {snap_fixture}"),
                }
            }
        }
        (checked, delta_frames)
    }

    /// The captures hold a lone spectator, so no entity delta against a base frame, no removal and
    /// no roster delta: the round-trip tests cover those.
    #[test]
    fn writer_reproduces_the_captured_snapshots_byte_for_byte() {
        let (connect, delta) = regate("net/gamestate.bin", "net/snapshots.bin");
        assert_eq!(
            (connect, delta),
            (24, 0),
            "the connect-time capture changed"
        );

        // Floors: a capture that shrank back to connect-time frames would say nothing about deltas.
        let (steady, delta_frames) = regate("net/gamestate-delta.bin", "net/snapshots-delta.bin");
        assert_eq!(
            steady, 400,
            "the steady-state capture shrank: {steady} frames"
        );
        assert!(
            delta_frames >= 399,
            "only {delta_frames} delta frames to pin"
        );
    }

    /// Retail 1.5 on mp_carentan dm: an allies probe beside an axis one. With `pm_flags` left raw
    /// the frames pin the 21-bit width.
    #[test]
    fn protocol_6_capture_reencodes_and_maps_pm_flags() {
        use crate::net::flags::{
            ET_PLAYER, ET_TURRET, PMF_MAY_CYCLE, PMF_OWN_VIEW, pm_flags_v6_to_v1,
        };
        use crate::net::protocol::PROTOCOL_V6;
        let raw = Cod1Wire {
            pm_flags_to_v1: |f| f,
            pm_flags_from_v1: |f| f,
            ..PROTOCOL_V6
        };
        let mut raw_flags = Vec::new();
        let (frames, delta_frames) = regate_as(
            &raw,
            "net/gamestate-1.5.bin",
            "net/snapshots-1.5.bin",
            true,
            |s| raw_flags.push(s.ps.field_i32(&raw, "pm_flags")),
        );
        assert!(frames >= 400, "only {frames} frames");
        assert!(delta_frames + 1 >= frames, "{delta_frames} delta frames");
        // A few spectator frames while the menus are answered, 1.5's 0x40000
        // (free to cycle), then the live player's own view, 0x20000, to the end.
        let spawn = raw_flags.iter().position(|&f| f == 0x20000).unwrap();
        assert!(spawn > 0 && raw_flags[..spawn].iter().all(|&f| f == 0x40000));
        assert!(raw_flags[spawn..].iter().all(|&f| f == 0x20000));

        let mut mapped = Vec::new();
        let mut types = std::collections::BTreeSet::new();
        regate_as(
            &PROTOCOL_V6,
            "net/gamestate-1.5.bin",
            "net/snapshots-1.5.bin",
            false,
            |s| {
                mapped.push(s.ps.field_i32(&PROTOCOL_V6, "pm_flags"));
                assert_eq!(s.clients.len(), 2, "both probes on the roster");
                for e in s.entities.values() {
                    types.insert(e.field_i32(&PROTOCOL_V6, "eType"));
                }
            },
        );
        // The other probe's body and carentan's MG42s, typed as on 1.1.
        assert!(
            types.contains(&ET_PLAYER) && types.contains(&ET_TURRET),
            "{types:?}"
        );
        let expect: Vec<i32> = raw_flags.iter().map(|&f| pm_flags_v6_to_v1(f)).collect();
        assert_eq!(mapped, expect);
        assert_eq!(mapped[spawn - 1], PMF_MAY_CYCLE);
        assert_eq!(mapped[spawn], PMF_OWN_VIEW);
    }

    /// `client-probes/probe_uofx.gsc`: a kar98k, a flamethrower, the artillery binoculars, a smoke
    /// grenade and a bipod mg34, each beside a following spectator.
    #[test]
    fn the_uo_events_capture_reencodes() {
        use crate::net::protocol::PROTOCOL_V22;
        let raw = Cod1Wire {
            pm_flags_to_v1: |f| f,
            pm_flags_from_v1: |f| f,
            eflags_to_v1: |f| f,
            ..PROTOCOL_V22
        };
        // The flame pair sends a `delta_angles[1]` that differs from its base only above 16 bits,
        // the smoke pair's grenade an `eFlags` whose 24 wire bits are 0 (`msg::above_width`).
        for tag in [
            "uo-quake",
            "uo-flame",
            "uo-arty",
            "uo-smoke",
            "uo-mg",
            "uo-turret",
            "uo-satchel",
            "uo-wreck",
        ] {
            let (frames, _) = regate_as(
                &raw,
                &format!("net/gamestate-{tag}.bin"),
                &format!("net/snapshots-{tag}.bin"),
                true,
                |_| {},
            );
            assert!(frames >= 850, "{tag}: only {frames} frames");
        }
    }

    /// An mp_cassino spectator that follows the axis player for stretches. The flag maps are left
    /// raw for the re-encoding.
    #[test]
    fn protocol_22_capture_reencodes_and_maps() {
        use crate::net::event_ids::EV_UO_BULLET_HIT;
        use crate::net::flags::{ET_PLAYER, ET_VEHICLE_V22, PMF_FOLLOW, pm_flags_v22_to_v1};
        use crate::net::protocol::PROTOCOL_V22;
        let raw = Cod1Wire {
            pm_flags_to_v1: |f| f,
            pm_flags_from_v1: |f| f,
            eflags_to_v1: |f| f,
            ..PROTOCOL_V22
        };
        let mut types = BTreeSet::new();
        let mut raw_flags = Vec::new();
        let (frames, delta_frames) = regate_as(
            &raw,
            "net/gamestate-uo.bin",
            "net/snapshots-uo.bin",
            true,
            |s| {
                raw_flags.push(s.ps.field_i32(&raw, "pm_flags"));
                types.extend(s.entities.values().map(|e| e.field_i32(&raw, "eType")));
            },
        );
        assert!(frames >= 800, "only {frames} frames");
        assert!(delta_frames + 1 >= frames, "{delta_frames} delta frames");
        // The other probe's body, cassino's two tanks, and the impacts of
        // its shots as temp entities (`ET_EVENTS` 16 + `EV_BULLET_HIT` 178).
        assert!(
            types.contains(&ET_PLAYER) && types.contains(&ET_VEHICLE_V22) && types.contains(&194),
            "{types:?}"
        );
        // A free spectator (0x100000), then follows (0x40000 among the
        // permissions).
        assert_eq!(raw_flags[0], 0x100000);
        assert!(raw_flags.iter().any(|f| f & 0x40000 != 0));

        let mut ring_events = BTreeSet::new();
        let mut mapped = Vec::new();
        let mut follows = 0;
        let mut tracker = crate::net::events::EventTracker::new();
        let gs_data = crate::testing::fixture("net/gamestate-uo.bin");
        let h = Huffman::new();
        let gs =
            crate::net::gamestate::parse(&mut MsgReader::new(&gs_data[4..], &h), &PROTOCOL_V22)
                .unwrap();
        let tank = |s: &Snapshot| {
            s.entities
                .values()
                .find(|e| e.field_i32(&PROTOCOL_V22, "eType") == ET_VEHICLE_V22)
                .map(|e| e.field_i32(&PROTOCOL_V22, "xmodel"))
        };
        regate_as(
            &PROTOCOL_V22,
            "net/gamestate-uo.bin",
            "net/snapshots-uo.bin",
            false,
            |s| {
                let f = s.ps.field_i32(&PROTOCOL_V22, "pm_flags");
                mapped.push(f);
                follows += usize::from(f & PMF_FOLLOW != 0);
                ring_events.extend(tracker.drain(s, &PROTOCOL_V22).iter().map(|e| e.event));
                if let Some(xmodel) = tank(s) {
                    let model = &gs.configstrings[PROTOCOL_V22.cs.models() + xmodel as usize];
                    assert!(model.starts_with("xmodel/mp_vehicle_"), "{model}");
                }
            },
        );
        assert!(follows > 0);
        let expect: Vec<i32> = raw_flags.iter().map(|&f| pm_flags_v22_to_v1(f)).collect();
        assert_eq!(mapped, expect);
        assert!(ring_events.contains(&EV_UO_BULLET_HIT), "{ring_events:?}");
    }

    /// The driven tank and jeep captures (docs/research/coduo-diff.md 18).
    #[test]
    fn uo_vehicle_captures_reencode() {
        use crate::net::flags::ET_VEHICLE_V22;
        use crate::net::protocol::PROTOCOL_V22;
        let raw = Cod1Wire {
            pm_flags_to_v1: |f| f,
            pm_flags_from_v1: |f| f,
            eflags_to_v1: |f| f,
            ..PROTOCOL_V22
        };
        for tag in ["uo-tank", "uo-jeep", "uo-overheat"] {
            let mut vehicle_frames = 0;
            let (frames, delta_frames) = regate_as(
                &raw,
                &format!("net/gamestate-{tag}.bin"),
                &format!("net/snapshots-{tag}.bin"),
                true,
                |s| {
                    vehicle_frames += usize::from(
                        s.entities
                            .values()
                            .any(|e| e.field_i32(&raw, "eType") == ET_VEHICLE_V22),
                    );
                },
            );
            assert!(frames >= 700, "{tag}: only {frames} frames");
            assert!(
                delta_frames + 1 >= frames,
                "{tag}: {delta_frames} delta frames"
            );
            assert_eq!(vehicle_frames, frames, "{tag}");
        }
    }
}
