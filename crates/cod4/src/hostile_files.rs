//! The readers of a zone's and an iwd's data that have no noise test beside
//! them.

use crate::assets::{Assets, ui};
use crate::fx::createfx;
use crate::{image, look, menuexp, scriptmenu, sound, xanimcalc};
use vcod_common::testing::fuzz_files;

fn text(b: &[u8]) -> String {
    vcod_common::text::latin1(b)
}

#[test]
fn hostile_files_never_panic_hang_or_fill_memory() {
    let pixels = |format: u32, faces: u8, len: usize| {
        let head = [format.to_le_bytes(), [4, 0, 4, 0]].concat();
        [head, vec![0, faces], vec![7; len]].concat()
    };
    fuzz_files(
        &[
            (
                "zone image blocks",
                pixels(image::d3dfmt::DXT1, 1, 24),
                image::tests::read,
            ),
            (
                "zone image cube",
                pixels(image::d3dfmt::L8, 6, 126),
                image::tests::read,
            ),
            (
                "zone clip",
                [
                    &[10, 1, 1, 0, 0, 0, 0, 0, 0, 2, 2][..],
                    &[0, 5, 10],
                    &[0, 1],
                ]
                .concat(),
                xanimcalc::tests::read,
            ),
            (
                // `(1 + 2) * min(3, dvarint("7"))`
                "menu expression",
                vec![
                    0, 0x10, 1, 129, 0, 5, 1, 130, 0, 1, 0, 2, 0, 0x19, 1, 131, 0, 0x11, 0, 0x1c,
                    3, 7, 0, 1, 0, 1,
                ],
                menuexp::tests::read,
            ),
            (
                "menu script",
                br#""uiScript" "openMenuOnDvar" "onlinegame" "1" "changeclass" ; "close" "self" ; "setdvar" "a" "2""#
                    .to_vec(),
                |b| scriptmenu::Cmd::parse(&text(b)).len() == 3,
            ),
            ("menu of items that share a script", b"a b ".repeat(1279), |b| {
                let script = Some(text(b));
                let item = ui::Item {
                    action: script.clone(),
                    scripts: ui::ItemScripts {
                        mouse_enter: script.clone(),
                        mouse_exit: script.clone(),
                        on_accept: script.clone(),
                        on_focus: script.clone(),
                        leave_focus: script,
                    },
                    ..Default::default()
                };
                let menu = ui::Menu {
                    items: vec![Some(item); 250],
                    ..Default::default()
                };
                scriptmenu::Layout::of(&menu, &Assets::default()).items.len() == 250
            }),
            (
                "arena",
                b"{\n\tmap\t\"mp_convoy\"\n\tlongname\t\"MPUI_CONVOY\"\n\tgametype\t\"dm war\"\n}\n"
                    .to_vec(),
                |b| scriptmenu::arenas(&text(b)).len() == 1,
            ),
            ("createfx", createfx::tests::one_effect().into(), |b| {
                createfx::effect_map(&text(b));
                createfx::placed(&text(b)).effects.len() == 1
            }),
            (
                "vision and fog",
                b"r_glow \"1\"\nr_filmContrast \"1.4\"\n\
                    setExpFog( 500, 3500, 0.5, 233/255, 0.5, 0 );\n"
                    .to_vec(),
                |b| {
                    look::Vision::parse(&text(b));
                    look::script_fog(&text(b)).is_some()
                },
            ),
            (
                "channels",
                b"# name\nauto, 0, 3d, unrestricted, pausable, 4\nmenu, 1, 2d\n".to_vec(),
                |b| sound::parse_channels(&text(b)).len() == 2,
            ),
        ],
        1000,
    );
}
