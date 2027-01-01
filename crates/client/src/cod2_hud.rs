//! A CoD2 session's 2D layer: the player's HUD (`cod2_player_hud`), hudelems, scoreboard, chat and
//! kill lines (cod2-hud.md 13-15). The board's team names, colours and banners are the server dvar
//! mirror's.

use std::collections::BTreeSet;

use vcod_cod2::hudelem::HudElem;
use vcod_cod2::net::delta::ClientState2;
use vcod_cod2::net::protocol::{CS_GAME_TYPE, CS_LAYOUT_118, CS_MAP_NAME};
use vcod_cod2::net::{ConfigStrings, Frame};
use vcod_cod2::ps;
use vcod_common::asset_source::{AssetSource, PakCache};
use vcod_common::localize::{Localized, replace_directives};
use vcod_common::net::protocol::CsRange;
use vcod_common::pk3::Pk3Fs;

pub use crate::cod2_player_hud::VoiceShown;
use crate::cod2_player_hud::{HudInput, PlayerHud, Stand};
use crate::console::shell::Shell;
use crate::hud::centerprint::{CenterPrint, OBITUARY_Y};
use crate::hud::chat::{self, Chat};
use crate::hud::cod2elem::{self, ScreenPlacement};
use crate::hud::font::{self, Slot, TextStyle, UiFonts};
use crate::hud::grenades::Marker;
use crate::hud::hudelem::Virtual;
use crate::hud::level_images::announced;
use crate::hud::messages::{KillLine, Kind, Window};
use crate::hud::scoreboard::{self, BoardView, Scoreboard};
use crate::hud::{ChatField, HudQuad};
use crate::play::cod2_events::Event2;
use crate::play::cod2_weapons::LevelWeapons;

/// `pm_type` 5 keeps the board up (cod2-movement.md).
use vcod_cod2::pmove::pm_type::{
    DEAD as PM_DEAD, INTERMISSION as PM_INTERMISSION, SPECTATOR as PM_SPECTATOR,
};

/// `b`'s status icon `n` is configstring `0x16 + n` (cod2-protocol.md 5).
const CS_STATUS_ICONS: usize = 0x16;
/// The vote's four configstrings, 1.1's 15..18.
const CS_VOTE: usize = 15;
/// `ps.eFlags` 0x100000: this client's vote is in.
const EF_VOTED: u32 = 0x10_0000;
/// `CG_Draw2D` hands `Con_DrawNotify` x 6 and the `Compass` menu's y, -140 from the bottom in the
/// stock file, plus 12 (cod2-hud.md 14; `CoD2MP_s.exe` 0x4c0ab0, 0x4cad60).
fn game_messages(fs: &dyn AssetSource) -> (f32, f32) {
    let menus = crate::hud::hudmenu::load_menus(fs, vcod_common::ui_menu::Limits::COD2);
    let compass = menus
        .iter()
        .find(|m| m.name.eq_ignore_ascii_case("Compass"));
    let y = compass.map_or(0.0, |m| m.rect[1]);
    (6.0, 480.0 + (y + 12.5).floor())
}

/// `Con_DrawBoldMessages(0, -60)` off the centre: the newest line's baseline on y 180.
const BOLD_MESSAGES: (f32, f32) = (320.0, 184.0);

/// A command's keys as its `[{command}]` prints them.
type KeyText<'a> = dyn Fn(&str) -> String + 'a;

/// `G_InitGame` (Mac 0x1addca), for a server whose mirror lacks one.
const SERVER_DVAR_DEFAULTS: [(&str, &str); 8] = [
    ("g_ScoresBanner_Allies", "mpflag_american"),
    ("g_ScoresBanner_Axis", "mpflag_german"),
    ("g_ScoresBanner_None", "mpflag_none"),
    ("g_ScoresBanner_Spectators", "mpflag_spectator"),
    ("g_TeamName_Allies", "GAME_ALLIES"),
    ("g_TeamName_Axis", "GAME_AXIS"),
    ("g_TeamColor_Allies", "0.5 0.5 1 1"),
    ("g_TeamColor_Axis", "1 0.5 0.5 1"),
];

/// Off the server mirror (configstrings 142..237 name them, 238.. hold their values;
/// cod2-protocol.md 15.4), else its `G_InitGame` default.
pub fn server_dvar<'a>(configstrings: &'a [String], name: &str) -> Option<&'a str> {
    let (first, last) = CS_LAYOUT_118.cvar_names;
    let offset = CS_LAYOUT_118.cvar_values - first;
    (first..=last)
        .find(|&i| {
            configstrings
                .get(i)
                .is_some_and(|n| n.eq_ignore_ascii_case(name))
        })
        .and_then(|i| configstrings.get(i + offset))
        .map(String::as_str)
        .or_else(|| {
            SERVER_DVAR_DEFAULTS
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case(name))
                .map(|(_, v)| *v)
        })
}

/// `CG_DrawScoreboard_GetTeamColor` (Mac 0x1c514c); white for a team that is not playing.
pub fn team_rgb(configstrings: &[String], team: i32) -> [f32; 3] {
    crate::hud::team_rgb(team, &|name| {
        server_dvar(configstrings, name).map(str::to_string)
    })
}

/// `UI_GetMapDisplayName` (Mac 0x14f4a4): the `.arena` `longname`, else the name without a leading
/// `maps/` and `mp/`.
fn map_display_name(arenas: &[crate::frontend::create::Arena], map: &str) -> String {
    if let Some(a) = arenas
        .iter()
        .find(|a| a.map.eq_ignore_ascii_case(map) && !a.long_name.is_empty())
    {
        return a.long_name.clone();
    }
    let strip = |s: &str, p: &str| -> Option<String> {
        let head = s.get(..p.len())?;
        let sep = s.as_bytes().get(p.len())?;
        (head.eq_ignore_ascii_case(p) && matches!(sep, b'/' | b'\\'))
            .then(|| s[p.len() + 1..].to_string())
    };
    let map = strip(map, "maps").unwrap_or_else(|| map.to_string());
    strip(&map, "mp").unwrap_or(map)
}

/// What the HUD draws under names of its own (`CG_RegisterGraphics`, Mac 0x14374a).
const GRAPHICS: [&str; 26] = [
    "white",
    "black",
    "hudColorBar",
    "net_disconnect",
    "lagometer",
    "voice_on",
    "voice_off",
    "stance_prone",
    "stance_crouch",
    "stance_stand",
    "stance_flash",
    "hit_direction",
    crate::hud::grenades::ICON,
    crate::hud::grenades::POINTER,
    "hint_mantle",
    "hint_health",
    "hint_friendly",
    "gfx/icons/hint_usable",
    "objective",
    "objective_friendly",
    "objective_friendly_chat",
    "compassping_friendlyfiring",
    "compassping_enemyfiring",
    "headiconyouinkillcam",
    "headicondisconnected",
    "headicontalkballoon",
];

