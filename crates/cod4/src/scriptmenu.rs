//! The server's script menus as the zones' `menuDef_t`s give them (`assets::ui::Menu`,
//! docs/research/cod4-hud.md 12): what each answers (an item's `scriptMenuResponse`, the menu's
//! `onEsc` one, the menus its `onOpen` opens in its place) and, in [`Layout`], what 1.7's UI draws
//! and runs. A script stays text until it runs ([`Cmd::parse`]); the expressions are
//! [`crate::menuexp`]'s.

use crate::assets::Assets;
use crate::assets::ui::{ItemExps, Menu, Statement, TypeData};
use crate::map::stub_name;
use crate::menuexp::{self, Env, Value};
use std::collections::HashSet;
use std::sync::Arc;

/// A menu's responses and redirects, and its layout.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScriptMenu {
    pub name: String,
    /// Each item's `scriptMenuResponse`, in item order, each once.
    pub responses: Vec<String>,
    /// The menu that stands in for one without a layout.
    pub redirect: Option<String>,
    /// The menu as drawn; `None` for one known only by its responses.
    pub layout: Option<Arc<Layout>>,
}

/// `menuDef_t`'s drawn and run parts.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    pub rect: [f32; 4],
    /// `horzAlign`, `vertAlign`.
    pub align: [i32; 2],
    /// `fullScreen` (+160).
    pub fullscreen: bool,
    /// `blurWorld` (+192), in 480-high virtual units.
    pub blur_world: f32,
    /// The menu window's `style` (+56) and `background` material: the
    /// `connect` menu's levelshot.
    pub style: i32,
    pub background: Option<String>,
    pub border: Border,
    /// `focusColor` (+232), `disableColor` (+248).
    pub focus_color: [f32; 4],
    pub disable_color: [f32; 4],
    pub on_open: String,
    pub on_close: String,
    pub on_esc: String,
    /// `execKey` handlers by key code.
    pub on_key: Vec<(i32, String)>,
    /// `visibleExp` (+212).
    pub visible: Statement,
    /// `soundName` (+224), played as the menu opens.
    pub sound: Option<String>,
    /// `rectXExp` (+264) and `rectYExp` (+272).
    pub rect_exps: [Statement; 2],
    pub items: Vec<LayoutItem>,
    /// Out of a mod's or a custom map's zone, which a server may have sent.
    pub servers: bool,
}

/// A `windowDef_t`'s `border` (+60), `borderSize` (+72) and `borderColor` (+120).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Border {
    /// 0 and 4 none, 1 full, 2 top and bottom, 3 the sides, 5 raised, 6 sunken.
    pub kind: i32,
    pub size: f32,
    pub color: [f32; 4],
}

/// `itemDef_s`'s drawn and run parts (offsets into the struct).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LayoutItem {
    pub name: String,
    /// `group` (+52): `show` and `hide` take it as they take the name.
    pub group: String,
    /// `type` (+180): 0 text, 1 button, 8 owner draw, ..
    pub kind: i32,
    /// `window.rect` (+4): x, y, w, h on the 640x480 grid, then the
    /// alignments (+20, +24).
    pub rect: [f32; 4],
    pub align: [i32; 2],
    /// `style` (+56): 1 filled, 3 shader, 5 the dvar's material, 6 load
    /// bar.
    pub style: i32,
    pub border: Border,
    /// `staticFlags` (+76) and the initial `dynamicFlags` (+80).
    pub static_flags: u32,
    pub dynamic_flags: u32,
    /// `foreColor` (+88), `backColor` (+104), `outlineColor` (+136).
    pub fore_color: [f32; 4],
    pub back_color: [f32; 4],
    pub outline_color: [f32; 4],
    /// `background`'s material name.
    pub background: Option<String>,
    pub text: Option<String>,
    pub dvar: Option<String>,
    /// `fontEnum` (+192), `textAlignMode` (+196), `textalignx`, `y`
    /// (+200), `textscale` (+208), `textStyle` (+212).
    pub font: i32,
    pub text_align: i32,
    pub text_offset: [f32; 2],
    pub text_scale: f32,
    pub text_style: i32,
    /// A message window's `gameMsgWindowIndex` (+216: 0 game messages, 1 bold, 2 subtitles) and
    /// `gameMsgWindowMode` (+220: 0 lines run down from the rect, 1 up from it).
    pub msg_window: [i32; 2],
    pub action: String,
    pub on_focus: String,
    pub leave_focus: String,
    pub mouse_enter: String,
    pub mouse_exit: String,
    /// An edit field's `onAccept`, run on Enter.
    pub on_accept: String,
    pub on_key: Vec<(i32, String)>,
    /// `dvarFlags` (+284) with `enableDvar` and `dvarTest`.
    pub dvar_flags: i32,
    pub enable_dvar: Option<String>,
    pub dvar_test: Option<String>,
    pub exps: ItemExps,
    /// `ownerDraw` (+64), `ownerDrawFlags` (+68) and a list box's `feeder` (`special`, +292).
    pub owner_draw: i32,
    pub owner_draw_flags: i32,
    pub feeder: f32,
    pub type_data: TypeData,
}

