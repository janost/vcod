//! Every stock CoD2 weapon file parses through `vcod_cod2::weapon` with no
//! key outside the loader's table and its known stale keys. Needs
//! `COD2_DIR`; passes vacuously without it.
use vcod_cod2::weapon;
use vcod_common::testing::cod2_fs;

#[test]
fn every_stock_weapon_parses_with_no_unknown_key() {
    let Some(fs) = cod2_fs() else {
        return;
    };
    let mut parsed = 0;
    let mut stale = std::collections::BTreeSet::new();
    for path in fs.list_prefix("weapons/mp/") {
        let Some(name) = path.strip_prefix("weapons/mp/").filter(|n| !n.is_empty()) else {
            continue;
        };
        let p = weapon::load(&fs, name).unwrap_or_else(|e| panic!("{name}: {e:#}"));
        assert!(p.unknown.is_empty(), "{name}: unknown keys {:?}", p.unknown);
        stale.extend(p.stale);
        let d = &p.def;
        assert!(
            !d.str("idleAnim").is_empty() || d.str("gunModel").is_empty(),
            "{name}"
        );
        parsed += 1;
    }
    assert_eq!(parsed, 42, "the stock weapons/mp files");
    assert_eq!(stale.len(), weapon::STALE_KEYS.len(), "{stale:?}");
}
