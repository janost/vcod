//! The front end's half of the menus (cod4-front-end.md 3, 5 and 6): the `uiScript`s the main
//! menu's screens run with no game up and the feeders their list boxes read. What the client has to
//! carry out goes into [`Front::requests`], the menu sounds into [`Front::sounds`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use vcod_cod4::assets::ui::{ExpEntry, MultiDef, TypeData};
use vcod_cod4::menuexp::{Value, atoi};
use vcod_cod4::net::parse::Gamestate;
use vcod_cod4::scriptmenu::{Cmd, ScriptMenu};
use vcod_common::game_dir::Home;
use vcod_common::net::cdkey::{self, KeyGame};

use super::ScriptMenus;
use crate::frontend::create::{BOT_ROWS, bot_row_heights};

/// The `ui_mp` menus' `feeder` numbers of `mods_menu`'s and `player_profile`'s list boxes.
pub const FEEDER_MODS: f32 = 9.0;
pub const FEEDER_PROFILES: f32 = 24.0;
/// The characters of a mod's `description.txt` the list shows (`FS_GetModList`
/// reads 0x30).
const DESCRIPTION_CHARS: usize = 0x30;
/// `UI_CreatePlayerProfile` refuses past 64 profiles, and keeps a new
/// name's first 31 bytes (cod4-front-end.md 3).
const MAX_PROFILES: usize = 64;
const PROFILE_NAME_BYTES: usize = 31;

/// The settings `createserver` and its game type pages set, which a
/// server started from the menu takes when they have a value.
pub const SERVER_DVARS: [&str; 9] = [
    "sv_hostname",
    "sv_maxclients",
    "sv_minping",
    "sv_maxping",
    "g_password",
    "sv_voice",
    "scr_teambalance",
    "g_allowvote",
    "sv_punkbuster",
];

/// What 1.7 registers [`SERVER_DVARS`] at (`iw3mp.exe` 0x5300a3.., 0x54192e) where no startup
/// config sets them. PunkBuster's 1 is left out: `vcod-server` has none.
pub const REGISTERED: [(&str, &str); 5] = [
    ("sv_hostname", "CoD4Host"),
    ("sv_minping", "0"),
    ("sv_maxping", "0"),
    ("sv_voice", "0"),
    ("g_allowvote", "1"),
];

/// Adds [`BOT_ROWS`] to `createserver`, each a copy of the row that picks `ui_dedicated`.
pub fn add_bot_rows(defs: &mut HashMap<String, ScriptMenu>) {
    let layout = defs.get_mut("createserver").and_then(|d| d.layout.as_mut());
    let Some(items) = layout.map(|l| &mut Arc::make_mut(l).items) else {
        return;
    };
    let dedicated = (items.iter()).find(|i| i.dvar.as_deref() == Some("ui_dedicated"));
    let Some((align, y)) = dedicated.map(|i| (i.align, i.rect[1])) else {
        return;
    };
    // The settings column is what hangs from its corner of the screen.
    let ys: Vec<f32> = (items.iter())
        .filter(|i| i.align == align)
        .map(|i| i.rect[1])
        .collect();
    let mut rows = Vec::new();
    // The stock rows light up at `ui_highlight` 1 to 12.
    for ((row, to), lit) in BOT_ROWS.iter().zip(bot_row_heights(&ys, y)).zip(101..) {
        for i in items.iter().filter(|i| i.align == align && i.rect[1] == y) {
            let mut i = i.clone();
            i.rect[1] = to;
            for e in Arc::make_mut(&mut i.exps.visible) {
                if let ExpEntry::Int(n) = e {
                    *n = lit;
                }
            }
            for e in Arc::make_mut(&mut i.exps.text) {
                if let ExpEntry::Str(s) = e {
                    *s = row.label.into();
                }
            }
            for c in &mut i.on_focus {
                if let Cmd::SetLocal(_, Value::Int(n)) = c {
                    *n = lit;
                }
            }
            if i.dvar.is_some() {
                i.dvar = Some(row.cvar.into());
                i.type_data = TypeData::Multi(MultiDef {
                    labels: row.choices.iter().map(|(l, _)| l.to_string()).collect(),
                    values: row.choices.iter().map(|&(_, v)| v).collect(),
                    ..MultiDef::default()
                });
            }
            rows.push(i);
        }
    }
    let end = items.iter().rposition(|i| i.align == align);
    let end = end.map_or(0, |i| i + 1);
    items.splice(end..end, rows);
}

