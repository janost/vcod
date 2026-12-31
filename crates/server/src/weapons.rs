//! The weapons a client holds, which one sits in each weapon slot, and which
//! one it spawned holding: written by the script builtins, sent as
//! `ps.weapons`, `ps.weaponslots` and `ps.weapon`.

use std::rc::Rc;

use crate::defs::Defs;
use vcod_common::asset_source::AssetSource;
use vcod_common::game::Game;
use vcod_common::pmove::weapon;
use vcod_common::weapon::WeaponDef;

/// The retail `weaponSlot` name table. Object model doc, section 20.
pub use vcod_common::weapon::SLOT_NAMES;

/// `ps.weaponslots` is eight bytes carried by the two 32-bit netfields
/// `weaponslots[0]` and `weaponslots[4]`.
pub const NUM_SLOTS: usize = weapon::NUM_SLOTS;

/// One player's weapons, in the wire's own terms.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct PlayerWeapons {
    /// `ps.weapons`: bit N set for weapon index N, the 1-based configstring 7
    /// position. Two 32-bit netfields, four on UO.
    /// Decoded against the retail captures in the object model doc, section 20.
    pub held: u128,
    /// `ps.weaponslots`: the weapon index occupying each slot, 0 for empty.
    pub slots: [u8; NUM_SLOTS],
    /// `ps.weapon`, the weapon `setSpawnWeapon` chose.
    pub current: u8,
}

impl PlayerWeapons {
    /// `giveWeapon`: hold the weapon and put it in its file's `weaponSlot`.
    /// A weapon whose file names no slot (including every weapon on a host
    /// with no paks mounted) is still held; only the slot byte goes unset.
    pub fn give(&mut self, index: usize, slot: usize) {
        if index < u128::BITS as usize {
            weapon::give_slot(&mut self.held, &mut self.slots, index as u8, slot);
        }
    }

    /// `BG_TakePlayerWeapon` (0x36b78): the weapon is dropped and every slot it
    /// stood in goes empty; one not held is a no-op. Not modelled: retail's
    /// search for another held weapon of the same slot to move in behind it.
    pub fn take(&mut self, index: usize) {
        if !self.holds(index) {
            return;
        }
        self.held &= !(1u128 << index);
        for s in self.slots.iter_mut().filter(|s| **s as usize == index) {
            *s = 0;
        }
    }

    /// `BG_GivePlayerWeapon` (`game.mp.i386.so` 0x36a38): [`Self::give`],
    /// and every mode on the weapon's `altWeapon` chain held beside it
    /// without a slot.
    pub fn give_chain(&mut self, table: &WeaponTable, index: usize, slot: usize) {
        if self.holds(index) {
            return;
        }
        self.give(index, slot);
        let Ok(start) = u8::try_from(index) else {
            return;
        };
        let alt_of = |w: u8| {
            table
                .get(usize::from(w))
                .map_or(0, |d| u8::try_from(d.alt_index).unwrap_or(0))
        };
        for alt in vcod_common::weapon_table::alt_chain(start, alt_of) {
            if self.holds(usize::from(alt)) {
                break;
            }
            self.give(usize::from(alt), 0);
        }
    }

    /// `BG_TakePlayerWeapon` (0x36b78) with the `altWeapon` chain: the slot
    /// the weapon or any of its modes stands in goes empty, and every mode is
    /// dropped.
    pub fn take_chain(&mut self, table: &WeaponTable, index: usize) {
        if !self.holds(index) {
            return;
        }
        let chain = table.alt_chain(index);
        for s in self
            .slots
            .iter_mut()
            .filter(|s| chain.contains(&(**s as usize)))
        {
            *s = 0;
        }
        for w in chain {
            if self.holds(w) {
                self.held &= !(1u128 << w);
            }
        }
    }

    /// Whether the player holds that weapon: retail's
    /// `COM_BitCheck(ps.weapons, index)`.
    pub fn holds(&self, index: usize) -> bool {
        index < u128::BITS as usize && weapon::bit_set(self.held, index as u8)
    }

    /// The two 32-bit words `weaponslots[0]` and `weaponslots[4]` carry.
    pub fn slot_words(&self) -> [i32; 2] {
        weapon::pack_slots(&self.slots)
    }
}

