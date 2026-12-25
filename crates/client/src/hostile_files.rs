//! The client's own readers of a pak's files that have no noise test beside
//! them.

use crate::{frontend::create::info_blocks, hud::font::parse_font_dat};

#[test]
fn hostile_files_never_panic_hang_or_fill_memory() {
    let arena = "// maps\n{\nmap \"mp_a\"\nlongname \"A\"\ngametype \"dm tdm\"\n}\n";
    vcod_common::testing::fuzz_files(
        &[
            ("cod1 font", vec![0; 256 * 80 + 72], |b| {
                parse_font_dat(b, 16).is_ok_and(|f| f.unit_scale().is_finite())
            }),
            ("cod1 arena", arena.into(), |b| {
                info_blocks(&vcod_common::text::latin1(b)).len() == 1
            }),
        ],
        1000,
    );
}
