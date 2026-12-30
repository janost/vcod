//! The weapon index table: every weapon file in configstring 7's order, with
//! the ammo, clip and shared-cap indexes the wire's arrays are read by
//! (docs/protocol-1.1.md, "How `ammo[]` and `ammoclip[]` are indexed"). The
//! server's `WeaponTable` and the client's predictor both index through
//! [`assign_indices`].

use crate::asset_source::AssetSource;
use crate::pmove::weapon::NUM_AMMO;
use crate::weapon::WeaponDef;

/// The item classnames compiled into the game module, after the weapon rows (0x7b9d8), with
/// their models.
const STATIC_ITEMS: &[(&str, &str)] = &[
    (
        "item_ammo_stielhandgranate_open",
        "xmodel/ammo_stielhandgranate1",
    ),
    (
        "item_ammo_stielhandgranate_closed",
        "xmodel/ammo_stielhandgranate2",
    ),
    ("item_health_small", "xmodel/health_small"),
    ("item_health", "xmodel/health_medium"),
    ("item_health_large", "xmodel/health_large"),
];

/// CoD2's (0x81850c0, rows 129 and 130).
const STATIC_ITEMS_COD2: &[(&str, &str)] = &[
    ("item_health_small", "xmodel/health_small"),
    ("item_health_large", "xmodel/health_large"),
];

/// The compiled-in rows of protocol `p`'s game.
pub fn static_items(p: &crate::net::protocol::Cod1Wire) -> &'static [(&'static str, &'static str)] {
    match p.transport.game {
        crate::game::Game::Cod2 => STATIC_ITEMS_COD2,
        _ => STATIC_ITEMS,
    }
}

/// The compiled-in row at item `index` on protocol `p`: [`static_items`]
/// follow the protocol's `max_weapons` weapon rows, 65..69 on 1.1 and 1.5,
/// 129..133 on United Offensive (coduo-diff.md 12). `(classname, model)`.
pub fn static_item(
    p: &crate::net::protocol::Cod1Wire,
    index: usize,
) -> Option<(&'static str, &'static str)> {
    let row = index.checked_sub(p.max_weapons + 1)?;
    static_items(p).get(row).copied()
}

/// Configstring 7's weapon file names. The wire's index is 1-based; an empty name takes none.
pub fn names(cs7: &str) -> impl Iterator<Item = &str> {
    cs7.split(' ').filter(|n| !n.is_empty())
}

/// `name`'s 1-based index in configstring 7, in any letter case.
pub fn index_of(cs7: &str, name: &str) -> Option<usize> {
    Some(names(cs7).position(|n| n.eq_ignore_ascii_case(name))? + 1)
}

/// Index 0 `None`, then one entry per name of configstring 7 in
/// wire order, indexed by [`assign_indices`]. A file that fails to load
/// leaves its slot `None`.
pub fn from_configstring(fs: &dyn AssetSource, cs7: &str) -> Vec<Option<WeaponDef>> {
    let mut defs: Vec<Option<WeaponDef>> = std::iter::once(None)
        .chain(names(cs7).map(|name| {
            crate::weapon::load(fs, name)
                .map_err(|e| log::warn!("weapon table: {name}: {e:#}"))
                .ok()
        }))
        .collect();
    assign_indices(&mut defs);
    link_alts(&mut defs, names(cs7));
    defs
}

/// Fills each def's `alt_index` from its `altWeapon` name against `names`,
/// configstring 7's order (index = position + 1).
pub fn link_alts<'a>(defs: &mut [Option<WeaponDef>], names: impl Iterator<Item = &'a str>) {
    let names: Vec<String> = names.map(str::to_ascii_lowercase).collect();
    for def in defs.iter_mut().flatten() {
        let alt = def.alt_weapon.to_ascii_lowercase();
        def.alt_index = names.iter().position(|n| *n == alt).map_or(0, |i| i + 1);
    }
}

/// The modes along `start`'s `altWeapon` chain, `start` excluded. The walk ends at an index 0, back
/// at `start`, or at the first index seen twice (a hostile configstring 7 naming a weapon twice).
pub fn alt_chain(start: u8, alt_of: impl Fn(u8) -> u8) -> impl Iterator<Item = u8> {
    let mut seen = [0u64; 4];
    let mut first_visit = move |w: u8| {
        let (word, bit) = (usize::from(w >> 6), w & 63);
        let new = seen[word] >> bit & 1 == 0;
        seen[word] |= 1 << bit;
        new
    };
    first_visit(start);
    let mut at = start;
    std::iter::from_fn(move || {
        at = alt_of(at);
        (at != 0 && first_visit(at)).then_some(at)
    })
    .fuse()
}

