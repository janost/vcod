//! The 15 stock MP maps, and what the tests over all of them read.

use glam::Vec3;
use vcod_cod2::d3dbsp::D3dBsp;
use vcod_common::pk3::Pk3Fs;

pub const MAPS: [&str; 15] = [
    "mp_breakout",
    "mp_brecourt",
    "mp_burgundy",
    "mp_carentan",
    "mp_dawnville",
    "mp_decoy",
    "mp_downtown",
    "mp_farmhouse",
    "mp_harbor",
    "mp_leningrad",
    "mp_matmata",
    "mp_railyard",
    "mp_rhine",
    "mp_toujane",
    "mp_trainstation",
];

/// `map`'s `.d3dbsp`, parsed, and its bytes.
pub fn load(fs: &Pk3Fs, map: &str) -> (D3dBsp, Vec<u8>) {
    let data = fs
        .read(&format!("maps/mp/{map}.d3dbsp"))
        .unwrap_or_else(|| panic!("{map} not in the iwds"));
    let bsp = D3dBsp::parse(&data).unwrap_or_else(|e| panic!("{map}: {e:#}"));
    (bsp, data)
}

/// The spawn origins of the entity text.
pub fn spawns(entities: &str) -> Vec<Vec3> {
    vcod_common::bsp::entity_blocks(entities)
        .filter(|b| {
            b.get("classname")
                .is_some_and(|c| c.starts_with("mp_") && c.ends_with("_spawn"))
        })
        .filter_map(|b| vcod_common::bsp::parse_vec3(b.get("origin")?))
        .map(Vec3::from_array)
        .collect()
}
