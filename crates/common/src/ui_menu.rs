//! The front end's menu files, `ui_mp/*.menu` and `ui/*.menu`: the full `menuDef` / `itemDef`
//! grammar the UI module reads, as far as the stock menus use it
//! (docs/research/cod11-front-end.md). [`crate::menu`] holds the tokenizer and the item cvar test.

use crate::asset_source::{Asset, AssetSource};
use crate::game::Game;
use crate::menu::{CvarGate, Script, block, tokenize};

/// `ITEM_TYPE_*` from `menudef.h`.
pub const ITEM_TYPE_TEXT: i32 = 0;
pub const ITEM_TYPE_BUTTON: i32 = 1;
pub const ITEM_TYPE_EDITFIELD: i32 = 4;
pub const ITEM_TYPE_LISTBOX: i32 = 6;
pub const ITEM_TYPE_OWNERDRAW: i32 = 8;
pub const ITEM_TYPE_NUMERICFIELD: i32 = 9;
pub const ITEM_TYPE_SLIDER: i32 = 10;
pub const ITEM_TYPE_YESNO: i32 = 11;
pub const ITEM_TYPE_MULTI: i32 = 12;
pub const ITEM_TYPE_BIND: i32 = 13;
/// CoD2's `ITEM_TYPE_DVARENUM` (its 13), which CoD1 lacks; CoD2's types
/// past its bind (14) read as `100 +` their number.
pub const ITEM_TYPE_DVARENUM: i32 = 113;
/// CoD2's `ITEM_TYPE_DECIMALFIELD` (its 17): an edit field that shows its
/// float dvar to two places.
pub const ITEM_TYPE_DECIMALFIELD: i32 = 117;

/// `WINDOW_STYLE_*`.
pub const WINDOW_STYLE_FILLED: i32 = 1;
pub const WINDOW_STYLE_SHADER: i32 = 3;
/// The shader the item's `cvar` names (`viewmap`'s layout image).
pub const WINDOW_STYLE_CVAR_SHADER: i32 = 6;

/// `ITEM_ALIGN_*`.
pub const ITEM_ALIGN_CENTER: i32 = 1;
pub const ITEM_ALIGN_RIGHT: i32 = 2;

/// `FEEDER_*` from `ui_mp/menudef.h`.
pub const FEEDER_SERVERS: i32 = 2;
pub const FEEDER_ALLMAPS: i32 = 4;
pub const FEEDER_PLAYER_LIST: i32 = 7;
pub const FEEDER_MODS: i32 = 9;
pub const FEEDER_SERVERSTATUS: i32 = 13;
/// CoD2's `FEEDER_MUTELIST` (`ui/menudefinition.h`), the `muteplayer`
/// script menu's list.
pub const FEEDER_MUTELIST: i32 = 0x14;
/// CoD2's `FEEDER_PLAYER_PROFILES` (`ui/menudefinition.h`).
pub const FEEDER_PLAYER_PROFILES: i32 = 0x18;

/// One `columns` entry of a list box: x offset, width and the character cap.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Column {
    pub pos: f32,
    pub width: f32,
    pub max_chars: usize,
}

/// `cvarFloat "name" default min max`: a slider's range.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SliderRange {
    pub default: f32,
    pub min: f32,
    pub max: f32,
}

/// `x y w h` in the 640x480 grid.
pub type Rect = [f32; 4];

#[derive(Debug, Clone)]
pub struct UiItem {
    pub name: String,
    pub group: String,
    pub kind: i32,
    pub style: i32,
    /// Relative to the menu's rect until [`UiMenu`] places it.
    pub rect: Rect,
    pub text: String,
    pub text_scale: f32,
    pub text_align: i32,
    pub text_align_x: f32,
    pub text_align_y: f32,
    /// `textstyle` (`ITEM_TEXTSTYLE_*`, item `+0xe4` in 1.1's
    /// `ui_mp_x86.dll`): the style every text draw of the item passes.
    pub text_style: i32,
    /// `textfont` (`UI_FONT_*`, item `+0xd0` in 1.1's `ui_mp_x86.dll`): the
    /// font handle every text draw and measure of the item passes.
    pub text_font: i32,
    pub fore: [f32; 4],
    pub back: [f32; 4],
    pub border: i32,
    pub border_size: f32,
    pub border_color: [f32; 4],
    pub outline_color: [f32; 4],
    pub background: Option<String>,
    pub visible: bool,
    pub decoration: bool,
    /// Text wraps at the rect's width (`autowrapped`).
    pub autowrap: bool,
    pub cvar: Option<String>,
    pub gate: Option<CvarGate>,
    pub ownerdraw: i32,
    pub ownerdraw_flag: i32,
    pub feeder: Option<i32>,
    pub element_height: f32,
    pub columns: Vec<Column>,
    /// `cvarFloatList`: an `ITEM_TYPE_MULTI`'s labels and the values they set.
    pub float_list: Vec<(String, f32)>,
    /// `cvarStrList`: the same with string values.
    pub str_list: Vec<(String, String)>,
    /// `cvarFloat`: an `ITEM_TYPE_SLIDER`'s cvar is `cvar`, this its range.
    pub slider: Option<SliderRange>,
    /// CoD2's `dvarEnumList`: the enum dvar an `ITEM_TYPE_DVARENUM` steps
    /// its `dvar` through (item +0x2ec, `ItemParse_dvarEnumList` Mac
    /// 0x1a9bd4).
    pub enum_list: Option<String>,
    /// CoD2's `ITEM_TYPE_VALIDFILEFIELD`: an edit field that takes
    /// letters, digits, `_` and `-` only (`I_isforfilename`, Mac 0x2942c).
    pub file_name_only: bool,
    /// CoD2's `accept`: the script Enter runs in the edit field
    /// (`Item_TextField_HandleKey`, Mac 0x16ee5e).
    pub accept: Script,
    /// An edit field's `maxChars` (0: no cap) and `maxPaintChars`.
    pub max_chars: usize,
    pub max_paint_chars: usize,
    /// [`script_commands`] splits a script.
    pub action: Script,
    pub double_click: Script,
    pub mouse_enter: Script,
    pub mouse_exit: Script,
    /// `onFocus` runs when the item takes the focus, `leaveFocus` whenever
    /// any item of its menu loses it (`Menu_ClearFocus`, 0x4000fe70).
    pub on_focus: Script,
    pub leave_focus: Script,
    /// `focusSound`: the sound alias the item plays as it takes the focus.
    pub focus_sound: Option<String>,
    /// `maxCharsGotoNext`: an edit field that fills to `maxChars` steps to
    /// the next item.
    pub max_chars_goto_next: bool,
    /// CoD2's `rect` alignment: `HORIZONTAL_ALIGN_*`, `VERTICAL_ALIGN_*`
    /// (0, the default, with neither given).
    pub align: [i32; 2],
}