/// The item kinds (`type`, +180) the menus' controls use.
pub const ITEM_TYPE_LISTBOX: i32 = 6;
pub const ITEM_TYPE_OWNERDRAW: i32 = 8;
pub const ITEM_TYPE_EDITFIELD: i32 = 4;
pub const ITEM_TYPE_SLIDER: i32 = 10;
pub const ITEM_TYPE_YESNO: i32 = 11;
pub const ITEM_TYPE_MULTI: i32 = 12;
pub const ITEM_TYPE_DVARENUM: i32 = 13;
pub const ITEM_TYPE_BIND: i32 = 14;
pub const ITEM_TYPE_GAME_MESSAGE_WINDOW: i32 = 19;
/// The edit field's kin: digits only, a file name, a decimal, upper case
/// (`Item_TextField_HandleKey`).
pub const ITEM_TYPE_NUMERICFIELD: i32 = 9;
pub const ITEM_TYPE_VALIDFILEFIELD: i32 = 16;
pub const ITEM_TYPE_DECIMALFIELD: i32 = 17;
pub const ITEM_TYPE_UPREDITFIELD: i32 = 18;

/// `Item_IsTextField`: the kinds that take typed text and
/// paint through `Item_TextField_Paint`.
pub fn is_text_field(kind: i32) -> bool {
    matches!(
        kind,
        ITEM_TYPE_EDITFIELD
            | ITEM_TYPE_NUMERICFIELD
            | ITEM_TYPE_VALIDFILEFIELD
            | ITEM_TYPE_DECIMALFIELD
            | ITEM_TYPE_UPREDITFIELD
    )
}
/// The owner draw of the controls pages' "press a key" line; the value is
/// CoD1's `ui/menudef.h` one, unverified on 1.7.
pub const UI_KEYBINDSTATUS: i32 = 250;

/// `WINDOW_VISIBLE` in `dynamicFlags`.
pub const WINDOW_VISIBLE: u32 = 0x4;
/// `dynamicFlags` 0x10000: the shader styles draw in `foreColor`, else
/// white (`Window_Paint`).
pub const WINDOW_FORECOLORSET: u32 = 0x10000;
/// `staticFlags` 0x100000, `decoration`: never takes the focus
/// (`Item_SetFocus`).
pub const WINDOW_DECORATION: u32 = 0x100000;

/// One command of a menu script, as 1.7's `commandList` (`iw3mp.exe`
/// 0x6b4940, 42 words) names them.
#[derive(Clone, Debug, PartialEq)]
pub enum Cmd {
    Play(String),
    /// `scriptMenuResponse`: `mr` with the open menu's slot.
    Response(String),
    /// `close self` or `close <menu>`.
    Close(String),
    Open(String),
    SetFocus(String),
    SetDvar(String, String),
    /// `exec` and `execNow`: a console line.
    Exec(String),
    /// `setLocalVarBool`, `Int`, `Float`, `String`.
    SetLocal(String, Value),
    /// `show` and `hide`: an item of the menu by name, its
    /// `WINDOW_VISIBLE` set or cleared.
    Show(String),
    Hide(String),
    /// `setItemColor item part r g b a` (`Script_SetItemColor`, `iw3mp.exe` 0x54bfa0).
    SetItemColor {
        item: String,
        part: String,
        rgba: [f32; 4],
    },
    /// A `uiScript` other than [`Cmd::OnDvar`]'s: its name, and for
    /// `update` the dvar it names.
    UiScript(String, Vec<String>),
    /// `uiScript openMenuOnDvar dvar value menu`, `closeMenuOnDvar` and their `Not` twins: `then`
    /// is the [`Cmd::Open`] or [`Cmd::Close`] that runs when `test` passes.
    OnDvar {
        test: DvarTest,
        then: Box<Cmd>,
    },
    /// `execOnDvarStringValue`, `IntValue`, `FloatValue` and their
    /// `execNow` twins: `line` runs when `dvar` reads `value` as `kind`
    /// compares them (`Script_ConditionalExecHandler`).
    ExecOnDvar {
        dvar: String,
        value: String,
        line: String,
        kind: DvarCompare,
    },
    /// `statSetUsingTable` (`iw3mp.exe` 0x54c940): stat `index` set to
    /// `table`'s column `ret` of the row whose column `column` reads
    /// `value`, each word as the script wrote it (cod4-front-end.md 4.1).
    StatSetUsingTable {
        index: String,
        table: String,
        column: String,
        value: String,
        ret: String,
    },
    /// `statClearBitMask` (0x54d060): the stat the dvar `index` holds loses
    /// the bits the dvar `mask` holds.
    StatClearBitMask {
        index: String,
        mask: String,
    },
    /// `statClearPerkNew` (0x54cee0): the named perk's "new" bit clears.
    StatClearPerkNew(String),
    /// A command vcod does not run, by its word.
    Other(String),
}

