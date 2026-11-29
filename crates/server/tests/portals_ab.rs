//! Area portals against retail: mp_carentan with the stock blocks of four
//! submodels replaced by `fixtures/portals/mp_carentan-portals.ent` and
//! every open leaf under node 616's front child moved to area 1
//! (`tools/bsp_split_areas.py`), under `client-probes/probe_portals` with one
//! `--probe-uo-weapon direct` client, on 1.1d, 1.5b and UO
//! (`fixtures/portals/mp_carentan-dm-portals*.txt`, recipes in their
//! headers). Two doors stand over the split; the client is sent the
//! far area's marker only while a door holds the portal open, and the
//! doors' frames and every mover's snapshot entry and exit must be
//! retail's (cod11-movers.md 26.11). `DOORS_REPORT`, `DOORS_WIRE` and
//! `DOORS_DUMP` work as in `doors_ab`. Needs `COD_DIR` at the capture's
//! install; without it the test returns early.

use crate::doors_ab::check_probe;
use vcod_common::net::protocol::{PROTOCOL_V1, PROTOCOL_V6, PROTOCOL_V22};
use vcod_common::pk3::Pk3Fs;

const BLOCKS: &str = include_str!("fixtures/portals/mp_carentan-portals.ent");
/// The node whose plane, y 2048 between x 1024 and 2048, both doors span.
const SPLIT_NODE: usize = 616;

/// `fs` with the portals lump and the split areas in mp_carentan's place.
fn with_portals(fs: Option<Pk3Fs>) -> Option<Pk3Fs> {
    let mut fs = fs?;
    let path = fs.resolve_map("mp_carentan")?;
    let bytes = fs.read(&path)?;
    let ents = vcod_common::testing::bsp_replacing_models(&bytes, BLOCKS);
    fs.overlay(
        &path,
        vcod_common::testing::bsp_splitting_areas(&ents, SPLIT_NODE),
    );
    Some(fs)
}

fn fs_11() -> Option<Pk3Fs> {
    with_portals(vcod_common::testing::game_fs_11())
}

fn fs_15() -> Option<Pk3Fs> {
    with_portals(vcod_common::testing::game_fs_15())
}

fn fs_uo() -> Option<Pk3Fs> {
    with_portals(vcod_common::testing::uo_fs())
}

#[test]
fn area_portals_open_and_shut_as_on_retail_11() {
    check_probe(
        fs_11,
        &PROTOCOL_V1,
        "probe_portals",
        "tests/fixtures/portals/mp_carentan-dm-portals.txt",
        "portals-11",
    );
}

#[test]
fn area_portals_open_and_shut_as_on_retail_15() {
    check_probe(
        fs_15,
        &PROTOCOL_V6,
        "probe_portals",
        "tests/fixtures/portals/mp_carentan-dm-portals-1.5.txt",
        "portals-15",
    );
}

#[test]
fn area_portals_open_and_shut_as_on_retail_uo() {
    check_probe(
        fs_uo,
        &PROTOCOL_V22,
        "probe_portals",
        "tests/fixtures/portals/mp_carentan-dm-portals-uo.txt",
        "portals-uo",
    );
}