pub struct Cod2Hud {
    /// The UI fonts, loaded on first use; `None` inside once that failed.
    fonts: PakCache<Option<Option<UiFonts>>>,
    game_messages: PakCache<Option<(f32, f32)>>,
    /// The player's own HUD: `hud.menu`'s owner draws, the crosshair.
    pub(crate) player: PlayerHud,
    /// [`HudInput::selected`] and [`HudInput::selected_at`], set by the session each frame.
    pub selected: u8,
    pub selected_at: i32,
    /// `+activate`'s key, for the hints.
    pub use_key: String,
    /// [`HudInput::stance_button`], set by the session each frame.
    pub stance_button: bool,
    /// `cg_drawMantleHint`, set by the session each frame.
    pub mantle_hint: bool,
    /// `cg_drawGun`, set by the session each frame.
    pub draw_gun: bool,
    /// `cg_drawCrosshair`.
    pub draw_crosshair: bool,
    /// `hud_enable`.
    pub enabled: bool,
    /// A menu is up.
    pub menu_up: bool,
    /// A menu ([`crate::frontend::Ui::hides_hud`]) or the server's `cg_drawHud` hides the HUD.
    pub hidden: bool,
    /// Set each frame.
    pub interrupted: bool,
    /// The session's lagometer under `cg_drawLagometer`, set each frame.
    pub lagometer: Option<crate::play::cod2_net::Lagometer>,
    /// `+scores`' board and the last `b` reply.
    pub scoreboard: Scoreboard,
    /// The `h` / `i` lines, localized, and the line being typed.
    pub chat: Chat,
    pub chat_field: Option<ChatField>,
    /// The kill lines (`CL_DeathMessagePrint`) and the obituary's centre
    /// print.
    pub kills: Window,
    /// The bold game messages (`CG_DrawBoldGameMessages`, Mac 0x1cfe56).
    pub bold: Window,
    /// Sound alias subtitles (`CL_SubtitlePrint`, cod2-sound.md 7.11).
    pub subtitles: Window,
    pub center: CenterPrint,
    /// Configstrings 15..18 as `CG_ConfigStringModified` keeps them.
    pub vote: crate::hud::vote::Vote,
    /// `cg_objectiveText`, which `CG_SetClientDvarFromServer` keeps for the
    /// board (Mac 0x1e2676).
    pub objective: String,
    /// The server's address, `None` for a demo.
    pub address: Option<String>,
    /// The keys bound to `+attack`, `toggleads` (else `+speed`) and
    /// `+melee` (else `+melee_breath`), for a spectator's follow lines.
    pub follow_keys: [String; 3],
    /// The drawn view's eye and angles, what the compass and the damage icons turn by.
    pub view: (glam::Vec3, [f32; 3]),
    /// Where the drawn body stands, set by the session each frame.
    pub stand: Stand,
    /// The shellshock's view kick this frame, which leaves the scope's overlay behind.
    pub shock_kick: [f32; 2],
    /// The sight's fraction this frame draws (`cod2_viewmodel::pos_frac`).
    pub sight: f32,
    /// The entity the crosshair trace met this frame (`cod2_names::scan`).
    pub crosshair_hit: Option<u32>,
    /// `cg_drawCrosshairNames`, `cg_drawCrosshairNamesPosX` and `PosY`.
    pub crosshair_names: (bool, i32, i32),
    names: crate::hud::crosshair_names::CrosshairNames,
    /// The game types' and the maps' display names, loaded on first use.
    game_types: PakCache<Option<Vec<vcod_common::ui_menu::GameType>>>,
    arenas: PakCache<Option<Vec<crate::frontend::create::Arena>>>,
    pub dvars: HudDvars,
    /// Voice chat's icons and talkers, set by the session each frame.
    pub voice: VoiceShown,
}