/// A dvar the front end keeps in the UI's table, vcod having no cvar for it.
pub fn ui_table_dvar(name: &str) -> bool {
    name.get(..3).is_some_and(|p| p.eq_ignore_ascii_case("ui_"))
        || SERVER_DVARS.iter().any(|d| d.eq_ignore_ascii_case(name))
        || CDKEY_DVARS.iter().any(|d| d.eq_ignore_ascii_case(name))
}

/// `cdkey_menu`'s fields: the key's four quarters and its check.
const CDKEY_DVARS: [&str; 5] = ["cdkey1", "cdkey2", "cdkey3", "cdkey4", "cdkey5"];

/// What a front-end script asks the client to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    /// `uiScript StartServer`: `ui_dedicated`, the picked game type and map, and the settings
    /// `cvars` as (name, value).
    StartServer {
        map: String,
        gametype: String,
        dedicated: i32,
        cvars: Vec<(String, String)>,
    },
    /// `uiScript RunMod` (`fs_game` `mods/<dir>` and a `vid_restart`), or
    /// `ClearMods` (`None`).
    RunMod(Option<String>),
    /// `uiScript loadPlayerProfile` (`Com_ChangePlayerProfile`).
    LoadProfile(String),
    /// `uiScript deletePlayerProfile` removed this profile's directory.
    ProfileDeleted(String),
    /// A script failed: what `App::tell_player` shows.
    Tell(String),
}

/// The front end's state past the menus.
#[derive(Clone, Debug, Default)]
pub struct Front {
    pub requests: Vec<Request>,
    /// `error_popmenu` holds an `App::tell_player` line, over a menu it goes back to.
    told: bool,
    /// The aliases the menus' `play` played.
    pub sounds: Vec<String>,
    /// Whose `mods/` the list reads.
    pub home: Option<Home>,
    /// The directory holding `players/profiles/`.
    pub players_root: Option<PathBuf>,
    /// Each directory under `mods/` and what it lists as (its `description.txt`, else its name).
    pub mods: Vec<(String, String)>,
    mod_pick: usize,
    /// By name; the pick is `ui_playerProfileSelected`.
    pub profiles: Vec<String>,
}

/// `FS_GetModList`: each directory under `mods` with its
/// description, by name.
pub fn mod_list(home: &Home) -> Vec<(String, String)> {
    let mut names: Vec<String> = (home.layer("mods").iter())
        .filter_map(|d| std::fs::read_dir(&d.path).ok())
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort_by_key(|n| n.to_ascii_lowercase());
    names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    names
        .into_iter()
        .map(|name| {
            let file = Path::new("mods").join(&name).join("description.txt");
            let desc = (home.dirs(file).iter())
                .find_map(|f| std::fs::read(f).ok())
                .map(|b| {
                    let text = vcod_common::text::utf8_or_latin1(b);
                    let text: String = text.chars().take(DESCRIPTION_CHARS).collect();
                    text.trim().to_string()
                })
                .filter(|d| !d.is_empty())
                .unwrap_or_else(|| name.clone());
            (name, desc)
        })
        .collect()
}

/// By name.
pub fn profile_list(root: &Path) -> Vec<String> {
    let Some(dir) = find_dir(root, "players").and_then(|p| find_dir(&p, "profiles")) else {
        return Vec::new();
    };
    let mut out: Vec<String> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    out.sort_by_key(|n| n.to_ascii_lowercase());
    out
}

