//! What a CoD2 connection shows the client, decoded once per snapshot out of the wire states
//! ([`super::Parser`]), in CoD2's own numbering ([`super::events`], [`super::flags`]). Angles are
//! degrees, positions world units, times the server's milliseconds.

use std::collections::VecDeque;

use glam::Vec3;

use super::delta::{ClientState2, EntityState2, PlayerState2};
use crate::{es, ps};

use super::events::{ET_SCRIPTMOVER, event_of};
use super::flags::{EF_TELEPORT_BIT, PMF_FIRST_PERSON};
use super::parse::{Gamestate2, Parsed, Parser, Snapshot2};
use super::protocol::{CS_LAYOUT_118, CS_WEAPONS};
use crate::trajectory::{TR_INTERPOLATE, TR_LINEAR_STOP, Trajectory2};
use vcod_common::net::Msec;
use vcod_common::net::configstring::ConfigstringJoin;
use vcod_common::net::protocol::CsRange;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EntityView {
    pub number: u32,
    pub etype: i32,
    /// The event a temp entity carries (`eType - ET_EVENTS`).
    pub event: Option<i32>,
    pub pos: Trajectory2,
    pub apos: Trajectory2,
    /// `es.index`: a model index, or an item or effect index by `etype`.
    pub model_index: i32,
    pub eflags: i32,
    pub legs_anim: i32,
    pub torso_anim: i32,
    pub weapon: i32,
    pub client_num: i32,
    pub ground_entity: i32,
    pub raw: EntityState2,
}

impl EntityView {
    pub fn new(es: &EntityState2) -> Self {
        let f = |ix: usize| es.i32_at(ix);
        let etype = f(es!("eType"));
        EntityView {
            number: es.number,
            etype,
            event: event_of(etype),
            pos: Trajectory2::pos(es),
            apos: Trajectory2::apos(es),
            model_index: f(es!("index")),
            eflags: f(es!("eFlags")),
            legs_anim: f(es!("legsAnim")),
            torso_anim: f(es!("torsoAnim")),
            weapon: f(es!("weapon")),
            client_num: f(es!("clientNum")),
            ground_entity: f(es!("groundEntityNum")),
            raw: *es,
        }
    }
}

/// The local client's playerstate.
#[derive(Clone, Debug, PartialEq)]
pub struct PlayerView {
    pub command_time: Msec,
    pub origin: [f32; 3],
    pub velocity: [f32; 3],
    pub viewangles: [f32; 3],
    /// `ANGLE2SHORT` units; a cmd's angles are the view's less these.
    pub delta_angles: [i32; 3],
    /// `viewHeightCurrent`, the eye over `origin`.
    pub view_height: f32,
    pub pm_type: i32,
    pub pm_flags: i32,
    pub eflags: i32,
    /// Whose view this is: the local client's own, or the one it follows.
    pub client_num: i32,
    /// The gamestate's client number, this connection's slot.
    pub own_client_num: i32,
    pub weapon: i32,
    pub raw: PlayerState2,
}

impl PlayerView {
    pub fn new(ps: &PlayerState2, own_client_num: i32) -> Self {
        let f = |ix: usize| ps.i32_at(ix);
        PlayerView {
            command_time: Msec::from_raw(f(ps!("commandTime"))),
            origin: ps.origin(),
            velocity: ps.vec3_at(ps!(3 "velocity")),
            viewangles: ps.viewangles(),
            delta_angles: ps!(3 "delta_angles").map(f),
            view_height: ps.f32_at(ps!("viewHeightCurrent")),
            pm_type: f(ps!("pm_type")),
            pm_flags: f(ps!("pm_flags")),
            eflags: f(ps!("eFlags")),
            client_num: f(ps!("clientNum")),
            own_client_num,
            weapon: f(ps!("weapon")),
            raw: ps.clone(),
        }
    }

    /// The client a spectator follows: `ps.clientNum` other than ours, as
    /// Q3's `cg.snap->ps.clientNum != cg.clientNum` test reads it.
    pub fn followed(&self) -> Option<i32> {
        (self.client_num != self.own_client_num).then_some(self.client_num)
    }