/// `CG_UpdateDvars` (registered by `CG_Init`, Mac 0x145214): the archived HUD dvars vcod honours.
#[derive(Clone, Debug, PartialEq)]
pub struct HudDvars {
    /// `cg_chatHeight`, `cg_chatTime`.
    pub chat: chat::Rules,
    /// `cg_hudChatPosition` (5, 150) and `cg_hudSayPosition` (5, 126).
    pub chat_pos: [f32; 2],
    pub say_pos: [f32; 2],
    /// `cg_hudStanceHintPrints`: each stance hint command's bound keys, `None` while it is off.
    pub stance_keys: Option<Vec<(&'static str, String)>>,
    /// `cg_hintFadeTime` (100).
    pub hint_fade_ms: i32,
    pub grenade: Marker,
    /// `+gostand`'s keys, else `+moveup`'s (`CG_DrawMantleHint`, Mac 0x18ae44).
    pub jump_key: Option<String>,
}

impl Default for HudDvars {
    fn default() -> Self {
        HudDvars {
            chat: chat::Rules::default(),
            chat_pos: [5.0, 150.0],
            say_pos: [5.0, 126.0],
            stance_keys: None,
            hint_fade_ms: 100,
            grenade: Marker::default(),
            jump_key: None,
        }
    }
}

impl HudDvars {
    /// `keys` gives a command's bound keys as the hints print them.
    pub fn read(shell: &Shell, keys: impl Fn(&str) -> Option<String>) -> HudDvars {
        let vec2 = |name: &str| {
            crate::console::shell::dvar_floats(shell.cvar(name).unwrap_or_default())
                .map(vcod_common::fguard::finite)
        };
        HudDvars {
            chat: chat::Rules::read(shell, false),
            chat_pos: vec2("cg_hudChatPosition"),
            say_pos: vec2("cg_hudSayPosition"),
            stance_keys: shell.cvar_bool("cg_hudStanceHintPrints").then(|| {
                crate::cod2_player_hud::stance_hint_commands()
                    .filter_map(|c| Some((c, keys(c)?)))
                    .collect()
            }),
            hint_fade_ms: shell.cvar_i32("cg_hintFadeTime"),
            grenade: Marker::read(shell, "cg_hudGrenadeIconMaxRange"),
            jump_key: keys("+gostand").or_else(|| keys("+moveup")),
        }
    }
}

/// `Con_DrawMessageWindow`'s lines (CoD2MP_s.exe 0x4066b0): style 3 through
/// the console text draw, no snap (cod2-fonts-menus.md 1.1).
const MESSAGE_STYLE: TextStyle = TextStyle::Cod2 {
    style: 3,
    snap: false,
};

impl Default for Cod2Hud {
    fn default() -> Self {
        let mut scoreboard = Scoreboard::default();
        scoreboard.style = &scoreboard::COD2;
        let mut kills = Window::new(Kind::Game);
        // Message window lines: style 3, unsnapped (0x406836 in 0x4066b0).
        kills.style = MESSAGE_STYLE;
        let mut bold = Window::new(Kind::Bold);
        bold.origin = Some(BOLD_MESSAGES);
        bold.style = MESSAGE_STYLE;
        let mut subtitles = Window::new(Kind::Subtitle);
        subtitles.style = MESSAGE_STYLE;
        let mut center = CenterPrint::default();
        center.cod2 = true;
        let mut vote = crate::hud::vote::Vote::default();
        vote.style = TextStyle::COD2;
        Cod2Hud {
            fonts: PakCache::default(),
            game_messages: PakCache::default(),
            player: PlayerHud::default(),
            selected: 0,
            selected_at: 0,
            stance_button: false,
            use_key: String::new(),
            mantle_hint: true,
            draw_gun: true,
            draw_crosshair: true,
            enabled: true,
            menu_up: false,
            hidden: false,
            interrupted: false,
            lagometer: None,
            scoreboard,
            chat: Chat::default(),
            chat_field: None,
            kills,
            bold,
            subtitles,
            center,
            vote,
            objective: String::new(),
            address: None,
            follow_keys: Default::default(),
            view: (glam::Vec3::ZERO, [0.0; 3]),
            stand: Stand::default(),
            shock_kick: [0.0; 2],
            sight: 0.0,
            crosshair_hit: None,
            crosshair_names: (true, 300, 180),
            names: Default::default(),
            game_types: PakCache::default(),
            arenas: PakCache::default(),
            dvars: HudDvars::default(),
            voice: VoiceShown::default(),
        }
    }
}

fn load_fonts(fs: &dyn AssetSource) -> Option<UiFonts> {
    UiFonts::load(fs)
        .inspect_err(|e| log::warn!("cod2 hud: no UI fonts: {e}"))
        .ok()
}

/// `CG_DrawDisconnect` (Mac 0x1cd848), after the board; the icon shows while `cg.time & 0x200` is
/// clear.
fn connection_interrupted(
    fonts: &UiFonts,
    loc: &Localized,
    now: i32,
    v: &Virtual,
    out: &mut Vec<HudQuad>,
) {
    use crate::hud::font::{Pen, Slot};
    let text = loc.message("CGAME_CONNECTIONINTERUPTED");
    let pen = Pen::pick(fonts, Slot::Default, 0.5, TextStyle::COD2, v);
    let w = pen.width(&text) as i32;
    pen.text(&text, (((640 - w) / 2) as f32, 100.0), [1.0; 4], out);
    if now & 0x200 == 0 {
        out.push(v.quad(296.0, 416.0, 48.0, 48.0, [1.0; 4], "net_disconnect"));
    }
}

/// `CG_Draw2D`'s lagometer (Mac 0x1d114a, cod2-protocol.md 18.6): frames above, snapshot pings
/// below, newest rightmost, a full red column for a refused snapshot.
fn lagometer(l: &crate::play::cod2_net::Lagometer, sp: &ScreenPlacement, out: &mut Vec<HudQuad>) {
    const YELLOW: [f32; 4] = [1.0, 1.0, 0.0, 1.0];
    const BLUE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];
    const GREEN: [f32; 4] = [0.0, 1.0, 0.0, 1.0];
    const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
    let mut quad = |x: f32, y: f32, w: f32, h: f32, rgba: [f32; 4], texture: &str| {
        let (x0, w) = sp.axis(0, x, w, 3);
        let (y0, h) = sp.axis(1, y, h, 3);
        out.push(HudQuad::rect([x0, y0, w, h], rgba, texture));
    };
    quad(-55.0, -140.0, 48.0, 48.0, [1.0; 4], "lagometer");
    for (i, offset) in l.frames(48).enumerate() {
        let x = -7.0 - i as f32;
        let v = offset as f32 * 0.053_333_335;
        if v > 0.0 {
            let (y, h) = if v <= 16.0 {
                (-124.0 - v, v)
            } else {
                (-140.0, 16.0)
            };
            quad(x, y, 1.0, h, YELLOW, "white");
        } else if v < 0.0 {
            quad(x, -124.0, 1.0, (-v).min(16.0), BLUE, "white");
        }
    }
    for (i, (ping, flags)) in l.snaps(48).enumerate() {
        let x = -7.0 - i as f32;
        if ping > 0 {
            let v = ping as f32 * 0.026_666_667;
            let (y, h) = if v <= 24.0 {
                (-92.0 - v, v)
            } else {
                (-116.0, 24.0)
            };
            let rgba = if flags & 1 != 0 { YELLOW } else { GREEN };
            quad(x, y, 1.0, h, rgba, "white");
        } else if ping < 0 {
            quad(x, -116.0, 1.0, 24.0, RED, "white");
        }
    }
}

/// The kill line, and the unlocalized centre print when the drawn player killed or was killed.
#[derive(Debug, PartialEq)]
pub struct Obit {
    pub line: KillLine,
    pub center: Option<String>,
}

/// `CG_Obituary` (Mac 0x1e4650, event 198) for a temp entity: `attackerEntityNum` 64 and up is
/// none, `parm` is `0x80 | mod` or the weapon's index. `None` when the victim or the attacker has
/// no client state.
pub fn obituary(
    victim: i32,
    attacker: i32,
    parm: i32,
    own: i32,
    clients: &[ClientState2],
    kill_icon: impl FnOnce(i32) -> Option<(String, bool, bool)>,
    team_rgb: impl Fn(i32) -> [f32; 3],
) -> Option<Obit> {
    let (icon, icon_wide, icon_flip) = if parm & 0x80 != 0 {
        let icon = crate::hud::killfeed::iw_mod_icon((parm & 0x7f) as u32, false);
        (icon.to_string(), false, false)
    } else {
        kill_icon(parm)
            .filter(|(icon, ..)| !icon.is_empty())
            .unwrap_or_else(|| ("killicondied".into(), false, false))
    };
    let named = |n: i32| {
        let (name, team) = board_client(clients, u32::try_from(n).ok()?)?;
        Some((name, team, team_rgb(team)))
    };
    let victim_info = named(victim)?;
    let attacker_info = if (0..64).contains(&attacker) {
        Some(named(attacker)?)
    } else {
        None
    };
    // A name as `CG_Obituary` copies it: 31 bytes, then `^7`.
    let cut = |name: &str| -> String { name.chars().take(31).collect() };
    let teammates = |a: &(String, i32, [f32; 3])| a.1 != 0 && a.1 == victim_info.1;
    let center = match &attacker_info {
        _ if attacker == victim => None,
        Some(a) if attacker == own => Some(if teammates(a) {
            format!(
                "CGAME_YOUKILLED\u{15}^1&&2^7 {}^7\u{14}CGAME_TEAMMATE",
                cut(&victim_info.0)
            )
        } else {
            format!("CGAME_YOUKILLED\u{15}{}^7", cut(&victim_info.0))
        }),
        Some(a) if victim == own => Some(if teammates(a) {
            format!(
                "CGAME_YOUWEREKILLED\u{15}^1&&2^7 {}^7\u{14}CGAME_TEAMMATE",
                cut(&a.0)
            )
        } else {
            format!("CGAME_YOUWEREKILLED\u{15}{}^7", cut(&a.0))
        }),
        _ => None,
    };
    let line_name = crate::hud::killfeed::line_name;
    Some(Obit {
        line: KillLine {
            attacker: attacker_info
                .filter(|_| attacker != victim)
                .map(|(name, _, rgb)| (line_name(&name), rgb)),
            icon,
            icon_wide,
            icon_flip,
            victim: (line_name(&victim_info.0), victim_info.2),
        },
        center,
    })
}

/// A 1-based `G_LocalizedStringIndex` index's reference, translated.
fn localized(frame: &Frame, loc: &Localized, keys: &KeyText, index: i32) -> Option<String> {
    let s = frame
        .configstrings
        .get(CS_LAYOUT_118.slot(CsRange::Localized, index)?);
    (!s.is_empty()).then(|| replace_directives(loc.get(s).unwrap_or(s), keys))
}

