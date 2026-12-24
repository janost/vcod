//! A side's threat board: where its bots saw, heard and were hit by
//! enemies, where its players died, and what its human players showed and
//! called. The driver writes it once a tick from what the side perceived
//! (`driver::write_boards`), never from where the enemies stand. Each bot
//! reads a new contact only after its own hashed delay ([`delay`]), so two
//! teammates seldom act on one contact on the same tick. A tally counts,
//! by 2D cell, where the side's contacts kept turning up over the round
//! ([`Tally`]); a roam reads both ([`Board::roam_pulls`]).

use super::dist_sq;
use crate::nav::Pull;

/// What put a [`Contact`] on the board.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContactKind {
    /// A bot's enemy in sight, at his chest.
    Seen,
    /// A step or a fight's noise a bot heard, or where a human teammate's
    /// shot struck.
    Heard,
    /// Back along a teammate's fresh hit: the bearing, not the range.
    Hurt,
    /// Where a teammate died.
    Death,
    /// Where a human teammate's "Enemy spotted" looked.
    Called,
}

impl ContactKind {
    /// How long a contact of the kind lasts past its last write, ms.
    pub fn life_ms(self) -> i32 {
        match self {
            ContactKind::Seen => 10_000,
            ContactKind::Heard => 6_000,
            ContactKind::Hurt => 8_000,
            ContactKind::Death => 15_000,
            ContactKind::Called => 10_000,
        }
    }

    /// How much a still bot's look ([`Board::best`]) makes of the kind:
    /// `Seen` and `Hurt` 3, `Called` and `Heard` 2, `Death` 1.
    pub fn weight(self) -> u8 {
        match self {
            ContactKind::Seen | ContactKind::Hurt => 3,
            ContactKind::Called | ContactKind::Heard => 2,
            ContactKind::Death => 1,
        }
    }
}

/// One spot on a side's board.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Contact {
    pub at: [f32; 3],
    pub kind: ContactKind,
    /// The enemy's slot, on a `Seen` contact.
    pub enemy: Option<usize>,
    /// The game's clock at the merged contact's first write ([`delay`]
    /// hashes it) and at its last (its life runs from it).
    pub since: i32,
    pub ms: i32,
}

/// Contacts a side keeps; past it the one with the least life left goes.
pub const BOARD_CAP: usize = 48;
/// A bot reads the contacts within this of its feet, units.
pub const READ_RANGE: f32 = 2500.0;
/// The least and most a bot waits before it reads a new contact, ms.
pub const READ_DELAY_MS: (i32, i32) = (200, 1000);
/// The side of the cube a contact other than `Seen` merges within, units.
const CELL: f32 = 256.0;
/// Salts the read delay apart from the other `posts::draw`s.
const DELAY_SALT: u32 = 0x626f_6100;
/// A still bot's look ([`Board::best`]) skips the contacts nearer than
/// this to its feet, units: it stands on them.
pub const LOOK_NEAR: f32 = 150.0;
/// A still bot's look ([`Board::best`]) skips the contacts farther than
/// this from its feet, units.
pub const LOOK_REACH: f32 = 2000.0;

/// A roam reads the contacts and tally cells within this of its feet,
/// units ([`Board::roam_pulls`]).
pub const ROAM_READ: f32 = 4000.0;
/// The least and most a roam makes of a contact past its kind's weight: a
/// factor hashed from the reader and the contact.
pub const ROAM_SPREAD: (f32, f32) = (0.6, 1.0);
/// The side of a tally cell, flat, units.
pub const TALLY_CELL: f32 = 512.0;
/// Tally cells a side keeps; past it the lowest count goes, the oldest
/// first on a tie.
pub const TALLY_CAP: usize = 256;
/// A tally cell's pull is this times `ln(1 + count)`.
pub const CELL_WEIGHT: f32 = 0.25;
/// Salts the roam's factor apart from the read delay.
const ROAM_SALT: u32 = 0x726f_616d;

/// What a write merges on: a `Seen` contact's enemy, any other's kind and
/// cell.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Key {
    Enemy(usize),
    Cell(ContactKind, [i32; 3]),
}

impl Contact {
    fn key(&self) -> Key {
        match (self.kind, self.enemy) {
            (ContactKind::Seen, Some(e)) => Key::Enemy(e),
            _ => Key::Cell(self.kind, self.at.map(|x| (x / CELL).floor() as i32)),
        }
    }