/// What `openMenuOnDvar` and its kin ask of a dvar.
#[derive(Clone, Debug, PartialEq)]
pub struct DvarTest {
    pub dvar: String,
    value: String,
    not: bool,
}

impl DvarTest {
    /// Any case; neither a test nor its `Not` passes on a dvar that does not exist (`iw3mp.exe`
    /// 0x545a60).
    pub fn passes(&self, now: Option<&str>) -> bool {
        now.is_some_and(|v| v.eq_ignore_ascii_case(&self.value) != self.not)
    }
}

/// How `execOnDvar*Value` compares (`Script_ExecIfStringsEqual`,
/// `IntsEqual`, `FloatsEqual`; names, rules and the 1e-5 tolerance
/// unverified on 1.7, no address recorded).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DvarCompare {
    /// Equal ignoring case.
    String,
    /// `atoi` of both equal.
    Int,
    /// `atof` of both within 1e-5.
    Float,
}

impl DvarCompare {
    /// Whether the dvar's `value` passes against `test`.
    pub fn passes(self, value: &str, test: &str) -> bool {
        use crate::menuexp::{atof, atoi};
        match self {
            DvarCompare::String => value.eq_ignore_ascii_case(test),
            DvarCompare::Int => atoi(value) == atoi(test),
            DvarCompare::Float => (atof(value) - atof(test)).abs() < 1e-5,
        }
    }
}

/// The bytes of a script that run: `Item_RunScript` copies it into 0x1400 of them
/// (cod4-front-end.md 2.1).
const MAX_SCRIPT: usize = 0x13FF;

impl Cmd {
    /// A script's commands (`Item_RunScript`): words in quotes or bare,
    /// `;` between them; a word outside the command list goes to
    /// `UI_RunMenuScript`, which reads the next word as its name.
    pub fn parse(script: &str) -> Vec<Cmd> {
        let end = script.char_indices().nth(MAX_SCRIPT);
        let t = tokens(&script[..end.map_or(script.len(), |(i, _)| i)]);
        let mut out = Vec::new();
        let mut i = 0;
        let arg = |i: &mut usize| {
            let a = t.get(*i).cloned().unwrap_or_default();
            *i += 1;
            a
        };
        while i < t.len() {
            let word = arg(&mut i);
            let cmd = match word.to_ascii_lowercase().as_str() {
                "play" => Cmd::Play(arg(&mut i)),
                "scriptmenuresponse" => Cmd::Response(arg(&mut i)),
                "close" => Cmd::Close(arg(&mut i)),
                "open" => Cmd::Open(arg(&mut i)),
                "setfocus" => Cmd::SetFocus(arg(&mut i)),
                "show" => Cmd::Show(arg(&mut i)),
                "hide" => Cmd::Hide(arg(&mut i)),
                "setitemcolor" if i + 6 <= t.len() => Cmd::SetItemColor {
                    item: arg(&mut i),
                    part: arg(&mut i),
                    rgba: [(); 4].map(|()| crate::menuexp::atof(&arg(&mut i)) as f32),
                },
                "setdvar" => {
                    let d = arg(&mut i);
                    Cmd::SetDvar(d, arg(&mut i))
                }
                "exec" | "execnow" => Cmd::Exec(arg(&mut i)),
                "setlocalvarbool" | "setlocalvarint" | "setlocalvarfloat" | "setlocalvarstring" => {
                    let name = arg(&mut i);
                    let v = arg(&mut i);
                    let v = match word.to_ascii_lowercase().as_str() {
                        "setlocalvarbool" => Value::Int((crate::menuexp::atoi(&v) != 0) as i32),
                        "setlocalvarint" => Value::Int(crate::menuexp::atoi(&v)),
                        "setlocalvarfloat" => Value::Float(crate::menuexp::atof(&v) as f32),
                        _ => Value::Str(v),
                    };
                    Cmd::SetLocal(name, v)
                }
                w if let Some(kind) = w
                    .strip_prefix("execnowondvar")
                    .or_else(|| w.strip_prefix("execondvar"))
                    .and_then(|k| match k {
                        "stringvalue" => Some(DvarCompare::String),
                        "intvalue" => Some(DvarCompare::Int),
                        "floatvalue" => Some(DvarCompare::Float),
                        _ => None,
                    }) =>
                {
                    let dvar = arg(&mut i);
                    let value = arg(&mut i);
                    Cmd::ExecOnDvar {
                        dvar,
                        value,
                        line: arg(&mut i),
                        kind,
                    }
                }
                w if let Some(&(_, args)) = COMMANDS.iter().find(|(c, _)| *c == w) => {
                    let end = args.end(&t, i).min(t.len());
                    let cmd = stat_command(w, &t[i..end]).unwrap_or(Cmd::Other(word));
                    i = end;
                    cmd
                }
                _ => {
                    let name = arg(&mut i);
                    let on_dvar = match name.to_ascii_lowercase().as_str() {
                        "openmenuondvar" => Some((false, Cmd::Open as fn(String) -> Cmd)),
                        "openmenuondvarnot" => Some((true, Cmd::Open as _)),
                        "closemenuondvar" => Some((false, Cmd::Close as _)),
                        "closemenuondvarnot" => Some((true, Cmd::Close as _)),
                        _ => None,
                    };
                    if let Some((not, then)) = on_dvar {
                        let test = DvarTest {
                            dvar: arg(&mut i),
                            value: arg(&mut i),
                            not,
                        };
                        let then = Box::new(then(arg(&mut i)));
                        Cmd::OnDvar { test, then }
                    } else if let Some(&(_, n)) = UI_SCRIPT_ARGS
                        .iter()
                        .find(|(s, _)| name.eq_ignore_ascii_case(s))
                    {
                        let args = (0..n).map(|_| arg(&mut i)).collect();
                        Cmd::UiScript(name, args)
                    } else {
                        Cmd::UiScript(name, Vec::new())
                    }
                }
            };
            out.push(cmd);
        }
        out
    }
}