    /// `cg + 0x2cd14`: an archived frame of the killcam (`CG_SetNextSnap`, Mac 0x1dee08).
    pub fn in_killcam(&self) -> bool {
        self.raw.i32_at(ps!("deltaTime")) != 0
    }

    /// Whether `entity` is the playerstate's first-person body, whose gun is the view weapon.
    pub fn is_first_person_body(&self, entity: i32) -> bool {
        self.pm_flags & PMF_FIRST_PERSON != 0 && entity == self.client_num
    }

    /// The eye: origin plus the view height.
    pub fn eye(&self) -> [f32; 3] {
        let [x, y, z] = self.origin;
        [x, y, z + self.view_height]
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SnapshotView {
    pub message_num: i32,
    pub server_time: Msec,
    pub snap_flags: u8,
    pub ps: PlayerView,
    /// Ascending by number.
    pub entities: Vec<EntityView>,
    pub clients: Vec<ClientState2>,
}

impl SnapshotView {
    pub fn new(s: &Snapshot2, own_client_num: i32) -> Self {
        SnapshotView {
            message_num: s.message_num,
            server_time: s.server_time,
            snap_flags: s.snap_flags,
            ps: PlayerView::new(&s.ps, own_client_num),
            entities: s.entities.iter().map(EntityView::new).collect(),
            clients: s.clients.clone(),
        }
    }

    /// Client `n`'s state, `None` when the snapshot does not carry it.
    pub fn client(&self, n: i32) -> Option<&ClientState2> {
        self.clients.iter().find(|c| c.number as i32 == n)
    }

    pub fn entity(&self, number: u32) -> Option<&EntityView> {
        self.entities
            .binary_search_by_key(&number, |e| e.number)
            .ok()
            .map(|i| &self.entities[i])
    }
}

/// The configstring table, kept live.
#[derive(Clone, Debug, Default)]
pub struct ConfigStrings {
    strings: Vec<String>,
    join: ConfigstringJoin,
}

impl ConfigStrings {
    pub fn from_gamestate(gs: &Gamestate2) -> Self {
        let mut strings = vec![String::new(); super::ops::MAX_CONFIGSTRINGS];
        for (&i, s) in &gs.configstrings {
            strings[usize::from(i)] = s.clone();
        }
        ConfigStrings {
            strings,
            ..ConfigStrings::default()
        }
    }

    pub fn get(&self, i: usize) -> &str {
        self.strings.get(i).map_or("", String::as_str)
    }

    /// Every slot, empty ones included, in index order.
    pub fn all(&self) -> &[String] {
        &self.strings
    }

    /// A server command: `d <index> <text>` (`SV_SetConfigstring` 0x8092780, `%c %i %s`, the text
    /// unquoted to the end), or a long one in `x` `y` `z` chunks (cod2-protocol.md 3.4). Returns
    /// the slot it changed.
    pub fn apply_command(&mut self, text: &[u8]) -> Option<usize> {
        let (i, val) = self.join.feed(text)?;
        *self.strings.get_mut(i)? = super::latin1(&val);
        Some(i)
    }

    /// The model of a 1-based `G_ModelIndex` index (`xmodel/...`).
    pub fn model(&self, index: i32) -> Option<&str> {
        self.block(CsRange::Model, index)
    }

    /// The material of a 1-based `G_ShaderIndex` index.
    pub fn material(&self, index: i32) -> Option<&str> {
        self.block(CsRange::Shader, index)
    }

    /// The effect of a 1-based `G_EffectIndex` index (`fx/...`).
    pub fn effect(&self, index: i32) -> Option<&str> {
        self.block(CsRange::Effect, index)
    }

    /// A 1-based `CS_WEAPONS` index's weapon name (`kar98k_mp`).
    pub fn weapon_name(&self, index: i32) -> Option<&str> {
        let i = usize::try_from(index).ok()?.checked_sub(1)?;
        self.get(CS_WEAPONS)
            .split(' ')
            .nth(i)
            .filter(|s| !s.is_empty())
    }

    /// The script menu a `t <n>` opens: 0-based from the block's first
    /// slot, as `GScr_PrecacheMenu` fills it (cod2-protocol.md 9).
    pub fn script_menu(&self, n: usize) -> Option<&str> {
        let (first, last) = CS_LAYOUT_118.bounds(CsRange::Menu);
        let s = self.get(first + n);
        (first + n <= last && !s.is_empty()).then_some(s)
    }

    /// Serverinfo's `mapname`.
    pub fn map_name(&self) -> Option<&str> {
        super::oob::info_value_for_key(self.get(0), "mapname")
    }

    fn block(&self, r: CsRange, index: i32) -> Option<&str> {
        let s = self.get(CS_LAYOUT_118.slot(r, index)?);
        (!s.is_empty()).then_some(s)
    }
}

/// `CG_AddLagometerSnapshotInfo`'s ring (cod2-protocol.md 18.6).
const LAGOMETER: i32 = 128;
/// The parse rings' depth: `CL_GetSnapshot` refuses a snapshot whose
/// entities or clients the 2048-slot rings have since overwritten.
const MAX_PARSE: u64 = 0x800;
/// `SNAPFLAG_NOT_ACTIVE`: the cgame starts on no snapshot carrying it.
const SNAPFLAG_NOT_ACTIVE: u8 = 2;
/// `SNAPFLAG_SERVERCOUNT`, toggled by each server restart: a flip starts
/// the cgame over on that snapshot.
const SNAPFLAG_SERVERCOUNT: u8 = 4;

/// Where the cgame is in the snapshots, by message number:
/// `cg.snap`, `cg.nextSnap` (the same when no newer one was read yet) and
/// `cgs.processedSnapshotNum`, the last one asked of `CL_GetSnapshot`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub cur: i32,
    pub next: i32,
    pub processed: i32,
}

/// A connection's view state: the live configstrings and the snapshots the
/// cgame may still read. Feed it every [`Parsed`] the parser returns.
#[derive(Clone, Debug, Default)]
pub struct NetView {
    pub configstrings: ConfigStrings,
    pub client_num: i32,
    /// The snapshot before [`Self::snap`] (`cl.snap` before the newest).
    pub prev: Option<SnapshotView>,
    /// The newest snapshot (`cl.snap`).
    pub snap: Option<SnapshotView>,
    /// Bumped by each gamestate: a new level (or the first) to load.
    pub gamestates: u32,
    /// Bumped by each gamestate and each change to a slot of the dvar
    /// mirror (`CsLayout::cvar_names` and their values).
    pub mirror_writes: u32,
    /// The kept snapshots before `prev`, oldest first.
    older: VecDeque<SnapshotView>,
    /// Each kept snapshot's message number and where its entities and
    /// clients start in the parse rings.
    starts: VecDeque<(i32, u64, u64)>,
    /// The parse rings' ends: every entity and client state parsed.
    parsed: (u64, u64),
    /// [`Self::process`]'s cursor; `None` until the cgame starts.
    cgame: Option<Cursor>,
}

impl NetView {
    /// Apply what one message brought: a gamestate resets everything, then
    /// its server commands' configstring updates, then its snapshot.
    pub fn update(&mut self, parser: &Parser, parsed: &Parsed) {
        if parsed.gamestate
            && let Some(gs) = &parser.gamestate
        {
            self.configstrings = ConfigStrings::from_gamestate(gs);
            self.client_num = gs.client_num;
            self.prev = None;
            self.snap = None;
            self.older.clear();
            self.starts.clear();
            self.cgame = None;
            self.gamestates += 1;
            self.mirror_writes += 1;
        }
        let (first, last) = CS_LAYOUT_118.cvar_names;
        let mirror = first..=CS_LAYOUT_118.cvar_values + last - first;
        for (_, text) in &parsed.commands {
            if let Some(i) = self.configstrings.apply_command(text)
                && mirror.contains(&i)
            {
                self.mirror_writes += 1;
            }
        }
        let Some(s) = parsed.snapshot.and_then(|n| parser.frame(n)) else {
            return;
        };
        let start = self.parsed;
        self.parsed.0 += s.entities.len() as u64;
        self.parsed.1 += s.clients.len() as u64;
        if s.valid
            && self
                .snap
                .as_ref()
                .is_none_or(|old| s.server_time > old.server_time)
        {
            self.push(SnapshotView::new(s, self.client_num), start);
        }
    }

