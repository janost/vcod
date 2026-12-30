//! The zones the HUD reads, loaded on first use beside the map's.

use std::collections::{HashMap, HashSet};

use vcod_cod4::hud::{self as h, ColourMap, HudAssets, KillIcon};
use vcod_common::game_dir::Home;
use vcod_common::localize::Localized;
use vcod_common::material::Blend2d;

use super::fonts::Fonts;
use super::{Cod4Hud, image_of};
use crate::cod4_fly::ServerPath;

pub(super) struct Loaded {
    pub(super) fonts: Fonts,
    pub(super) images: HashMap<String, ColourMap>,
    pub(super) blends: HashMap<String, Blend2d>,
    in_scene: HashSet<String>,
    pub(super) localized: std::sync::Arc<Localized>,
    pub(super) kill_icons: HashMap<String, KillIcon>,
    pub(super) rank_icons: HashMap<(i32, i32), String>,
    pub(super) rank_levels: HashMap<i32, String>,
    pub(super) weapon_hud: HashMap<String, h::WeaponHud>,
    pub(super) script_menus: HashMap<String, vcod_cod4::scriptmenu::ScriptMenu>,
    tables: HashMap<String, h::Table>,
    pub(super) gametypes: HashMap<String, String>,
    pub(super) ui_lists: UiLists,
    /// By lowercased name, the last `set` of each.
    startup_dvars: HashMap<String, String>,
    /// The configs the Options pages `exec`, by name.
    menu_cfgs: HashMap<String, String>,
    pub(super) slots: std::cell::RefCell<Option<AmmoSlots>>,
}

type AmmoSlots = (std::sync::Arc<[String]>, std::sync::Arc<[(usize, usize)]>);

impl Loaded {
    /// Weapon `n` of the level's list, which starts at 1.
    pub(super) fn weapon(&self, list: &[String], n: u32) -> Option<&h::WeaponHud> {
        self.weapon_hud.get(list.get((n as usize).checked_sub(1)?)?)
    }

    /// [`Self::weapon`] with its `ammo` and `ammoclip` slots.
    pub(super) fn weapon_slots(
        &self,
        list: &std::sync::Arc<[String]>,
        n: u32,
    ) -> Option<(&h::WeaponHud, (usize, usize))> {
        let d = self.weapon(list, n)?;
        Some((d, self.ammo_slots(list)[n as usize - 1]))
    }

    pub(super) fn layout(&self, menu: &str) -> Option<&vcod_cod4::scriptmenu::Layout> {
        self.script_menus.get(menu)?.layout.as_deref()
    }

    /// Whether 1.7 draws `material` as a sprite in the scene (cod4-hud.md 17.3).
    pub(super) fn in_scene(&self, material: &str) -> bool {
        self.in_scene.contains(&material.to_ascii_lowercase())
    }

    /// Kept while `list` stays the same one ([`crate::play::cod4::weapon_list`] hands out one per
    /// change).
    pub(super) fn ammo_slots(
        &self,
        list: &std::sync::Arc<[String]>,
    ) -> std::sync::Arc<[(usize, usize)]> {
        let mut kept = self.slots.borrow_mut();
        match &*kept {
            Some((l, slots)) if std::sync::Arc::ptr_eq(l, list) => slots.clone(),
            _ => {
                let slots: std::sync::Arc<[(usize, usize)]> =
                    h::ammo_slots(list, &self.weapon_hud).into();
                *kept = Some((list.clone(), slots.clone()));
                slots
            }
        }
    }
}