/// Off the snapshot's client states; `None` for a client it does not carry, whose row the board
/// leaves out.
pub fn board_client(clients: &[ClientState2], n: u32) -> Option<(String, i32)> {
    let c = clients.iter().find(|c| c.number == n)?;
    Some((c.name(), c.team()))
}

/// A hudelem's text before its label merges in: a value prints as `%g`
/// (`CoD2MP_s.exe` 0x4dd6b8, cod2-hud.md).
fn elem_body(e: &HudElem, frame: &Frame, loc: &Localized, keys: &KeyText, now: i32) -> String {
    match e.kind {
        1 => localized(frame, loc, keys, e.text).unwrap_or_default(),
        2 => crate::hud::hudelem::format_g(e.value),
        3 => board_client(&frame.snap.clients, e.value.round() as u32)
            .map(|c| c.0)
            .unwrap_or_default(),
        4 => frame.configstrings.get(CS_MAP_NAME).to_string(),
        5 => frame.configstrings.get(CS_GAME_TYPE).to_string(),
        7..=10 => crate::hud::hudelem::timer_text(e.kind - 3, e.time, now),
        _ => String::new(),
    }
}

impl Cod2Hud {
    /// The frame's obituaries into the kill lines and the centre print.
    pub fn on_events(
        &mut self,
        events: &[Event2],
        frame: &Frame,
        weapons: &LevelWeapons,
        loc: &Localized,
        now_ms: i32,
    ) {
        self.player.on_events(events, frame, now_ms);
        // The replay of a kill prints nothing (event 198, Mac 0x1e4650).
        if frame.snap.ps.in_killcam() {
            return;
        }
        for ev in events
            .iter()
            .filter(|e| e.event == vcod_cod2::net::events::EV_OBITUARY)
        {
            let Some(obit) = self.obit(ev, frame, weapons) else {
                continue;
            };
            if let Some(text) = &obit.center {
                self.center.print(&loc.message(text), OBITUARY_Y, now_ms);
            }
            self.kills.push_kill(obit.line, now_ms);
        }
    }

    /// The last `CG_DamageFeedback`'s view kick (`play::cod2_view`).
    pub fn damage_kick(&self) -> crate::play::cod2_view::DamageKick {
        self.player.damage_kick()
    }

    /// [`obituary`] for one event off the snapshot that carried it.
    pub fn obit(&self, ev: &Event2, frame: &Frame, weapons: &LevelWeapons) -> Option<Obit> {
        let own = frame.snap.ps.raw.i32_at(ps!("clientNum"));
        let cs = frame.configstrings.all();
        obituary(
            ev.other_entity,
            ev.attacker,
            ev.parm,
            own,
            &frame.snap.clients,
            |weapon| {
                let def = &weapons.get(weapon)?.def;
                let icon = def.str("killIcon").to_string();
                Some((icon, def.flag("wideKillIcon"), def.flag("flipKillIcon")))
            },
            |team| team_rgb(cs, team),
        )
    }

    /// The images a level's HUD may draw, for [`crate::renderer::Renderer::prewarm_hud`].
    pub fn level_images(
        &mut self,
        cs: &ConfigStrings,
        weapons: &LevelWeapons,
        fs: &dyn AssetSource,
    ) -> BTreeSet<String> {
        let all = cs.all();
        let mut out: BTreeSet<String> = GRAPHICS
            .into_iter()
            .chain(crate::hud::killfeed::iw_mod_icons(false))
            .chain(scoreboard::SCROLL_IMAGES.into_iter().flatten())
            .map(str::to_string)
            .collect();
        let banners = scoreboard::BANNERS.iter();
        out.extend(banners.filter_map(|b| server_dvar(all, b).map(str::to_string)));
        out.extend(self.player.level_images(weapons, fs));
        (self.game_messages.of(fs)).get_or_insert_with(|| game_messages(fs));
        let fonts = self.fonts.of(fs).get_or_insert_with(|| load_fonts(fs));
        out.extend(fonts.iter().flat_map(|f| f.pages()).map(|p| p.to_string()));
        let blocks = [CsRange::Shader, CsRange::StatusIcon, CsRange::HeadIcon];
        for name in announced(all, &CS_LAYOUT_118, &blocks) {
            out.insert(format!("{name}{}", cod2elem::NEEDLE));
            out.insert(name.clone());
        }
        out
    }

