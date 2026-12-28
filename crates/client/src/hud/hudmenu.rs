//! The `hud.menu` items vcod does not draw natively: every visible item that is
//! not an owner draw. Stock has none; mods add text that reads a cvar the
//! server sets with `v`, and shader panels
//! (docs/research/cod11-hud-protocol.md, section 9, "Mod items").

use super::HudQuad;
use super::font::UiFonts;
use super::hudelem::{Anchor, Virtual};
use crate::frontend::{Painter, Ui};
use vcod_common::asset_source::{Asset, AssetSource};
use vcod_common::localize::Localized;
use vcod_common::ui_menu::{ITEM_TYPE_OWNERDRAW, MenuFile, UiItem};

/// `cg_hudFiles`' default; CoD2 loads it by name (`CG_LoadHudMenu`, Mac 0x144100).
const HUD_FILES: &str = "ui_mp/hud.txt";

#[derive(Default)]
pub struct HudMenu {
    items: Vec<UiItem>,
}

/// The menu files the list names, `ui_mp/hud.menu` without a list.
pub fn load_files(fs: &dyn AssetSource) -> Vec<MenuFile> {
    let list = fs
        .read(HUD_FILES)
        .map(|b| menu_files(&vcod_common::text::latin1(&b)))
        .filter(|files| !files.is_empty())
        .unwrap_or_else(|| vec!["ui_mp/hud.menu".to_string()]);
    list.iter()
        .filter_map(|f| MenuFile::find(fs, f).ok())
        .collect()
}

impl HudMenu {
    pub fn load(fs: &dyn AssetSource) -> HudMenu {
        let items = load_files(fs)
            .into_iter()
            .flat_map(|file| file.menus)
            .filter(|m| m.visible)
            .flat_map(|m| m.items)
            .filter(|i| i.visible && i.kind != ITEM_TYPE_OWNERDRAW && i.ownerdraw == 0)
            .collect();
        HudMenu { items }
    }

    pub fn images(&self) -> impl Iterator<Item = &String> {
        self.items.iter().filter_map(|i| i.background.as_ref())
    }

    /// Each item keeps to the window edge its rect is nearest
    /// ([`Anchor::of_span`]); `cvar` reads a client cvar.
    pub fn build(
        &self,
        fonts: &UiFonts,
        v: &Virtual,
        loc: &Localized,
        cvar: &dyn Fn(&str) -> Option<String>,
        out: &mut Vec<HudQuad>,
    ) {
        for item in &self.items {
            let [x, _, w, _] = item.rect;
            let p = Painter {
                v: v.at(Anchor::of_span(x, x + w)),
                fonts: Some(fonts),
                exact: false,
            };
            if !item
                .gate
                .as_ref()
                .is_none_or(|g| g.passes(cvar(&g.cvar).as_deref()))
            {
                continue;
            }
            p.window(item, (item.back, item.border_color), None, out);
            // `Item_Text_Paint`
            let text = if !item.text.is_empty() {
                loc.translate(&item.text).into_owned()
            } else if let Some(c) = &item.cvar {
                loc.translate(&cvar(c).unwrap_or_default()).into_owned()
            } else {
                continue;
            };
            if text.is_empty() {
                continue;
            }
            let (x, y) = Ui::text_origin(item, p.width(&text, item), 0.0, false);
            p.text(&text, x, y, item, item.fore, item.text_style, out);
        }
    }
}