/// None when the install's iwds do not open.
fn startup_dvars(
    install: &vcod_cod4::install::Install,
) -> (HashMap<String, String>, HashMap<String, String>) {
    let open = || {
        let fs = install.open_iwds()?;
        // The game's own menus run these: a mod's text would run as theirs.
        let own = match install.fs_game() {
            Some(_) => Some(install.clone().with_fs_game(None).open_iwds()?),
            None => None,
        };
        anyhow::Ok((fs, own))
    };
    match open() {
        Ok((fs, own)) => (
            vcod_common::text::startup_cvars(vcod_common::game::Game::Cod4, |n| fs.read(n))
                .into_iter()
                .map(|(k, v)| (k.to_ascii_lowercase(), v))
                .collect(),
            crate::play::cod4_menus::MENU_CFGS
                .iter()
                .filter_map(|&n| {
                    Some((
                        n.to_string(),
                        vcod_common::text::utf8_or_latin1(own.as_ref().unwrap_or(&fs).read(n)?),
                    ))
                })
                .collect(),
        ),
        Err(e) => {
            log::warn!("cod4 hud: no startup configs: {e:#}");
            Default::default()
        }
    }
}

/// What [`Loaded`] is built of, read off the install.
#[derive(Clone)]
struct HudParts {
    assets: HudAssets,
    /// [`Loaded::startup_dvars`] and [`Loaded::menu_cfgs`].
    startup_dvars: HashMap<String, String>,
    menu_cfgs: HashMap<String, String>,
}

impl HudParts {
    fn read(
        home: &Home,
        at: &ServerPath,
        assets: impl FnOnce(&vcod_cod4::install::Install) -> anyhow::Result<HudAssets>,
    ) -> Option<HudParts> {
        vcod_cod4::install::Install::at(home.clone())
            .map(|i| at.over(i))
            .ok_or_else(|| anyhow::anyhow!("{} is no CoD4 install", home.install().display()))
            .and_then(|i| {
                let assets = assets(&i)?;
                let (startup_dvars, menu_cfgs) = startup_dvars(&i);
                Ok(HudParts {
                    assets,
                    startup_dvars,
                    menu_cfgs,
                })
            })
            .inspect_err(|e| log::warn!("cod4 hud: {e:#}"))
            .ok()
    }

    /// None when the zones lack the UI fonts.
    fn loaded(self) -> Option<Box<Loaded>> {
        let a = self.assets;
        let fonts = Fonts::load(&a);
        if fonts.is_none() {
            log::warn!("cod4 hud: the zones lack the UI fonts");
        }
        let mut localized = Localized::default();
        for (k, v) in &a.localize {
            localized.insert(k, v);
        }
        Some(Box::new(Loaded {
            fonts: fonts?,
            images: a.images,
            blends: a.blends,
            in_scene: a.in_scene,
            localized: std::sync::Arc::new(localized),
            kill_icons: a.kill_icons,
            rank_icons: a.rank_icons,
            rank_levels: a.rank_levels,
            weapon_hud: a.weapon_hud,
            script_menus: a.script_menus,
            tables: a.tables,
            ui_lists: UiLists {
                maps: a.arenas,
                gametypes: a
                    .gametype_order
                    .iter()
                    .map(|g| {
                        let key = a.gametypes.get(&g.to_ascii_lowercase());
                        (g.clone(), key.cloned().unwrap_or_else(|| g.clone()))
                    })
                    .collect(),
            },
            gametypes: a.gametypes,
            startup_dvars: self.startup_dvars,
            menu_cfgs: self.menu_cfgs,
            slots: Default::default(),
        }))
    }
}

/// The call vote's lists (cod4-hud.md 12.6).
type UiLists = crate::play::cod4_menus::Lists;

/// The zones' script menus by lowercased name.
pub(crate) type ScriptMenuDefs = HashMap<String, vcod_cod4::scriptmenu::ScriptMenu>;

/// What the script menus draw with (`cod4_menu`).
pub(crate) struct MenuAssets<'a> {
    pub(crate) fonts: &'a Fonts,
    pub(super) l: &'a Loaded,
}

impl MenuAssets<'_> {
    /// A material's HUD texture.
    pub(crate) fn image(&self, material: &str) -> Option<String> {
        image_of(self.l, material)
    }

    /// `UI_SafeTranslateString`: a localized key's text, else the key.
    pub(crate) fn translate<'b>(&'b self, key: &'b str) -> &'b str {
        self.l.localized.get(key).unwrap_or(key)
    }
}