impl Default for UiItem {
    fn default() -> Self {
        UiItem {
            name: String::new(),
            group: String::new(),
            kind: ITEM_TYPE_TEXT,
            style: 0,
            rect: [0.0; 4],
            text: String::new(),
            text_scale: 0.55,
            text_align: 0,
            text_align_x: 0.0,
            text_align_y: 0.0,
            text_style: 0,
            text_font: 0,
            fore: [1.0; 4],
            back: [0.0; 4],
            border: 0,
            border_size: 1.0,
            border_color: [0.0; 4],
            outline_color: [0.0; 4],
            background: None,
            visible: false,
            decoration: false,
            autowrap: false,
            cvar: None,
            gate: None,
            ownerdraw: 0,
            ownerdraw_flag: 0,
            feeder: None,
            element_height: 0.0,
            columns: Vec::new(),
            float_list: Vec::new(),
            str_list: Vec::new(),
            slider: None,
            enum_list: None,
            file_name_only: false,
            accept: Script::default(),
            max_chars: 0,
            max_paint_chars: 0,
            action: Script::default(),
            double_click: Script::default(),
            mouse_enter: Script::default(),
            mouse_exit: Script::default(),
            on_focus: Script::default(),
            leave_focus: Script::default(),
            focus_sound: None,
            max_chars_goto_next: false,
            align: [0; 2],
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct UiMenu {
    pub name: String,
    pub rect: Rect,
    pub fullscreen: bool,
    pub popup: bool,
    /// `outOfBoundsClick` (0x40018620 sets `WINDOW_OOB_CLICK`, 0x20000): a
    /// click off the focused menu closes it. No stock menu sets it.
    pub out_of_bounds_click: bool,
    /// `visible`: the cgame paints only visible `hud.menu` menus.
    pub visible: bool,
    pub focus_color: [f32; 4],
    pub on_open: Script,
    pub on_close: Script,
    pub on_esc: Script,
    /// UO's `onAnyKey`: a key neither the focused item nor an `execKey` takes runs it, ahead of
    /// what the key does itself (uo ui 0x40016df5).
    pub on_any_key: Script,
    /// `execKey "c"` / `execKeyInt n`: a script per key number, which a key
    /// press runs ahead of the focus keys (`Menu_HandleKey`, 0x400136b0).
    pub exec_keys: Vec<(u8, Script)>,
    /// Rects already offset by the menu's origin.
    pub items: Vec<UiItem>,
    /// CoD2's `rect` alignment, as [`UiItem::align`].
    pub align: [i32; 2],
    /// CoD2's `blurWorld`: the world blurred behind the menu, 0 for none.
    pub blur_world: f32,
    /// The menu's own window, which `Menu_Paint` draws under its items:
    /// `style`, `forecolor`, `backcolor`, `border`, `borderSize`,
    /// `bordercolor` and `background`. Its rect is the menu's.
    pub window: UiItem,
}

/// botlib's `MAX_TOKEN`, in characters: it reads no file past a longer word.
const MAX_TOKEN: usize = 1024;

/// The file `path`'s `text` as tokens after the precompiler (`crate::menu_precomp`):
/// `#include`s inlined through `include`, conditionals resolved, every
/// macro expanded.
pub(crate) fn expand(
    path: &str,
    text: &str,
    include: &dyn Fn(&str) -> Option<String>,
) -> Vec<String> {
    let mut tokens = tokenize(&crate::menu_precomp::run(path, text, include));
    if let Some(end) = (tokens.iter()).position(|t| t.chars().nth(MAX_TOKEN).is_some()) {
        log::warn!("{path}: a word over {MAX_TOKEN} characters, the rest is not read");
        tokens.truncate(end);
    }
    tokens
}

/// Every `menuDef` in `text`. `include` reads an `#include`d file.
pub fn parse_file(text: &str, include: &dyn Fn(&str) -> Option<String>) -> Vec<UiMenu> {
    parse_menu_file(text, include).menus
}

/// What a game's UI holds; it drops the rest (cod11-front-end.md 1, cod2-fonts-menus.md 2).
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub menus: usize,
    /// Of one menu.
    pub items: usize,
}

impl Limits {
    pub const COD1: Limits = Limits {
        menus: 64,
        items: 128,
    };
    pub const UO: Limits = Limits {
        menus: 100,
        items: 192,
    };
    pub const COD2: Limits = Limits {
        menus: 128,
        items: 256,
    };

    /// The cgame's UI code holds as many as the UI's.
    pub fn of(fs: &crate::pk3::Pk3Fs) -> Limits {
        match fs.game() {
            Game::Cod2 | Game::Cod4 => Limits::COD2,
            Game::Cod1 if crate::net::protocol::install_protocol(fs).is_uo() => Limits::UO,
            Game::Cod1 => Limits::COD1,
        }
    }

    /// Adds to `menus` what it still holds of `new`.
    pub fn add(self, menus: &mut Vec<UiMenu>, new: Vec<UiMenu>) {
        let room = self.menus.saturating_sub(menus.len());
        menus.extend(new.into_iter().take(room).map(|mut m| {
            m.items.truncate(self.items);
            m
        }));
    }
}

/// A menu file: its menus and what its `assetGlobalDef` sets.
#[derive(Debug, Default)]
pub struct MenuFile {
    pub menus: Vec<UiMenu>,
    /// `itemFocusSound`, the focus sound of an item with no `focusSound`
    /// (`ui_mp_x86.dll` 0x40007fe8).
    pub item_focus_sound: Option<String>,
    /// `cursor`, the shader the UI draws at the mouse while a menu is up
    /// (`ui_mp_x86.dll` 0x40008060).
    pub cursor: Option<String>,
    /// What retail's parser would refuse: a CoD2 file's keywords its
    /// keyword tables lack, the first [`MAX_ERRORS`]. Not checked for CoD1.
    pub errors: Vec<String>,
    /// Of its text and of its words after the precompiler, in bytes.
    size: usize,
}

/// The file and each `#include` read through [`AssetSource::read`], so a
/// [`crate::pk3::Pk3Fs`] marks their paks.
impl Asset for MenuFile {
    fn find(src: &dyn AssetSource, path: &str) -> anyhow::Result<Self> {
        let read = |p: &str| src.read(p).map(|b| crate::text::latin1(&b));
        let Some(text) = read(path) else {
            anyhow::bail!("{path} not found");
        };
        Ok(parse_menu_file_in(src.game(), path, &text, &read))
    }
}

/// [`parse_file`] with the file's `assetGlobalDef` keys vcod reads.
pub fn parse_menu_file(text: &str, include: &dyn Fn(&str) -> Option<String>) -> MenuFile {
    parse_menu_file_in(Game::Cod1, "menu", text, include)
}

/// [`parse_menu_file`] in `game`'s grammar. CoD2's renames each `cvar` keyword `dvar`, gives `rect`
/// two optional alignment numbers and adds keywords vcod skips by their arguments
/// (docs/research/cod2-fonts-menus.md, section 2). CoD1's menus are held to UO's [`Limits`] here.
pub fn parse_menu_file_in(
    game: Game,
    path: &str,
    text: &str,
    include: &dyn Fn(&str) -> Option<String>,
) -> MenuFile {
    let tokens = expand(path, text, include);
    let mut file = MenuFile {
        size: text.len() + tokens.iter().map(|t| t.len() + 1).sum::<usize>(),
        ..MenuFile::default()
    };
    let limits = match game {
        Game::Cod1 => Limits::UO,
        Game::Cod2 | Game::Cod4 => Limits::COD2,
    };
    let mut i = 0;
    while i < tokens.len() {
        if tokens[i].eq_ignore_ascii_case("menuDef") {
            i += 1;
            let body = block(&tokens, &mut i);
            if file.menus.len() < limits.menus {
                let menu = parse_menu(body, game, limits.items, &mut file.errors);
                file.menus.push(menu);
            }
        } else if tokens[i].eq_ignore_ascii_case("assetGlobalDef") {
            i += 1;
            let body = block(&tokens, &mut i);
            let value = |key: &str| {
                let k = body.iter().position(|t| t.eq_ignore_ascii_case(key))?;
                body.get(k + 1).cloned()
            };
            file.item_focus_sound = value("itemFocusSound").or(file.item_focus_sound);
            file.cursor = value("cursor").or(file.cursor);
        } else {
            i += 1;
        }
    }
    file
}

/// The files read off one list, which may name a file any number of times. The longest stock list
/// names 53.
const MAX_FILES: usize = 256;

/// The text the files of one list may bring, in bytes. The longest list
/// of an install or a mod, a UO mod's, brings 538 KB.
const MAX_LIST_TEXT: usize = 16 << 20;

/// `GetMenuBuffer` (`ui_mp_x86.dll` 0x40007c30, CoD2 Mac 0x14f276) reads no larger list or game
/// type name.
const MAX_MENU_BUFFER: u64 = 0x7fff;

/// The files a menu list (`ui_mp/menus.txt`) names, as `UI_LoadMenus` (`ui_mp_x86.dll` 0x400085b0)
/// reads it: tokens up to the first bare `}`, each `loadMenu { ... }` block naming one or more,
/// others skipped (docs/research/cod11-front-end.md, section 1).
pub fn menu_list(path: &str, text: &str) -> Vec<String> {
    if text.chars().count() as u64 > MAX_MENU_BUFFER {
        log::warn!("menu file too large: {path}, max allowed is {MAX_MENU_BUFFER}");
        return Vec::new();
    }
    let tokens = expand(path, text, &|_| None);
    let mut files = Vec::new();
    let mut i = 0;
    while let Some(t) = tokens.get(i) {
        if t == "}" {
            break;
        }
        i += 1;
        if !t.eq_ignore_ascii_case("loadMenu") {
            continue;
        }
        // A `loadMenu` without its block ends the list.
        if tokens.get(i).map(String::as_str) != Some("{") {
            break;
        }
        i += 1;
        while let Some(f) = tokens.get(i) {
            i += 1;
            if f == "}" {
                break;
            }
            if files.len() == MAX_FILES {
                return files;
            }
            files.push(f.clone());
        }
    }
    files
}

/// The files of a [`menu_list`] that `find` has, up to [`MAX_LIST_TEXT`].
pub fn load_list(
    files: Vec<String>,
    find: impl Fn(&str) -> Option<MenuFile>,
) -> impl Iterator<Item = MenuFile> {
    let mut left = MAX_LIST_TEXT;
    let read = files.into_iter().map_while(move |path| {
        if left == 0 {
            log::warn!("{path}: not read, the menus before it pass {MAX_LIST_TEXT} bytes");
            return None;
        }
        let file = find(&path);
        match &file {
            Some(f) => left = left.saturating_sub(f.size),
            // Stock lists name files no pak ships; `UI_ParseMenuInternal` (Mac 0x1acac4) skips one
            // without a warning.
            None => log::trace!("ui: no {path}, skipped"),
        }
        Some(file)
    });
    read.flatten()
}

/// A game type the UI lists: its script's name (`dm`, the key a server's
/// `gametype` is matched against) and the localization reference its
/// `<script>.txt` names (`DM_DEATHMATCH`), or the script's name without one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameType {
    pub script: String,
    pub name: String,
}

/// `UI_LoadGameTypes` (`ui_mp_x86.dll` 0x4000cf80; docs/research/cod11-front-end.md, "The game type
/// filter"): every `maps/mp/gametypes/*.gsc` whose name does not start with `_`, at most 31, named
/// by the first token of its `.txt`, in [`crate::pk3::Pk3Fs::file_list`]'s order.
pub fn game_types(fs: &crate::pk3::Pk3Fs) -> Vec<GameType> {
    const DIR: &str = "maps/mp/gametypes/";
    const MAX: usize = 31;
    let mut out = Vec::new();
    for path in fs.file_list(DIR, ".gsc") {
        let name = &path[DIR.len()..];
        let script = &name[..name.len() - ".gsc".len()];
        if script.starts_with('_') {
            continue;
        }
        if out.len() == MAX {
            log::warn!("Too many game type scripts found! Only loading the first {MAX}");
            break;
        }
        let txt = format!("{DIR}{script}.txt");
        let name = fs
            .read_limited(&txt, MAX_MENU_BUFFER)
            .and_then(|b| tokenize(&crate::text::latin1(&b)).into_iter().next())
            .unwrap_or_else(|| {
                log::warn!("menu file not found: {txt}, using default");
                script.to_string()
            });
        out.push(GameType {
            script: script.to_string(),
            name,
        });
    }
    if out.is_empty() {
        log::warn!("No game type scripts found in maps/mp/gametypes folder");
    }
    out
}

/// `cl_language`'s names by index (CoDMP.exe table at 0x571b30, read through
/// UI syscall 2 at 0x4a9a00; an index past the table reads `english`).
const LANGUAGES: [&str; 14] = [
    "english",
    "french",
    "german",
    "italian",
    "spanish",
    "british",
    "russian",
    "polish",
    "korean",
    "taiwanese",
    "japanese",
    "chinese",
    "thai",
    "leet",
];

/// The path the UI tries before a menu file's own, `<dir>/<language>/<file>` (`ui_mp_x86.dll`
/// 0x400084f7..0x40008566 for a list's files, 0x400083d6 for a script menu). `None` for English,
/// language 0 (docs/research/cod11-front-end.md, section 1).
pub fn localized_menu_path(path: &str, cl_language: &str) -> Option<String> {
    let index = crate::text::atoi_msvc(cl_language);
    if index == 0 {
        return None;
    }
    let language = language_name(index);
    let split = path.rfind('/').map_or(0, |i| i + 1);
    let (dir, file) = path.split_at(split);
    Some(format!("{dir}{language}/{file}"))
}

/// The language a `cl_language` names, English without one: the folder of
/// its strings ([`crate::localize::Localized::load`]).
pub fn language_of(cl_language: &str) -> &'static str {
    language_name(crate::text::atoi_msvc(cl_language))
}