    /// `start` is where `v`'s entities and clients were parsed from; what `CL_GetSnapshot` can no
    /// longer return is dropped.
    pub fn push(&mut self, v: SnapshotView, start: (u64, u64)) {
        self.starts.push_back((v.message_num, start.0, start.1));
        if let Some(p) = self.prev.take() {
            self.older.push_back(p);
        }
        self.prev = self.snap.replace(v);
        while self.older.front().is_some_and(|o| !self.readable(o)) {
            self.older.pop_front();
        }
        let first = self.chain().next().map_or(0, |s| s.message_num);
        while self.starts.front().is_some_and(|&(n, ..)| n < first) {
            self.starts.pop_front();
        }
    }

    /// Nothing drawn lerps from before now: a `fast_restart`'s level
    /// spawns its entities again.
    pub fn reset_lerp(&mut self) {
        self.prev = None;
        self.older.clear();
        self.cgame = None;
    }

    /// Every kept snapshot, oldest first.
    fn chain(&self) -> impl Iterator<Item = &SnapshotView> {
        self.older
            .iter()
            .chain(self.prev.as_ref())
            .chain(self.snap.as_ref())
    }

    /// Whether `CL_GetSnapshot` (Mac 0x17a02c) still returns `s`: under 32
    /// messages behind the newest, its entities and clients not yet
    /// overwritten in the 2048-slot parse rings.
    fn readable(&self, s: &SnapshotView) -> bool {
        let Some(newest) = &self.snap else {
            return false;
        };
        // A view built by hand (a test) kept no parse starts.
        let rings = self
            .starts
            .iter()
            .find(|(n, ..)| *n == s.message_num)
            .is_none_or(|&(_, ents, clients)| {
                self.parsed.0 - ents < MAX_PARSE && self.parsed.1 - clients < MAX_PARSE
            });
        newest.message_num.wrapping_sub(s.message_num) < super::ops::PACKET_BACKUP as i32 && rings
    }