/// The `uiScript`s that read words after their name, and how many: `UI_RunMenuScript` (iw3mp.exe
/// 0x545bc0) at 0x546b2c, 0x5467aa, 0x546b70 and 0x5459e0 (`tools/re/cod4_menu_commands.py`,
/// cod4-front-end.md 2).
const UI_SCRIPT_ARGS: [(&str, usize); 3] = [("update", 1), ("ServerSort", 1), ("setPbClStatus", 1)];

/// What a [`COMMANDS`] row reads after its word.
#[derive(Clone, Copy)]
enum Args {
    Words(usize),
    /// A `(` ... `)` list when a `(` follows, else this many words: the
    /// stat commands' readers take their values in parentheses or bare.
    Listed(usize),
}

impl Args {
    /// The index past the arguments that start at `at` in `t`.
    fn end(self, t: &[String], at: usize) -> usize {
        match self {
            Args::Listed(_) if t.get(at).is_some_and(|w| w == "(") => {
                let mut depth = 0usize;
                for (i, w) in t.iter().enumerate().skip(at) {
                    match w.as_str() {
                        "(" => depth += 1,
                        ")" if depth == 1 => return i + 1,
                        ")" => depth -= 1,
                        _ => {}
                    }
                }
                t.len()
            }
            Args::Words(n) | Args::Listed(n) => at + n,
        }
    }
}

/// A stat command's arguments (cod4-front-end.md 4.1): an opening `(` and the `,`s between them
/// skipped, for the table also `tablelookup` and its `(`, any case; `None` for another command.
fn stat_command(word: &str, a: &[String]) -> Option<Cmd> {
    let mut words = a.iter().map(String::as_str);
    let mut next = || words.next().unwrap_or_default().to_string();
    // The next word past any of `skip`.
    let mut arg = |skip: &[&str]| {
        let mut w = next();
        while skip.iter().any(|s| w.eq_ignore_ascii_case(s)) {
            w = next();
        }
        w
    };
    Some(match word {
        "statsetusingtable" => Cmd::StatSetUsingTable {
            index: arg(&["("]),
            table: arg(&["tablelookup", ",", "("]),
            column: arg(&[","]),
            value: arg(&[","]),
            ret: arg(&[","]),
        },
        "statclearbitmask" => Cmd::StatClearBitMask {
            index: arg(&["("]),
            mask: arg(&[","]),
        },
        "statclearperknew" => Cmd::StatClearPerkNew(arg(&["("])),
        _ => return None,
    })
}