/// The language `cl_language`'s index names: [`LANGUAGES`], English past
/// the table.
fn language_name(index: i32) -> &'static str {
    usize::try_from(index)
        .ok()
        .and_then(|i| LANGUAGES.get(i))
        .unwrap_or(&LANGUAGES[0])
}

/// The language check (CoDMP.exe 0x4a9b10, 0x4a9d00; front-end doc 1): how many languages a
/// `localized_<language>_*` pak carries, and the `cl_language` it forces when the chosen one's
/// strings do not load: the first in table order whose do, else English. `None` keeps the value.
pub fn check_language(fs: &crate::pk3::Pk3Fs, cl_language: &str) -> (usize, Option<String>) {
    let flagged: Vec<usize> = (0..LANGUAGES.len())
        .filter(|&i| {
            fs.paks().any(|p| {
                p.localized
                    && p.name.len() > "localized_".len()
                    && p.name["localized_".len()..]
                        .split('_')
                        .next()
                        .is_some_and(|l| l.eq_ignore_ascii_case(LANGUAGES[i]))
            })
        })
        .collect();
    let loads = |name: &str| {
        !fs.file_list(&format!("localizedstrings/{name}"), ".str")
            .is_empty()
    };
    if loads(language_of(cl_language)) {
        return (flagged.len(), None);
    }
    let pick = flagged
        .iter()
        .find(|&&i| loads(LANGUAGES[i]))
        .copied()
        .unwrap_or(0);
    (flagged.len(), Some(pick.to_string()))
}

/// `listBoxDef_t`'s `columnInfo` slots: a larger `columns` count is cut to
/// this (Q3's `MAX_LB_COLUMNS`; CoD4's `listBoxDef_s` holds 16, cod4-hud.md).
const MAX_LB_COLUMNS: usize = 16;

/// `multiDef_t`'s entries: what a `cvarStrList` or `cvarFloatList` holds (cod11-front-end.md 3).
const MAX_MULTI: usize = 32;

/// The column count a `columns` token gives, cut to [`MAX_LB_COLUMNS`].
fn column_count(t: Option<&String>) -> usize {
    (num(t) as usize).min(MAX_LB_COLUMNS)
}

/// Q3's `atof`/`atoi` plus the `0x` hex `menudef.h` uses for flags.
fn num(t: Option<&String>) -> f32 {
    let Some(t) = t else { return 0.0 };
    if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        return i64::from_str_radix(hex, 16).unwrap_or(0) as f32;
    }
    t.parse().unwrap_or(0.0)
}

fn nums<const N: usize>(tokens: &[String], i: usize) -> [f32; N] {
    std::array::from_fn(|k| num(tokens.get(i + 1 + k)))
}

/// CoD2's `rect`: four numbers, then up to two alignment integers on the
/// same line. The tokens carry no lines, but no keyword is a number.
fn rect_align(tokens: &[String], i: usize, align: &mut [i32; 2]) -> usize {
    let mut n = 0;
    while n < 2 {
        match tokens.get(i + 5 + n).and_then(|t| t.parse::<i32>().ok()) {
            Some(v) => align[n] = v,
            None => break,
        }
        n += 1;
    }
    5 + n
}

/// The errors a file keeps. A stock file has none.
const MAX_ERRORS: usize = 256;

/// Notes a keyword the tables lack, both names cut to a line's length.
fn unknown_keyword(errors: &mut Vec<String>, owner: &str, kind: &str, word: &str) {
    if errors.len() < MAX_ERRORS {
        errors.push(format!("{owner:.64}: unknown {kind} keyword {word:.64}"));
    }
}