/// `Com_SetInitialPlayerProfile`: `players/profiles/active.txt`'s first
/// word, when that profile's directory exists.
pub fn active_profile(root: &Path) -> Option<String> {
    let dir = find_dir(root, "players").and_then(|p| find_dir(&p, "profiles"))?;
    let text = std::fs::read_to_string(dir.join("active.txt")).ok()?;
    let name = text.split_whitespace().next()?;
    profile_list(root)
        .into_iter()
        .find(|p| p.eq_ignore_ascii_case(name))
}

/// `None` without the directory.
pub fn profile_dir(root: &Path, name: &str) -> Option<PathBuf> {
    let dir = find_dir(root, "players").and_then(|p| find_dir(&p, "profiles"))?;
    find_dir(&dir, name)
}

/// `players/profiles` under `root`, as it is on disk, else where 1.7
/// creates it.
pub fn profiles_root(root: &Path) -> PathBuf {
    let players = find_dir(root, "players").unwrap_or_else(|| root.join("players"));
    find_dir(&players, "profiles").unwrap_or_else(|| players.join("profiles"))
}

/// `Com_NewPlayerProfile`: false when the directory cannot be made. A name that would leave it (a
/// separator, `.` or `..`) is refused; retail's file field never lets one be typed.
pub fn create_profile(root: &Path, name: &str) -> bool {
    let Some(dir) = vcod_common::game_dir::confined_component(&profiles_root(root), name) else {
        log::warn!("cod4 front end: profile name {name:?} refused");
        return false;
    };
    match std::fs::create_dir_all(&dir) {
        Ok(()) => true,
        Err(e) => {
            log::warn!("Unable to create new profile path: {}: {e}", dir.display());
            false
        }
    }
}

/// `Com_DeletePlayerProfile`: false when there is no such directory or it cannot be removed.
pub fn delete_profile(root: &Path, name: &str) -> bool {
    let Some(dir) = profile_dir(root, name).filter(|_| !name.is_empty()) else {
        return false;
    };
    std::fs::remove_dir_all(&dir)
        .inspect_err(|e| log::warn!("cannot delete {}: {e}", dir.display()))
        .is_ok()
}

/// `dir/name` as it is on disk, an exact match first. Read off the listing: on a case-folding file
/// system `alpha` is a directory too, under the wrong name.
fn find_dir(dir: &Path, name: &str) -> Option<PathBuf> {
    let exact = vcod_common::game_dir::confined_component(dir, name)?;
    let Ok(list) = std::fs::read_dir(dir) else {
        return exact.is_dir().then_some(exact);
    };
    let mut hit = None;
    for e in list.flatten() {
        let file = e.file_name();
        let file = file.to_string_lossy();
        if file.eq_ignore_ascii_case(name) && e.path().is_dir() {
            if file == name {
                return Some(e.path());
            }
            hit.get_or_insert(e.path());
        }
    }
    hit
}

impl ScriptMenus {
    /// `text` in `error_popmenu` over the menu that is up. False with no such menu in the zones, or
    /// while it shows another text.
    pub fn tell(
        &mut self,
        title: String,
        text: &str,
        gs: &Gamestate,
        out: &mut Vec<String>,
    ) -> bool {
        let popup = crate::cod4_front::ERROR_POPUP;
        let up = |m: &super::OpenMenu| m.name.eq_ignore_ascii_case(popup);
        if !self.defs.contains_key(popup) || self.below.iter().chain(&self.open).any(up) {
            return false;
        }
        self.ui.dvars.insert("com_errortitle".into(), title);
        self.ui
            .dvars
            .insert("com_errormessage".into(), text.to_string());
        self.front.told = self.open.is_some();
        out.extend(self.open_by_name(popup, gs));
        true
    }

    /// The popup's `open main` (its Exit and Esc) after a [`Self::tell`] is left out once, so that
    /// the menu under it stays.
    pub(super) fn keeps_menu(&mut self, from: &str, opens: &str) -> bool {
        from.eq_ignore_ascii_case(crate::cod4_front::ERROR_POPUP)
            && opens.eq_ignore_ascii_case("main")
            && std::mem::take(&mut self.front.told)
    }