    fn by_num(&self, n: i32) -> Option<&SnapshotView> {
        self.chain()
            .find(|s| s.message_num == n)
            .filter(|s| self.readable(s))
    }

    /// `CG_ReadNextSnapshot`: the first readable snapshot past message
    /// `after` (any, for `None`), skipping those `CL_GetSnapshot` refuses.
    fn read_after(&self, after: Option<i32>) -> Option<&SnapshotView> {
        self.chain()
            .filter(|s| after.is_none_or(|a| s.message_num > a))
            .find(|s| self.readable(s))
    }

    /// Every snapshot past message `after` up to `last` that `CL_GetSnapshot` still returns, oldest
    /// first: the cgame takes each for its `cg.nextSnap` on the way. `last` alone the first time.
    pub fn passed(&self, after: Option<i32>, last: i32) -> impl Iterator<Item = &SnapshotView> {
        let after = after.unwrap_or(last.saturating_sub(1));
        self.chain()
            .filter(move |s| s.message_num > after && s.message_num <= last)
            .filter(|s| self.readable(s))
    }

    /// `CG_ProcessSnapshots` (Mac 0x1df762) at cg time `t`: the cursor `from` leaves and the
    /// frame's time. A `SNAPFLAG_SERVERCOUNT` flip starts over on that snapshot
    /// (`CG_SetInitialSnapshot`); with none to read, the time is held at least at `cg.snap`'s.
    fn select(&self, from: Option<Cursor>, t: Msec) -> Option<(Cursor, Msec)> {
        let mut c = match from.filter(|c| self.by_num(c.cur).is_some()) {
            Some(c) => c,
            None => {
                let mut after = None;
                loop {
                    let s = self.read_after(after)?;
                    if s.snap_flags & SNAPFLAG_NOT_ACTIVE == 0 {
                        let n = s.message_num;
                        break Cursor {
                            cur: n,
                            next: n,
                            processed: n,
                        };
                    }
                    after = Some(s.message_num);
                }
            }
        };
        if self.by_num(c.next).is_none() {
            c.next = c.cur;
        }
        loop {
            let cur = self.by_num(c.cur)?;
            if c.next == c.cur {
                let Some(n) = self.read_after(Some(c.processed.max(c.cur))) else {
                    return Some((c, t.max(cur.server_time)));
                };
                c.processed = n.message_num;
                if (n.snap_flags ^ cur.snap_flags) & SNAPFLAG_SERVERCOUNT != 0 {
                    c.cur = n.message_num;
                    c.next = n.message_num;
                    continue;
                }
                c.next = n.message_num;
            }
            let next = self.by_num(c.next)?;
            if t >= cur.server_time && t < next.server_time {
                return Some((c, t));
            }
            c.cur = c.next;
        }
    }

