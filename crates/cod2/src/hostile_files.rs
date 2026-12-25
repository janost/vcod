//! The readers of an iwd's files that have no noise test beside them.

use crate::material::{file, statemap, tech, techset};
use crate::{efx, font, weapon, xmodel};
use vcod_common::testing::fuzz_files;

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

#[test]
fn hostile_files_never_panic_hang_or_fill_memory() {
    fuzz_files(
        &[
            ("cod2 xmodel", xmodel::tests::descriptor_file(), |b| {
                xmodel::parse_descriptor(b, |_| Ok(2)).is_ok()
            }),
            ("cod2 xmodelparts", xmodel::tests::parts_file(), |b| {
                xmodel::parse_parts(b).is_ok_and(|p| xmodel::base_pose(&p).len() == p.bones.len())
            }),
            ("cod2 xmodelsurfs", xmodel::tests::surfs_file(), |b| {
                xmodel::parse_surfs(b).is_ok()
            }),
            ("cod2 material", file::tests::sample(), |b| {
                file::MaterialFile::parse(b).is_ok()
            }),
            ("cod2 techset", techset::tests::SHARED.into(), |b| {
                techset::TechniqueSet::parse(&text(b)).is_ok()
            }),
            ("cod2 technique", tech::tests::TWO.into(), |b| {
                tech::Technique::parse(&text(b)).is_ok()
            }),
            ("cod2 statemap", statemap::tests::FOGGED.into(), |b| {
                statemap::StateMap::parse(&text(b)).is_ok()
            }),
            ("cod2 effect", efx::tests::CURVE.into(), |b| {
                efx::parse(b).is_ok()
            }),
            ("cod2 font", font::tests::sample(), |b| {
                font::parse(b).is_ok()
            }),
            ("cod2 weapon", weapon::tests::ROCKET.into(), |b| {
                weapon::parse("x_mp", b, &["none", "mp40"].map(String::from)).is_ok()
            }),
        ],
        1000,
    );
}