    /// A front-end `uiScript`; false when it is not one.
    pub(crate) fn front_script(
        &mut self,
        name: &str,
        args: &[String],
        gs: &Gamestate,
        out: &mut Vec<String>,
        depth: u32,
    ) -> bool {
        let players = self.front.players_root.clone();
        match name.to_ascii_lowercase().as_str() {
            // `Cmd_ExecuteSingleCommand(.., "quit")`.
            "quit" => self.console.push("quit".into()),
            "startserver" => self.start_server(),
            "loadmods" => {
                self.front.mods = self.front.home.as_ref().map(mod_list).unwrap_or_default();
                self.front.mod_pick = 0;
            }
            "runmod" => {
                if let Some((dir, _)) = self.front.mods.get(self.front.mod_pick) {
                    let game = format!("mods/{dir}");
                    self.front.requests.push(Request::RunMod(Some(game)));
                }
            }
            "clearmods" => self.front.requests.push(Request::RunMod(None)),
            "addplayerprofiles" => {
                self.front.profiles = players.as_deref().map(profile_list).unwrap_or_default();
                self.profile_count();
            }
            // `UI_SelectActivePlayerProfile`: the list's pick follows
            // `com_playerProfile`, when it is listed.
            "selectactiveplayerprofile" => {
                let active = self.dvar("com_playerProfile").unwrap_or_default();
                if let Some(row) = self.profile_row(&active) {
                    self.select_profile(row);
                }
            }
            "createplayerprofile" => self.create_profile(gs, out, depth),
            "deleteplayerprofile" => self.delete_profile(gs, out, depth),
            // `Com_ChangePlayerProfile`: the client writes `active.txt` and switches to the
            // profile's config.
            "loadplayerprofile" => {
                let picked = self.dvar("ui_playerProfileSelected").unwrap_or_default();
                let active = self.dvar("com_playerProfile").unwrap_or_default();
                let listed = self
                    .profile_row(&picked)
                    .map(|r| self.front.profiles[r].clone());
                let picked = listed.unwrap_or_default();
                let exists = players
                    .as_deref()
                    .is_some_and(|r| profile_dir(r, &picked).is_some());
                if !picked.is_empty() && !picked.eq_ignore_ascii_case(&active) && exists {
                    self.ui
                        .dvars
                        .insert("com_playerprofile".into(), picked.clone());
                    self.front.requests.push(Request::LoadProfile(picked));
                }
            }
            // `error_popmenu`'s dismissal.
            "clearerror" => {
                self.ui
                    .dvars
                    .insert("com_errormessage".into(), String::new());
            }
            "closemenuondvar" | "closemenuondvarnot" => {
                let [dvar, value, menu] =
                    [0, 1, 2].map(|i| args.get(i).cloned().unwrap_or_default());
                let is = self.dvar(&dvar).unwrap_or_default() == value;
                if is == name.eq_ignore_ascii_case("closeMenuOnDvar") {
                    self.close_named(&menu, gs, out, depth + 1);
                }
            }
            // `iw3mp.exe` 0x545cdf, `CL_GetCDKey` 0x475ef0: the quarters show with 16 characters,
            // the check with 4.
            "getcdkey" => {
                let (key, check) = cdkey::menu_key(KeyGame::Cod4);
                for i in 1..=5 {
                    self.set_dvar(&format!("cdkey{i}"), "");
                }
                if let Some(quarters) = key_quarters(&key) {
                    for (i, q) in quarters.iter().enumerate() {
                        self.set_dvar(&format!("cdkey{}", i + 1), q);
                    }
                }
                if check.len() == 4 {
                    self.set_dvar("cdkey5", &check);
                }
            }
            // 0x545e8a, `CL_CDKeyValidate` 0x4712e0, `CL_SetCDKey` 0x475f70, whose registry write
            // vcod leaves out.
            "verifycdkey" => {
                let field = |i: u32| self.dvar(&format!("cdkey{i}")).unwrap_or_default();
                let key: String = (1..=4).map(field).collect();
                let check = field(5);
                let ok = cdkey::valid(&key, &check);
                let msg = if ok {
                    "EXE_CDKEYVALID"
                } else {
                    "EXE_CDKEYINVALID"
                };
                let text = (self.strings.as_ref())
                    .and_then(|l| l.get(msg))
                    .unwrap_or(msg)
                    .to_string();
                self.set_dvar("ui_cdkeyvalid", &text);
                if ok {
                    let saved = cdkey::store(KeyGame::Cod4, &key, &check, false);
                    self.front.requests.extend(saved.err().map(Request::Tell));
                }
            }
            // No single player, no list refresh in the front end's own
            // scripts (the browser's are its own), nothing to sort.
            "startsingleplayer" | "stoprefresh" | "loadarenas" | "sortplayerprofiles" => {
                log::debug!("cod4 front end: uiScript {name}: nothing to do");
            }
            _ => return false,
        }
        true
    }