/// Every weapon file in configstring 7 ([`crate::defs::Defs::weapons`]), parsed
/// once at map load and indexed as on the wire: 0 unused, 1.. the CS 7 order.
pub struct WeaponTable {
    defs: Vec<Option<WeaponDef>>,
    list: Rc<Defs>,
}

impl WeaponTable {
    /// No weapon at any index. For tests and hosts with no paks mounted.
    pub fn empty(list: &Defs) -> WeaponTable {
        WeaponTable {
            defs: Vec::new(),
            list: Rc::new(list.clone()),
        }
    }

    /// Walks the weapon list in wire order, parsing each weapon file. A
    /// missing file logs and leaves that slot `None` rather than failing
    /// the map load.
    pub fn load(fs: &dyn AssetSource, list: &Defs) -> WeaponTable {
        let mut defs: Vec<Option<WeaponDef>> = vec![None; list.num_items()];
        for (i, name) in list.weapons.split(' ').enumerate() {
            match vcod_common::weapon::load(fs, name) {
                Ok(def) => defs[i + 1] = Some(def),
                Err(e) => log::warn!("weapon table: {name}: {e:#}"),
            }
        }
        vcod_common::weapon_table::link_alts(&mut defs, list.weapons.split(' '));
        WeaponTable::from_defs(defs).with_list(list)
    }

    /// Indexes the parsed files through
    /// `vcod_common::weapon_table::assign_indices`, the walk the client's
    /// table runs too. A test hands it hand-built defs.
    pub fn from_defs(mut defs: Vec<Option<WeaponDef>>) -> WeaponTable {
        vcod_common::weapon_table::assign_indices(&mut defs);
        WeaponTable {
            defs,
            list: Rc::new(crate::defs::V1.clone()),
        }
    }

    /// The table read as `list`'s.
    pub fn with_list(self, list: &Defs) -> WeaponTable {
        WeaponTable {
            list: Rc::new(list.clone()),
            ..self
        }
    }

    /// A CoD2 level's table: index 0 empty, then `defs` in the order the
    /// level named each weapon (`builtins::cod2::register_weapon`), indexed
    /// and alt-linked as [`WeaponTable::load`] does.
    pub fn cod2(names: &[String], defs: Vec<Option<WeaponDef>>) -> WeaponTable {
        let mut defs: Vec<Option<WeaponDef>> = std::iter::once(None).chain(defs).collect();
        vcod_common::weapon_table::link_alts(&mut defs, names.iter().map(String::as_str));
        let mut table = WeaponTable {
            list: Rc::new(crate::defs::COD2.clone()),
            ..WeaponTable::from_defs(defs)
        };
        // CoD2's `BG_SetupAmmoIndexes` and `BG_SetupClipIndexes`: slot 0 is the empty name, so
        // clipless weapons share it, and the match is case-sensitive (cod2-protocol.md 15.6).
        let present: Vec<usize> = (0..table.defs.len())
            .filter(|&i| table.defs[i].is_some())
            .collect();
        let names_of = |f: fn(&WeaponDef) -> &str, defs: &[Option<WeaponDef>]| {
            vcod_cod2::weapon::clip_indices(
                present
                    .iter()
                    .map(|&i| f(defs[i].as_ref().unwrap()).to_string())
                    .collect::<Vec<_>>()
                    .iter()
                    .map(String::as_str)
                    .collect::<Vec<_>>(),
            )
        };
        let ammo = names_of(|d| &d.ammo_name, &table.defs);
        let clip = names_of(|d| &d.clip_name, &table.defs);
        for (k, &i) in present.iter().enumerate() {
            let d = table.defs[i].as_mut().unwrap();
            d.ammo_index = ammo[k];
            d.clip_index = clip[k];
        }
        table
    }

    /// The weapon list and item rows the table was loaded from.
    pub fn list(&self) -> &Rc<Defs> {
        &self.list
    }

    pub fn get(&self, index: usize) -> Option<&WeaponDef> {
        self.defs.get(index).and_then(|d| d.as_ref())
    }

    pub fn defs(&self) -> &[Option<WeaponDef>] {
        &self.defs
    }

    /// The `weaponclass` condition in `mp/playeranim.script` tests against
    /// this. `""` for the empty slot 0 and for any index with no weapon.
    pub fn class(&self, index: usize) -> &str {
        self.get(index).map_or("", |d| d.weapon_class.as_str())
    }