    /// [`delay`]'s salt for the contact's key.
    fn salt(key: Key) -> u32 {
        let k = match key {
            Key::Enemy(e) => e as u32,
            Key::Cell(_, [x, y, z]) => (x as u32)
                .wrapping_mul(0x9e37_79b1)
                .wrapping_add((y as u32).wrapping_mul(0x85eb_ca77))
                .wrapping_add((z as u32).wrapping_mul(0xc2b2_ae3d)),
        };
        DELAY_SALT ^ k
    }

    /// Ms of life left at `now`.
    fn left(&self, now: i32) -> i32 {
        self.kind.life_ms() - now.wrapping_sub(self.ms)
    }
}

/// How long `reader` waits after `c`'s first write before it reads it, ms,
/// within [`READ_DELAY_MS`]: a hash of the reader's slot, the first write
/// and the contact's enemy or cell. A merge keeps both, so a contact
/// written again every tick is still read once its delay is up.
pub fn delay(reader: usize, c: &Contact) -> i32 {
    salted_delay(reader, c.since, Contact::salt(c.key()))
}

/// [`delay`] from the contact's first write and its key's salt.
fn salted_delay(reader: usize, since: i32, salt: u32) -> i32 {
    let (lo, hi) = READ_DELAY_MS;
    let d = super::posts::draw(reader, since as u32, salt);
    lo + (d % (hi - lo + 1) as u64) as i32
}

/// The tally cell `at` stands in.
fn tally_cell(at: [f32; 3]) -> [i32; 2] {
    [at[0], at[1]].map(|x| (x / TALLY_CELL).floor() as i32)
}

/// One tally cell: how many writes counted in it, and the height of the
/// last, which its pull stands at.
#[derive(Clone, Copy, Debug)]
struct Tally {
    cell: [i32; 2],
    count: u32,
    z: f32,
}

/// One side's contacts, in the order they were first written, and its
/// tally.
#[derive(Clone, Debug, Default)]
pub struct Board {
    contacts: Vec<Contact>,
    /// Each contact's key and [`delay`] salt, kept at its write: one entry
    /// per contact, in its order.
    keys: Vec<(Key, u32)>,
    /// The cells counted, in the order first counted.
    tally: Vec<Tally>,
}

impl Board {
    /// Puts `c` on the board: a `Seen` contact merges with the one of its
    /// enemy, any other with the one of its kind in its cell. A merge keeps
    /// the first write's `since` and takes the newer `ms` and spot. A full
    /// board drops the contact with the least life left first. A new
    /// contact counts in its tally cell, and so does a `Seen` one moved
    /// into another; a `Death` never does.
    pub fn write(&mut self, c: Contact) {
        let key = c.key();
        if let Some(i) = self.keys.iter().position(|k| k.0 == key) {
            let old = &mut self.contacts[i];
            if c.ms.wrapping_sub(old.ms) >= 0 {
                let moved = c.kind == ContactKind::Seen && tally_cell(old.at) != tally_cell(c.at);
                old.ms = c.ms;
                old.at = c.at;
                if moved {
                    self.count_in(c.at);
                }
            }
            return;
        }
        if c.kind != ContactKind::Death {
            self.count_in(c.at);
        }
        if self.contacts.len() >= BOARD_CAP
            && let Some(i) = (0..self.contacts.len()).min_by_key(|&i| self.contacts[i].left(c.ms))
        {
            self.contacts.remove(i);
            self.keys.remove(i);
        }
        self.contacts.push(c);
        self.keys.push((key, Contact::salt(key)));
    }

    /// One more write in `at`'s tally cell. A full tally first drops the
    /// cell with the lowest count, the oldest on a tie.
    fn count_in(&mut self, at: [f32; 3]) {
        let cell = tally_cell(at);
        if let Some(t) = self.tally.iter_mut().find(|t| t.cell == cell) {
            t.count += 1;
            t.z = at[2];
            return;
        }
        if self.tally.len() >= TALLY_CAP
            && let Some(i) = (0..self.tally.len()).min_by_key(|&i| self.tally[i].count)
        {
            self.tally.remove(i);
        }
        self.tally.push(Tally {
            cell,
            count: 1,
            z: at[2],
        });
    }