    /// Moves the cursor to `t`: the frame's time and the message numbers asked of `CL_GetSnapshot`,
    /// each with whether one came back (what `CG_AddLagometerSnapshotInfo` records). A lost or
    /// invalid one counts as refused.
    pub fn process(&mut self, t: i32) -> (i32, Vec<(i32, bool)>) {
        let Some((c, time)) = self.select(self.cgame, Msec::from_raw(t)) else {
            return (t, Vec::new());
        };
        // The first process reports every kept message from the oldest.
        let first = self.chain().next().map_or(c.processed, |s| s.message_num);
        let from = self
            .cgame
            .map_or(Some(first), |o| o.processed.checked_add(1));
        // The server picks the numbers: no more than the lagometer's ring
        // keeps is listed (cod2-protocol.md 18.6).
        let read = from.map_or(Vec::new(), |from| {
            let from = from.max(c.processed.saturating_sub(LAGOMETER - 1));
            (from..=c.processed)
                .map(|n| (n, self.by_num(n).is_some()))
                .collect()
        });
        self.cgame = Some(c);
        (time.raw(), read)
    }

    /// The cgame's cursor, `None` before [`Self::process`] ran.
    pub fn cursor(&self) -> Option<Cursor> {
        self.cgame
    }

    /// The view at `t` from [`Self::process`]'s cursor, which does not move; before any process it
    /// starts as the cgame would. With no readable snapshot to start on, the newest alone.
    pub fn frame(&self, t: i32) -> Option<Frame<'_>> {
        let t = Msec::from_raw(t);
        let newest = self.snap.as_ref()?;
        let Some((c, time)) = self.select(self.cgame, t) else {
            return Some(Frame {
                snap: newest,
                prev: None,
                time_ms: t.max(newest.server_time).raw(),
                frac: 0.0,
                configstrings: &self.configstrings,
            });
        };
        let cur = self.by_num(c.cur)?;
        let next = self.by_num(c.next)?;
        // `CG_SetFrameInterpolation` (Mac 0x1633be): 0 for one snapshot,
        // never below 0.
        let frac = if next.server_time == cur.server_time {
            0.0
        } else {
            ((time - cur.server_time) as f32 / (next.server_time - cur.server_time) as f32).max(0.0)
        };
        Some(Frame {
            snap: next,
            prev: (c.next != c.cur).then_some(cur),
            time_ms: time.raw(),
            frac,
            configstrings: &self.configstrings,
        })
    }
}

/// One render frame's view of the connection.
#[derive(Clone, Copy, Debug)]
pub struct Frame<'a> {
    /// `cg.nextSnap`: the snapshot whose entities are drawn, the newest
    /// once the frame's time passed every other.
    pub snap: &'a SnapshotView,
    /// `cg.snap`, the snapshot before it the frame lerps from; `None` when
    /// there is no newer one to lerp to (the two are the same).
    pub prev: Option<&'a SnapshotView>,
    /// The frame's time, `cg.time`: in `[prev, snap)` while lerping, else
    /// at least `snap`'s, past it when the clock runs ahead of the
    /// snapshots.
    pub time_ms: i32,
    /// `cg.frameInterpolation`: where `time_ms` sits from `prev` (0) to
    /// `snap` (1); 0 with no `prev`.
    pub frac: f32,
    pub configstrings: &'a ConfigStrings,
}

fn lerp3(a: [f32; 3], b: [f32; 3], f: f32) -> [f32; 3] {
    [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * f)
}

/// Whether two states of one entity straddle a teleport: their
/// [`EF_TELEPORT_BIT`]s differ, and the client snaps to the newer.
fn teleported(older_eflags: i32, newer_eflags: i32) -> bool {
    (older_eflags ^ newer_eflags) & EF_TELEPORT_BIT != 0
}