    fn profile_count(&mut self) {
        let n = self.front.profiles.len().to_string();
        self.ui.dvars.insert("ui_playerprofilecount".into(), n);
    }

    /// Matches `name` in any case.
    fn profile_row(&self, name: &str) -> Option<usize> {
        (!name.is_empty())
            .then(|| {
                self.front
                    .profiles
                    .iter()
                    .position(|p| p.eq_ignore_ascii_case(name))
            })
            .flatten()
    }

    /// Every open profile list box picks `row`.
    fn select_profile(&mut self, row: usize) {
        for m in self.below.iter_mut().chain(self.open.as_mut()) {
            let Some(layout) = &m.layout else {
                continue;
            };
            for (i, it) in layout.items.iter().enumerate() {
                if it.feeder == FEEDER_PROFILES {
                    let start = m.lists.get(&i).map_or(0, |l| l.0.min(row));
                    m.lists.insert(i, (start, row));
                }
            }
        }
        self.front_feeder_select(FEEDER_PROFILES, row);
    }

    /// `UI_CreatePlayerProfile` of `ui_playerProfileNameNew`; a popup says why when the list is
    /// full, the name is taken or the directory cannot be made.
    fn create_profile(&mut self, gs: &Gamestate, out: &mut Vec<String>, depth: u32) {
        let new = self.dvar("ui_playerProfileNameNew").unwrap_or_default();
        if new.is_empty() {
            return;
        }
        let mut cut = PROFILE_NAME_BYTES.min(new.len());
        while !new.is_char_boundary(cut) {
            cut -= 1;
        }
        let name = new[..cut].to_string();
        self.ui
            .dvars
            .insert("ui_playerprofilenamenew".into(), String::new());
        let popup = if self.front.profiles.len() >= MAX_PROFILES {
            Some("profile_create_too_many_popmenu")
        } else if self.profile_row(&name).is_some() {
            Some("profile_exists_popmenu")
        } else if !self
            .front
            .players_root
            .as_deref()
            .is_some_and(|r| create_profile(r, &name))
        {
            Some("profile_create_fail_popmenu")
        } else {
            None
        };
        if let Some(menu) = popup {
            self.push_menu(menu, gs, out, depth + 1);
            return;
        }
        self.front.profiles.push(name.clone());
        self.front.profiles.sort_by_key(|n| n.to_ascii_lowercase());
        self.profile_count();
        if let Some(row) = self.profile_row(&name) {
            self.select_profile(row);
        }
    }