    /// `now` is the server time; `clock` the HUD clock in seconds the scoreboard fades on.
    pub fn build(
        &mut self,
        frame: &Frame,
        weapons: &LevelWeapons,
        fs: &Pk3Fs,
        loc: &Localized,
        (w, h): (f32, f32),
        now: i32,
        clock: f64,
        keys: &KeyText,
    ) -> Vec<HudQuad> {
        let ps = &frame.snap.ps;
        let mut out = Vec::new();
        // `^8` and `^9`, both teams' dvars (`CoD2MP_s.exe` 0x4033c0).
        let cs = frame.configstrings.all();
        font::set_team_colours(true, &|n| server_dvar(cs, n).map(str::to_string));
        let fonts = self
            .fonts
            .of(fs)
            .get_or_insert_with(|| load_fonts(fs))
            .as_ref();
        let Some(fonts) = fonts else {
            return out;
        };
        let stance_keys = self.dvars.stance_keys.clone();
        let lookup = move |c: &str| {
            stance_keys
                .as_ref()?
                .iter()
                .find(|(k, _)| *k == c)
                .map(|(_, v)| v.clone())
        };
        let input = HudInput {
            view: self.view,
            stand: self.stand,
            shock_kick: self.shock_kick,
            sight: self.sight,
            weapons,
            selected: self.selected,
            selected_at: self.selected_at,
            use_key: &self.use_key,
            jump_key: self.dvars.jump_key.as_deref(),
            mantle_hint: self.mantle_hint,
            draw_gun: self.draw_gun,
            draw_crosshair: self.draw_crosshair,
            enabled: self.enabled,
            hidden: self.hidden,
            stance_keys: self.dvars.stance_keys.as_ref().map(|_| &lookup as _),
            stance_button: self.stance_button,
            hint_fade_ms: self.dvars.hint_fade_ms,
            grenade: self.dvars.grenade,
            voice: &self.voice,
        };
        self.chat.set_rules(self.dvars.chat);
        let intermission = ps.pm_type == PM_INTERMISSION;
        // From here on in `CG_Draw2D`'s order (cod2-hud.md 1).
        self.player
            .build_first(frame, loc, fonts, (w, h), now, &input, &mut out);
        if !self.hidden {
            self.player.spectator(frame, fonts, (w, h), loc, &mut out);
        }
        let (names_on, x, y) = self.crosshair_names;
        if names_on && !self.hidden && ps.pm_type < PM_DEAD && !intermission {
            self.names.update(self.crosshair_hit, now);
            if let Some((name, rgba)) = crate::cod2_names::shown(&self.names, frame, now) {
                self.player
                    .crosshair_name(&name, rgba, (x, y), fonts, (w, h), loc, &mut out);
            }
        }
        let mut elems: Vec<HudElem> = ps
            .raw
            .hud_archival
            .iter()
            .chain(ps.raw.hud_current.iter())
            .map(HudElem::from_wire)
            .collect();
        vcod_common::crt::qsort(&mut elems, |e| e.sort);
        let sp = ScreenPlacement::new(w, h);
        let k = sp.virtual_to_real[1];
        self.chat.expire(now);
        if !intermission && !self.hidden {
            let font = fonts.pick(Slot::Default, chat::SCALE, h);
            let strips = chat::StripStyle {
                font,
                size: 10.0,
                pad: 24.0,
                bar: Some("hudColorBar"),
                // `UI_DrawText` style 3 (CoD2MP_s.exe 0x4c79ae).
                text: &|s, at, px, rgba, out| {
                    font::layout_on(font, s, at, px, rgba, TextStyle::COD2, k, out);
                },
            };
            self.chat
                .build_strips(&strips, now, &sp, self.dvars.chat_pos, &mut out);
        }
        let pass = cod2elem::Pass {
            // Its x87 runs in single precision (cod2-fonts-menus.md 3).
            round: f32::round_ties_even,
            text_unit: 1.0,
            font: &|e| {
                let (slot, scale) = match e.font {
                    1 => (Slot::BigFixed, 0.5 * e.font_scale),
                    2 => (Slot::SmallFixed, e.font_scale / 3.0),
                    _ => (Slot::Default, 0.25 * e.font_scale),
                };
                (fonts.pick(slot, scale, h), scale)
            },
            text: &|n| {
                let label = localized(frame, loc, keys, elems[n].label).unwrap_or_default();
                let body = elem_body(&elems[n], frame, loc, keys, now);
                match label.find("&&1") {
                    Some(i) => format!("{}{body}{}", &label[..i], &label[i + 3..]),
                    None => format!("{label}{body}"),
                }
            },
            image: &|i, suffix| {
                let name = frame.configstrings.material(i)?;
                Some(format!("{name}{suffix}"))
            },
            // Style 3 through `R_AddCmdDrawText`, unsnapped (CoD2MP_s.exe 0x4dd9b8).
            draw: &|_, f, s, at, scale, rgba, out| {
                font::layout(f, s, at, scale, None, rgba, MESSAGE_STYLE, k, out);
            },
        };
        if !intermission {
            if !self.hidden {
                cod2elem::build(&pass, &elems, false, &sp, now, &mut out);
            }
            if ps.pm_type != PM_SPECTATOR {
                self.player
                    .build_menus(frame, fs, loc, fonts, (w, h), now, &input, &mut out);
            }
            // Only a free spectator's foreground elements go with the HUD (0x4cbd9d).
            if !self.hidden || ps.pm_type != PM_SPECTATOR {
                cod2elem::build(&pass, &elems, true, &sp, now, &mut out);
            }
        }
        self.scoreboard.intermission = intermission;
        let info = |key: &str| {
            vcod_common::net::info_value_for_key(frame.configstrings.get(0), key).unwrap_or("")
        };
        let cs = frame.configstrings.all();
        // `UI_GetGameTypeDisplayName` (Mac 0x14f58c): the first token of
        // the game type's `.txt`, translated by the board.
        let game_types = self
            .game_types
            .of(fs)
            .get_or_insert_with(|| vcod_common::ui_menu::game_types(fs));
        let gametype = info("g_gametype");
        let gametype = game_types
            .iter()
            .find(|g| g.script.eq_ignore_ascii_case(gametype))
            .map_or(gametype, |g| g.name.as_str());
        let arenas = self
            .arenas
            .of(fs)
            .get_or_insert_with(|| crate::frontend::create::load_arenas(fs));
        let map = map_display_name(arenas, info("mapname"));
        let objective = &self.objective;
        let cvar = |name: &str| {
            if name.eq_ignore_ascii_case("cg_objectiveText") {
                return Some(objective.clone());
            }
            server_dvar(cs, name).map(str::to_string)
        };
        let client = |n: u32| board_client(&frame.snap.clients, n);
        // `CG_ServerCommand`'s `b` (Mac 0x1e2ea4) takes icons 1 to 8; 0 is
        // none, and slot 0x16 the `winner` string.
        let status_icon = |n: i32| {
            let n = usize::try_from(n).ok().filter(|n| (1..=8).contains(n))?;
            let s = frame.configstrings.get(CS_STATUS_ICONS + n);
            (!s.is_empty()).then(|| s.to_string())
        };
        let view = BoardView {
            now: clock,
            own_client: u32::try_from(frame.snap.ps.raw.i32_at(ps!("clientNum"))).ok(),
            client: &client,
            cvar: &cvar,
            loc,
            fill_keys: &|s| replace_directives(s, keys),
            gametype,
            map: &map,
            hostname: info("sv_hostname"),
            address: self.address.as_deref(),
            status_icon: &status_icon,
            voice: &|n| self.voice.board_icon(n),
        };
        let v = Virtual::cod2((w, h));
        let board = self.scoreboard.build(&view, fonts, &v, &mut out);
        // 1.1's two vote lines (Mac 0x1d114a, cod2-protocol.md 3.4.2); no sound marks a change.
        let cs: Vec<String> = (0..4)
            .map(|i| frame.configstrings.get(CS_VOTE + i).to_string())
            .collect();
        self.vote.update(&cs, 0, false, now);
        if intermission || self.hidden {
            return out;
        }
        self.player
            .build_late(frame, &input, fonts, (w, h), now, loc, &mut out);
        if !board {
            let keys = (!self.menu_up).then_some(&self.follow_keys);
            self.player
                .follow(frame, fonts, (w, h), loc, keys, &mut out);
        }
        let voted = ps.eflags as u32 & EF_VOTED != 0;
        self.vote
            .build(fonts, loc, now, voted, &|_| None, &v.left(), &mut out);
        if let Some(l) = &self.lagometer {
            lagometer(l, &sp, &mut out);
        }
        if self.interrupted {
            connection_interrupted(fonts, loc, now, &v, &mut out);
        }
        // A board, held or fading, hides the rest.
        if !board {
            self.center.build(fonts, now, &v, &mut out);
            let at = self.game_messages.of(fs);
            self.kills.origin = Some(*at.get_or_insert_with(|| game_messages(fs)));
            self.kills.build(fonts, now, &v.left(), &mut out);
            self.bold.build(fonts, now, &v, &mut out);
            self.subtitles.build(fonts, now, &v.left(), &mut out);
            if let Some(field) = &self.chat_field {
                chat::field_cod2(field, fonts, loc, &sp, self.dvars.say_pos, &mut out);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vcod_cod2::net::delta::field_index;
    use vcod_cod2::net::fields::CLIENT_STATE_FIELDS;
    use vcod_common::net::Msec;

    /// A client state named `name` on `team`, as a snapshot carries it.
    fn client(number: u32, name: &str, team: u32) -> ClientState2 {
        let mut c = ClientState2::null(number);
        c.f[field_index(&CLIENT_STATE_FIELDS, "team")] = team;
        let mut bytes = name.as_bytes().to_vec();
        bytes.resize(32, 0);
        for k in 0..8 {
            let i = field_index(&CLIENT_STATE_FIELDS, &format!("name[{}]", k * 4));
            c.f[i] = u32::from_le_bytes(bytes[k * 4..k * 4 + 4].try_into().unwrap());
        }
        c
    }

    /// A snapshot at 1000 ms.
    fn snap(
        ps: vcod_cod2::net::PlayerState2,
        entities: Vec<vcod_cod2::net::EntityState2>,
        clients: Vec<ClientState2>,
    ) -> vcod_cod2::net::SnapshotView {
        let snap = vcod_cod2::net::Snapshot2 {
            message_num: 1,
            server_time: Msec::from_raw(1000),
            delta_num: -1,
            snap_flags: 0,
            valid: true,
            ps_lc: 0,
            ps,
            entities,
            clients,
        };
        vcod_cod2::net::SnapshotView::new(&snap, 0)
    }

    fn frame<'a>(snap: &'a vcod_cod2::net::SnapshotView, cs: &'a ConfigStrings) -> Frame<'a> {
        Frame {
            snap,
            prev: None,
            time_ms: 1000,
            frac: 1.0,
            configstrings: cs,
        }
    }

    /// `CG_Draw2D` (CoD2MP_s.exe 0x4cbd0b, Mac 0x1d114a), by the art each part draws.
    #[test]
    fn the_2d_layer_paints_in_retails_order() {
        use vcod_cod2::net::delta::EntityState2;
        use vcod_cod2::net::events::{ET_MISSILE, EV_OBITUARY};
        use vcod_cod2::net::fields::{ENTITY_STATE_FIELDS, HUDELEM_FIELDS, PLAYER_STATE_FIELDS};
        let mut fs = Pk3Fs::empty();
        let item = |draw: i32| {
            format!("itemDef {{ rect 0 0 9 9 visible 1 ownerdraw {draw} background menu }}")
        };
        let compass = "menuDef { name Compass visible 1 rect -10 -115 115 115 1 3 }";
        let (map, hint) = (item(85), item(80));
        let menu = format!("{{ {compass} menuDef {{ visible 1 {map} {hint} }} }}");
        fs.overlay("ui_mp/hud.menu", menu.into_bytes());
        let mut loc = Localized::default();
        let text = "REFERENCE MANTLE\nLANG_ENGLISH \"&&1\"\n";
        loc.parse_into("platform", text, "english");
        let shader = |n| CS_LAYOUT_118.slot(CsRange::Shader, n).unwrap() as u16;
        let gs = vcod_cod2::net::Gamestate2 {
            server_command_sequence: 0,
            configstrings: [(shader(1), "bars".into()), (shader(2), "title".into())].into(),
            baselines: Default::default(),
            client_num: 0,
            checksum_feed: 0,
        };
        let cs = ConfigStrings::from_gamestate(&gs);
        let weapons = crate::play::cod2_weapons::tests::level(&[("frag", "")]);
        type Look<'a> = &'a dyn Fn(&mut Cod2Hud);
        let paint = |pm_type: u32, held: bool, look: Look, words: &[(&str, u32)]| -> Vec<String> {
            let mut ps = vcod_cod2::net::PlayerState2::default();
            for &(name, v) in [("pm_type", pm_type)].iter().chain(words) {
                ps.f[field_index(&PLAYER_STATE_FIELDS, name)] = v;
            }
            for (n, foreground) in [(0, 1), (1, 0)] {
                for (name, v) in [
                    ("type", 6),
                    ("materialIndex", 2 - n as u32),
                    ("width", 9),
                    ("height", 9),
                    ("color.rgba", u32::MAX),
                    ("foreground", foreground),
                ] {
                    ps.hud_current[n][field_index(&HUDELEM_FIELDS, name)] = v;
                }
            }
            let mut frag = EntityState2::null(71);
            frag.f[field_index(&ENTITY_STATE_FIELDS, "eType")] = ET_MISSILE as u32;
            frag.f[field_index(&ENTITY_STATE_FIELDS, "weapon")] = 1;
            let clients = vec![client(0, "me", 1), client(1, "bob", 2)];
            let snap = snap(ps, vec![frag], clients);
            let f = frame(&snap, &cs);
            let mut hud = Cod2Hud::default();
            *hud.fonts.of(&fs) = Some(Some(crate::hud::hudelem::tests::test_fonts()));
            hud.dvars.jump_key = Some("Space".into());
            hud.use_key = "F".into();
            hud.chat.push("hello", 1000);
            hud.lagometer = Some(Default::default());
            look(&mut hud);
            if held {
                hud.scoreboard.press(0.0);
            }
            let kill = Event2 {
                entity: 70,
                event: EV_OBITUARY,
                parm: 0x80 | 7,
                etype: 0,
                eflags: 0,
                weapon: 0,
                surf: 0,
                other_entity: 1,
                attacker: 0,
                time: 0,
                scale: 0,
                angles2: [0.0; 2],
                pos: glam::Vec3::ZERO,
                angles: glam::Vec3::ZERO,
                from_ps: false,
            };
            hud.on_events(&[kill], &f, &Default::default(), &loc, 1000);
            let size = (640.0, 480.0);
            let keys = |d: &str| d.to_string();
            let quads = hud.build(&f, &weapons, &fs, &loc, size, 1000, 0.0, &keys);
            for q in quads.iter().filter(|q| *q.texture == *"killiconmelee") {
                let rows = q.verts[0][1]..q.verts[2][1];
                assert!(
                    rows.contains(&384.0),
                    "12 under 377 as it slides in: {rows:?}"
                );
            }
            quads.iter().map(|q| q.texture.to_string()).collect()
        };
        // Its text and its black rules aside.
        let art = |pm_type, held, look: Look, words: &[_]| {
            let mut art = paint(pm_type, held, look, words);
            art.retain(|t| t != "fonts/test" && t != "black");
            art.dedup();
            art.join(" ")
        };
        let order = |pm_type, held, words: &[_]| art(pm_type, held, &|_| (), words);
        let kill = "killiconmelee";
        let frag = "hud_grenadepointer hud_grenadeicon";
        assert_eq!(
            order(0, false, &[]),
            format!("hudColorBar bars menu title {frag} lagometer {kill}")
        );
        assert_eq!(
            order(0, true, &[]),
            format!("hudColorBar bars menu title white {frag} lagometer"),
            "a held board hides the messages"
        );
        assert_eq!(
            order(4, false, &[]),
            format!("hudColorBar bars title lagometer {kill}"),
            "a free spectator"
        );
        assert_eq!(order(5, false, &[]), "white", "the intermission");
        let menu: Look = &|h| (h.menu_up, h.hidden) = (true, true);
        assert_eq!(art(0, true, menu, &[]), "title white", "under a menu");
        assert_eq!(art(4, false, menu, &[]), "", "a spectator's menu");
        assert_eq!(art(5, false, menu, &[]), "white", "the intermission's menu");
        let replay = [("deltaTime", 3000), ("pm_flags", 0x40_0000)];
        assert_eq!(
            order(0, false, &replay),
            "hudColorBar bars menu title lagometer",
            "the killcam shows no frag and announces no kill"
        );
        let mantle: &[(&str, u32)] = &[("mantleState.flags", 8)];
        let text = |look: Look, words: &[_]| {
            let quads = paint(0, false, look, words);
            quads.iter().filter(|t| *t == "fonts/test").count()
        };
        assert_eq!(
            text(&|_| (), mantle) - text(&|_| (), &[]),
            "Space".len(),
            "the mantle hint names the jump key"
        );
        let said = |line: &'static str| text(&move |h| h.chat.push(line, 1000), &[]);
        assert_eq!(
            said("^8me^7: x"),
            said("me: x"),
            "a name in his team's colour"
        );
        let off: Look = &|h| h.enabled = false;
        assert_eq!(
            art(0, false, off, &[]),
            format!("hudColorBar bars title {frag} lagometer {kill}"),
            "hud_enable 0 takes the compass"
        );
        assert_eq!(
            text(off, mantle) - text(off, &[]),
            "Space".len(),
            "not the hint"
        );
    }

    /// The new path's paks hold the fonts the old one lacks.
    #[test]
    fn another_search_path_leaves_nothing_of_the_old_one() {
        let path = |fonts: bool| {
            // CoD1's kind, whose font files are plain bytes.
            let mut fs = Pk3Fs::empty();
            for size in [12, 16, 18, 24, 30, 32].iter().filter(|_| fonts) {
                fs.overlay(&format!("fonts/fontImage_{size}.dat"), vec![0; 20552]);
            }
            fs
        };
        let mut hud = Cod2Hud::default();
        let mut loads = |fs: &Pk3Fs| {
            hud.level_images(&ConfigStrings::default(), &Default::default(), fs);
            matches!(&*hud.fonts, Some(Some(_)))
        };
        assert!(!loads(&path(false)));
        assert!(loads(&path(true)));
    }

    /// `CoD2MP_s.exe` 0x4dd61f, 0x4dcbb0, 0x4dcc20 and 0x4dcca0.
    #[test]
    fn a_hudelem_prints_its_value_a_name_or_its_clock() {
        let now = 7_000_000;
        let use_key = CS_LAYOUT_118.slot(CsRange::Localized, 1).unwrap() as u16;
        let gs = vcod_cod2::net::Gamestate2 {
            server_command_sequence: 0,
            configstrings: [
                (19, "mp_burgundy".into()),
                (20, "ctf".into()),
                (use_key, "USE [[{+activate}]]".into()),
            ]
            .into(),
            baselines: Default::default(),
            client_num: 0,
            checksum_feed: 0,
        };
        let snap = vcod_cod2::net::SnapshotView {
            message_num: 1,
            server_time: Msec::from_raw(now),
            snap_flags: 0,
            ps: vcod_cod2::net::view::PlayerView::new(&Default::default(), 0),
            entities: Vec::new(),
            clients: vec![client(0, "me", 0), client(5, "^2Bob", 1)],
        };
        let f = Frame {
            snap: &snap,
            prev: None,
            time_ms: now,
            frac: 0.0,
            configstrings: &vcod_cod2::net::ConfigStrings::from_gamestate(&gs),
        };
        let text = |kind, value, time| {
            let e = HudElem {
                kind,
                value,
                time,
                text: 1,
                ..Default::default()
            };
            elem_body(&e, &f, &Localized::default(), &|_| "F".into(), now)
        };
        assert_eq!(text(1, 0.0, 0), "USE [F]", "a command's key");
        assert_eq!(text(3, 5.0, 0), "^2Bob", "a player's name");
        assert_eq!(text(3, 6.0, 0), "", "a player who left");
        assert_eq!(text(4, 0.0, 0), "mp_burgundy", "the map's name");
        assert_eq!(text(5, 20.0, 0), "ctf", "the game type");
        assert_eq!(text(2, 100.0 / 3.0, 0), "33.3333");
        assert_eq!(text(2, 1_234_567.5, 0), "1.23457e+06");
        assert_eq!(text(7, 0.0, now + 64_100), "1:05", "a countdown rounds up");
        assert_eq!(text(8, 0.0, now - 64_900), "1:04", "a count up");
        assert_eq!(text(9, 0.0, now + 5_250), "0:05.3", "tenths left");
        assert_eq!(text(10, 0.0, now - 5_250), "0:05.2", "tenths up");
        assert_eq!(text(8, 0.0, now - 3_720_000), "1:02:00", "an hour");
        assert_eq!(text(8, 0.0, i32::MIN), "0:00", "a hostile time");
    }

    /// The stance prints' keys only while they are on.
    #[test]
    fn hud_dvars_read_the_positions_and_the_hint_keys() {
        let mut shell = Shell::of(vcod_common::game::Game::Cod2);
        shell.use_cod2_cvars();
        let off = HudDvars::read(&shell, |_| None);
        assert_eq!(off, HudDvars::default());
        let up = HudDvars::read(&shell, |c| (c == "+moveup").then(|| "X".into()));
        assert_eq!(up.jump_key.as_deref(), Some("X"), "no key on +gostand");
        shell.execute("cg_hudChatPosition 20 300; cg_hudStanceHintPrints 1");
        shell.execute("cg_hintFadeTime 250; cg_chatHeight 4");
        let keys = |c: &str| match c {
            "+gostand" => Some("SPACE".to_string()),
            "+moveup" | "+activate" => Some("X".into()),
            _ => None,
        };
        let d = HudDvars::read(&shell, keys);
        assert_eq!(d.jump_key.as_deref(), Some("SPACE"));
        assert_eq!(d.chat_pos, [20.0, 300.0]);
        assert_eq!(d.say_pos, [5.0, 126.0]);
        assert_eq!(d.hint_fade_ms, 250);
        assert_eq!(d.chat.height, 4);
        let hints = [("+gostand", "SPACE"), ("+moveup", "X")];
        let hints = hints.map(|(c, k)| (c, k.to_string()));
        assert_eq!(d.stance_keys, Some(hints.to_vec()));
        assert_eq!(crate::cod2_player_hud::stance_hint_commands().count(), 10);
    }

    /// On a 640x480 window: a frame 75 ms behind is a 4-unit blue bar from y 356, a ping of 450 a
    /// 12-unit green one up from 388.
    #[test]
    fn the_lagometer_draws_from_the_bottom_right() {
        let mut l = crate::play::cod2_net::Lagometer::default();
        // `latest` 0: the frame's time is its offset.
        l.frame(-75);
        l.parsed(5, 450, 0);
        l.read(&[(4, false), (5, true)]);
        let mut out = Vec::new();
        lagometer(&l, &ScreenPlacement::new(640.0, 480.0), &mut out);
        let rect = |q: &HudQuad| {
            let [a, _, c, _] = q.verts;
            [a[0], a[1], c[0] - a[0], c[1] - a[1]].map(|v| (v * 100.0).round() / 100.0)
        };
        assert_eq!(
            (rect(&out[0]), &*out[0].texture),
            ([585.0, 340.0, 48.0, 48.0], "lagometer")
        );
        assert_eq!(
            (rect(&out[1]), out[1].rgba[2]),
            ([633.0, 356.0, 1.0, 4.0], 1.0)
        );
        assert_eq!(
            (rect(&out[2]), out[2].rgba[1]),
            ([633.0, 376.0, 1.0, 12.0], 1.0)
        );
        assert_eq!(
            (rect(&out[3]), out[3].rgba[0]),
            ([632.0, 364.0, 1.0, 24.0], 1.0)
        );
        assert_eq!(out.len(), 4);
    }

    /// Retail's mp_toujane tdm (cod2-hud.md 13): names from 142, values 96 on.
    #[test]
    fn server_dvars_come_off_the_mirror() {
        let mut cs = vec![String::new(); 400];
        cs[149] = "g_TeamColor_Allies".into();
        cs[245] = "0.25098 0.25098 0.74902 0".into();
        cs[150] = "g_teamname_allies".into();
        cs[246] = "MPUI_BRITISH".into();
        assert_eq!(server_dvar(&cs, "g_TeamName_Allies"), Some("MPUI_BRITISH"));
        assert_eq!(server_dvar(&cs, "g_TeamName_Axis"), Some("GAME_AXIS"));
        assert_eq!(team_rgb(&cs, 2), [0.25098, 0.25098, 0.74902]);
        assert_eq!(team_rgb(&cs, 1), [1.0, 0.5, 0.5]);
        assert_eq!(team_rgb(&cs, 3), [1.0; 3]);
    }

    /// `UI_GetMapDisplayName`: the arena's `longname`, else the bare name.
    #[test]
    fn the_board_names_the_map_by_its_arena() {
        let arenas = [crate::frontend::create::Arena {
            map: "mp_toujane".into(),
            long_name: "Toujane, Tunisia".into(),
            gametypes: None,
        }];
        assert_eq!(map_display_name(&arenas, "MP_Toujane"), "Toujane, Tunisia");
        assert_eq!(map_display_name(&arenas, "maps/mp/mp_custom"), "mp_custom");
        assert_eq!(map_display_name(&arenas, "mp_custom"), "mp_custom");
    }

    /// A means of death's icon never flips.
    #[test]
    fn an_obituary_flips_the_weapon_icon() {
        let clients = [client(0, "a", 1), client(1, "b", 2)];
        let rgb = |t: i32| [t as f32, 0.0, 0.0];
        let icon = |_| Some(("gfx/icons/hud@kar98.tga".to_string(), true, true));
        let obit = obituary(1, 0, 3, 5, &clients, icon, rgb).unwrap();
        assert!(obit.line.icon_flip && obit.line.icon_wide);
        assert_eq!(obit.line.attacker, Some(("a".into(), [1.0, 0.0, 0.0])));
        assert_eq!(obit.line.victim, ("b".into(), [2.0, 0.0, 0.0]));
        let obit = obituary(1, 0, 0x80 | 8, 5, &clients, icon, rgb).unwrap();
        assert_eq!(obit.line.icon, "killiconheadshot");
        assert!(!obit.line.icon_flip);
    }

    /// Retail's reply to `score` (cod2-protocol.md 3.4.1).
    #[test]
    fn a_two_player_dm_reply_draws_two_rows() {
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let fonts = UiFonts::load(&fs).unwrap();
        let loc = Localized::load(&fs, "english");
        let clients = [client(0, "vcodplay", 0), client(1, "other", 0)];
        assert_eq!(board_client(&clients, 1), Some(("other".into(), 0)));
        assert_eq!(board_client(&clients, 2), None);
        let mut board = Scoreboard::new();
        board.press(0.0);
        let reply = "b 2 0 0 0 0 0 0 0 1 0 0 0 0";
        board.on_server_command(&reply.split(' ').map(str::to_string).collect::<Vec<_>>());
        let lookup = |n: u32| board_client(&clients, n);
        let view = BoardView {
            now: 0.0,
            own_client: Some(0),
            client: &lookup,
            cvar: &|_| None,
            loc: &loc,
            fill_keys: &|s| s.to_string(),
            gametype: "dm",
            map: "mp_toujane",
            hostname: "retail",
            address: None,
            status_icon: &|_| None,
            voice: &|_| None,
        };
        let mut out = Vec::new();
        assert!(board.build(&view, &fonts, &Virtual::new((640.0, 480.0)), &mut out));
        assert_eq!(board.rows_drawn(), 2);
        assert!(
            !out.iter().any(|q| q.texture.starts_with("voice_")),
            "no talker, no mute: an empty voice column"
        );
        // Client 1 talking draws `voice_on` 13 x 13 at the voice column's left; muted, `voice_off`.
        board.style = &scoreboard::COD2;
        let mut shown = VoiceShown {
            own: false,
            talkers: vec![1],
            muted: 0,
        };
        for (muted, icon) in [(0, "voice_on"), (1 << 1, "voice_off")] {
            shown.muted = muted;
            let voice = |n: u32| shown.board_icon(n);
            let view = BoardView {
                voice: &voice,
                ..view
            };
            let mut out = Vec::new();
            assert!(board.build(&view, &fonts, &Virtual::new((640.0, 480.0)), &mut out));
            let icons: Vec<&HudQuad> = out
                .iter()
                .filter(|q| q.texture.starts_with("voice_"))
                .collect();
            assert_eq!(icons.len(), 1, "{icon}");
            assert_eq!(&*icons[0].texture, icon);
            let xs = icons[0].verts.map(|v| v[0]);
            let ys = icons[0].verts.map(|v| v[1]);
            let span = |a: [f32; 4]| {
                a.iter().fold(f32::MIN, |m, &v| m.max(v))
                    - a.iter().fold(f32::MAX, |m, &v| m.min(v))
            };
            assert!(
                (span(xs) - 13.0).abs() < 0.01 && (span(ys) - 13.0).abs() < 0.01,
                "{:?}",
                icons[0].verts
            );
        }
    }

    /// `CG_Draw2D` paints the HUD menus only past `pm_type` 4.
    #[test]
    fn the_talker_list_names_each_talker() {
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let loc = Localized::load(&fs, "english");
        let clients = vec![client(0, "vcodplay", 0), client(3, "^1talker", 0)];
        let draw = |pm_type: u32, voice: VoiceShown| {
            use vcod_cod2::net::fields::PLAYER_STATE_FIELDS;
            let mut ps = vcod_cod2::net::PlayerState2::default();
            ps.f[field_index(&PLAYER_STATE_FIELDS, "pm_type")] = pm_type;
            let snap = snap(ps, Vec::new(), clients.clone());
            let cs = ConfigStrings::default();
            let f = frame(&snap, &cs);
            let mut hud = Cod2Hud {
                voice,
                ..Cod2Hud::default()
            };
            hud.build(
                &f,
                &Default::default(),
                &fs,
                &loc,
                (640.0, 480.0),
                1000,
                0.0,
                &|d| d.to_string(),
            )
        };
        let voice = VoiceShown {
            own: true,
            talkers: vec![3],
            muted: 0,
        };
        let out = draw(0, voice.clone());
        let icons = out.iter().filter(|q| *q.texture == *"voice_on").count();
        assert_eq!(icons, 2, "our own icon and the talker's");
        // The free spectator's HUD draws no menus.
        let out = draw(4, voice);
        assert!(!out.iter().any(|q| *q.texture == *"voice_on"));
    }
}