/// The quoted `.menu` paths of a `loadMenu` list.
fn menu_files(text: &str) -> Vec<String> {
    text.split('"')
        .skip(1)
        .step_by(2)
        .filter(|s| s.to_ascii_lowercase().ends_with(".menu"))
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use vcod_common::pk3::Pk3Fs;

    /// Shaped like a mod's addition to `hud.menu`: two stock owner draws, a
    /// banner fed by a server-set cvar, a static label and a hidden menu.
    const HUD: &str = r#"
#define MENU_TRUE 1
{
  menuDef { name "Health" visible MENU_TRUE rect 0 0 640 480
    itemDef { name "healthbar" visible 1 rect 10 10 64 8 background "gfx/hud/hud@health_bar.tga" ownerdraw 21 }
  }
  menuDef { name "mod_corner" visible MENU_TRUE rect 0 0 640 480
    itemDef { name "banner" type 1 visible MENU_TRUE rect 5 3 480 14 cvar "scr_mod_banner" decoration textscale 0.22 textaligny 10 textstyle 3 }
    itemDef { name "label" visible 1 rect 5 20 100 14 text "Hello" textscale 0.22 }
    itemDef { name "gated" visible 1 rect 5 40 100 14 text "Gated" cvartest "scr_mod_on" showCvar { "1" } }
    itemDef { name "boxed" visible 1 rect 5 80 100 14 border 1 bordersize 1 bordercolor 1 0 0 1 text "Hello" textscale 0.22 textfont 5 cvartest "scr_mod_box" showCvar { "1" } }
    itemDef { name "off" visible 0 rect 5 60 100 14 text "Off" }
  }
  menuDef { name "hidden" visible 0 rect 0 0 640 480
    itemDef { name "x" visible 1 rect 0 0 10 10 text "Hidden" }
  }
}
"#;

    #[test]
    fn keeps_the_visible_items_that_are_not_owner_draws() {
        let mut fs = Pk3Fs::empty();
        let menu = HUD.replace("\"Hello\"", "\"Gr\u{fc}\u{df}e\"");
        fs.overlay("ui_mp/hud.menu", vcod_common::text::latin1_bytes(&menu));
        let h = HudMenu::load(&fs);
        let names: Vec<_> = h.items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["banner", "label", "gated", "boxed"]);
        assert_eq!(h.items[1].text, "Gr\u{fc}\u{df}e", "a Latin-1 menu file");
    }

    #[test]
    fn hud_txt_names_the_files() {
        assert_eq!(
            menu_files("{\n\tloadMenu { \"ui_mp/hud.menu\" \"ui_mp/mod.MENU\" }\n}"),
            ["ui_mp/hud.menu", "ui_mp/mod.MENU"]
        );
    }

    #[test]
    fn stock_hud_menu_adds_nothing() {
        let Some(fs) = vcod_common::testing::stock_fs() else {
            return;
        };
        assert!(HudMenu::load(&fs).items.is_empty());
    }

    #[test]
    fn draws_a_cvar_banner_once_the_server_sets_it() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let fonts = UiFonts::load(&fs).unwrap();
        let mut over = Pk3Fs::empty();
        over.overlay("ui_mp/hud.menu", HUD.as_bytes().to_vec());
        let h = HudMenu::load(&over);
        let loc = Localized::default();
        let quads = |cvar: &dyn Fn(&str) -> Option<String>| {
            let mut out = Vec::new();
            h.build(&fonts, &Virtual::new((640.0, 480.0)), &loc, cvar, &mut out);
            out
        };
        let boxed = quads(&|c| (c == "scr_mod_box").then(|| "1".to_string()));
        let quads = |cvar: &dyn Fn(&str) -> Option<String>| quads(cvar).len();
        let label = quads(&|_| None);
        assert!(label > 0, "the static label draws");
        let banner = quads(&|c| (c == "scr_mod_banner").then(|| "King".to_string()));
        assert_eq!(
            banner,
            label + 2 * 4,
            "four glyphs, each with its style 3 shadow"
        );
        let gated = quads(&|c| (c == "scr_mod_on").then(|| "1".to_string()));
        assert_eq!(gated, label + 5, "style 0: no shadows");
        // cgame 1.1 0x30040ba0 paints the border, 0x30045470 passes the font.
        assert_eq!(boxed.len(), label + 4 + 5, "a border's four sides");
        let (plain, boxed) = (&boxed[..label], &boxed[label..]);
        assert!(boxed[..4].iter().all(|q| q.rgba == [1.0, 0.0, 0.0, 1.0]));
        assert_ne!(plain[0].texture, boxed[4].texture, "`textfont` 5");
        assert_eq!(boxed[0].verts[0], [5.0, 80.0]);
    }
}