    /// `UI_DeletePlayerProfile` of `ui_playerProfileSelected`; the active profile's delete clears
    /// `com_playerProfile`.
    fn delete_profile(&mut self, gs: &Gamestate, out: &mut Vec<String>, depth: u32) {
        if self.front.profiles.is_empty() {
            return;
        }
        let sel = self.dvar("ui_playerProfileSelected").unwrap_or_default();
        let row = self.profile_row(&sel);
        let removed = row.is_some()
            && self
                .front
                .players_root
                .as_deref()
                .is_some_and(|r| delete_profile(r, &sel));
        let Some(row) = row.filter(|_| removed) else {
            self.push_menu("profile_delete_fail_popmenu", gs, out, depth + 1);
            return;
        };
        let active = self.dvar("com_playerProfile").unwrap_or_default();
        if active.eq_ignore_ascii_case(&sel) {
            self.ui
                .dvars
                .insert("com_playerprofile".into(), String::new());
        }
        let name = self.front.profiles.remove(row);
        self.front.requests.push(Request::ProfileDeleted(name));
        if self.front.profiles.is_empty() {
            self.ui
                .dvars
                .insert("ui_playerprofileselected".into(), String::new());
        } else {
            self.select_profile(row.min(self.front.profiles.len() - 1));
        }
        self.profile_count();
    }

    /// `uiScript StartServer`; `ui_dedicated` is clamped to 0..2.
    fn start_server(&mut self) {
        let at = |m: &ScriptMenus, d: &str| usize::try_from(atoi(&m.dvar(d).unwrap_or_default()));
        let map = at(self, "ui_currentNetMap")
            .ok()
            .and_then(|i| self.lists.maps.get(i))
            .map(|a| a.map.clone());
        let gametype = at(self, "ui_netGameType")
            .ok()
            .and_then(|i| self.lists.gametypes.get(i))
            .map(|(g, _)| g.clone());
        let (Some(map), Some(gametype)) = (map, gametype) else {
            let why = crate::frontend::create::NO_MAP.into();
            self.front.requests.push(Request::Tell(why));
            return;
        };
        let dedicated = atoi(&self.dvar("ui_dedicated").unwrap_or_default()).clamp(0, 2);
        // The game type pages' `scr_*` settings, by name.
        let bots = BOT_ROWS.iter().map(|r| &r.cvar);
        let mut names: Vec<String> = (SERVER_DVARS.iter().chain(bots))
            .map(|d| d.to_string())
            .collect();
        let mut scr: Vec<String> = (self.ui.dvars.keys())
            .filter(|d| d.starts_with("scr_"))
            .cloned()
            .collect();
        scr.sort();
        names.extend(scr);
        let cvars = names
            .into_iter()
            .filter_map(|d| {
                let v = self.dvar(&d)?;
                (!v.is_empty()).then_some((d, v))
            })
            .collect();
        self.front.requests.push(Request::StartServer {
            map,
            gametype,
            dedicated,
            cvars,
        });
    }

    /// The front end's feeders' row counts, `None` for another feeder.
    pub(super) fn front_feeder_count(&self, feeder: f32) -> Option<usize> {
        if feeder == FEEDER_MODS {
            Some(self.front.mods.len())
        } else if feeder == FEEDER_PROFILES {
            Some(self.front.profiles.len())
        } else {
            None
        }
    }

    pub(super) fn front_feeder_text(&self, feeder: f32, row: usize) -> Option<String> {
        if feeder == FEEDER_MODS {
            Some(
                self.front
                    .mods
                    .get(row)
                    .map(|(_, d)| d.clone())
                    .unwrap_or_default(),
            )
        } else if feeder == FEEDER_PROFILES {
            Some(self.front.profiles.get(row).cloned().unwrap_or_default())
        } else {
            None
        }
    }