    /// The writes counted in `at`'s tally cell this round.
    #[cfg(test)]
    pub fn count(&self, at: [f32; 3]) -> u32 {
        let cell = tally_cell(at);
        self.tally
            .iter()
            .find(|t| t.cell == cell)
            .map_or(0, |t| t.count)
    }

    /// Drops the contacts whose kind's life ran out since their last write.
    pub fn evict(&mut self, now: i32) {
        let mut live = self.contacts.iter().map(|c| c.left(now) > 0);
        self.keys.retain(|_| live.next() == Some(true));
        self.contacts.retain(|c| c.left(now) > 0);
    }

    /// The contacts `reader`, its feet at `at`, reads at `now`: those whose
    /// [`delay`] for it ran since their first write, within [`READ_RANGE`].
    pub fn read(&self, reader: usize, at: [f32; 3], now: i32) -> impl Iterator<Item = &Contact> {
        self.read_within(reader, at, now, READ_RANGE)
    }

    /// [`Board::read`] within `range` of `at`.
    pub fn read_within(
        &self,
        reader: usize,
        at: [f32; 3],
        now: i32,
        range: f32,
    ) -> impl Iterator<Item = &Contact> {
        self.read_keyed(reader, at, now, range).map(|(c, _)| c)
    }

    /// [`Board::read_within`] with each contact's [`delay`] salt.
    fn read_keyed(
        &self,
        reader: usize,
        at: [f32; 3],
        now: i32,
        range: f32,
    ) -> impl Iterator<Item = (&Contact, u32)> {
        (self.contacts.iter().zip(&self.keys))
            .filter(move |(c, k)| {
                dist_sq(at, c.at) <= range * range
                    && now.wrapping_sub(c.since) >= salted_delay(reader, c.since, k.1)
            })
            .map(|(c, k)| (c, k.1))
    }

    /// What a roam of `reader`, its feet at `at`, is drawn toward at `now`
    /// ([`crate::nav::NavGraph::roam_from`]): each contact it reads within
    /// [`ROAM_READ`] ([`Board::read_within`]), weighing its kind's
    /// [`ContactKind::weight`] / 3 times a factor in [`ROAM_SPREAD`] hashed
    /// from the reader and the contact, so teammates weigh it apart; and
    /// each tally cell within [`ROAM_READ`], at its centre, weighing
    /// [`CELL_WEIGHT`] times `ln(1 + count)`.
    pub fn roam_pulls(&self, reader: usize, at: [f32; 3], now: i32) -> Vec<Pull> {
        let (lo, hi) = ROAM_SPREAD;
        let contacts = self
            .read_keyed(reader, at, now, ROAM_READ)
            .map(|(c, salt)| {
                let d = super::posts::draw(reader, c.since as u32, salt ^ ROAM_SALT);
                let spread = lo + (hi - lo) * (d % 1024) as f32 / 1023.0;
                Pull {
                    at: c.at.into(),
                    weight: f32::from(c.kind.weight()) / 3.0 * spread,
                }
            });
        let cells = self.tally.iter().filter_map(|t| {
            let [x, y] = t.cell.map(|i| (i as f32 + 0.5) * TALLY_CELL);
            let centre = [x, y, t.z];
            (dist_sq(at, centre) <= ROAM_READ * ROAM_READ).then(|| Pull {
                at: centre.into(),
                weight: CELL_WEIGHT * (t.count as f32).ln_1p(),
            })
        });
        contacts.chain(cells).collect()
    }

    /// The contact a still bot `reader`, its feet at `at`, looks toward at
    /// `now`: of those it [`Board::read`]s between [`LOOK_NEAR`] and
    /// [`LOOK_REACH`] of its feet, the heaviest kind
    /// ([`ContactKind::weight`]), then the newest write, then the first
    /// written.
    pub fn best(&self, reader: usize, at: [f32; 3], now: i32) -> Option<&Contact> {
        let near = LOOK_NEAR * LOOK_NEAR..=LOOK_REACH * LOOK_REACH;
        (self.read(reader, at, now))
            .filter(|c| near.contains(&dist_sq(at, c.at)))
            .fold(None, |best: Option<&Contact>, c| match best {
                Some(b) if !Self::outranks(c, b) => Some(b),
                _ => Some(c),
            })
    }