fn parse_menu(body: &[String], game: Game, max_items: usize, errors: &mut Vec<String>) -> UiMenu {
    let cod2 = game == Game::Cod2;
    let mut menu = UiMenu {
        focus_color: [1.0; 4],
        ..UiMenu::default()
    };
    let mut i = 0;
    while i < body.len() {
        let key = body[i].to_ascii_lowercase();
        if cod2 && key != "{" && cod2::menu_arity(&key).is_none() {
            unknown_keyword(errors, &menu.name, "menu", &body[i]);
        }
        match key.as_str() {
            "name" => {
                menu.name = body.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            "rect" => {
                menu.rect = nums::<4>(body, i);
                i += if cod2 {
                    rect_align(body, i, &mut menu.align)
                } else {
                    5
                };
            }
            "blurworld" if cod2 => {
                menu.blur_world = num(body.get(i + 1));
                i += 2;
            }
            "fullscreen" => {
                menu.fullscreen = num(body.get(i + 1)) != 0.0;
                i += 2;
            }
            "popup" => {
                menu.popup = true;
                i += 1;
            }
            "outofboundsclick" => {
                menu.out_of_bounds_click = true;
                i += 1;
            }
            "visible" => {
                menu.visible = num(body.get(i + 1)) != 0.0;
                i += 2;
            }
            "focuscolor" => {
                menu.focus_color = nums::<4>(body, i);
                i += 5;
            }
            "forecolor" | "backcolor" | "bordercolor" => {
                let c = nums::<4>(body, i);
                match key.as_str() {
                    "forecolor" => menu.window.fore = c,
                    "backcolor" => menu.window.back = c,
                    _ => menu.window.border_color = c,
                }
                i += 5;
            }
            "style" | "border" | "bordersize" | "background" => {
                let w = &mut menu.window;
                let arg = body.get(i + 1);
                match key.as_str() {
                    "style" => w.style = num(arg) as i32,
                    "border" => w.border = num(arg) as i32,
                    "bordersize" => w.border_size = num(arg),
                    _ => w.background = arg.cloned(),
                }
                i += 2;
            }
            "onopen" | "onclose" | "onesc" => {
                i += 1;
                let script = Script::of(block(body, &mut i));
                match key.as_str() {
                    "onopen" => menu.on_open = script,
                    "onclose" => menu.on_close = script,
                    _ => menu.on_esc = script,
                }
            }
            "onanykey" if !cod2 => {
                i += 1;
                menu.on_any_key = Script::of(block(body, &mut i));
            }
            "itemdef" => {
                i += 1;
                let item = block(body, &mut i);
                if menu.items.len() < max_items {
                    menu.items.push(parse_item(item, game, errors));
                }
            }
            // `MenuParse_execKey` (0x40018780) keys on the string's first
            // byte, `execKeyInt` (0x400187c0) on the number.
            "execkey" | "execkeyint" => {
                let arg = body.get(i + 1).cloned().unwrap_or_default();
                let n = if key == "execkey" {
                    arg.bytes().next().unwrap_or(0)
                } else {
                    num(Some(&arg)) as u8
                };
                i += 2;
                let script = Script::of(block(body, &mut i));
                if n != 0 {
                    menu.exec_keys.retain(|(k, _)| *k != n);
                    menu.exec_keys.push((n, script));
                }
            }
            // Any other block is skipped whole.
            "{" => {
                block(body, &mut i);
            }
            _ if cod2 => cod2::skip(body, &mut i, cod2::menu_arity(&key)),
            _ => i += 1,
        }
    }
    // `Menu_PostParse` (0x4000fe30): a fullscreen menu's own rect is dropped.
    if menu.fullscreen {
        menu.rect = [0.0, 0.0, 640.0, 480.0];
    }
    let [x, y, ..] = menu.rect;
    let base = menu.window.border_inset();
    for item in &mut menu.items {
        let b = base + item.border_inset();
        item.rect[0] += x + b;
        item.rect[1] += y + b;
    }
    menu
}

impl UiItem {
    /// What a border moves a window's contents by: its size, 0 without one
    /// (`Item_SetScreenCoords`, cod11-front-end.md 20.10).
    pub fn border_inset(&self) -> f32 {
        if self.border != 0 {
            self.border_size
        } else {
            0.0
        }
    }
}

fn parse_item(tokens: &[String], game: Game, errors: &mut Vec<String>) -> UiItem {
    let cod2 = game == Game::Cod2;
    let mut item = UiItem::default();
    let mut cvar_test: Option<String> = None;
    let mut show: Option<(bool, Script)> = None;
    let mut i = 0;
    let s = |i: usize| tokens.get(i + 1).cloned().unwrap_or_default();
    while i < tokens.len() {
        let key = tokens[i].to_ascii_lowercase();
        if cod2 && key != "{" && cod2::item_arity(&key).is_none() {
            unknown_keyword(errors, &item.name, "menu item", &tokens[i]);
        }
        let mut skip = 2;
        match key.as_str() {
            "name" => item.name = s(i),
            "group" => item.group = s(i),
            "type" => {
                item.kind = num(tokens.get(i + 1)) as i32;
                if cod2 {
                    // `ITEM_TYPE_VALIDFILEFIELD` (16): an edit field that
                    // takes `I_isforfilename`'s characters only.
                    item.file_name_only = item.kind == 16;
                    item.kind = cod2::item_type(item.kind);
                }
            }
            "style" => item.style = num(tokens.get(i + 1)) as i32,
            "rect" => {
                item.rect = nums::<4>(tokens, i);
                skip = if cod2 {
                    rect_align(tokens, i, &mut item.align)
                } else {
                    5
                };
            }
            // `ItemParse_origin`: shifts the rect parsed so far; a `rect`
            // after it starts over.
            "origin" => {
                let [x, y] = nums::<2>(tokens, i);
                item.rect[0] += x;
                item.rect[1] += y;
                skip = 3;
            }
            "text" => item.text = s(i),
            "textscale" => item.text_scale = num(tokens.get(i + 1)),
            "textalign" => item.text_align = num(tokens.get(i + 1)) as i32,
            "textalignx" => item.text_align_x = num(tokens.get(i + 1)),
            "textaligny" => item.text_align_y = num(tokens.get(i + 1)),
            "textstyle" => item.text_style = num(tokens.get(i + 1)) as i32,
            "textfont" => item.text_font = num(tokens.get(i + 1)) as i32,
            "forecolor" | "backcolor" | "bordercolor" | "outlinecolor" => {
                let c = nums::<4>(tokens, i);
                match key.as_str() {
                    "forecolor" => item.fore = c,
                    "backcolor" => item.back = c,
                    "bordercolor" => item.border_color = c,
                    _ => item.outline_color = c,
                }
                skip = 5;
            }
            "border" => item.border = num(tokens.get(i + 1)) as i32,
            "bordersize" => item.border_size = num(tokens.get(i + 1)),
            "background" => item.background = Some(s(i)),
            "visible" => item.visible = num(tokens.get(i + 1)) != 0.0,
            "decoration" => {
                item.decoration = true;
                skip = 1;
            }
            "autowrapped" => {
                item.autowrap = true;
                skip = 1;
            }
            "cvar" | "dvar" => item.cvar = Some(s(i)),
            "cvartest" | "dvartest" => cvar_test = Some(s(i)),
            "showcvar" | "hidecvar" | "showdvar" | "hidedvar" => {
                let shown = key.starts_with("show");
                i += 1;
                show = Some((shown, Script::of(block(tokens, &mut i))));
                continue;
            }
            "ownerdraw" => {
                item.ownerdraw = num(tokens.get(i + 1)) as i32;
                // An ownerdraw is its own item type (`ITEM_TYPE_OWNERDRAW`).
                item.kind = ITEM_TYPE_OWNERDRAW;
            }
            "ownerdrawflag" => item.ownerdraw_flag |= num(tokens.get(i + 1)) as i32,
            "feeder" => item.feeder = Some(num(tokens.get(i + 1)) as i32),
            "elementheight" => item.element_height = num(tokens.get(i + 1)),
            "columns" => {
                let n = column_count(tokens.get(i + 1));
                item.columns = (0..n)
                    .map(|c| {
                        let at = i + 2 + c * 3;
                        Column {
                            pos: num(tokens.get(at)),
                            width: num(tokens.get(at + 1)),
                            max_chars: num(tokens.get(at + 2)) as usize,
                        }
                    })
                    .collect();
                skip = 2 + n * 3;
            }
            "action" | "doubleclick" | "mouseenter" | "mouseexit" | "onfocus" | "leavefocus"
            | "accept" => {
                i += 1;
                let script = Script::of(block(tokens, &mut i));
                match key.as_str() {
                    "action" => item.action = script,
                    "accept" => item.accept = script,
                    "doubleclick" => item.double_click = script,
                    "mouseenter" => item.mouse_enter = script,
                    "onfocus" => item.on_focus = script,
                    "leavefocus" => item.leave_focus = script,
                    _ => item.mouse_exit = script,
                }
                continue;
            }
            "cvarfloat" | "dvarfloat" => {
                item.cvar = Some(s(i));
                let [default, min, max] = std::array::from_fn(|k| num(tokens.get(i + 2 + k)));
                item.slider = Some(SliderRange { default, min, max });
                skip = 5;
            }
            "focussound" => item.focus_sound = Some(s(i)),
            "dvarenumlist" => item.enum_list = Some(s(i)),
            // 0x40017b10 sets the edit data's `+0x14`.
            "maxcharsgotonext" => {
                item.max_chars_goto_next = true;
                skip = 1;
            }
            "maxchars" => item.max_chars = num(tokens.get(i + 1)) as usize,
            "maxpaintchars" => item.max_paint_chars = num(tokens.get(i + 1)) as usize,
            "cvarstrlist" | "dvarstrlist" => {
                i += 1;
                // The stock lists separate their entries with commas.
                let words: Vec<&String> = block(tokens, &mut i)
                    .iter()
                    .filter(|t| t.as_str() != ",")
                    .collect();
                item.str_list = words
                    .chunks(2)
                    .take(MAX_MULTI)
                    .map(|p| {
                        (
                            p[0].clone(),
                            p.get(1).map_or(String::new(), |v| v.to_string()),
                        )
                    })
                    .collect();
                continue;
            }
            "cvarfloatlist" | "dvarfloatlist" => {
                i += 1;
                item.float_list = block(tokens, &mut i)
                    .chunks(2)
                    .take(MAX_MULTI)
                    .map(|p| (p[0].clone(), num(p.get(1))))
                    .collect();
                continue;
            }
            "{" => {
                // An unhandled key's block.
                block(tokens, &mut i);
                continue;
            }
            _ if cod2 => {
                cod2::skip(tokens, &mut i, cod2::item_arity(&key));
                continue;
            }
            _ => skip = 1,
        }
        i += skip;
    }
    if let (Some(cvar), Some((show, values))) = (cvar_test, show) {
        item.gate = Some(CvarGate {
            cvar,
            show,
            values: Script::of(values.words().filter(|v| *v != ";")),
        });
    }
    item
}

/// CoD2's menu grammar: the keyword tables (`itemParseKeywords` and
/// `menuParseKeywords`, CoD2MP Mac 1.3 0x34c8a0 and 0x34cbc0) with what
/// each keyword reads after it.
mod cod2 {
    use crate::menu::block;

    #[derive(Clone, Copy)]
    pub(super) enum Arity {
        /// That many tokens.
        Args(usize),
        /// A `{ }` script or list.
        Block,
        /// One token, then a block (`execKey`).
        ArgBlock,
        /// `rect`: four numbers and up to two alignments.
        Rect,
        /// `columns n` and three numbers per column.
        Columns,
    }
    use Arity::*;

    /// Item keywords, lowercased, in the table's order.
    const ITEM: [(&str, Arity); 65] = [
        ("name", Args(1)),
        ("text", Args(1)),
        ("textfile", Args(1)),
        ("textsavegame", Args(0)),
        ("group", Args(1)),
        ("rect", Rect),
        ("origin", Args(2)),
        ("style", Args(1)),
        ("decoration", Args(0)),
        ("notselectable", Args(0)),
        ("noscrollbars", Args(0)),
        ("wrapped", Args(0)),
        ("autowrapped", Args(0)),
        ("horizontalscroll", Args(0)),
        ("type", Args(1)),
        ("elementwidth", Args(1)),
        ("elementheight", Args(1)),
        ("feeder", Args(1)),
        ("elementtype", Args(1)),
        ("columns", Columns),
        ("border", Args(1)),
        ("bordersize", Args(1)),
        ("visible", Args(1)),
        ("ownerdraw", Args(1)),
        ("align", Args(1)),
        ("textalign", Args(1)),
        ("textalignx", Args(1)),
        ("textaligny", Args(1)),
        ("textscale", Args(1)),
        ("textstyle", Args(1)),
        ("textfont", Args(1)),
        ("backcolor", Args(4)),
        ("forecolor", Args(4)),
        ("bordercolor", Args(4)),
        ("outlinecolor", Args(4)),
        ("background", Args(1)),
        ("onfocus", Block),
        ("leavefocus", Block),
        ("mouseenter", Block),
        ("mouseexit", Block),
        ("mouseentertext", Block),
        ("mouseexittext", Block),
        ("action", Block),
        ("accept", Block),
        ("special", Args(1)),
        ("dvar", Args(1)),
        ("maxchars", Args(1)),
        ("maxcharsgotonext", Args(0)),
        ("maxpaintchars", Args(1)),
        ("focussound", Args(1)),
        ("dvarfloat", Args(4)),
        ("dvarstrlist", Block),
        ("dvarfloatlist", Block),
        ("dvarenumlist", Args(1)),
        ("ownerdrawflag", Args(1)),
        ("enabledvar", Block),
        ("dvartest", Args(1)),
        ("disabledvar", Block),
        ("showdvar", Block),
        ("hidedvar", Block),
        ("focusdvar", Block),
        ("cinematic", Args(1)),
        ("doubleclick", Block),
        ("execkey", ArgBlock),
        ("execkeyint", ArgBlock),
    ];

    /// Menu keywords, lowercased, in the table's order.
    const MENU: [(&str, Arity); 32] = [
        ("name", Args(1)),
        ("fullscreen", Args(1)),
        ("rect", Rect),
        ("style", Args(1)),
        ("visible", Args(1)),
        ("onopen", Block),
        ("onclose", Block),
        ("onesc", Block),
        ("border", Args(1)),
        ("bordersize", Args(1)),
        ("backcolor", Args(4)),
        ("forecolor", Args(4)),
        ("bordercolor", Args(4)),
        ("focuscolor", Args(4)),
        ("disablecolor", Args(4)),
        ("outlinecolor", Args(4)),
        ("background", Args(1)),
        ("ownerdraw", Args(1)),
        ("ownerdrawflag", Args(1)),
        ("outofboundsclick", Args(0)),
        ("soundloop", Args(1)),
        ("itemdef", Block),
        ("cinematic", Args(1)),
        ("popup", Args(0)),
        ("fadeclamp", Args(1)),
        ("fadecycle", Args(1)),
        ("fadeamount", Args(1)),
        ("fadeinamount", Args(1)),
        ("execkey", ArgBlock),
        ("execkeyint", ArgBlock),
        ("blurworld", Args(1)),
        ("legacysplitscreenscale", Args(0)),
    ];

    fn find(table: &[(&str, Arity)], key: &str) -> Option<Arity> {
        table.iter().find(|(k, _)| *k == key).map(|&(_, a)| a)
    }

    pub(super) fn item_arity(key: &str) -> Option<Arity> {
        find(&ITEM, key)
    }

    pub(super) fn menu_arity(key: &str) -> Option<Arity> {
        find(&MENU, key)
    }

    /// Steps `*i` past the keyword at it and what it reads; an unknown
    /// keyword (`None`, already reported) past itself alone.
    pub(super) fn skip(tokens: &[String], i: &mut usize, arity: Option<Arity>) {
        *i += 1;
        match arity {
            None => {}
            Some(Args(n)) => *i += n,
            Some(Block) => {
                block(tokens, i);
            }
            Some(ArgBlock) => {
                *i += 1;
                block(tokens, i);
            }
            Some(Rect) => *i += super::rect_align(tokens, *i - 1, &mut [0; 2]) - 1,
            Some(Columns) => {
                let n = super::column_count(tokens.get(*i));
                *i += 1 + n * 3;
            }
        }
    }

    /// CoD2's `ITEM_TYPE_*` onto vcod's: 0..12 are CoD1's, the bind (14) CoD1's 13, the file name
    /// field (16) an edit field ([`super::UiItem::file_name_only`]), the upper-case field (18)
    /// CoD1's 15, the rest `100 +` their number.
    pub(super) fn item_type(t: i32) -> i32 {
        match t {
            0..=12 => t,
            14 => super::ITEM_TYPE_BIND,
            16 => super::ITEM_TYPE_EDITFIELD,
            18 => 15,
            _ => t.saturating_add(100),
        }
    }
}

/// Splits on `;`, and before any known command word: retail splits by each command's argument
/// count, so a missing `;` is fine there.
pub fn script_commands(script: &Script) -> Vec<Vec<String>> {
    let mut out: Vec<Vec<String>> = Vec::new();
    let mut cur: Vec<String> = Vec::new();
    for t in script.words() {
        if t == ";" {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            continue;
        }
        if !cur.is_empty() && is_command(t) && args_done(&cur) {
            out.push(std::mem::take(&mut cur));
        }
        match cod1_command(t) {
            Some(c) if cur.is_empty() => cur.push(c.to_string()),
            _ => cur.push(t.to_string()),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// CoD2's renamed script commands (`commandList`, CoD2MP Mac 1.3
/// 0x34b260) as CoD1's, so one runner serves both.
fn cod1_command(t: &str) -> Option<&'static str> {
    Some(match t.to_ascii_lowercase().as_str() {
        "setdvar" => "setcvar",
        "execondvarintvalue" => "execoncvarintvalue",
        "execondvarfloatvalue" => "execoncvarfloatvalue",
        _ => return None,
    })
}

/// The script command words the stock front-end menus use.
fn is_command(t: &str) -> bool {
    cod1_command(t).is_some()
        || matches!(
            t.to_ascii_lowercase().as_str(),
            "play"
                | "open"
                | "close"
                | "show"
                | "hide"
                | "exec"
                | "setcvar"
                | "uiscript"
                | "ingameclose"
                | "setitemcolor"
                | "setfocus"
                | "fadein"
                | "fadeout"
                | "execoncvarintvalue"
                | "execoncvarfloatvalue"
                | "scriptmenuresponse"
        )
}

/// Whether `cur` has all the arguments its command word takes, so the next
/// command word starts a new command rather than being an argument.
fn args_done(cur: &[String]) -> bool {
    let want = match cur[0].to_ascii_lowercase().as_str() {
        "setcvar" => 2,
        "setitemcolor" => 6,
        "execoncvarintvalue" | "execoncvarfloatvalue" => 3,
        _ => 1,
    };
    cur.len() > want
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::latin1;

    const MENU: &str = r#"
#define FOCUS .98 .96 .39 1
#define ITEM_TEXTSTYLE_SHADOWEDMORE 6
{
  \\ Server Join \\
  menuDef {
    name "main"
    rect 10 20 640 480
    focusColor FOCUS
    onESC { uiScript closeJoin
      close joinserver ; open main }
    style 1 backcolor .1 .15 .1 1 border 1 borderSize 2 bordercolor .5 .5 .5 .5
    #include "bg.menu"
    itemDef {
      name play
      text "@MENU_JOIN_GAME"
      type 1
      rect 385 190 250 15
      border 1
      borderSize 3
      textscale .4
      textaligny 14
      textstyle ITEM_TEXTSTYLE_SHADOWEDMORE
      textfont 2
      forecolor .9 .9 .9 .9
      visible 1
      action { play "mouse_click"; close main ; open joinserver }
      cvarTest "cl_ingame"
      showCVar { "0" }
    }
    itemDef {
      name serverlist
      type 6
      rect 19 145 600 302
      elementheight 15
      feeder 0x02
      columns 2  2 20 20  21 40 40
      cvarFloatList { "@MENU_56K" 4000 }
      doubleClick { uiScript JoinServer }
      visible 1
    }
  }
}
"#;

    fn parse(text: &str) -> Vec<UiMenu> {
        parse_file(text, &|p| {
            (p == "bg.menu").then(|| {
                "itemDef { name main_back_top style 3 rect 0 0 640 320 background \"ui_mp/assets/main_back_top_mp.tga\" visible 1 decoration }".to_string()
            })
        })
    }

    #[test]
    fn parses_layout_scripts_and_includes() {
        let menus = parse(MENU);
        assert_eq!(menus.len(), 1);
        let m = &menus[0];
        assert_eq!(m.name, "main");
        assert_eq!(m.focus_color, [0.98, 0.96, 0.39, 1.0]);
        let w = &m.window;
        assert_eq!((w.style, w.border, w.border_size), (1, 1, 2.0));
        assert_eq!((w.back, w.border_color), ([0.1, 0.15, 0.1, 1.0], [0.5; 4]));
        assert_eq!(m.items.len(), 3);
        let bg = &m.items[0];
        assert_eq!(bg.style, WINDOW_STYLE_SHADER);
        assert!(bg.decoration);
        // the menu's border moves an item by 2, its own by its size
        assert_eq!(bg.rect, [12.0, 22.0, 640.0, 320.0]);
        let play = &m.items[1];
        assert_eq!(play.kind, ITEM_TYPE_BUTTON);
        assert_eq!(play.rect, [400.0, 215.0, 250.0, 15.0]);
        assert_eq!(play.fore, [0.9, 0.9, 0.9, 0.9]);
        assert_eq!((play.text_align_y, play.text_style), (14.0, 6));
        assert_eq!((play.text_font, m.items[2].text_font), (2, 0));
        let gate = play.gate.as_ref().unwrap();
        assert_eq!((gate.cvar.as_str(), gate.show), ("cl_ingame", true));
        assert_eq!(
            script_commands(&play.action),
            vec![
                vec!["play", "mouse_click"],
                vec!["close", "main"],
                vec!["open", "joinserver"]
            ]
        );
        let list = &m.items[2];
        assert_eq!(list.feeder, Some(FEEDER_SERVERS));
        assert_eq!(list.columns.len(), 2);
        assert_eq!(list.columns[1].pos, 21.0);
        assert_eq!(list.columns[1].max_chars, 40);
        assert_eq!(list.float_list, vec![("@MENU_56K".to_string(), 4000.0)]);
        assert!(list.visible);
    }

    #[test]
    fn exec_keys_and_focus_scripts_parse() {
        let menus = parse(
            r#"{ menuDef { name m outOfBoundsClick
                execKey "q" { close m }
                execKeyInt 9 { open x }
                execKey "q" { open y }
                itemDef { name a onFocus { play "mouse_over" } leaveFocus { hide b }
                  focusSound "sound/misc/menu2.wav" visible 1 }
            } }"#,
        );
        let m = &menus[0];
        assert!(m.out_of_bounds_click);
        let keys: Vec<(u8, Vec<Vec<String>>)> = (m.exec_keys.iter())
            .map(|(k, s)| (*k, script_commands(s)))
            .collect();
        let cmd = |a: &str, b: &str| vec![vec![a.to_string(), b.to_string()]];
        assert_eq!(keys, vec![(9, cmd("open", "x")), (b'q', cmd("open", "y"))]);
        let a = &m.items[0];
        assert_eq!(script_commands(&a.on_focus), cmd("play", "mouse_over"));
        assert_eq!(script_commands(&a.leave_focus), cmd("hide", "b"));
        assert_eq!(a.focus_sound.as_deref(), Some("sound/misc/menu2.wav"));
        assert!(a.visible);
    }

    #[test]
    fn item_focus_sound_cursor_and_max_chars_goto_next_parse() {
        let file = parse_menu_file(
            r#"{ assetGlobalDef { font "fonts/normalFont" 16 itemFocusSound "mouse_over"
                cursor "ui/assets/3_cursor3" }
                menuDef { name m itemDef { name a maxchars 4 maxCharsGotoNext visible 1 } } }"#,
            &|_| None,
        );
        assert_eq!(file.item_focus_sound.as_deref(), Some("mouse_over"));
        assert_eq!(file.cursor.as_deref(), Some("ui/assets/3_cursor3"));
        let a = &file.menus[0].items[0];
        assert!(a.max_chars_goto_next && a.visible);
        assert_eq!(a.max_chars, 4);
    }

    #[test]
    fn cod2_reads_dvar_keywords_onto_the_cvar_fields() {
        let text = r#"{ menuDef { name m rect 0 0 640 480 4 4 blurWorld 2.5 fadeClamp 1
            soundLoop "music_mainmenu_mp" legacySplitScreenScale
            itemDef { name a type 14 rect 10 20 30 40 2 1 textfont 1 textstyle 3
              dvar "r_gamma" dvarTest "ui_x" showDvar { "1" ; "2" }
              enableDvar { "3" } elementtype 0 elementwidth 5 columns 1 2 190 25
              dvarFloatList { "@MENU_YES" 1 "@MENU_NO" 0 } special 0
              action { setdvar ui_x 1; execOnDvarIntValue ui_x 1 "quit" } visible 1 }
            itemDef { name b type 13 cvar "x" dvarEnumList "r_mode" } } }"#;
        let file = parse_menu_file_in(Game::Cod2, "t.menu", text, &|_| None);
        let m = &file.menus[0];
        assert_eq!(
            (m.rect, m.align, m.blur_world),
            ([0.0, 0.0, 640.0, 480.0], [4, 4], 2.5)
        );
        let a = &m.items[0];
        assert_eq!(a.kind, ITEM_TYPE_BIND);
        assert_eq!((a.rect, a.align), ([10.0, 20.0, 30.0, 40.0], [2, 1]));
        assert_eq!(a.cvar.as_deref(), Some("r_gamma"));
        let gate = a.gate.as_ref().unwrap();
        assert_eq!((gate.cvar.as_str(), gate.show), ("ui_x", true));
        assert_eq!(gate.values, Script::of(["1", "2"]));
        assert_eq!(a.float_list.len(), 2);
        assert!(a.visible);
        assert_eq!(
            script_commands(&a.action),
            vec![
                vec!["setcvar", "ui_x", "1"],
                vec!["execoncvarintvalue", "ui_x", "1", "quit"]
            ]
        );
        assert_eq!(m.items[1].kind, ITEM_TYPE_DVARENUM);
        assert_eq!(m.items[1].enum_list.as_deref(), Some("r_mode"));
        // `cvar` is CoD1's; CoD2's table has only `dvar`.
        assert_eq!(file.errors, ["b: unknown menu item keyword cvar"]);
        // CoD1's grammar takes the alignments as stray tokens and checks nothing.
        let cod1 = parse_menu_file(text, &|_| None);
        assert!(cod1.errors.is_empty());
        assert_eq!(cod1.menus[0].align, [0, 0]);
    }

    #[test]
    fn stock_cod2_menus_parse_without_errors() {
        use crate::asset_source::AssetSource;
        let Some(fs) = crate::testing::cod2_fs() else {
            return;
        };
        let read = |p: &str| fs.read(p).map(|b| latin1(&b));
        let mut files: Vec<String> = ["ui_mp/menus.txt", "ui_mp/ingame.txt", "ui_mp/hud.txt"]
            .iter()
            .flat_map(|l| menu_list(l, &read(l).unwrap_or_else(|| panic!("{l} missing"))))
            .collect();
        let listed = files.len();
        // The rest; `button_mainmenu.menu` and kin are `#include` pieces.
        files.extend(fs.list("ui_mp", ".menu"));
        let (mut menus, mut errors) = (0, Vec::new());
        for (n, path) in files.iter().enumerate() {
            // `menus.txt` names files the iwds lack, as CoD1's does.
            let Some(text) = read(path) else { continue };
            let file = parse_menu_file_in(Game::Cod2, path, &text, &read);
            assert!(n >= listed || !file.menus.is_empty(), "{path}: no menuDef");
            menus += file.menus.len();
            errors.extend(file.errors.into_iter().map(|e| format!("{path}: {e}")));
        }
        assert!(errors.is_empty(), "{errors:#?}");
        assert!(menus >= 60, "{menus} menus in {} files", files.len());
        let main = parse_menu_file_in(
            Game::Cod2,
            "main.menu",
            &read("ui_mp/main.menu").unwrap(),
            &read,
        );
        let resume = (main.menus.iter())
            .flat_map(|m| &m.items)
            .find(|i| i.name == "resume" && i.gate.is_some())
            .expect("main.menu's resume item and its cl_ingame gate");
        assert_eq!(resume.gate.as_ref().unwrap().cvar, "cl_ingame");
    }

    #[test]
    fn a_missing_semicolon_still_splits_commands() {
        let m = &parse(MENU)[0];
        assert_eq!(
            script_commands(&m.on_esc),
            vec![
                vec!["uiScript", "closeJoin"],
                vec!["close", "joinserver"],
                vec!["open", "main"]
            ]
        );
    }

    #[test]
    fn stock_front_end_menus_parse() {
        let Some(fs) = crate::testing::game_fs_11() else {
            return;
        };
        let read = |p: &str| fs.read(p).map(|b| latin1(&b));
        let main = parse_file(&read("ui_mp/main.menu").unwrap(), &read);
        let m = main.iter().find(|m| m.name == "main").unwrap();
        // menu_background.menu's two backdrop halves come first.
        assert_eq!(
            m.items[0].background.as_deref(),
            Some("ui_mp/assets/main_back_top_mp.tga")
        );
        let join = m
            .items
            .iter()
            .find(|i| i.text == "@MENU_JOIN_GAME")
            .unwrap();
        assert!(
            script_commands(&join.action)
                .iter()
                .any(|c| c == &["open", "joinserver"])
        );
        let js = parse_file(&read("ui_mp/joinserver.menu").unwrap(), &read);
        let list = js[0]
            .items
            .iter()
            .find(|i| i.feeder == Some(FEEDER_SERVERS))
            .unwrap();
        assert_eq!(list.columns.len(), 6);
        assert_eq!(list.element_height, 15.0);
        assert_eq!(
            script_commands(&list.double_click),
            vec![vec!["uiScript", "JoinServer"]]
        );
        let quit = parse_file(&read("ui/quit.menu").unwrap(), &read);
        let yes = quit[0].items.iter().find(|i| i.name == "yes").unwrap();
        assert!(
            script_commands(&yes.action)
                .iter()
                .any(|c| c == &["uiScript", "quit"])
        );
        // Popups place their items inside their own rect, past both borders.
        assert_eq!(yes.rect[0], 204.0 + 44.0 + 2.0);
        // the file says `rect 1 0`, but a fullscreen menu sits at 0 0
        assert_eq!((js[0].fullscreen, js[0].rect[0]), (true, 0.0));
    }

    #[test]
    fn origin_shifts_the_rect_before_it_only() {
        let Some(fs) = crate::testing::game_fs_11() else {
            return;
        };
        let read = |p: &str| fs.read(p).map(|b| latin1(&b));
        let menus = parse_file(&read("ui_mp/createserver.menu").unwrap(), &read);
        let op = menus.iter().find(|m| m.name == "createserver_op").unwrap();
        let at = |text: &str| op.items.iter().find(|i| i.text == text).unwrap().rect;
        // The game type's `origin` comes before its `rect` and is lost; the
        // fields below put it after and stack 15 apart from it.
        assert_eq!(at("@MENU_GAME_TYPE")[..2], [10.0, 158.0]);
        assert_eq!(at("@MENU_SERVER_NAME")[..2], [10.0, 173.0]);
        assert_eq!(at("@MENU_DEDICATED")[..2], [10.0, 188.0]);
        let maps = menus
            .iter()
            .find(|m| m.name == "createserver_maps")
            .unwrap();
        let list = maps
            .items
            .iter()
            .find(|i| i.feeder == Some(FEEDER_ALLMAPS))
            .unwrap();
        assert_eq!(list.rect, [404.0, 274.0, 192.0, 130.0]);
    }

    #[test]
    fn stock_options_controls_parse() {
        let Some(fs) = crate::testing::game_fs() else {
            return;
        };
        let read = |p: &str| fs.read(p).map(|b| latin1(&b));
        let find = |file: &str, text: &str| {
            parse_file(&read(file).unwrap(), &read)[0]
                .items
                .iter()
                .find(|i| i.text == text)
                .cloned()
                .unwrap()
        };
        let sens = find("ui/options_look.menu", "@MENU_MOUSE_SENSITIVITY");
        assert_eq!(sens.kind, ITEM_TYPE_SLIDER);
        assert_eq!(sens.cvar.as_deref(), Some("sensitivity"));
        assert_eq!(
            sens.slider,
            Some(SliderRange {
                default: 5.0,
                min: 1.0,
                max: 30.0
            })
        );
        // OPTIONS_WINDOW_POS 5 75 plus the item's 5 145.
        assert_eq!(sens.rect, [10.0, 220.0, 350.0, 13.0]);
        let filter = find("ui/options_graphics.menu", "@MENU_TEXTURE_FILTER");
        assert_eq!(filter.str_list.len(), 2);
        assert_eq!(filter.str_list[1].1, "GL_LINEAR_MIPMAP_LINEAR");
        let name = find("ui_mp/options_multi.menu", "@MENU_PLAYER_NAME");
        assert_eq!(name.kind, ITEM_TYPE_EDITFIELD);
        assert_eq!((name.max_chars, name.max_paint_chars), (32, 18));
        let fwd = find("ui/options_move.menu", "@MENU_FORWARD");
        assert_eq!(fwd.kind, ITEM_TYPE_BIND);
        assert_eq!(fwd.cvar.as_deref(), Some("+forward"));
        let perf = parse_file(&read("ui/options_performance.menu").unwrap(), &read);
        assert!(script_commands(&perf[0].on_close).iter().any(|c| c
            == &[
                "execOnCvarIntValue",
                "ui_lod",
                "4",
                "set r_lodscale 4;set r_lodbias -200"
            ]));
    }

    #[test]
    fn menu_list_reads_load_menu_blocks_to_the_closing_brace() {
        let text = r#"// multiplayer menu defs
{
    loadMenu { "ui_mp/main.menu" }
    loadMenu { "ui/quit.menu" "ui/error.menu" }	//TEMP
    something
}
    loadMenu { "ui_mp/after.menu" }
"#;
        assert_eq!(
            menu_list("menus.txt", text),
            ["ui_mp/main.menu", "ui/quit.menu", "ui/error.menu"]
        );
        assert!(menu_list("menus.txt", "{ loadMenu \"x.menu\" }").is_empty());
    }

    #[test]
    fn a_menu_is_tried_under_the_language_directory_first() {
        assert_eq!(localized_menu_path("ui_mp/main.menu", "0"), None);
        assert_eq!(localized_menu_path("ui_mp/main.menu", ""), None);
        assert_eq!(
            localized_menu_path("ui_mp/main.menu", "2"),
            Some("ui_mp/german/main.menu".into())
        );
        assert_eq!(
            localized_menu_path("ui_mp/scriptmenus/team_american.menu", " 1x"),
            Some("ui_mp/scriptmenus/french/team_american.menu".into())
        );
        assert_eq!(
            localized_menu_path("main.menu", "99"),
            Some("english/main.menu".into())
        );
    }

    #[test]
    fn the_language_check_falls_back_to_a_language_with_strings() {
        let Some(fs) = crate::testing::game_fs() else {
            return;
        };
        assert_eq!(check_language(&fs, "0"), (1, None));
        assert_eq!(check_language(&fs, "2"), (1, Some("0".into())));
        assert_eq!(check_language(&fs, "99"), (1, None));
    }

    #[test]
    fn game_types_list_the_scripts_without_an_underscore_named_by_their_txt() {
        let mut fs = crate::pk3::Pk3Fs::empty();
        for f in [
            "dm.gsc",
            "_teams.gsc",
            "sd.gsc",
            "dm.txt",
            "mine.gsc",
            "mine.txt",
            "tuer.gsc",
            "tuer.txt",
        ] {
            let body: &[u8] = match f {
                "dm.txt" => b"\"DM_DEATHMATCH\"\r\n",
                "tuer.txt" => b"\"T\xfcr\"",
                // longer than the game's buffer: named by its script
                "mine.txt" => &[b'a'; 0x8000],
                _ => b"",
            };
            fs.overlay(&format!("maps/MP/gametypes/{f}"), body.to_vec());
        }
        let got: Vec<(String, String)> = game_types(&fs)
            .into_iter()
            .map(|g| (g.script, g.name))
            .collect();
        let want = [
            ("dm", "DM_DEATHMATCH"),
            ("mine", "mine"),
            ("sd", "sd"),
            ("tuer", "T\u{fc}r"),
        ];
        assert_eq!(got, want.map(|(a, b)| (a.to_string(), b.to_string())));
    }

    /// A newer pak's game types come first, as `FS_GetFileList` walks the
    /// search path, not in name order.
    #[test]
    fn game_types_follow_the_search_path() {
        let dir = tempfile::tempdir().unwrap();
        let pak = |name: &str, scripts: &[&str]| {
            let entries: Vec<(String, &[u8])> = scripts
                .iter()
                .map(|s| (format!("maps/mp/gametypes/{s}.gsc"), &b""[..]))
                .collect();
            let refs: Vec<(&str, &[u8])> = entries.iter().map(|(n, b)| (n.as_str(), *b)).collect();
            std::fs::write(dir.path().join(name), crate::testing::pk3_with(&refs)).unwrap();
        };
        pak("pak5.pk3", &["dm", "sd"]);
        pak("zzz_mod.pk3", &["tdm"]);
        let fs = crate::pk3::Pk3Fs::open(dir.path()).unwrap();
        let got: Vec<String> = game_types(&fs).into_iter().map(|g| g.script).collect();
        assert_eq!(got, ["tdm", "dm", "sd"]);
    }

    #[test]
    fn a_huge_column_count_or_item_type_is_cut() {
        for n in ["1e30", "4000000000", "-5"] {
            let text = format!("menuDef {{ itemDef {{ type 6 columns {n} 1 2 3 visible 1 }} }}");
            for game in [Game::Cod1, Game::Cod2] {
                let file = parse_menu_file_in(game, "t.menu", &text, &|_| None);
                let cols = file.menus[0].items[0].columns.len();
                assert!(cols <= MAX_LB_COLUMNS, "{n}: {cols}");
            }
        }
        let text = "menuDef { itemDef { type 2147483647 } }";
        let file = parse_menu_file_in(Game::Cod2, "t.menu", text, &|_| None);
        assert_eq!(file.menus[0].items[0].kind, i32::MAX);
    }

    #[test]
    fn the_stock_game_types_are_the_five_in_pak5() {
        let Some(fs) = crate::testing::stock_fs_11() else {
            return;
        };
        let names: Vec<String> = game_types(&fs).into_iter().map(|g| g.name).collect();
        assert_eq!(
            names,
            [
                "BEL_BEHIND_ENEMY_LINES",
                "DM_DEATHMATCH",
                "RE_RETRIEVAL",
                "SD_SEARCH_AND_DESTROY",
                "TDM_TEAM_DEATHMATCH"
            ]
        );
    }

    #[test]
    fn script_menu_response_is_a_command_word() {
        let script = tokenize(r#"play "mouse_click" scriptMenuResponse "allies" close team_x"#);
        let script = Script::of(script);
        assert_eq!(
            script_commands(&script),
            [
                vec!["play", "mouse_click"],
                vec!["scriptMenuResponse", "allies"],
                vec!["close", "team_x"],
            ]
        );
    }

    /// Through an item's action or an `execKey`.
    #[test]
    fn every_stock_script_menu_answers_the_server() {
        let Some(fs) = crate::testing::game_fs() else {
            return;
        };
        let read = |p: &str| fs.read(p).map(|b| latin1(&b));
        let mut checked = 0;
        for path in fs.list_prefix("ui_mp/scriptmenus/") {
            let Some(name) = path
                .strip_prefix("ui_mp/scriptmenus/")
                .and_then(|n| n.strip_suffix(".menu"))
            else {
                continue;
            };
            let menus = parse_file(&read(&path).unwrap(), &read);
            assert_eq!(menus.len(), 1, "{path}");
            let m = &menus[0];
            assert!(m.name.eq_ignore_ascii_case(name), "{path}: {}", m.name);
            let answers = |s: &Script| {
                script_commands(s)
                    .iter()
                    .any(|c| c[0].eq_ignore_ascii_case("scriptMenuResponse") && c.len() == 2)
            };
            assert!(
                m.items.iter().any(|i| answers(&i.action))
                    || m.exec_keys.iter().any(|(_, s)| answers(s)),
                "{path}"
            );
            checked += 1;
        }
        assert!(checked >= 15, "{checked}");
    }

    /// A long name over many unknown keywords must not multiply.
    #[test]
    fn a_menu_keeps_a_bounded_error_list() {
        let text = format!(
            "menuDef {{ name \"{}\" {} }}",
            "n".repeat(MAX_TOKEN),
            "bogus ".repeat(10_000)
        );
        let file = parse_menu_file_in(Game::Cod2, "t.menu", &text, &|_| None);
        assert_eq!(file.errors.len(), MAX_ERRORS);
        assert!(file.errors.iter().all(|e| e.len() < 200));
    }

    #[test]
    fn a_list_and_a_file_stop_at_what_the_ui_holds() {
        let list = format!("{{ loadMenu {{ {} }} }}", "a.menu ".repeat(1000));
        assert_eq!(menu_list("menus.txt", &list).len(), MAX_FILES);
        let long = format!("{{ loadMenu {{ {} }} }}", "a.menu ".repeat(5000));
        assert!(menu_list("menus.txt", &long).is_empty(), "over 32 KB");
        let large = format!("menuDef {{ onOpen {{ {} }} }}", "a ".repeat(500_000));
        let find = |path: &str| Some(parse_menu_file_in(Game::Cod1, path, &large, &|_| None));
        let read = load_list(vec!["a.menu".to_string(); MAX_FILES], find).count();
        assert_eq!(read, MAX_LIST_TEXT.div_ceil(2 * large.len()), "1 MB each");
        let text = format!("menuDef {{ {} }}", "itemDef {} ".repeat(300)).repeat(200);
        for (game, menus, items) in [(Game::Cod1, 100, 192), (Game::Cod2, 128, 256)] {
            let file = parse_menu_file_in(game, "t.menu", &text, &|_| None);
            assert_eq!(file.menus.len(), menus, "{game:?}");
            assert!(
                file.menus.iter().all(|m| m.items.len() == items),
                "{game:?}"
            );
        }
    }

    #[test]
    fn a_script_and_a_list_hold_what_retail_keeps() {
        let item = |body: &str| {
            let text = format!("menuDef {{ itemDef {{ {body} }} }}");
            parse_file(&text, &|_| None)[0].items[0].clone()
        };
        let long = "a ".repeat(5000);
        let count = |s: &Script| s.words().count();
        assert_eq!(count(&item(&format!("action {{ {long} }}")).action), 512);
        let gate = item(&format!("cvarTest x showCvar {{ {long} }}")).gate;
        assert_eq!(count(&gate.unwrap().values), 512);
        let list = item(&format!("cvarStrList {{ {long} }}")).str_list;
        assert_eq!(list.len(), MAX_MULTI);
        let list = item(&format!("cvarFloatList {{ {long} }}")).float_list;
        assert_eq!(list.len(), MAX_MULTI);
        // `"xxx" ` and `"play" ` leave 13 characters, one of them the quote.
        let text = format!("action {{ {} play mouse_click_far }}", "x".repeat(1000));
        let cut = item(&text).action;
        assert_eq!(cut.words().last(), Some("mouse_click_"));
        let text = item(&format!("name a text {}", "x".repeat(MAX_TOKEN + 1)));
        assert_eq!((&*text.name, &*text.text), ("a", ""), "a word too long");
    }

    #[test]
    fn a_hostile_menu_never_panics() {
        crate::testing::fuzz("menu", MENU.as_bytes(), 1500, |b| {
            parse(&latin1(b));
        });
    }
}