pub(crate) struct LevelZones {
    pub(super) map: String,
    pub(super) at: ServerPath,
    pub(super) loaded: Option<Box<Loaded>>,
}

impl Cod4Hud {
    /// [`Self::load_under`] with no mod. A test run walks each map's zones once.
    #[cfg(test)]
    pub(crate) fn load(&mut self, home: &Home, map: &str) {
        use std::collections::BTreeMap;
        use std::sync::{Arc, Mutex, OnceLock};
        type Reads = BTreeMap<(std::path::PathBuf, String), Arc<OnceLock<Option<HudParts>>>>;
        static READS: Mutex<Reads> = Mutex::new(BTreeMap::new());
        let read = READS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry((home.install().to_path_buf(), map.to_string()))
            .or_default()
            .clone();
        let parts = read.get_or_init(|| {
            HudParts::read(home, &ServerPath::default(), |i| HudAssets::load(i, map))
        });
        self.install_level(LevelZones {
            map: map.to_string(),
            at: ServerPath::default(),
            loaded: parts.clone().and_then(HudParts::loaded),
        });
    }

    /// Loads again when `map` or the `fs_game` changes: a level's minimap image and the strings of
    /// its gametype scripts ride its own zone. True when it loaded.
    pub(crate) fn load_under(&mut self, home: &Home, map: &str, at: &ServerPath) -> bool {
        if self.at.fs_game == at.fs_game && self.zones_map.as_deref() == Some(map) {
            return false;
        }
        self.zones_map = Some(map.to_string());
        self.load_with(home, at, |i| HudAssets::load(i, map));
        true
    }

    /// `HudAssets::load_front` for the main menu, and its sounds.
    pub(crate) fn load_front(
        &mut self,
        home: &Home,
        fs_game: Option<&str>,
    ) -> Option<vcod_cod4::sound::SoundSet> {
        self.zones_map = None;
        let mut sounds = None;
        self.load_with(home, &ServerPath::of_mod(fs_game), |i| {
            let (assets, set) = HudAssets::load_front(i)?;
            sounds = Some(set);
            Ok(assets)
        });
        sounds
    }

    /// What the connect screen draws with before the gamestate names a map.
    pub(crate) fn load_connect(&mut self, home: &Home) {
        self.zones_map = None;
        self.load_with(home, &ServerPath::default(), |i| {
            HudAssets::load_zones(i, h::hud_zones())
        });
    }

    /// On any thread, for [`Self::install_level`]; `assets` when the map's load built them off its
    /// own walks.
    pub(crate) fn read_level(
        home: &Home,
        map: &str,
        at: &ServerPath,
        assets: Option<HudAssets>,
    ) -> LevelZones {
        LevelZones {
            map: map.to_string(),
            at: at.clone(),
            loaded: HudParts::read(home, at, |i| match assets {
                Some(a) => Ok(a),
                None => HudAssets::load(i, map),
            })
            .and_then(HudParts::loaded),
        }
    }

    /// False, keeping the held zones, when they are that map's already.
    pub(crate) fn install_level(&mut self, z: LevelZones) -> bool {
        if self.at.fs_game == z.at.fs_game && self.zones_map.as_deref() == Some(&z.map) {
            return false;
        }
        self.zones_map = Some(z.map);
        self.at = z.at;
        self.loaded = z.loaded;
        true
    }

    fn load_with(
        &mut self,
        home: &Home,
        at: &ServerPath,
        assets: impl FnOnce(&vcod_cod4::install::Install) -> anyhow::Result<HudAssets>,
    ) {
        self.at = at.clone();
        self.loaded = HudParts::read(home, at, assets).and_then(HudParts::loaded);
    }

    pub(crate) fn script_menus(&self) -> Option<(&ScriptMenuDefs, &HashMap<String, h::Table>)> {
        let l = self.loaded.as_ref()?;
        Some((&l.script_menus, &l.tables))
    }