/// Angles lerped the short way round, degrees.
fn lerp_angles(a: Vec3, b: Vec3, f: f32) -> Vec3 {
    Vec3::from_array([0, 1, 2].map(|i| {
        let d = (b[i] - a[i] + 180.0).rem_euclid(360.0) - 180.0;
        a[i] + d * f
    }))
}

impl Frame<'_> {
    /// The state the cgame draws `e` from (`cent->currentState`): the older snapshot's; the
    /// newest's for an entity new in [`Self::snap`] or whose teleport bit flipped
    /// (`CG_ResetEntity`, cod2-protocol.md 12.3).
    fn current<'s>(&'s self, e: &'s EntityView) -> &'s EntityView {
        self.prev
            .and_then(|p| p.entity(e.number))
            .filter(|old| !teleported(old.eflags, e.eflags))
            .unwrap_or(e)
    }

    /// The older snapshot's time, `cg.snap->serverTime`.
    pub fn older_ms(&self) -> Msec {
        self.prev.map_or(self.snap.server_time, |p| p.server_time)
    }

    /// Whether `CG_CalcEntityLerpPositions` (Mac 0x163c40) lerps it
    /// between the snapshots: `TR_INTERPOLATE`, or a client's
    /// `TR_LINEAR_STOP` (number below 64).
    pub fn interpolates(e: &EntityView) -> bool {
        e.pos.tr_type == TR_INTERPOLATE || (e.pos.tr_type == TR_LINEAR_STOP && e.number < 64)
    }

    /// Where `e` is drawn, origin and angles in degrees: lerped (Mac 0x1636d2), else its older
    /// state at the render time, moved with the script mover under it (Mac 0x163b00, translation
    /// only). Retail hands a player's yaw to his client info: the player drawer's work.
    pub fn entity_place(&self, e: &EntityView) -> (Vec3, Vec3) {
        let cur = self.current(e);
        if Self::interpolates(cur) {
            let (pos, ang) = (
                e.pos.evaluate_f32(self.snap.server_time.raw()),
                e.apos.evaluate_f32(self.snap.server_time.raw()),
            );
            let from = self.older_ms().raw();
            return (
                cur.pos.evaluate_f32(from).lerp(pos, self.frac),
                lerp_angles(cur.apos.evaluate_f32(from), ang, self.frac),
            );
        }
        let mut origin = cur.pos.evaluate_f32(self.time_ms);
        origin += self
            .ride(cur.ground_entity, self.older_ms().raw(), self.time_ms)
            .0;
        (origin, cur.apos.evaluate_f32(self.time_ms))
    }

    /// `CG_AdjustPositionForMover` (Mac 0x163b00): how far the entity numbered `ground` moves and
    /// turns between two times, nothing when it is no script mover.
    pub fn ride(&self, ground: i32, from: i32, to: i32) -> (Vec3, Vec3) {
        let mover = u32::try_from(ground)
            .ok()
            .filter(|n| (1..=1021).contains(n))
            .and_then(|n| self.snap.entity(n))
            .filter(|m| m.etype == ET_SCRIPTMOVER);
        let Some(mover) = mover.map(|m| self.current(m)) else {
            return (Vec3::ZERO, Vec3::ZERO);
        };
        let step = |t: &Trajectory2| t.evaluate_f32(to) - t.evaluate_f32(from);
        (step(&mover.pos), step(&mover.apos))
    }

    pub fn entity_origin(&self, e: &EntityView) -> Vec3 {
        self.entity_place(e).0
    }

    /// `cg.snap`'s playerstate once `CG_SetNextSnap` (Mac 0x1dee08) took [`Self::snap`] in: the
    /// newer's own after a respawn, a change of player and, in a body's view, a teleport.
    pub fn older_ps(&self) -> &PlayerView {
        let new = &self.snap.ps;
        let old = self.prev.map_or(new, |p| &p.ps);
        let cut = old.client_num != new.client_num
            || old.raw.stats[5] != new.raw.stats[5]
            || new.pm_flags & PMF_FIRST_PERSON != 0 && teleported(old.eflags, new.eflags);
        if cut { new } else { old }
    }

    /// The local eye, lerped between the two playerstates.
    pub fn eye(&self) -> [f32; 3] {
        lerp3(self.older_ps().eye(), self.snap.ps.eye(), self.frac)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::delta::field_index;
    use crate::net::fields::ENTITY_STATE_FIELDS;

    #[test]
    fn configstring_updates_and_chunks() {
        let mut cs = ConfigStrings {
            strings: vec![String::new(); 2048],
            ..ConfigStrings::default()
        };
        assert_eq!(cs.apply_command(b"d 335 xmodel/prop_barrel"), Some(335));
        assert_eq!(cs.model(1), Some("xmodel/prop_barrel"));
        assert_eq!(cs.apply_command(b"x 1 \\a\\1"), None);
        assert_eq!(cs.apply_command(b"y 1 \\b"), None);
        assert_eq!(cs.apply_command(b"z 1 \\2"), Some(1));
        assert_eq!(cs.get(1), "\\a\\1\\b\\2");
        assert_eq!(cs.apply_command(b"d 7 defaultweapon_mp kar98k_mp"), Some(7));
        assert_eq!(cs.weapon_name(2), Some("kar98k_mp"));
        assert_eq!(cs.weapon_name(3), None);
        assert_eq!(cs.apply_command(b"v ui_x \"0\""), None);
        assert_eq!(cs.apply_command(b"d 1 "), Some(1));
        assert_eq!(cs.get(1), "");
    }

    /// A player entity (lerped, number under 64) at `x` with `eflags`.
    fn body(x: f32, eflags: i32) -> EntityView {
        let mut es = EntityState2::null(3);
        let mut set = |name: &str, v: u32| es.f[field_index(&ENTITY_STATE_FIELDS, name)] = v;
        set("eType", 1);
        set("pos.trType", TR_LINEAR_STOP as u32);
        set("pos.trBase[0]", x.to_bits());
        set("eFlags", eflags as u32);
        EntityView::new(&es)
    }

    fn snap(time: i32, entities: Vec<EntityView>) -> SnapshotView {
        SnapshotView {
            message_num: 0,
            server_time: Msec::from_raw(time),
            snap_flags: 0,
            ps: PlayerView::new(&PlayerState2::default(), 0),
            entities,
            clients: Vec::new(),
        }
    }

    #[test]
    fn teleport_bit_and_entering_snap_to_the_newer_state() {
        let cs = ConfigStrings {
            strings: vec![String::new(); 2048],
            ..ConfigStrings::default()
        };
        let at = |older: Vec<EntityView>, newer: EntityView| {
            let (a, b) = (snap(1000, older), snap(1050, vec![newer]));
            let f = Frame {
                snap: &b,
                prev: Some(&a),
                time_ms: 1025,
                frac: 0.5,
                configstrings: &cs,
            };
            f.entity_origin(&b.entities[0]).x
        };
        assert_eq!(at(vec![body(0.0, 0)], body(100.0, 0)), 50.0);
        assert_eq!(at(vec![body(0.0, 0x40)], body(100.0, 0)), 50.0);
        assert_eq!(at(vec![body(0.0, 0)], body(100.0, EF_TELEPORT_BIT)), 100.0);
        assert_eq!(at(vec![body(0.0, EF_TELEPORT_BIT)], body(100.0, 0)), 100.0);
        assert_eq!(at(vec![], body(100.0, 0)), 100.0);
        let mut runner = body(100.0, 0);
        runner.pos.tr_time = 1020;
        runner.pos.tr_duration = 50;
        runner.pos.delta.x = 200.0;
        assert_eq!(at(vec![], runner), 103.0, "entering, carried 6 at 1050");
        assert!(teleported(0x42, 0x40));
        assert!(!teleported(0x42, 0x2));
    }

    /// Snapshots at both ends of `int`: `CG_SetFrameInterpolation`'s two
    /// `int` differences wrap as retail's do (to `i32::MIN` over -1).
    #[test]
    fn frac_wraps_at_the_ends_of_int() {
        let mut v = NetView::default();
        for (n, t) in [(1, i32::MIN), (2, i32::MAX)] {
            let mut s = snap(t, vec![body(0.0, 0)]);
            s.message_num = n;
            v.push(s, (0, 0));
        }
        let (time, _) = v.process(0);
        let f = v.frame(time).unwrap();
        assert_eq!(
            (f.prev.map(|p| p.message_num), f.snap.message_num),
            (Some(1), 2)
        );
        assert_eq!(f.frac, i32::MIN as f32 / -1.0);
    }

    /// Message `n` at `50 * n` ms, one body at x `n`.
    fn numbered(n: i32, flags: u8) -> SnapshotView {
        let mut s = snap(50 * n, vec![body(n as f32, 0)]);
        s.message_num = n;
        s.snap_flags = flags;
        s
    }

    fn view_of(nums: &[(i32, u8)]) -> NetView {
        let mut v = NetView::default();
        for &(n, flags) in nums {
            v.push(numbered(n, flags), (0, 0));
        }
        v
    }

    /// The drawn pair, frac and time at `t` after processing there.
    fn at(v: &mut NetView, t: i32) -> (Option<i32>, i32, f32, i32) {
        let (time, _) = v.process(t);
        let f = v.frame(time).unwrap();
        (
            f.prev.map(|p| p.message_num),
            f.snap.message_num,
            f.frac,
            f.time_ms,
        )
    }

    #[test]
    fn the_cgame_lerps_the_pair_around_its_time() {
        let mut v = view_of(&[(1, 0), (2, 0), (3, 0), (4, 0)]);
        assert_eq!(at(&mut v, 60), (Some(1), 2, 0.2, 60));
        assert_eq!(at(&mut v, 125), (Some(2), 3, 0.5, 125));
        assert_eq!(at(&mut v, 230), (None, 4, 0.0, 230));
        // Once past a snapshot the cgame never goes back to it.
        assert_eq!(at(&mut v, 160), (None, 4, 0.0, 200));
        v.push(numbered(5, 0), (0, 0));
        assert_eq!(at(&mut v, 210), (Some(4), 5, 0.2, 210));
    }

    #[test]
    fn lost_inactive_and_restarted_snapshots() {
        let mut v = view_of(&[(1, SNAPFLAG_NOT_ACTIVE), (2, 0), (4, 0)]);
        let read = vec![(1, true), (2, true), (3, false), (4, true)];
        assert_eq!(v.process(110), (110, read));
        assert_eq!(at(&mut v, 150), (Some(2), 4, 0.5, 150));
        // A time before the cgame's first snapshot walks on to the newest
        // and holds there (`CG_ProcessSnapshots`' clamp).
        let mut v = view_of(&[(1, 0), (2, 0)]);
        assert_eq!(at(&mut v, 20), (None, 2, 0.0, 100));
        let mut v = view_of(&[
            (1, 0),
            (2, 0),
            (3, SNAPFLAG_SERVERCOUNT),
            (4, SNAPFLAG_SERVERCOUNT),
        ]);
        assert_eq!(at(&mut v, 60), (Some(1), 2, 0.2, 60));
        assert_eq!(at(&mut v, 160), (Some(3), 4, 0.2, 160));
    }

    /// `CL_GetSnapshot` refuses a snapshot 32 messages behind the newest.
    #[test]
    fn snapshots_32_behind_are_gone() {
        let v = view_of(&(1..=40).map(|n| (n, 0)).collect::<Vec<_>>());
        assert_eq!(v.chain().next().unwrap().message_num, 9);
        assert_eq!(v.frame(460).unwrap().prev.unwrap().message_num, 9);
    }

    #[test]
    fn a_sequence_jump_lists_a_short_range() {
        let mut v = view_of(&[(100, 0)]);
        v.process(5000);
        for n in [0x4000_0000, i32::MAX] {
            let mut s = snap(6000, vec![body(0.0, 0)]);
            s.message_num = n;
            v.push(s, (0, 0));
            let (_, read) = v.process(6000);
            assert_eq!(read.len(), LAGOMETER as usize, "{n:#x}");
            assert_eq!(read.last(), Some(&(n, true)));
        }
        assert_eq!(v.process(6000).1, []);
    }

    #[test]
    fn angles_lerp_the_short_way() {
        let at = |yaw| Vec3::new(0.0, yaw, 0.0);
        assert_eq!(lerp_angles(at(350.0), at(10.0), 0.5).y, 360.0);
    }
}