/// The rest of `commandList` (iw3mp.exe 0x6b4940, 42 rows), lowercased, with what each handler
/// reads (`tools/re/cod4_menu_commands.py`, cod4-front-end.md 2). vcod skips them, but for the
/// three stat commands ([`stat_command`]) and a `setItemColor` with all its words.
const COMMANDS: [(&str, Args); 22] = [
    ("fadein", Args::Words(1)),
    ("fadeout", Args::Words(1)),
    ("showmenu", Args::Words(1)),
    ("hidemenu", Args::Words(1)),
    ("setcolor", Args::Words(5)),
    ("ingameopen", Args::Words(1)),
    ("ingameclose", Args::Words(1)),
    ("setbackground", Args::Words(1)),
    ("setitemcolor", Args::Words(6)),
    ("focusfirst", Args::Words(0)),
    ("setfocusbydvar", Args::Words(1)),
    ("scriptmenurespondondvarstringvalue", Args::Words(3)),
    ("scriptmenurespondondvarintvalue", Args::Words(3)),
    ("scriptmenurespondondvarfloatvalue", Args::Words(3)),
    ("feedertop", Args::Words(0)),
    ("feederbottom", Args::Words(0)),
    ("openforgametype", Args::Words(1)),
    ("closeforgametype", Args::Words(1)),
    ("statclearperknew", Args::Listed(1)),
    ("statsetusingtable", Args::Listed(2)),
    ("statclearbitmask", Args::Listed(2)),
    ("getautoupdate", Args::Words(0)),
];

impl ScriptMenu {
    /// The menu `m` out of the zone `a` it was walked from.
    pub fn of(m: &Menu, a: &Assets, servers: bool) -> ScriptMenu {
        let layout = Layout {
            servers,
            ..Layout::of(m, a)
        };
        let (mut responses, mut seen) = (Vec::new(), HashSet::new());
        for c in layout.items.iter().flat_map(|it| Cmd::parse(&it.action)) {
            if let Cmd::Response(r) = c
                && seen.insert(r.clone())
            {
                responses.push(r);
            }
        }
        ScriptMenu {
            name: m.window.name.clone().unwrap_or_default(),
            responses,
            layout: Some(Arc::new(layout)),
            ..ScriptMenu::default()
        }
    }
}

impl LayoutItem {
    /// `Item_EnableShowViaDvar`: whether `dvarTest`'s value is in `enableDvar`'s list, read through
    /// `flag` (1 enable, 4 show: the flag set, listed; else not listed); true with no test.
    pub fn dvar_enabled(&self, flag: i32, env: &dyn Env) -> bool {
        let (Some(list), Some(test)) = (
            self.enable_dvar.as_deref().filter(|s| !s.is_empty()),
            self.dvar_test.as_deref().filter(|s| !s.is_empty()),
        ) else {
            return true;
        };
        let v = env.dvar(test).unwrap_or_default();
        let listed = vcod_common::text::cmd_tokenize(vcod_common::game::Game::Cod4, list)
            .iter()
            .any(|t| t != ";" && t.eq_ignore_ascii_case(&v));
        listed == (self.dvar_flags & flag != 0)
    }

    /// `Item_IsVisible`: `WINDOW_VISIBLE`, its `dvarTest`'s show or hide, and its `visible when`.
    /// The paint writes `WINDOW_VISIBLE` off `ownerDrawFlags`, whatever it was (0x553c42):
    /// 4 only on the Favorites source, 0x1000 only off it.
    pub fn visible(&self, env: &dyn Env) -> bool {
        let on = match self.owner_draw_flags {
            0 => self.dynamic_flags & WINDOW_VISIBLE != 0,
            flags => {
                let source = env.dvar("ui_netSource").unwrap_or_default();
                let favorites = menuexp::atoi(&source) == 2;
                (flags & 4 == 0 || favorites) && (flags & 0x1000 == 0 || !favorites)
            }
        };
        on && (self.dvar_flags & 0xc == 0 || self.dvar_enabled(4, env))
            && (self.exps.visible.is_empty() || menuexp::truth(&self.exps.visible, env))
    }
}

impl Layout {
    /// The scripts' `show` and `hide` (`Menu_ShowItemByName`): every item `name` names or groups.
    pub fn show(&mut self, name: &str, on: bool) {
        for it in self.named(name) {
            it.dynamic_flags = match on {
                true => it.dynamic_flags | WINDOW_VISIBLE,
                false => it.dynamic_flags & !WINDOW_VISIBLE,
            };
        }
    }

    /// The scripts' `setItemColor`: `backcolor`, `forecolor` or `bordercolor`, any case, of every
    /// item `name` names or groups.
    pub fn set_color(&mut self, name: &str, part: &str, rgba: [f32; 4]) {
        for it in self.named(name) {
            match part.to_ascii_lowercase().as_str() {
                "backcolor" => it.back_color = rgba,
                "forecolor" => {
                    it.fore_color = rgba;
                    it.dynamic_flags |= WINDOW_FORECOLORSET;
                }
                "bordercolor" => it.border.color = rgba,
                _ => {}
            }
        }
    }