    /// What the menus read under the server's dvars.
    pub(crate) fn startup_dvars(&self) -> Option<&HashMap<String, String>> {
        Some(&self.loaded.as_ref()?.startup_dvars)
    }

    pub(crate) fn menu_cfgs(&self) -> Option<&HashMap<String, String>> {
        Some(&self.loaded.as_ref()?.menu_cfgs)
    }

    pub(crate) fn ui_lists(&self) -> Option<&UiLists> {
        Some(&self.loaded.as_ref()?.ui_lists)
    }

    /// The fonts, images and strings the script menus draw with.
    pub(crate) fn menu_assets(&self) -> Option<MenuAssets<'_>> {
        let l = self.loaded.as_ref()?;
        Some(MenuAssets { fonts: &l.fonts, l })
    }

    pub(super) fn localized(&self) -> Option<&Localized> {
        Some(&self.loaded.as_ref()?.localized)
    }

    /// Shared with the script menus' `locString()` and `keyBinding()`.
    pub(crate) fn strings(&self) -> Option<std::sync::Arc<Localized>> {
        Some(self.loaded.as_ref()?.localized.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vcod_common::material::BlendFactor;

    /// The game's own Graphics page runs them, so their lines have its rights.
    #[test]
    fn a_mods_iwd_puts_no_text_under_the_games_menus() {
        use vcod_common::testing::pk3_with;
        let dir = tempfile::tempdir().unwrap();
        for (iwd, text) in [("main/iw_00.iwd", "own"), ("mods/x/z.iwd", "mod")] {
            let path = dir.path().join(iwd);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let default = format!("set whose {text}");
            let files = [
                ("options_graphics_set.cfg", text.as_bytes()),
                ("default_mp.cfg", default.as_bytes()),
            ];
            std::fs::write(path, pk3_with(&files)).unwrap();
        }
        std::fs::create_dir(dir.path().join("zone")).unwrap();
        let install = vcod_cod4::install::Install::at(dir.path()).unwrap();
        let (dvars, cfgs) = startup_dvars(&install.with_fs_game(Some("mods/x")));
        assert_eq!(cfgs["options_graphics_set.cfg"], "own");
        assert_eq!(dvars["whose"], "mod");
    }

    /// The next level's minimap image, and the selector's `@PLATFORM_PRESS_TO_SET_AIRSTRIKE` as its
    /// text.
    #[test]
    fn a_new_map_reloads_the_zones_and_the_selector_reads_localized() {
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let shell = crate::console::shell::Shell::cod4();
        let mut hud = Cod4Hud::default();
        assert!(hud.load_under(install.home(), "mp_crash", &ServerPath::default()));
        assert!(hud.texture_of("compass_map_mp_crash").is_some());
        for (material, blend) in [
            ("hud_icon_nvg", Blend2d::ALPHA),
            ("scorebar_usmc", Blend2d::OPAQUE),
            ("hud_bullets_rifle", Blend2d::CUTOUT),
            (
                "minimap_light_on",
                Blend2d::of(BlendFactor::One, BlendFactor::One),
            ),
            (
                "map_artillery_selector",
                Blend2d::of(BlendFactor::OneMinusDstColor, BlendFactor::One),
            ),
        ] {
            let name = hud.texture_of(material).unwrap();
            assert_eq!(crate::hud::split_blend(&name).0, blend, "{name}");
        }
        assert!(
            !hud.load_under(install.home(), "mp_crash", &ServerPath::default()),
            "same map: kept"
        );
        assert!(hud.load_under(install.home(), "mp_backlot", &ServerPath::default()));
        assert!(hud.texture_of("compass_map_mp_backlot").is_some());
        let texts = hud.fullscreen_texts(&shell);
        println!("{texts:?}");
        assert!(!texts.is_empty());
        assert!(
            texts
                .iter()
                .all(|t| !t.contains('@') && !t.contains("PLATFORM_")),
            "{texts:?}"
        );
    }
}