/// Assigns the ammo, clip and shared-cap indexes in index order; ammo and clip names have a table
/// each. A def past the playerstate's `NUM_AMMO` slots is dropped to `None`.
pub fn assign_indices(defs: &mut [Option<WeaponDef>]) {
    let mut ammo_names: Vec<String> = Vec::new();
    let mut clip_names: Vec<String> = Vec::new();
    let mut cap_names: Vec<String> = Vec::new();
    for slot in defs.iter_mut() {
        let Some(def) = slot else { continue };
        let ammo = def.ammo_name.to_ascii_lowercase();
        let clip = def.clip_name.to_ascii_lowercase();
        if name_index(&ammo_names, &ammo) >= NUM_AMMO || name_index(&clip_names, &clip) >= NUM_AMMO
        {
            log::warn!(
                "weapon table: {:?}: past {} ammo or clip names",
                def.display_name,
                NUM_AMMO - 1
            );
            *slot = None;
            continue;
        }
        def.ammo_index = intern(&mut ammo_names, ammo);
        def.clip_index = intern(&mut clip_names, clip);
        def.shared_cap_index = (!def.shared_ammo_cap_name.is_empty()).then(|| {
            intern(
                &mut cap_names,
                def.shared_ammo_cap_name.to_ascii_lowercase(),
            )
        });
    }
}

/// A lowercased name's index, or the one it would take. The first is 1, not 0, as the retail hit
/// capture's spawn line shows.
fn name_index(table: &[String], lower: &str) -> usize {
    table.iter().position(|n| n == lower).unwrap_or(table.len()) + 1
}

/// [`name_index`], appending the name on a miss.
fn intern(table: &mut Vec<String>, lower: String) -> usize {
    let i = name_index(table, &lower);
    if i > table.len() {
        table.push(lower);
    }
    i
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_items_follow_the_protocols_weapon_rows() {
        use crate::net::protocol::{PROTOCOL_V1, PROTOCOL_V22};
        let small = Some(("item_health_small", "xmodel/health_small"));
        assert_eq!(static_item(&PROTOCOL_V1, 67), small);
        assert_eq!(static_item(&PROTOCOL_V22, 131), small);
        // UO's 65..69 are weapon rows.
        assert_eq!(static_item(&PROTOCOL_V22, 67), None);
        assert_eq!(static_item(&PROTOCOL_V1, 64), None);
        assert_eq!(static_item(&PROTOCOL_V1, 70), None);
        assert_eq!(
            static_item(&PROTOCOL_V22, 133).unwrap().0,
            "item_health_large"
        );
    }

    #[test]
    fn indices_start_at_one_and_follow_first_use() {
        let mk = |ammo: &str, clip: &str| {
            Some(WeaponDef {
                ammo_name: ammo.into(),
                clip_name: clip.into(),
                ..Default::default()
            })
        };
        let mut defs = vec![None, mk("a", "x"), mk("b", "y"), mk("A", "z")];
        assign_indices(&mut defs);
        let idx = |i: usize| {
            defs[i]
                .as_ref()
                .map(|d| (d.ammo_index, d.clip_index))
                .unwrap()
        };
        assert_eq!(idx(1), (1, 1));
        assert_eq!(idx(2), (2, 2));
        assert_eq!(idx(3), (1, 3));
    }

    #[test]
    fn stock_list_matches_the_retail_spawn_line() {
        let Some(fs) = crate::testing::game_fs_11() else {
            return;
        };
        assert_eq!(from_configstring(&fs, "").len(), 1, "no names");
        let gap = from_configstring(&fs, "colt_mp  bar_mp ");
        assert_eq!(gap.len(), 3, "an empty name takes no index");
        assert!(gap[2].is_some());
        // configstring 7 as retail sends it on mp_carentan dm
        let cs7 = include_str!("../../server/tests/fixtures/configstrings/mp_carentan-dm.txt")
            .lines()
            .find_map(|l| l.strip_prefix("7 "))
            .unwrap();
        let defs = from_configstring(&fs, cs7);
        let names: Vec<&str> = cs7.split(' ').collect();
        let clip = |name: &str| {
            let i = names.iter().position(|n| *n == name).unwrap() + 1;
            defs[i].as_ref().unwrap().clip_index
        };
        assert_eq!(clip("colt_mp"), 3);
        assert_eq!(clip("fraggrenade_mp"), 6);
        assert_eq!(clip("m1carbine_mp"), 10);
        // Both files name `BAR`: one name, one ammo index.
        let ammo = |name: &str| {
            let i = names.iter().position(|n| *n == name).unwrap() + 1;
            defs[i].as_ref().unwrap().ammo_index
        };
        assert_eq!(ammo("bar_mp"), ammo("bar_slow_mp"));
        // The select-fire pairs link both ways; a weapon with none reads 0.
        let alt = |name: &str| {
            let i = names.iter().position(|n| *n == name).unwrap() + 1;
            defs[i].as_ref().unwrap().alt_index
        };
        let bar = names.iter().position(|n| *n == "bar_mp").unwrap() + 1;
        assert_eq!(alt("bar_slow_mp"), bar);
        assert_eq!(alt("bar_mp"), bar + 1);
        assert_eq!(alt("m1carbine_mp"), 0);
    }

    /// `A B B` in configstring 7 gives 1->2, 2->1, 3->1.
    #[test]
    fn the_alt_chain_ends_on_any_table() {
        let walk = |alt: &[u8], from: u8| -> Vec<u8> {
            alt_chain(from, |w| alt.get(usize::from(w)).copied().unwrap_or(0)).collect()
        };
        assert_eq!(walk(&[0, 2, 1], 1), [2]);
        assert_eq!(walk(&[0, 2, 1, 1], 3), [1, 2]);
        assert_eq!(walk(&[0, 2, 0], 1), [2]);
        assert_eq!(walk(&[0, 0, 0, 0, 5, 6, 5], 4), [5, 6]);
    }
}
