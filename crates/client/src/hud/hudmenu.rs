//! The items of the loaded `hud.menu`, painted in file order
//! (docs/research/cod11-hud-protocol.md 9.14). The stock file holds owner
//! draws alone; mods move them and add text off a cvar and shader panels.

use super::HudQuad;
use super::font::UiFonts;
use super::hudelem::{Anchor, Virtual};
use crate::frontend::{Painter, Ui};
use crate::renderer::MAX_HUD_QUADS;
use vcod_common::asset_source::{Asset, AssetSource};
use vcod_common::localize::Localized;
use vcod_common::pk3::Pk3Fs;
use vcod_common::ui_menu::{
    ITEM_TYPE_OWNERDRAW, Limits, MenuFile, UiItem, UiMenu, load_list, menu_list,
};

/// `cg_hudFiles`' default; CoD2 loads it by name (`CG_LoadHudMenu`, Mac 0x144100).
const HUD_FILES: &str = "ui_mp/hud.txt";

/// Every visible item of every visible menu.
#[derive(Default)]
pub struct HudMenu {
    items: Vec<UiItem>,
}

/// The owner draws of `menudef.h` vcod draws (1.1 0x30026bb0, UO 0x300320e0).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnerDraw {
    /// `true`: UO's `_VEHICLE` item, a jeep passenger's.
    Ammo(bool),
    AmmoBack(bool),
    ModeIcon(bool),
    WeaponName,
    WeaponNameBack,
    CursorHint,
    Stance,
    /// Turned by the view.
    Compass,
    /// The highlight and the needle.
    CompassStill,
    Objectives,
    Friends,
    Vehicles,
    HealthBar,
    Shader,
    /// For the vehicle type in the item's `textfont`, 0 for any.
    VehicleBody,
    VehicleBarrel,
    /// For the seat in the item's `textstyle` too.
    VehicleSeat,
}

impl OwnerDraw {
    /// UO numbers what follows the teammates' item one higher.
    fn of(id: i32, uo: bool) -> Option<OwnerDraw> {
        Some(match (id, uo) {
            (5 | 70, _) => OwnerDraw::Ammo(false),
            (6, _) => OwnerDraw::AmmoBack(false),
            (20, _) => OwnerDraw::Stance,
            (72, _) => OwnerDraw::CursorHint,
            (81, _) => OwnerDraw::WeaponName,
            (82, _) => OwnerDraw::WeaponNameBack,
            (83, _) => OwnerDraw::ModeIcon(false),
            (84, _) => OwnerDraw::Compass,
            (85, _) => OwnerDraw::CompassStill,
            (86, _) => OwnerDraw::Objectives,
            (88, _) => OwnerDraw::Friends,
            (89, true) => OwnerDraw::Vehicles,
            (89, false) | (90, true) => OwnerDraw::HealthBar,
            (91, false) | (92, true) => OwnerDraw::Shader,
            (93, true) => OwnerDraw::VehicleBody,
            (94, true) => OwnerDraw::VehicleBarrel,
            (95, true) => OwnerDraw::VehicleSeat,
            (103, true) => OwnerDraw::ModeIcon(true),
            (105, true) => OwnerDraw::Ammo(true),
            (106, true) => OwnerDraw::AmmoBack(true),
            _ => return None,
        })
    }

    /// The window edge its `rect` keeps to: the weapon name's text ends at the rect's right.
    fn anchor(self, [x, _, w, _]: [f32; 4]) -> Anchor {
        match self {
            OwnerDraw::WeaponName | OwnerDraw::WeaponNameBack => Anchor::of_span(x + w, x + w),
            _ => Anchor::of_span(x, x + w),
        }
    }
}

/// The menus of the files the list names, of `ui_mp/hud.menu` without a list.
pub fn load_menus(fs: &dyn AssetSource, limits: Limits) -> Vec<UiMenu> {
    let list = fs
        .read(HUD_FILES)
        .map(|b| menu_list(HUD_FILES, &vcod_common::text::latin1(&b)))
        .filter(|files| !files.is_empty())
        .unwrap_or_else(|| vec!["ui_mp/hud.menu".to_string()]);
    let mut menus = Vec::new();
    for file in load_list(list, |f| MenuFile::find(fs, f).ok()) {
        limits.add(&mut menus, file.menus);
    }
    menus
}