    /// `c` weighs more than `b`, or as much and was written since.
    fn outranks(c: &Contact, b: &Contact) -> bool {
        match c.kind.weight().cmp(&b.kind.weight()) {
            std::cmp::Ordering::Equal => c.ms.wrapping_sub(b.ms) > 0,
            o => o.is_gt(),
        }
    }

    /// Empties the board and its tally: a new round.
    pub fn clear(&mut self) {
        self.contacts.clear();
        self.keys.clear();
        self.tally.clear();
    }

    /// Every contact, read or not, for the tests.
    #[cfg(test)]
    pub(crate) fn contacts(&self) -> &[Contact] {
        &self.contacts
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ContactKind::*;

    fn contact(at: [f32; 3], kind: ContactKind, enemy: Option<usize>, ms: i32) -> Contact {
        Contact {
            at,
            kind,
            enemy,
            since: ms,
            ms,
        }
    }

    /// Two sightings of slot 4, 300 units apart, leave one contact at the
    /// newer spot with the first `since`.
    #[test]
    fn a_seen_enemy_merges_by_slot() {
        let mut b = Board::default();
        b.write(contact([0.0; 3], Seen, Some(4), 1000));
        b.write(contact([300.0, 0.0, 0.0], Seen, Some(4), 1500));
        b.write(contact([0.0; 3], Seen, Some(5), 1500));
        let c = b.contacts();
        assert_eq!(c.len(), 2, "another enemy is another contact");
        assert_eq!(
            c[0],
            Contact {
                at: [300.0, 0.0, 0.0],
                kind: Seen,
                enemy: Some(4),
                since: 1000,
                ms: 1500,
            }
        );
    }

    /// A heard contact merges with one of its kind in its 256-unit cell,
    /// not with another kind there nor with one in the next cell.
    #[test]
    fn heard_contacts_merge_by_cell_and_kind() {
        let mut b = Board::default();
        b.write(contact([10.0, 10.0, 0.0], Heard, None, 1000));
        b.write(contact([200.0, 100.0, 50.0], Heard, None, 1100));
        b.write(contact([200.0, 100.0, 50.0], Hurt, None, 1100));
        b.write(contact([300.0, 100.0, 50.0], Heard, None, 1200));
        let c = b.contacts();
        assert_eq!(c.len(), 3);
        assert_eq!(
            (c[0].at, c[0].since, c[0].ms),
            ([200.0, 100.0, 50.0], 1000, 1100)
        );
        assert_eq!((c[1].kind, c[2].kind), (Hurt, Heard));
        // An older write merges without moving the contact back.
        b.write(contact([20.0, 20.0, 0.0], Heard, None, 900));
        assert_eq!(
            (b.contacts()[0].at, b.contacts()[0].ms),
            ([200.0, 100.0, 50.0], 1100)
        );
    }

    #[test]
    fn contacts_expire_by_kind() {
        let kinds = [
            (Seen, 10_000),
            (Heard, 6_000),
            (Hurt, 8_000),
            (Death, 15_000),
            (Called, 10_000),
        ];
        for (kind, life) in kinds {
            let mut b = Board::default();
            b.write(contact([0.0; 3], kind, (kind == Seen).then_some(1), 1000));
            b.evict(1000 + life - 1);
            assert_eq!(b.contacts().len(), 1, "{kind:?} lives {life} ms");
            b.evict(1000 + life);
            assert!(b.contacts().is_empty(), "{kind:?} is gone after {life} ms");
        }
        // A merge's newer write starts the life again.
        let mut b = Board::default();
        b.write(contact([0.0; 3], Heard, None, 0));
        b.write(contact([1.0; 3], Heard, None, 5_000));
        b.evict(10_000);
        assert_eq!(b.contacts().len(), 1);
    }

    /// Past [`BOARD_CAP`] the contact with the least life left goes: here
    /// an old `Heard` before a newer `Seen` and the long-lived `Death`.
    #[test]
    fn a_full_board_drops_the_least_life_left() {
        let mut b = Board::default();
        b.write(contact([0.0; 3], Death, None, 0));
        b.write(contact([0.0; 3], Heard, None, 1000));
        for e in 0..BOARD_CAP - 2 {
            b.write(contact([0.0; 3], Seen, Some(e), 2000));
        }
        assert_eq!(b.contacts().len(), BOARD_CAP);
        b.write(contact([5000.0, 0.0, 0.0], Heard, None, 3000));
        let c = b.contacts();
        assert_eq!(c.len(), BOARD_CAP);
        assert_eq!(c[0].kind, Death, "15 s life outlasts the rest");
        assert!(!c.iter().any(|c| c.kind == Heard && c.ms == 1000));
        assert_eq!(c[BOARD_CAP - 1].at, [5000.0, 0.0, 0.0]);
    }

    /// A contact first written at t is read from t + its delay on, and not
    /// a tick before.
    #[test]
    fn a_reader_waits_its_hashed_delay() {
        for reader in 0..20 {
            let mut b = Board::default();
            let c = contact([100.0, 0.0, 0.0], Heard, None, 4000);
            b.write(c);
            let d = delay(reader, &c);
            assert!((READ_DELAY_MS.0..=READ_DELAY_MS.1).contains(&d));
            assert_eq!(b.read(reader, [0.0; 3], 4000 + d - 1).count(), 0);
            assert_eq!(b.read(reader, [0.0; 3], 4000 + d).count(), 1);
        }
    }

    /// A merge keeps `since`, so a contact written again every tick is
    /// read once the reader's delay since the first write is up.
    #[test]
    fn a_contact_refreshed_every_tick_is_read_after_its_delay() {
        let mut b = Board::default();
        let first = contact([100.0, 0.0, 0.0], Seen, Some(3), 4000);
        let d = delay(7, &first);
        let mut read = None;
        for t in (4000..6000).step_by(50) {
            b.write(contact(
                [100.0 + (t - 4000) as f32 * 0.1, 0.0, 0.0],
                Seen,
                Some(3),
                t,
            ));
            if read.is_none() && b.read(7, [0.0; 3], t).count() == 1 {
                read = Some(t);
            }
        }
        let t = read.expect("read within the run");
        assert!(t >= 4000 + d && t < 4000 + d + 50, "read at {t}, delay {d}");
    }

    /// Two readers first read one contact on different ticks on at least
    /// 85 of 100 slot pairs: the contact is written on a tick, so a reader
    /// reads it on the first tick its delay has run.
    #[test]
    fn two_readers_see_one_contact_on_different_ticks() {
        let tick = |d: i32| (d + crate::server::FRAME_MS - 1) / crate::server::FRAME_MS;
        let differ = (0..100)
            .filter(|&i| {
                let c = contact(
                    [i as f32 * 300.0, 0.0, 0.0],
                    Heard,
                    None,
                    1000 + 50 * i as i32,
                );
                tick(delay(2 * i, &c)) != tick(delay(2 * i + 1, &c))
            })
            .count();
        assert!(differ >= 85, "{differ} of 100 pairs differ");
    }

    /// `best` takes the heaviest kind, then the newest write, then the
    /// first written: a `Hurt` weighs as a `Seen`, a `Called` as a `Heard`.
    #[test]
    fn board_best_prefers_seen_then_newest() {
        let now = 20_000;
        let mut b = Board::default();
        b.write(contact([0.0, 500.0, 0.0], Death, None, 3000));
        b.write(contact([0.0, 900.0, 0.0], Heard, None, 2000));
        b.write(contact([500.0, 0.0, 0.0], Seen, Some(1), 1000));
        b.write(contact([0.0, -500.0, 0.0], Called, None, 2500));
        assert_eq!(b.best(1, [0.0; 3], now).map(|c| c.kind), Some(Seen));
        b.write(contact([-500.0, 0.0, 0.0], Seen, Some(2), 1500));
        assert_eq!(
            b.best(1, [0.0; 3], now).unwrap().enemy,
            Some(2),
            "the newer"
        );
        b.write(contact([-900.0, 0.0, 0.0], Hurt, None, 1500));
        assert_eq!(
            b.best(1, [0.0; 3], now).unwrap().enemy,
            Some(2),
            "a tie goes to the first written"
        );
        b.write(contact([-900.0, 0.0, 0.0], Hurt, None, 1600));
        assert_eq!(b.best(1, [0.0; 3], now).map(|c| c.kind), Some(Hurt));
    }

    /// `best` skips a contact nearer than [`LOOK_NEAR`] or farther than
    /// [`LOOK_REACH`], each edge kept.
    #[test]
    fn board_best_skips_contacts_under_150_and_past_reach() {
        let best = |x: f32| {
            let mut b = Board::default();
            b.write(contact([x, 0.0, 0.0], Seen, Some(3), 0));
            b.best(1, [0.0; 3], 5000).map(|c| c.at[0])
        };
        assert_eq!(best(LOOK_NEAR - 1.0), None);
        assert_eq!(best(LOOK_NEAR), Some(LOOK_NEAR));
        assert_eq!(best(LOOK_REACH), Some(LOOK_REACH));
        assert_eq!(best(LOOK_REACH + 1.0), None);
        let mut b = Board::default();
        b.write(contact([100.0, 0.0, 0.0], Seen, Some(3), 0));
        b.write(contact([2100.0, 0.0, 0.0], Seen, Some(4), 0));
        b.write(contact([0.0, 800.0, 0.0], Death, None, 0));
        assert_eq!(b.best(1, [0.0; 3], 5000).map(|c| c.kind), Some(Death));
    }

    /// `best` reads through [`Board::read`]: nothing before the reader's
    /// delay, the contact from it on.
    #[test]
    fn board_best_reads_only_after_the_delay() {
        for reader in 0..10 {
            let mut b = Board::default();
            let c = contact([600.0, 0.0, 0.0], Seen, Some(9), 4000);
            b.write(c);
            let d = delay(reader, &c);
            assert_eq!(b.best(reader, [0.0; 3], 4000 + d - 1), None);
            assert_eq!(b.best(reader, [0.0; 3], 4000 + d), Some(&c));
        }
    }

    #[test]
    fn a_reader_out_of_range_reads_nothing() {
        let mut b = Board::default();
        b.write(contact([0.0; 3], Death, None, 0));
        assert_eq!(b.read(1, [READ_RANGE, 0.0, 0.0], 5000).count(), 1);
        assert_eq!(b.read(1, [READ_RANGE + 1.0, 0.0, 0.0], 5000).count(), 0);
    }

    /// A new contact counts once in its 512-unit cell, flat; a merge in
    /// the same cell does not; a `Seen` contact moved into a new cell
    /// counts there, the old cell keeping its count; an older write moves
    /// nothing and counts nothing.
    #[test]
    fn the_tally_counts_a_new_contact_once_and_a_cell_change() {
        let mut b = Board::default();
        b.write(contact([100.0, 100.0, 0.0], Seen, Some(4), 1000));
        assert_eq!(b.count([100.0, 100.0, 0.0]), 1);
        b.write(contact([200.0, 100.0, 300.0], Seen, Some(4), 1050));
        assert_eq!(b.count([0.0; 3]), 1, "the same cell, any height");
        b.write(contact([700.0, 100.0, 0.0], Seen, Some(4), 1100));
        assert_eq!((b.count([0.0; 3]), b.count([600.0, 0.0, 0.0])), (1, 1));
        b.write(contact([100.0, 100.0, 0.0], Seen, Some(4), 900));
        assert_eq!((b.count([0.0; 3]), b.count([600.0, 0.0, 0.0])), (1, 1));
        b.write(contact([100.0, 100.0, 0.0], Heard, None, 1200));
        b.write(contact([120.0, 100.0, 0.0], Heard, None, 1250));
        assert_eq!(b.count([0.0; 3]), 2, "a new contact counts, its merge not");
        b.write(contact([400.0, 100.0, 0.0], Heard, None, 1300));
        assert_eq!(b.count([0.0; 3]), 3, "a new 256-unit contact cell");
    }

    #[test]
    fn a_death_is_not_tallied() {
        let mut b = Board::default();
        b.write(contact([100.0, 100.0, 0.0], Death, None, 1000));
        assert_eq!(b.count([100.0, 100.0, 0.0]), 0);
        assert_eq!(b.contacts().len(), 1);
    }

    /// Past [`TALLY_CAP`] cells the lowest count goes, the oldest of them:
    /// cell 1, not cell 0 (counted twice) nor cell 2.
    #[test]
    fn the_tally_keeps_its_cap_by_dropping_the_least() {
        let mut b = Board::default();
        let at = |i: usize| [i as f32 * TALLY_CELL + 10.0, 0.0, 0.0];
        b.write(contact(at(0), Heard, None, 0));
        b.write(contact(at(0), Hurt, None, 0));
        for i in 1..TALLY_CAP {
            b.write(contact(at(i), Heard, None, i as i32));
        }
        assert_eq!(b.tally.len(), TALLY_CAP);
        b.write(contact(at(TALLY_CAP), Heard, None, 5000));
        assert_eq!(b.tally.len(), TALLY_CAP);
        assert_eq!(b.count(at(0)), 2);
        assert_eq!(b.count(at(1)), 0);
        assert_eq!(b.count(at(2)), 1);
        assert_eq!(b.count(at(TALLY_CAP)), 1);
    }

    /// A new round ([`Board::clear`]) starts the tally again.
    #[test]
    fn a_restart_clears_the_tally() {
        let mut b = Board::default();
        b.write(contact([100.0, 0.0, 0.0], Heard, None, 1000));
        b.clear();
        assert_eq!(b.count([100.0, 0.0, 0.0]), 0);
        b.write(contact([100.0, 0.0, 0.0], Heard, None, 2000));
        assert_eq!(b.count([100.0, 0.0, 0.0]), 1);
    }

    /// A roam's contact pull waits the reader's delay, as a read does;
    /// the tally cell's pull, of what the side already wrote, does not.
    #[test]
    fn a_roam_reads_only_what_its_delay_let_through() {
        for reader in 0..10 {
            let mut b = Board::default();
            let c = contact([600.0, 100.0, 0.0], Seen, Some(9), 4000);
            b.write(c);
            let d = delay(reader, &c);
            let cell = Pull {
                at: [768.0, 256.0, 0.0].into(),
                weight: CELL_WEIGHT * 2f32.ln(),
            };
            assert_eq!(b.roam_pulls(reader, [0.0; 3], 4000 + d - 1), [cell]);
            let pulls = b.roam_pulls(reader, [0.0; 3], 4000 + d);
            assert_eq!(pulls.len(), 2);
            assert_eq!(pulls[0].at, c.at.into());
            assert_eq!(pulls[1], cell);
        }
    }

    /// A contact pull weighs its kind's weight / 3 times a factor in
    /// [`ROAM_SPREAD`]; nothing past [`ROAM_READ`] pulls.
    #[test]
    fn roam_pulls_weigh_by_kind_and_reach() {
        let mut b = Board::default();
        b.write(contact([1000.0, 0.0, 0.0], Seen, Some(1), 0));
        b.write(contact([0.0, 1000.0, 0.0], Death, None, 0));
        b.write(contact([ROAM_READ + 300.0, 0.0, 0.0], Hurt, None, 0));
        let pulls = b.roam_pulls(3, [0.0; 3], 10_000);
        let (lo, hi) = ROAM_SPREAD;
        let weight = |at: [f32; 3]| pulls.iter().find(|p| p.at == at.into()).map(|p| p.weight);
        let seen = weight([1000.0, 0.0, 0.0]).unwrap();
        assert!((lo..=hi).contains(&seen), "{seen}");
        let death = weight([0.0, 1000.0, 0.0]).unwrap();
        assert!((lo / 3.0..=hi / 3.0).contains(&death), "{death}");
        assert_eq!(weight([ROAM_READ + 300.0, 0.0, 0.0]), None);
        // The Seen's cell, centred at (768, 256); the Death has none and
        // the Hurt's lies out of reach.
        assert_eq!(pulls.len(), 3);
    }

    /// Two readers weigh one contact apart on at least 85 of 100 slot
    /// pairs, so a side does not roam to one spot together.
    #[test]
    fn two_teammates_weigh_one_contact_apart() {
        let differ = (0..100)
            .filter(|&i| {
                let mut b = Board::default();
                let at = [i as f32 * 30.0, 500.0, 0.0];
                b.write(contact(at, Heard, None, 1000 + 50 * i as i32));
                let w = |r: usize| {
                    let p = b.roam_pulls(r, [0.0; 3], 20_000);
                    p.iter().find(|p| p.at == at.into()).unwrap().weight
                };
                w(2 * i) != w(2 * i + 1)
            })
            .count();
        assert!(differ >= 85, "{differ} of 100 pairs differ");
    }
}
