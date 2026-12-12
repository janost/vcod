//! The map's `light` entities against retail's gamestates:
//! `handshake-1.7-cargoship.txt` and `handshake-1.7-broadcast.txt`
//! (`crates/cod4/tests/fixtures/net/`) carry the baselines of the
//! `ET_PRIMARY_LIGHT`s `SP_light` kept (cod4-world.md 3.5.2.1): their
//! numbers, poses, light and seed. Needs `COD4_DIR`.

use vcod_cod4::light_entity::ET_PRIMARY_LIGHT;
use vcod_cod4::net::capture;

use super::test_harness::*;
use super::*;

/// A capture's baselines of type `ET_PRIMARY_LIGHT`.
fn retail_lights(name: &str) -> Vec<EntityState> {
    let text = std::fs::read_to_string(format!("{FIXTURES}/handshake-1.7-{name}.txt")).unwrap();
    let gs = side(&capture::parse(&text).unwrap()).gs;
    gs.baselines
        .values()
        .filter(|e| e.etype() == ET_PRIMARY_LIGHT)
        .copied()
        .collect()
}

/// `e` as a client decodes it: the origin's axes whole
/// (`MSG_WriteOriginFloat`, `floor(x + 0.5)`; mp_cargoship's light 3
/// stands at x -2382.5 and goes out as -2382).
fn on_the_wire(mut e: EntityState) -> EntityState {
    for f in EntityState::table(e.etype()) {
        if (-92..=-90).contains(&f.bits) {
            let x = f64::from(f32::from_bits(e.0[f.word()]));
            e.0[f.word()] = ((x + 0.5).floor() as f32).to_bits();
        }
    }
    e
}

#[test]
fn the_maps_light_entities_go_out_as_on_retail() {
    // the probe's numbers (each capture's header)
    for (name, numbers) in [("cargoship", &[134, 137, 141][..]), ("broadcast", &[173])] {
        let retail = retail_lights(name);
        let got: Vec<u32> = retail.iter().map(EntityState::number).collect();
        assert_eq!(got, numbers, "{name}");
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            continue;
        };
        let mut sv = Cod4Server::new(test_cfg(&format!("mp_{name}"), "war"), 7);
        sv.load(Some(&install)).unwrap();
        let ours: Vec<EntityState> = sv
            .game
            .baselines
            .values()
            .filter(|e| e.etype() == ET_PRIMARY_LIGHT)
            .map(|e| on_the_wire(*e))
            .collect();
        assert_eq!(ours, retail, "{name}");
    }
}
