//! Install lookups for tests. Each returns `None` without its environment
//! variable, so CI (no game data) passes, and panics when the variable is set
//! but names no install ([`vcod_common::testing::install_root`]).

use crate::assets::Assets;
use crate::install::Install;
use crate::walk::{Keep, WalkedFile, walk_file};
use crate::zone_cache::ZoneCache;
use anyhow::Result;
use flate2::Compression;
use flate2::write::ZlibEncoder;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

/// Off, [`shared_walk`] walks a zone each time: a tool that measures loads
/// wants them cold.
pub static SHARE_ZONES: AtomicBool = AtomicBool::new(true);

/// The zones under every level, and the map most tests play. The others are
/// walked for each load, or a census would hold them all.
const SHARED_ZONES: [&str; 6] = [
    "code_post_gfx_mp",
    "localized_code_post_gfx_mp",
    "ui_mp",
    "common_mp",
    "localized_common_mp",
    "mp_crash",
];

/// [`crate::walk::walk_file`] in a test build: one walk a process for each
/// of [`SHARED_ZONES`]. The lock makes a second load wait for the first's.
pub(crate) fn shared_walk(
    path: &Path,
    keep: Keep,
    walk: impl FnOnce() -> Result<WalkedFile>,
) -> Result<WalkedFile> {
    static ZONES: Mutex<ZoneCache> = Mutex::new(ZoneCache::new(true));
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    if !SHARE_ZONES.load(Ordering::Relaxed) || !SHARED_ZONES.contains(&name) {
        return walk();
    }
    let zones = ZONES.lock().unwrap_or_else(PoisonError::into_inner);
    zones.walked(path, keep, walk)
}

/// Zone `name` of [`cod4_install`] with its bulk data, shared as [`shared_walk`] does.
pub fn zone(name: &str) -> Option<Arc<Assets>> {
    let path = cod4_install()?.zone("english", name);
    let walked = walk_file(&path, Keep::All);
    Some(walked.unwrap_or_else(|e| panic!("{name}: {e:#}")).assets)
}

pub fn le(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|w| w.to_le_bytes()).collect()
}

/// The fastfile around an inflated stream (XFile header on).
pub fn deflated(inflated: &[u8]) -> Vec<u8> {
    let mut z = ZlibEncoder::new(Vec::new(), Compression::fast());
    z.write_all(inflated).expect("a Vec takes every byte");
    let mut out = b"IWffu100".to_vec();
    out.extend(5u32.to_le_bytes());
    out.extend(z.finish().expect("a Vec takes every byte"));
    out
}

/// A fastfile of `body` under `blocks`.
pub fn fastfile(blocks: &[u32; 9], body: &[u8]) -> Vec<u8> {
    let mut inflated = le(&[body.len() as u32, 0]);
    inflated.extend(le(blocks));
    inflated.extend(body);
    deflated(&inflated)
}

/// The client install `$COD4_DIR` names (`zone/english/`, `main/`).
pub fn cod4_install() -> Option<Install> {
    let root = vcod_common::testing::install_root(crate::install::ENV, "cod4", "zone")?;
    vcod_common::iwi::load_wavelet_tables(&root);
    Install::at(root)
}

/// [`cod4_install`] under the stock example mod, `fs_game mods/ModWarfare`.
pub fn cod4_mod_install() -> Option<Install> {
    let install = cod4_install()?;
    let there = ["Mods", "mods"].map(|d| install.root().join(d).join("ModWarfare").is_dir());
    if !there.contains(&true) {
        vcod_common::testing::skip("cod4", "COD4_DIR has no Mods/ModWarfare");
        return None;
    }
    let install = install.with_fs_game(Some("mods/ModWarfare"));
    assert!(install.mod_zone().is_some(), "Mods/ModWarfare: no mod.ff");
    Some(install)
}

/// The retail 1.7 dedicated server's install, `$COD4_LNXDED_DIR`: its own
/// `zone/english/` holds the subset of zones the server ships with.
pub fn cod4_lnxded_install() -> Option<Install> {
    Install::at(vcod_common::testing::install_root(
        "COD4_LNXDED_DIR",
        "cod4_lnxded",
        "zone",
    )?)
}

/// The stock MP map zones' names, sorted: every `zone/english/mp_*.ff` but
/// the `_load` screens. `COD4_MAPS=<a,b>` keeps those whose name holds one
/// of the parts; without it the 21 of 1.7 are asserted.
pub fn stock_maps(install: &Install) -> Vec<String> {
    let filter: Vec<String> = std::env::var("COD4_MAPS")
        .map(|v| v.split(',').map(str::to_owned).collect())
        .unwrap_or_default();
    let mut maps: Vec<String> = install
        .zones("english")
        .unwrap()
        .iter()
        .filter_map(|p| p.file_stem()?.to_str().map(str::to_owned))
        .filter(|n| n.starts_with("mp_") && !n.ends_with("_load"))
        .filter(|n| filter.is_empty() || filter.iter().any(|f| n.contains(f.as_str())))
        .collect();
    maps.sort();
    if filter.is_empty() {
        assert_eq!(maps.len(), 21, "{maps:?}");
    }
    maps
}

/// The passed-trace body probe's rows (cod4-collision.md 3.4.1.7), each
/// `row( "name", ( x, y, z ), ( x, y, z ) );` line of its `war.gsc`: the
/// name and the start and end off the body's origin.
pub fn body_passed_rows(gsc: &str) -> Vec<(&str, glam::Vec3, glam::Vec3)> {
    gsc.lines()
        .filter_map(|l| l.trim().strip_prefix("row( \"")?.split_once('"'))
        .map(|(name, rest)| {
            let n: Vec<f32> = rest
                .split(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'))
                .filter(|w| !w.is_empty())
                .map(|w| w.parse().unwrap())
                .collect();
            let v = |i: usize| glam::Vec3::new(n[i], n[i + 1], n[i + 2]);
            (name, v(0), v(3))
        })
        .collect()
}

/// The capture's words for `name` (`PROBE body <name> <words>`), split.
pub fn body_passed_take<'a>(take: &'a str, name: &str) -> Vec<&'a str> {
    let prefix = format!("PROBE body {name} ");
    let line = take.lines().find_map(|l| l.strip_prefix(&prefix));
    line.unwrap_or_else(|| panic!("no row {name}"))
        .split(' ')
        .collect()
}