    fn named(&mut self, name: &str) -> impl Iterator<Item = &mut LayoutItem> {
        (self.items.iter_mut()).filter(move |it| {
            it.name.eq_ignore_ascii_case(name) || it.group.eq_ignore_ascii_case(name)
        })
    }

    /// The first item named `name`.
    pub fn item(&self, name: &str) -> Option<&LayoutItem> {
        self.items.iter().find(|it| it.name == name)
    }

    /// The menu's `visible when`; true without one.
    pub fn shows(&self, env: &dyn Env) -> bool {
        self.visible.is_empty() || menuexp::truth(&self.visible, env)
    }

    /// How far off its `rect` the menu's own rect expressions put it (`iw3mp.exe` 0x55481f); its
    /// items go along (0x558cf0).
    pub fn moved(&self, env: &impl Env) -> [f32; 2] {
        [0, 1].map(|k| match &self.rect_exps[k] {
            e if e.is_empty() => 0.0,
            e => menuexp::float(e, env) - self.rect[k],
        })
    }

    /// `it`'s `rect` with its rect expressions (`Item_Paint`; x and y off the menu's).
    pub fn item_rect(&self, it: &LayoutItem, env: &impl Env) -> [f32; 4] {
        let e = &it.exps;
        let moved = self.moved(env);
        let mut r = it.rect;
        for (k, exp) in [&e.rect_x, &e.rect_y, &e.rect_w, &e.rect_h]
            .into_iter()
            .enumerate()
        {
            if !exp.is_empty() {
                r[k] = menuexp::float(exp, env) + if k < 2 { self.rect[k] } else { 0.0 };
            }
            if k < 2 {
                r[k] += moved[k];
            }
        }
        r
    }

    pub fn of(m: &Menu, a: &Assets) -> Layout {
        let r = Raw(&m.raw);
        let script = |s: &Option<String>| s.clone().unwrap_or_default();
        let material = |id: Option<crate::assets::Id<crate::assets::material::Material>>| {
            id.map(|m| stub_name(&a.materials[m.index()].name).to_string())
        };
        Layout {
            rect: r.rect(4),
            align: [r.i(20), r.i(24)],
            fullscreen: r.i(160) != 0,
            blur_world: r.f(192),
            style: r.i(56),
            background: material(m.window.background),
            border: r.border(),
            focus_color: r.colour(232),
            disable_color: r.colour(248),
            on_open: script(&m.on_open),
            on_close: script(&m.on_close),
            on_esc: script(&m.on_esc),
            on_key: m.on_key.clone(),
            visible: m.visible_exp.clone(),
            sound: m.sound_name.clone(),
            rect_exps: m.rect_exps.clone(),
            items: m
                .items
                .iter()
                .flatten()
                .map(|it| {
                    let r = Raw(&it.raw);
                    LayoutItem {
                        name: it.window.name.clone().unwrap_or_default(),
                        group: it.window.group.clone().unwrap_or_default(),
                        kind: it.kind,
                        rect: r.rect(4),
                        align: [r.i(20), r.i(24)],
                        style: r.i(56),
                        border: r.border(),
                        static_flags: r.i(76) as u32,
                        dynamic_flags: r.i(80) as u32,
                        fore_color: r.colour(88),
                        back_color: r.colour(104),
                        outline_color: r.colour(136),
                        background: material(it.window.background),
                        text: it.text.clone(),
                        dvar: it.dvar.clone(),
                        font: r.i(192),
                        text_align: r.i(196),
                        text_offset: [r.f(200), r.f(204)],
                        text_scale: r.f(208),
                        text_style: r.i(212),
                        msg_window: [r.i(216), r.i(220)],
                        action: script(&it.action),
                        on_focus: script(&it.scripts.on_focus),
                        leave_focus: script(&it.scripts.leave_focus),
                        mouse_enter: script(&it.scripts.mouse_enter),
                        mouse_exit: script(&it.scripts.mouse_exit),
                        on_accept: script(&it.scripts.on_accept),
                        on_key: it.on_key.clone(),
                        dvar_flags: r.i(284),
                        enable_dvar: it.enable_dvar.clone(),
                        dvar_test: it.dvar_test.clone(),
                        exps: it.exps.clone(),
                        owner_draw: r.i(64),
                        owner_draw_flags: r.i(68),
                        feeder: r.f(292),
                        type_data: it.type_data.clone(),
                    }
                })
                .collect(),
            servers: false,
        }
    }
}

/// A map of the arena file (`mp/cod2maps.arena`, a `code_post_gfx_mp` rawfile), which the call
/// vote's lists read (`UI_LoadArenas`, cod4-hud.md 12.6). `longname` is a localized key.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Arena {
    pub map: String,
    pub longname: String,
    pub gametypes: Vec<String>,
}