    /// `index` and every weapon its `altWeapon` chain reaches, in chain
    /// order: the walk `RegisterItem` (0x4e504) and `BG_GivePlayerWeapon`
    /// (0x36a38) make over `def+0x2fc`, stopping at 0 or back at the start.
    pub fn alt_chain(&self, index: usize) -> Vec<usize> {
        let mut chain = vec![index];
        let mut alt = self.get(index).map_or(0, |d| d.alt_index);
        while alt != 0 && !chain.contains(&alt) {
            chain.push(alt);
            alt = self.get(alt).map_or(0, |d| d.alt_index);
        }
        chain
    }

    /// [`WeaponDef::offhand_class`], 0 for no weapon.
    pub fn offhand_class(&self, index: usize) -> i32 {
        self.get(index).map_or(0, |d| d.offhand_class)
    }

    /// CoD2's `BG_DoesWeaponNeedSlot` (0x80ebfb6): not the binoculars, not an offhand. CoD1's grab
    /// and take know no such weapon (1.1d 0x2c561, 1.5b 0x1b745, UO 0x1fd31).
    pub fn needs_slot(&self, index: usize) -> bool {
        self.list.proto.transport.game != Game::Cod2
            || self
                .get(index)
                .is_none_or(|d| d.weapon_class != "item" && d.offhand_class == 0)
    }

    /// The `SLOT_NAMES` index the weapon file's `weaponSlot` names, 0 for a
    /// weapon with none.
    pub fn slot(&self, index: usize) -> usize {
        self.get(index).map_or(0, WeaponDef::slot_type)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::defs::V1;

    /// UO numbers up to 127 weapons. A chain gives every mode up to one already held.
    #[test]
    fn give_chain_ends_on_an_alt_cycle() {
        let def = |alt_index| {
            Some(WeaponDef {
                alt_index,
                ..WeaponDef::default()
            })
        };
        let mut defs: Vec<Option<WeaponDef>> = (0..66).map(|_| def(0)).collect();
        defs[0] = None;
        defs[1] = def(64);
        defs[64] = def(65);
        defs[65] = def(64);
        defs[2] = def(3);
        defs[3] = def(4);
        defs[4] = def(2);
        let table = WeaponTable::from_defs(defs);
        let mut w = PlayerWeapons::default();
        w.give_chain(&table, 1, 1);
        assert_eq!(w.held, 1 << 1 | 1 << 64 | 1 << 65);
        w.take_chain(&table, 1);
        w.give_chain(&table, 2, 2);
        assert_eq!(w.held, 1 << 2 | 1 << 3 | 1 << 4);
        w.take_chain(&table, 3);
        assert_eq!(w.held, 0);
    }

    /// `colt_mp` (4), `fraggrenade_mp` (8) and `m1carbine_mp` (12), the carbine
    /// in `primary` and the colt in `pistol`.
    #[test]
    fn the_wire_words_match_the_retail_capture() {
        let mut w = PlayerWeapons::default();
        w.give(V1.weapon_index("colt_mp").unwrap(), 3);
        w.give(V1.weapon_index("fraggrenade_mp").unwrap(), 4);
        w.give(V1.weapon_index("m1carbine_mp").unwrap(), 1);
        w.current = V1.weapon_index("m1carbine_mp").unwrap() as u8;

        assert_eq!(w.held as u32 as i32, 4368);
        assert_eq!(w.slot_words(), [67111936, 8]);
        assert_eq!(w.current, 12);
    }

    /// Both stock frags name the one `grenades` cap; a rifle has none.
    #[test]
    fn the_shared_cap_and_the_slot_come_off_the_table() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let t = WeaponTable::load(&fs, &crate::defs::V1);
        let get = |n: &str| t.get(V1.weapon_index(n).unwrap()).unwrap();
        assert!(get("fraggrenade_mp").shared_cap_index.is_some());
        assert_eq!(
            get("fraggrenade_mp").shared_cap_index,
            get("stielhandgranate_mp").shared_cap_index
        );
        assert_eq!(get("m1carbine_mp").shared_cap_index, None);
        assert_eq!(t.slot(V1.weapon_index("fg42_mp").unwrap()), 1);
        assert_eq!(t.slot(V1.weapon_index("m1carbine_mp").unwrap()), 1);
        assert_eq!(t.slot(V1.weapon_index("colt_mp").unwrap()), 3);
        assert_eq!(t.slot(V1.weapon_index("fraggrenade_mp").unwrap()), 4);
        assert_eq!(t.slot(0), 0);
    }
}
