//! The readers of a pak's files that have no noise test beside them.

use crate::testing::fuzz_files;
use crate::{
    animscript, animtree, bsp, iwi, localize, net, pak_checksum, props, sun, voicechat, weapon,
    xmodel,
};
use std::sync::OnceLock;

fn text(b: &[u8]) -> String {
    crate::text::latin1(b)
}

#[test]
fn hostile_files_never_panic_hang_or_fill_memory() {
    let image = |format, len| [iwi::tests::header(format, 0, 8, 4, [0; 4]), vec![7; len]].concat();
    let sun: String = sun::SunFile::KEYS
        .map(|k| format!("{k} \"1.5\"\n"))
        .concat();
    let demo = {
        let mut w = net::demo::DemoWriter::new(Vec::new());
        w.write_message(7, &[1, 2, 3, 4, 5]).unwrap();
        w.finish().unwrap()
    };
    fuzz_files(
        &[
            ("iwi blocks", image(11, 40), |b| iwi::decode(b).is_ok()),
            ("iwi bitmap", image(1, 176), |b| iwi::decode(b).is_ok()),
            ("iwi wavelet", image(7, 64), |b| {
                static TABLES: OnceLock<iwi::WaveletTables> = OnceLock::new();
                let tables = TABLES.get_or_init(iwi::wavelet::tests::tables);
                iwi::Iwi::parse_with(b, Some(tables)).is_ok()
            }),
            (
                "pk3 directory",
                crate::testing::pk3_with(&[("a.shader", b"x"), ("b.shader", b"y")]),
                |b| pak_checksum::entry_crcs(std::io::Cursor::new(b)).is_ok(),
            ),
            ("animscript", animscript::tests::SAMPLE.into(), |b| {
                animscript::AnimScript::parse(&text(b)).is_ok()
            }),
            ("animtree", animtree::tests::SAMPLE.into(), |b| {
                let tree = animtree::AnimTree::parse(&text(b));
                let named = ["pb_x", "legs"].map(String::from).into();
                tree.is_ok_and(|t| animtree::AnimIndex::build(&t, &named).len() > 1)
            }),
            (
                "voice chat",
                b"male\ncat\n{\nsnd icon\n\"snd 2\"\n}\nother { a }\n".to_vec(),
                |b| voicechat::parse(&text(b)).is_ok(),
            ),
            ("localized strings", localize::tests::SAMPLE.into(), |b| {
                let mut l = localize::Localized::default();
                l.parse_into("ui", &text(b), "english");
                l.get("UI_MAIN_MENU").is_some()
            }),
            ("sun", sun.into(), |b| {
                sun::SunFile::parse(&text(b), "a.sun").is_some()
            }),
            (
                "weapon",
                br"WEAPONFILE\clipSize\5\fireTime\0.33\adsZoomFov\50\weaponClass\rifle\fireSound\a"
                    .to_vec(),
                |b| weapon::WeaponDef::from_map(&xmodel::parse_weapon(&text(b))).clip_size == 5,
            ),
            ("demo", demo, |b| {
                let mut r = net::demo::DemoReader::new(b.to_vec(), &net::protocol::PROTOCOL_V1);
                while r.next_message().is_ok() {}
                r.next_message() == Err(net::demo::DemoEnd::Completed)
            }),
            (
                "entities",
                b"{\n\"classname\" \"misc_model\"\n\"model\" \"xmodel/a\"\n\"origin\" \"1 2 3\"\n\
                \"angle\" \"90\"\n\"modelscale_vec\" \"1 2 1\"\n}\n\
                {\n\"classname\" \"corona\"\n\"origin\" \"0 0 8\"\n\"scale\" \"2\"\n}\n"
                    .to_vec(),
                |b| {
                    let t = text(b);
                    props::static_model_error(&t, crate::game::Game::Cod1, true);
                    bsp::find_spawn(&t);
                    props::placements(&t).len() + bsp::coronas(&t).len() == 2
                },
            ),
        ],
        1000,
    );
}