/// The arena file's `{ key "value" .. }` blocks.
pub fn arenas(text: &str) -> Vec<Arena> {
    let mut out = Vec::new();
    let mut cur: Option<Arena> = None;
    let words = tokens(text);
    let mut i = 0;
    while i < words.len() {
        match words[i].as_str() {
            "{" => cur = Some(Arena::default()),
            "}" => out.extend(cur.take()),
            key => {
                let value = words.get(i + 1).cloned().unwrap_or_default();
                if let Some(a) = cur.as_mut() {
                    match key.to_ascii_lowercase().as_str() {
                        "map" => a.map = value,
                        "longname" => a.longname = value,
                        "gametype" => {
                            a.gametypes = value.split_whitespace().map(str::to_string).collect()
                        }
                        _ => {}
                    }
                }
                i += 1;
            }
        }
        i += 1;
    }
    out
}

/// Little-endian fields of a loaded struct; 0 past its end.
struct Raw<'a>(&'a [u8]);

impl Raw<'_> {
    fn i(&self, o: usize) -> i32 {
        self.0
            .get(o..o + 4)
            .map_or(0, |b| i32::from_le_bytes(b.try_into().unwrap()))
    }
    fn f(&self, o: usize) -> f32 {
        f32::from_bits(self.i(o) as u32)
    }
    fn rect(&self, o: usize) -> [f32; 4] {
        std::array::from_fn(|k| self.f(o + 4 * k))
    }
    fn colour(&self, o: usize) -> [f32; 4] {
        self.rect(o)
    }
    fn border(&self) -> Border {
        Border {
            kind: self.i(60),
            size: self.f(72),
            color: self.colour(120),
        }
    }
}

