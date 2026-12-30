//! `SPECTATOR` in free flight, and a spectator's lines while the board is down
//! (cgame 1.1 0x30018550 and 0x30018710, 1.5 0x30019740 and 0x300198e0, UO
//! 0x3001bd50 and 0x3001bee0; docs/research/cod11-spectator-follow.md 11.2).

use super::HudQuad;
use super::font::{Pen, Slot, TextStyle, UiFonts};
use super::hudelem::Virtual;
use vcod_common::localize::Localized;
use vcod_common::net::flags::{
    PMF_FOLLOW, PMF_FORCED_FOLLOW, PMF_MAY_CYCLE, PMF_MAY_FREE, PMF_OWN_VIEW,
};
use vcod_common::net::protocol::Cod1Wire;

/// Font 0.
const KEY_SCALE: f32 = 0.208_333_33;
const NAME_SCALE: f32 = 1.0 / 3.0;
const KEY_X: f32 = 240.0;
const KEY_LINE: f32 = 10.0;

/// The cycle pair, the stop line and the first line's baseline. 1.1 goes by the
/// follow and the view, 1.5 and UO by the permission bits (`pm_flags` in vcod's
/// layout, `Cod1Wire::pm_flags_to_v1`).
fn key_lines(p: &Cod1Wire, pm_flags: i32) -> Option<(bool, bool, f32)> {
    if p.is_v1() {
        let looks = pm_flags & (PMF_FORCED_FOLLOW | PMF_OWN_VIEW) == 0;
        return looks.then_some((true, pm_flags & PMF_FOLLOW != 0, 426.0));
    }
    let cycle =
        pm_flags & PMF_MAY_CYCLE != 0 || pm_flags & (PMF_FOLLOW | PMF_FORCED_FOLLOW) == PMF_FOLLOW;
    let stop = pm_flags & PMF_MAY_FREE != 0;
    let y = if p.is_uo() { 416.0 } else { 426.0 };
    (cycle || stop).then_some((cycle, stop, y))
}

/// Text and baseline.
#[derive(Debug, Default)]
pub struct Lines {
    pub keys: Vec<(String, f32)>,
    pub following: Option<(String, f32)>,
}

/// `descriptive` is `cg_descriptiveText`; a followed client without info reads
/// `?`. An unbound cycle key reads as its command; the stop line, on `toggle
/// cl_run` else `+speed`, goes when neither is bound.
pub fn lines(
    p: &Cod1Wire,
    pm_flags: i32,
    descriptive: bool,
    name: Option<&str>,
    loc: &Localized,
    bound: &dyn Fn(&str) -> Option<String>,
) -> Lines {
    let line = |key: &str, cmd: &str| {
        let fmt = loc.get(key).unwrap_or(key);
        fmt.replacen("%s", cmd, 1)
    };
    let mut keys = Vec::new();
    if let Some((cycle, stop, mut y)) = key_lines(p, pm_flags).filter(|_| descriptive) {
        if cycle {
            for (key, cmd) in [
                ("CGAME_FOLLOWNEXTPLAYER", "+attack"),
                ("CGAME_FOLLOWPREVIOUSPLAYER", "+melee"),
            ] {
                let k = bound(cmd).unwrap_or_else(|| cmd.to_string());
                keys.push((line(key, &k), y));
                y += KEY_LINE;
            }
        }
        if stop && let Some(k) = bound("toggle cl_run").or_else(|| bound("+speed")) {
            keys.push((line("CGAME_FOLLOWSTOP", &k), y));
        }
    }
    let following = (pm_flags & PMF_FOLLOW != 0).then(|| {
        let text = loc.message(&format!("CGAME_FOLLOWING\u{15}: {}", name.unwrap_or("?")));
        (text, if p.is_uo() { 404.0 } else { 414.0 })
    });
    Lines { keys, following }
}

pub fn build(
    Lines { keys, following }: &Lines,
    fonts: &UiFonts,
    v: &Virtual,
    out: &mut Vec<HudQuad>,
) {
    let pen = |scale| Pen::pick(fonts, Slot::Default, scale, TextStyle::SHADOWED, v);
    let key = pen(KEY_SCALE);
    for (text, y) in keys {
        key.text(text, (KEY_X, *y), [1.0; 4], out);
    }
    if let Some((text, y)) = following {
        let name = pen(NAME_SCALE);
        let x = (640.0 - name.width(text).trunc()) * 0.5;
        name.text(text, (x, *y), [1.0; 4], out);
    }
}

/// 1.1 0x30018070, 1.5 0x30019100, UO 0x3001b720. 1.1 centres font 4's text by
/// its width in font 0.
pub fn label(p: &Cod1Wire, fonts: &UiFonts, loc: &Localized, v: &Virtual, out: &mut Vec<HudQuad>) {
    let (y, measured) = if p.is_v1() {
        (458.0, Slot::Default)
    } else if p.is_uo() {
        (443.0, Slot::BigFixed)
    } else {
        (453.0, Slot::BigFixed)
    };
    let pen = |slot| Pen::pick(fonts, slot, NAME_SCALE, TextStyle::SHADOWED, v);
    let text = loc.get("CGAME_SPECTATOR").unwrap_or("CGAME_SPECTATOR");
    let x = (640.0 - pen(measured).trap_width(text)) * 0.5;
    pen(Slot::BigFixed).text(text, (x, y), [1.0; 4], out);
}