/// Draws an owner draw's item on the grid of its window edge.
type DrawOwner<'a> = dyn FnMut(OwnerDraw, &UiItem, Virtual, &mut Vec<HudQuad>) + 'a;

impl HudMenu {
    pub fn load(fs: &Pk3Fs) -> HudMenu {
        let items = load_menus(fs, Limits::of(fs))
            .into_iter()
            .filter(|m| m.visible)
            .flat_map(|m| m.items)
            .filter(|i| i.visible)
            .collect();
        HudMenu { items }
    }

    pub fn images(&self) -> impl Iterator<Item = &String> {
        self.items.iter().filter_map(|i| i.background.as_ref())
    }

    /// `Menu_PaintAll` (0x3004a6f0). Each item keeps to the window edge its rect is nearest
    /// ([`Anchor::of_span`]); `cvar` reads a client cvar, `owner` draws an owner draw.
    pub fn build(
        &self,
        uo: bool,
        fonts: &UiFonts,
        v: &Virtual,
        loc: &Localized,
        cvar: &dyn Fn(&str) -> Option<String>,
        owner: &mut DrawOwner,
        out: &mut Vec<HudQuad>,
    ) {
        for item in &self.items {
            let gate = item.gate.as_ref();
            // the HUD pass draws no more
            if out.len() > MAX_HUD_QUADS {
                return;
            }
            if !gate.is_none_or(|g| g.passes(cvar(&g.cvar).as_deref())) {
                continue;
            }
            let draw = OwnerDraw::of(item.ownerdraw, uo);
            let [x, _, w, _] = item.rect;
            let anchor = draw.map_or(Anchor::of_span(x, x + w), |d| d.anchor(item.rect));
            let p = Painter {
                v: v.at(anchor),
                fonts: Some(fonts),
                exact: false,
            };
            p.window(item, (item.back, item.border_color), None, out);
            if item.kind == ITEM_TYPE_OWNERDRAW {
                if let Some(draw) = draw {
                    owner(draw, item, p.v, out);
                }
                continue;
            }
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
            let (x, y) = Ui::text_origin(item, p.width(&text, item), false);
            p.text(&text, x, y, item, item.fore, item.text_style, out);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::hud::font::tests::named;
    use crate::hud::hudelem::tests::test_fonts;

    /// The owner draws at the rects of 1.1's stock file, or of UO's.
    pub(crate) fn stock_menu(uo: bool) -> HudMenu {
        let art = |n: &str| format!(r#"background "gfx/hud/hud@{n}.tga""#);
        let small = "textscale .21 textstyle";
        let mut items = vec![
            (72, "300 325 40 40", format!("{small} 6")),
            (20, "100 434.375 40 40", format!("{small} 6")),
        ];
        if uo {
            for (id, rect, name, seat, kind) in [
                (93, "100 434.375 40 40", "tankbody", 0, 2),
                (94, "120 454.375 40 40", "tankbarrel", 0, 2),
                (95, "100 434.375 40 40", "tank_maingun", 1, 2),
                (95, "100 434.375 40 40", "tank_machinegun", 2, 2),
                (93, "100 434.375 40 40", "jeepbody", 0, 1),
                (95, "100 434.375 40 40", "jeep_driver_1", 1, 1),
            ] {
                let keys = format!("{} textstyle {seat} textfont {kind}", art(name));
                items.push((id, rect, keys));
            }
        }
        let name = "textscale .3 textstyle 3";
        items.extend([
            (
                82,
                "242.5 431 320 20",
                format!("textscale .3 {}", art("weaponnameback")),
            ),
            (6, "557.5 421.625 80 40", art("ammocounterback")),
            (83, "537.5 430.375 20 20", String::new()),
            (81, "242.5 446 320 30", name.to_string()),
            (5, "570 444.625 55 40", format!("{small} 3")),
        ]);
        let bar = format!("forecolor .7 .4 0 1 {}", art("health_bar"));
        items.extend(match uo {
            true => [
                (92, "501 436 128 32", art("health")),
                (90, "502 460 126 6", bar),
                (92, "488 457 12 12", art("health_cross")),
            ],
            false => [
                (91, "501 460 130 12", art("health_back")),
                (89, "502 461 128 10", bar),
                (91, "488 460 12 12", art("health_cross")),
            ],
        });
        items.extend([
            (84, "-25 345 160 160", art("compassback")),
            (85, "-25 345 160 160", art("compasshighlight")),
            (84, "-25 345 160 160", art("compassface")),
            (85, "35 395 40 40", art("compass_arrow")),
            (88, "-25 345 160 160", String::new()),
            (86, "-25 345 160 160", String::new()),
        ]);
        let items: String = items
            .iter()
            .map(|(id, rect, keys)| {
                format!("itemDef {{ visible 1 rect {rect} {keys} ownerdraw {id} }}\n")
            })
            .collect();
        menu(&items)
    }

    /// `items` in one visible menu at the grid's corner.
    pub(crate) fn menu(items: &str) -> HudMenu {
        let mut fs = Pk3Fs::empty();
        let file = format!("{{ menuDef {{ visible 1 rect 0 0 640 480 {items} }} }}");
        fs.overlay("ui_mp/hud.menu", file.into_bytes());
        HudMenu::load(&fs)
    }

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
    fn keeps_the_visible_items_of_the_visible_menus() {
        let mut fs = Pk3Fs::empty();
        let menu = HUD.replace("\"Hello\"", "\"Gr\u{fc}\u{df}e\"");
        fs.overlay("ui_mp/hud.menu", vcod_common::text::latin1_bytes(&menu));
        let h = HudMenu::load(&fs);
        let names: Vec<_> = h.items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["healthbar", "banner", "label", "gated", "boxed"]);
        assert_eq!(h.items[2].text, "Gr\u{fc}\u{df}e", "a Latin-1 menu file");
    }

    #[test]
    fn hud_txt_names_the_files() {
        let mut fs = Pk3Fs::empty();
        let item = "itemDef { visible 1 } ";
        for (name, items) in [("hud", 1), ("mod", 2), ("big", 200)] {
            let menu = format!("menuDef {{ visible 1 {} }}", item.repeat(items));
            fs.overlay(&format!("ui_mp/{name}.menu"), menu.into_bytes());
        }
        let often = "\"ui_mp/big.menu\" ".repeat(1000);
        for (list, items) in [
            ("\"ui_mp/hud.menu\" \"ui_mp/mod.MENU\"", 3),
            (&often, 64 * 128),
        ] {
            let list = format!("{{\n\tloadMenu {{ {list} }}\n}}");
            fs.overlay(HUD_FILES, list.into_bytes());
            assert_eq!(HudMenu::load(&fs).items.len(), items);
        }
    }

    /// An owner draw vcod lacks leaves a hole in the stock HUD.
    fn draws_every_item(fs: Option<Pk3Fs>, uo: bool) {
        let Some(fs) = fs else { return };
        let items = HudMenu::load(&fs).items;
        assert!(!items.is_empty());
        for i in items {
            assert!(OwnerDraw::of(i.ownerdraw, uo).is_some(), "{i:?}");
        }
    }

    #[test]
    fn vcod_draws_every_item_of_the_stock_file() {
        draws_every_item(vcod_common::testing::stock_fs(), false);
    }

    mod uo {
        #[test]
        fn vcod_draws_every_item_of_uos_file() {
            super::draws_every_item(vcod_common::testing::uo_fs(), true);
        }
    }

    #[test]
    fn draws_a_cvar_banner_once_the_server_sets_it() {
        let fonts = UiFonts {
            console: named("console"),
            ..test_fonts()
        };
        let mut over = Pk3Fs::empty();
        over.overlay("ui_mp/hud.menu", HUD.as_bytes().to_vec());
        let h = HudMenu::load(&over);
        let loc = Localized::default();
        let quads = |cvar: &dyn Fn(&str) -> Option<String>| {
            let mut out = Vec::new();
            let v = Virtual::new((640.0, 480.0));
            let owner = &mut |_, _: &_, _, _: &mut _| {};
            h.build(false, &fonts, &v, &loc, cvar, owner, &mut out);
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
        assert_eq!(boxed[0].verts[0], [6.0, 81.0], "its size in from the rect");
        let item = format!(
            r#"itemDef {{ visible 1 textscale 1 text "{}" }}"#,
            "a".repeat(1000)
        );
        let mut out = Vec::new();
        let (v, owner) = (
            Virtual::new((640.0, 480.0)),
            &mut |_, _: &_, _, _: &mut _| {},
        );
        menu(&item.repeat(20)).build(false, &fonts, &v, &loc, &|_| None, owner, &mut out);
        assert_eq!(out.len(), 17_000, "no more than the HUD pass draws");
    }
}