/// A menu script's words: quoted strings unquoted, `;` dropped.
fn tokens(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = s.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() || c == ';' {
            chars.next();
        } else if c == '"' {
            chars.next();
            let mut w = String::new();
            for c in chars.by_ref() {
                if c == '"' {
                    break;
                }
                w.push(c);
            }
            out.push(w);
        } else {
            let mut w = String::new();
            while let Some(&c) = chars.peek() {
                if c.is_whitespace() || c == ';' || c == '"' {
                    break;
                }
                w.push(c);
                chars.next();
            }
            out.push(w);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exec_on_dvar_reads_its_test_and_line() {
        let c = Cmd::parse(
            "\"execOnDvarIntValue\" \"ui_zfeather\" 0 \"set r_zfeather 0;set r_depthPrepassModels 0\" ; \"execondvarstringvalue\" \"ui_zfeather\" 1 \"set cg_laserLight 1\" ; \"close\" \"self\" ; ",
        );
        assert_eq!(
            c,
            [
                Cmd::ExecOnDvar {
                    dvar: "ui_zfeather".into(),
                    value: "0".into(),
                    line: "set r_zfeather 0;set r_depthPrepassModels 0".into(),
                    kind: DvarCompare::Int,
                },
                Cmd::ExecOnDvar {
                    dvar: "ui_zfeather".into(),
                    value: "1".into(),
                    line: "set cg_laserLight 1".into(),
                    kind: DvarCompare::String,
                },
                Cmd::Close("self".into()),
            ]
        );
        assert!(DvarCompare::Int.passes("1.5", "1"));
        assert!(DvarCompare::String.passes("Auto", "auto"));
        assert!(DvarCompare::Float.passes("1", "1.000001"));
        assert!(!DvarCompare::Float.passes("1", "1.1"));
    }

    #[test]
    fn scripts_read_into_commands() {
        let test = |dvar: &str, value: &str, not| DvarTest {
            dvar: dvar.into(),
            value: value.into(),
            not,
        };
        for (now, is, not) in [
            (Some("War"), true, false),
            (Some("dm"), false, true),
            (None, false, false),
        ] {
            let passes = |not| test("g", "war", not).passes(now);
            assert_eq!((passes(false), passes(true)), (is, not), "{now:?}");
        }
        assert_eq!(
            Cmd::parse(
                "\"play\" \"mouse_over\" ; \"setLocalVarInt\" \"ui_highlight\" 3 ; \"setLocalVarString\" \"ui_choicegroup\" \"\" ; ; "
            ),
            [
                Cmd::Play("mouse_over".into()),
                Cmd::SetLocal("ui_highlight".into(), Value::Int(3)),
                Cmd::SetLocal("ui_choicegroup".into(), Value::Str(String::new())),
            ]
        );
        assert_eq!(
            Cmd::parse(
                "\"setLocalVarString\" \"ui_team\" \"marines\" \"uiScript\" \"openMenuOnDvar\" \"onlinegame\" 1 \"changeclass\" ; \"close\" \"self\" ; "
            ),
            [
                Cmd::SetLocal("ui_team".into(), Value::Str("marines".into())),
                Cmd::OnDvar {
                    test: test("onlinegame", "1", false),
                    then: Box::new(Cmd::Open("changeclass".into())),
                },
                Cmd::Close("self".into()),
            ]
        );
        assert_eq!(
            Cmd::parse("\"execNow\" \"set a 1; set b 2\" \"setfocus\" \"auto_assign\""),
            [
                Cmd::Exec("set a 1; set b 2".into()),
                Cmd::SetFocus("auto_assign".into())
            ]
        );
        let cut = Cmd::parse(&"play \u{e9} ".repeat(1000));
        assert_eq!(cut.len(), 732, "the words past 5119 bytes");
        assert_eq!(cut[730], Cmd::Play("\u{e9}".into()));
    }

    #[test]
    fn ui_scripts_take_their_words() {
        assert_eq!(
            Cmd::parse(
                "\"uiScript\" \"closeMenuOnDvar\" \"ui_playerProfileAlreadyChosen\" 1 \"player_profile\" ; \"uiScript\" \"addPlayerProfiles\" ; \"uiScript\" \"closeJoin\" \"close\" \"self\""
            ),
            [
                Cmd::OnDvar {
                    test: DvarTest {
                        dvar: "ui_playerProfileAlreadyChosen".into(),
                        value: "1".into(),
                        not: false,
                    },
                    then: Box::new(Cmd::Close("player_profile".into())),
                },
                Cmd::UiScript("addPlayerProfiles".into(), Vec::new()),
                Cmd::UiScript("closeJoin".into(), Vec::new()),
                Cmd::Close("self".into()),
            ]
        );
    }

    #[test]
    fn many_different_responses_do_not_hang_the_load() {
        let item = |i: u32| {
            let answers = (0..150).map(|n| format!("scriptmenuresponse {} ", 150 * i + n));
            Some(crate::assets::ui::Item {
                action: Some(answers.collect::<String>() + "scriptmenuresponse 0"),
                ..Default::default()
            })
        };
        let menu = Menu {
            items: (0..1000).map(item).collect(),
            ..Default::default()
        };
        vcod_common::testing::fuzz("menu of many responses", b"x", 1, |_| {
            let m = ScriptMenu::of(&menu, &Assets::default(), true);
            assert_eq!(m.responses.len(), 150_000);
            assert_eq!(m.responses[149_999], "149999");
        });
    }

    #[test]
    fn arenas_read_their_blocks() {
        let a = arenas(
            "{\n\tmap\t\t\t\"mp_convoy\"\n\tlongname\t\"MPUI_CONVOY\"\n\tgametype\t\"dm war\"\n}\n\n{ map \"mp_bog\" }",
        );
        assert_eq!(
            a,
            [
                Arena {
                    map: "mp_convoy".into(),
                    longname: "MPUI_CONVOY".into(),
                    gametypes: vec!["dm".into(), "war".into()],
                },
                Arena {
                    map: "mp_bog".into(),
                    ..Arena::default()
                },
            ]
        );
    }

    #[test]
    fn stat_commands_read_their_lists() {
        let cmds = Cmd::parse(concat!(
            "\"statsetusingtable\" ( \"2402\" , \"tableLookup\" ( \"mp/statstable.csv\" , 4 , \"m16\" , 1 ) ) ; ",
            "\"statClearBitMask\" \"ui_tempStorage\" \"ui_tempMask\" ; ; ",
            "\"setDvar\" \"ui_tempStorage\" \"\" ; ",
            "\"statClearPerkNew\" ( \"c4_mp\" ) ; \"setbackground\" \"x\" \"play\" \"y\" ; ",
            "\"uiScript\" \"sortPlayerProfiles\" ; \"close\" \"self\"",
        ));
        assert_eq!(
            cmds,
            [
                Cmd::StatSetUsingTable {
                    index: "2402".into(),
                    table: "mp/statstable.csv".into(),
                    column: "4".into(),
                    value: "m16".into(),
                    ret: "1".into(),
                },
                Cmd::StatClearBitMask {
                    index: "ui_tempStorage".into(),
                    mask: "ui_tempMask".into(),
                },
                Cmd::SetDvar("ui_tempStorage".into(), String::new()),
                Cmd::StatClearPerkNew("c4_mp".into()),
                Cmd::Other("setbackground".into()),
                Cmd::Play("y".into()),
                Cmd::UiScript("sortPlayerProfiles".into(), Vec::new()),
                Cmd::Close("self".into()),
            ]
        );
    }
}