#[cfg(test)]
mod tests {
    use super::*;
    use vcod_common::net::protocol::{PROTOCOL_V1, PROTOCOL_V6, PROTOCOL_V22};

    fn loc() -> Localized {
        let mut l = Localized::default();
        for (k, v) in [
            (
                "CGAME_FOLLOWNEXTPLAYER",
                "- Press [%s] to follow next player",
            ),
            (
                "CGAME_FOLLOWPREVIOUSPLAYER",
                "- Press [%s] to follow previous player",
            ),
            ("CGAME_FOLLOWSTOP", "- Press [%s] to stop following"),
            ("CGAME_FOLLOWING", "following"),
        ] {
            l.insert(k, v);
        }
        l
    }

    fn texts(p: &Cod1Wire, pm_flags: i32, bound: &dyn Fn(&str) -> Option<String>) -> Vec<String> {
        let Lines { keys, following } = lines(p, pm_flags, true, Some("Bob"), &loc(), bound);
        keys.into_iter()
            .chain(following)
            .map(|(t, y)| format!("{y} {t}"))
            .collect()
    }

    /// 0x30018550.
    #[test]
    fn the_1_1_key_lines_follow_its_view_bits() {
        let run = |c: &str| (c == "toggle cl_run").then(|| "SHIFT".to_string());
        let mouse = |c: &str| (c == "+attack").then(|| "MOUSE1".to_string());
        assert_eq!(
            texts(&PROTOCOL_V1, 0, &mouse),
            [
                "426 - Press [MOUSE1] to follow next player",
                "436 - Press [+melee] to follow previous player",
            ]
        );
        assert_eq!(
            texts(&PROTOCOL_V1, PMF_FOLLOW, &run),
            [
                "426 - Press [+attack] to follow next player",
                "436 - Press [+melee] to follow previous player",
                "446 - Press [SHIFT] to stop following",
                "414 following: Bob",
            ]
        );
        assert_eq!(
            texts(&PROTOCOL_V1, PMF_FOLLOW | PMF_FORCED_FOLLOW, &run),
            ["414 following: Bob"]
        );
        assert!(texts(&PROTOCOL_V1, PMF_OWN_VIEW, &run).is_empty());
        // Neither stop key bound: no stop line.
        assert_eq!(texts(&PROTOCOL_V1, PMF_FOLLOW, &|_| None).len(), 3);
    }

    /// 1.5 0x30019740, UO 0x3001bd50, 0x3001bda4 and 0x3001bf7d.
    #[test]
    fn the_1_5_and_uo_key_lines_follow_the_permissions() {
        let run = |c: &str| (c == "+speed").then(|| "SHIFT".to_string());
        let stop = "- Press [SHIFT] to stop following";
        assert!(texts(&PROTOCOL_V6, 0, &run).is_empty());
        assert_eq!(
            texts(&PROTOCOL_V6, PMF_MAY_FREE, &run),
            [format!("426 {stop}")]
        );
        assert_eq!(
            texts(&PROTOCOL_V22, PMF_FOLLOW | PMF_MAY_FREE, &run),
            [
                "416 - Press [+attack] to follow next player".to_string(),
                "426 - Press [+melee] to follow previous player".into(),
                format!("436 {stop}"),
                "404 following: Bob".into(),
            ]
        );
        assert_eq!(texts(&PROTOCOL_V6, PMF_MAY_CYCLE, &run).len(), 2);
        assert_eq!(
            texts(&PROTOCOL_V6, PMF_FOLLOW | PMF_FORCED_FOLLOW, &run),
            ["414 following: Bob"]
        );
    }

    /// 1.1 0x300180a5 and 0x30018103, 1.5 0x30019144, UO 0x3001b764.
    #[test]
    fn the_free_flights_label_draws_in_font_4_and_1_1_centres_it_by_font_0() {
        let mut fonts = crate::hud::hudelem::tests::test_fonts();
        // What handles 0 and 4 pick at 600 lines; the letters are 8 wide in 0, 10 in 4.
        fonts.big = crate::hud::font::tests::named("0");
        fonts.bold = crate::hud::font::tests::named("4");
        fonts.bold.glyphs.iter_mut().for_each(|g| g.advance = 10.0);
        let mut loc = Localized::default();
        loc.insert("CGAME_SPECTATOR", "WATCHER");
        let v = Virtual::new((800.0, 600.0));
        let place = |p: &Cod1Wire| {
            let mut out = Vec::new();
            label(p, &fonts, &loc, &v, &mut out);
            // A shadow and a glyph a letter.
            assert_eq!(out.len(), 14);
            assert!(out.iter().all(|q| &*q.texture == "4"));
            let [x, bottom] = out[1].verts[3];
            (x / v.scale, (bottom / v.scale).round())
        };
        // Seven letters: 8 units wide each by font 0, 10 by font 4.
        assert_eq!(place(&PROTOCOL_V1), (292.0, 458.0));
        assert_eq!(place(&PROTOCOL_V6), (285.0, 453.0));
        assert_eq!(place(&PROTOCOL_V22), (285.0, 443.0));
    }
}
