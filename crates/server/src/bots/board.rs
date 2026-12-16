//! A side's threat board: where its bots saw, heard and were hit by
//! enemies, where its players died, and what its human players showed and
//! called. The driver writes it once a tick from what the side perceived
//! (`driver::write_boards`), never from where the enemies stand. Each bot
//! reads a new contact only after its own hashed delay ([`delay`]), so two
//! teammates seldom act on one contact on the same tick.

use super::dist_sq;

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

/// What a write merges on: a `Seen` contact's enemy, any other's kind and
/// cell.
#[derive(PartialEq)]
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
    let key = match c.key() {
        Key::Enemy(e) => e as u32,
        Key::Cell(_, [x, y, z]) => (x as u32)
            .wrapping_mul(0x9e37_79b1)
            .wrapping_add((y as u32).wrapping_mul(0x85eb_ca77))
            .wrapping_add((z as u32).wrapping_mul(0xc2b2_ae3d)),
    };
    let (lo, hi) = READ_DELAY_MS;
    let d = super::posts::draw(reader, c.since as u32, DELAY_SALT ^ key);
    lo + (d % (hi - lo + 1) as u64) as i32
}

/// One side's contacts, in the order they were first written.
#[derive(Clone, Debug, Default)]
pub struct Board {
    contacts: Vec<Contact>,
}

impl Board {
    /// Puts `c` on the board: a `Seen` contact merges with the one of its
    /// enemy, any other with the one of its kind in its cell. A merge keeps
    /// the first write's `since` and takes the newer `ms` and spot. A full
    /// board drops the contact with the least life left first.
    pub fn write(&mut self, c: Contact) {
        let key = c.key();
        if let Some(old) = self.contacts.iter_mut().find(|o| o.key() == key) {
            if c.ms.wrapping_sub(old.ms) >= 0 {
                old.ms = c.ms;
                old.at = c.at;
            }
            return;
        }
        if self.contacts.len() >= BOARD_CAP
            && let Some(i) = (0..self.contacts.len()).min_by_key(|&i| self.contacts[i].left(c.ms))
        {
            self.contacts.remove(i);
        }
        self.contacts.push(c);
    }

    /// Drops the contacts whose kind's life ran out since their last write.
    pub fn evict(&mut self, now: i32) {
        self.contacts.retain(|c| c.left(now) > 0);
    }

    /// The contacts `reader`, its feet at `at`, reads at `now`: those whose
    /// [`delay`] for it ran since their first write, within [`READ_RANGE`].
    pub fn read(&self, reader: usize, at: [f32; 3], now: i32) -> impl Iterator<Item = &Contact> {
        self.contacts.iter().filter(move |c| {
            now.wrapping_sub(c.since) >= delay(reader, c)
                && dist_sq(at, c.at) <= READ_RANGE * READ_RANGE
        })
    }

    pub fn clear(&mut self) {
        self.contacts.clear();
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

    #[test]
    fn a_reader_out_of_range_reads_nothing() {
        let mut b = Board::default();
        b.write(contact([0.0; 3], Death, None, 0));
        assert_eq!(b.read(1, [READ_RANGE, 0.0, 0.0], 5000).count(), 1);
        assert_eq!(b.read(1, [READ_RANGE + 1.0, 0.0, 0.0], 5000).count(), 0);
    }
}