    /// A front-end feeder's pick; false for another feeder.
    pub(super) fn front_feeder_select(&mut self, feeder: f32, row: usize) -> bool {
        if feeder == FEEDER_MODS {
            self.front.mod_pick = row;
        } else if feeder == FEEDER_PROFILES {
            let name = self.front.profiles.get(row).cloned().unwrap_or_default();
            self.ui
                .dvars
                .insert("ui_playerprofileselected".into(), name);
        } else {
            return false;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As 1.7 writes them; a description shows its first 0x30 bytes.
    #[test]
    fn cod4_front_lists_read_mods_and_profiles() {
        let root = tempfile::tempdir().unwrap();
        let r = root.path();
        for d in [
            "Mods/ModWarfare",
            "Mods/plain",
            "players/profiles/Alpha",
            "players/profiles/bravo",
        ] {
            std::fs::create_dir_all(r.join(d)).unwrap();
        }
        std::fs::write(r.join("Mods/ModWarfare/description.txt"), [0xfc; 0x40]).unwrap();
        std::fs::write(r.join("players/profiles/active.txt"), "BRAVO\n").unwrap();
        assert_eq!(
            mod_list(&r.into()),
            [
                ("ModWarfare".to_string(), "\u{fc}".repeat(0x30)),
                ("plain".to_string(), "plain".to_string())
            ]
        );
        assert_eq!(profile_list(r), ["Alpha", "bravo"]);
        assert_eq!(active_profile(r).as_deref(), Some("bravo"));
        assert_eq!(
            profile_dir(r, "alpha"),
            Some(r.join("players/profiles/Alpha"))
        );
        std::fs::write(r.join("players/profiles/active.txt"), "charlie").unwrap();
        assert_eq!(active_profile(r), None);
        #[cfg(unix)]
        {
            let link = |to: &str, at: &str| {
                std::os::unix::fs::symlink(r.join(to), r.join(at)).unwrap();
            };
            link("Mods/plain", "Mods/zlinked");
            link("players/profiles/Alpha", "players/profiles/charlie");
            assert_eq!(mod_list(&r.into())[2].0, "zlinked", "a symlinked mod");
            let active = active_profile(r);
            assert_eq!(active.as_deref(), Some("charlie"), "a symlinked profile");
        }
    }

    #[test]
    fn cod4_profile_scripts_stay_in_players_profiles() {
        let root = tempfile::tempdir().unwrap();
        let r = root.path();
        let profiles = r.join("players/profiles");
        std::fs::create_dir_all(profiles.join("Alpha")).unwrap();
        // `players/x`, one level up, and a directory outside the install
        std::fs::create_dir_all(r.join("players/x")).unwrap();
        let outside = tempfile::tempdir().unwrap();
        let abs = outside.path().to_str().unwrap().to_string();
        let mut m = ScriptMenus::front_end();
        m.front.players_root = Some(r.to_path_buf());
        let gs = Gamestate::default();
        let mut out = Vec::new();
        assert!(m.front_script("addPlayerProfiles", &[], &gs, &mut out, 0));
        for bad in ["../x", abs.as_str(), "C:x"] {
            m.set_dvar("ui_playerProfileSelected", bad);
            m.front_script("loadPlayerProfile", &[], &gs, &mut out, 0);
            assert!(m.front.requests.is_empty(), "{bad}");
            assert_eq!(profile_dir(r, bad), None, "{bad}");
            assert!(!delete_profile(r, bad), "{bad}");
            m.set_dvar("ui_playerProfileNameNew", &format!("{bad}/new"));
            m.front_script("createPlayerProfile", &[], &gs, &mut out, 0);
        }
        assert!(r.join("players/x").is_dir());
        assert!(outside.path().is_dir());
        assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0);
        assert_eq!(profile_list(r), ["Alpha"]);
        m.set_dvar("ui_playerProfileSelected", "alpha");
        m.front_script("loadPlayerProfile", &[], &gs, &mut out, 0);
        assert_eq!(m.front.requests, [Request::LoadProfile("Alpha".into())]);
    }
}

/// As `CL_GetCDKey` copies them: by retail's bytes, one character each.
fn key_quarters(key: &str) -> Option<[String; 4]> {
    let b = vcod_common::text::latin1_bytes(key);
    (b.len() == 16)
        .then(|| std::array::from_fn(|i| vcod_common::text::latin1(&b[i * 4..i * 4 + 4])))
}

#[cfg(test)]
mod key_tests {
    #[test]
    fn a_key_splits_by_retails_bytes() {
        let q = super::key_quarters("ABC\u{e9}DEFGHIJKLMNO").unwrap();
        assert_eq!(q[0], "ABC\u{e9}");
        assert_eq!(q[3], "LMNO");
        assert_eq!(super::key_quarters("ABCD").map(|_| ()), None);
    }
}
