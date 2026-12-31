//! Client cvars the server sets with `v`, `CG_MapRestart` and the 140/204 configstring mirror, all
//! written into the console's cvar store, where the last write wins
//! (docs/research/cod11-hud-protocol.md, section 0).

use std::collections::{HashMap, HashSet};

use crate::console::shell::{Effect, Shell, is_local};
use vcod_common::net::protocol::{CS_LAYOUT_V1, CsLayout};

/// The names the server set this connection, keyed lowercase; their values are the console's. A
/// name not yet written reads the mirror.
pub struct ClientCvars {
    set: HashSet<String>,
    /// Where the mirror sits: configstrings 140..=203 name the cvars and
    /// 204..=267 hold their values on 1.1, United Offensive's 149 and 277
    /// blocks hold 128 each (`CsLayout`).
    layout: CsLayout,
}

impl Default for ClientCvars {
    fn default() -> Self {
        Self {
            set: HashSet::new(),
            layout: CS_LAYOUT_V1,
        }
    }
}

impl ClientCvars {
    /// The connection's configstring layout.
    pub fn set_layout(&mut self, layout: CsLayout) {
        self.layout = layout;
    }

    /// The name slots and the offset to each one's value.
    fn mirror(&self) -> (std::ops::RangeInclusive<usize>, usize) {
        let (first, last) = self.layout.cvar_names;
        (first..=last, self.layout.cvar_values - first)
    }

    /// `trap_Cvar_Set` from the cgame: trap 9 (CoDMP.exe 0x402331) is `Cvar_Set2` with `force`, so
    /// a server-set cvar lands whatever its flags. Returns what the set asks of the caller.
    fn server_set(&mut self, shell: &mut Shell, name: &str, value: &str) -> Vec<Effect> {
        let out = shell.server_set(name, value);
        if !is_local(name) && shell.cvar(name).is_some() {
            self.set.insert(name.to_lowercase());
        }
        out
    }

    /// `v <name> "<value>"` (cgame 0x30030550, UO 0x3003d570): the cgame
    /// sets the cvar. `None` when the command is not a `v`.
    pub fn on_server_command(
        &mut self,
        tokens: &[String],
        shell: &mut Shell,
    ) -> Option<Vec<Effect>> {
        if tokens.first().map(String::as_str) != Some("v") {
            return None;
        }
        let name = tokens.get(1)?;
        let value = tokens.get(2).map_or("", String::as_str);
        Some(self.server_set(shell, name, value))
    }

    /// `CG_MapRestart`'s `trap_Cvar_Set`s (1.1 cgame 0x3002ca60, uo 0x30039500; events doc 9.8).
    /// `cl_stance`'s reset is the caller's: vcod keeps the stance in its input, not a cvar.
    pub fn on_map_restart(&mut self, shell: &mut Shell) -> Vec<Effect> {
        // The cgame's own write, not the server's: it stays, as the respawn reset's does.
        let mut out = shell.force("cl_run", "1");
        for (name, value) in [("cg_thirdperson", "0"), ("cg_objectivetext", "")] {
            out.extend(self.server_set(shell, name, value));
        }
        out
    }

    /// The cgame's mirror writer (1.1 0x3002bc60, 1.5 0x3002d0f0, UO 0x30038430), run by `CG_Init`
    /// and by every change to a slot of either block ([`Self::in_mirror`]), all pairs again. A
    /// console `set` between two writes holds until the next.
    pub fn apply_mirror(&mut self, configstrings: &[String], shell: &mut Shell) -> Vec<Effect> {
        let pairs: Vec<(String, String)> = self
            .mirrored(configstrings)
            .map(|(n, v)| (n.to_owned(), v.to_owned()))
            .collect();
        let mut out = Vec::new();
        for (name, value) in pairs {
            out.extend(self.server_set(shell, &name, &value));
        }
        out
    }

    /// Whether configstring `index` is a mirror name or value slot (cgame 1.1 0x3002c72a, UO
    /// 0x30038f35).
    pub fn in_mirror(&self, index: usize) -> bool {
        let (names, offset) = self.mirror();
        (*names.start()..=*names.end() + offset).contains(&index)
    }

    /// The mirror's pairs in slot order, stopping at the first empty name (1.1 0x3002bc60, UO
    /// 0x30038430).
    fn mirrored<'a>(
        &self,
        configstrings: &'a [String],
    ) -> impl Iterator<Item = (&'a str, &'a str)> {
        let (names, offset) = self.mirror();
        names
            .map(move |i| {
                let name = configstrings.get(i).map_or("", String::as_str);
                let value = configstrings.get(i + offset).map_or("", String::as_str);
                (name, value)
            })
            .take_while(|(name, _)| !name.is_empty())
    }

    /// A server-set cvar's console value, else the mirror entry under a case-insensitive name
    /// match, else the console's.
    pub fn get(&self, name: &str, configstrings: &[String], shell: &Shell) -> Option<String> {
        let key = name.to_lowercase();
        if !self.set.contains(&key)
            && let Some((_, v)) = self
                .mirrored(configstrings)
                .find(|(n, _)| n.eq_ignore_ascii_case(name))
        {
            return Some(v.to_owned());
        }
        shell.cvar(name).map(str::to_owned)
    }

    /// The mirror's values with the server-set cvars' console values over them, keyed lowercase.
    pub fn all(&self, configstrings: &[String], shell: &Shell) -> HashMap<String, String> {
        let mut out: HashMap<String, String> = self
            .mirrored(configstrings)
            .map(|(n, v)| (n.to_lowercase(), v.to_owned()))
            .collect();
        out.extend(
            self.set
                .iter()
                .filter_map(|k| Some((k.clone(), shell.cvar(k)?.to_owned()))),
        );
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::shell::MAX_CVARS;

    fn toks(s: &str) -> Vec<String> {
        s.split(' ').map(str::to_string).collect()
    }

    /// The names it made, and the console's own, still take a `v` past the table's size.
    #[test]
    fn the_server_makes_at_most_max_cvars_names() {
        let mut c = ClientCvars::default();
        let mut shell = Shell::new();
        for i in 0..MAX_CVARS + 50 {
            c.on_server_command(&toks(&format!("v junk{i} 1")), &mut shell);
        }
        assert_eq!(shell.cvar(&format!("junk{}", MAX_CVARS - 1)), Some("1"));
        assert_eq!(shell.cvar(&format!("junk{MAX_CVARS}")), None);
        c.on_server_command(&toks("v junk0 2"), &mut shell);
        c.on_server_command(&toks("v cg_drawGun 0"), &mut shell);
        assert_eq!(shell.cvar("junk0"), Some("2"));
        assert_eq!(shell.cvar("cg_drawGun"), Some("0"));

        // A systeminfo shares the count; the console's own names still set.
        let info: String = (0..1100).map(|i| format!(r"\info{i}\1")).collect();
        let info = format!(r"{info}\rate\5000\sv_cheats\1\fs_game\m");
        shell.apply_systeminfo(&info);
        assert_eq!(shell.cvar("info0"), None);
        for (name, value) in [("rate", "5000"), ("sv_cheats", "1"), ("fs_game", "m")] {
            assert_eq!(shell.cvar(name), Some(value));
        }
    }

    /// What the server only set, or the player set since, stays.
    #[test]
    fn the_servers_cvars_go_with_the_connection() {
        let mut shell = Shell::new();
        let info: String = (0..1100).map(|i| format!(r"\info{i}\1")).collect();
        shell.apply_systeminfo(&format!(r"{info}\rate\5000"));
        assert_eq!(shell.cvar(&format!("info{}", MAX_CVARS - 1)), Some("1"));
        assert_eq!(shell.cvar(&format!("info{MAX_CVARS}")), None);
        shell.execute("seta info1 mine");
        shell.connection_ended();
        assert_eq!(shell.cvar("info0"), None);
        assert_eq!(shell.cvar("info1"), Some("mine"));
        assert_eq!(shell.cvar("rate"), Some("25000"), "his own again");
        shell.apply_systeminfo(r"\next\1");
        assert_eq!(shell.cvar("next"), Some("1"));
    }

    /// What a server writes over a saved option, in every way it can.
    #[test]
    fn a_saved_option_is_the_servers_until_the_connection_ends() {
        use crate::console::shell::Origin;
        use vcod_common::game::Game;
        for game in [Game::Cod1, Game::Cod2, Game::Cod4] {
            let mut shell = Shell::of(game);
            let mut c = ClientCvars::default();
            let saved = |shell: &Shell, name: &str| {
                let line = format!("seta {name} \"");
                let text = shell.config_text();
                let value = text.lines().find_map(|l| l.strip_prefix(&line));
                value.unwrap_or_default().trim_end_matches('"').to_string()
            };
            shell.execute("seta r_fastsky 0; set sensitivity 3; set m_yaw 0.03; set name Me");
            shell.execute("set cl_run 0; set rate 20000; set snaps 30; set cg_marks 1");
            shell.set_for_run("cg_brass", "0");
            c.on_server_command(&toks("v r_drawSun 0"), &mut shell);
            c.on_server_command(&toks("v r_fastsky 1"), &mut shell);
            c.on_server_command(&toks("v cg_brass 1"), &mut shell);
            c.on_server_command(&toks("v cg_marks 0"), &mut shell);
            let mut cs = vec![String::new(); 300];
            (cs[140], cs[204]) = ("sensitivity".into(), "99".into());
            c.apply_mirror(&cs, &mut shell);
            shell.apply_systeminfo(r"\rate\5000\fs_game\sent");
            shell.execute_as("set m_yaw 1; toggle cl_freelook", Origin::Server);
            shell.lend("name", "Evil");
            c.on_server_command(&toks("v name Worse"), &mut shell);
            // A second write, as after a map change, takes no server's value for the player's.
            c.on_server_command(&toks("v r_drawSun 2"), &mut shell);
            for (name, live, own) in [
                ("r_drawSun", "2", "1"),
                ("r_fastsky", "1", "0"),
                ("sensitivity", "99", "3"),
                ("rate", "5000", "20000"),
                ("m_yaw", "1", "0.03"),
                ("cl_freelook", "0", "1"),
                ("name", "Worse", "Me"),
            ] {
                assert_eq!(shell.cvar(name), Some(live), "{game:?} {name} works");
                assert_eq!(saved(&shell, name), own, "{game:?} {name} saved");
            }
            assert_eq!(
                saved(&shell, "cg_brass"),
                "1",
                "{game:?} the command line's"
            );

            // His own set, of the server's value too, and the cgame's reset.
            let out = shell.execute("set cg_marks 0; set snaps 25");
            assert!(out.contains(&Effect::SaveConfig), "{game:?}");
            c.on_map_restart(&mut shell);
            // A zoom bind copies what a server never wrote.
            shell.execute("setfromcvar was m_pitch; set m_pitch 0.01; setfromcvar m_pitch was");
            assert!(!shell.connection_ended(), "{game:?} no restart was run");
            for (name, own) in [
                ("r_drawSun", "1"),
                ("r_fastsky", "0"),
                ("sensitivity", "3"),
                ("rate", "20000"),
                ("m_yaw", "0.03"),
                ("cl_freelook", "1"),
                ("name", "Me"),
                ("cg_marks", "0"),
                ("snaps", "25"),
                ("cl_run", "1"),
                ("m_pitch", "0.022"),
            ] {
                assert_eq!(shell.cvar(name), Some(own), "{game:?} {name} after it");
                assert_eq!(saved(&shell, name), own, "{game:?} {name} saved after it");
            }
            assert_eq!(shell.cvar("cg_brass"), Some("0"), "{game:?} for this run");

            // A script may set what the player's console may not.
            if game == Game::Cod4 {
                shell.register_cod4_options();
            }
            let tweaks: &[(&str, &str)] = match game {
                Game::Cod4 => &[
                    ("r_fullbright", "1"),
                    ("r_filmUseTweaks", "1"),
                    ("r_filmTweakContrast", "2"),
                ],
                _ => &[("fx_draw", "0")],
            };
            for (name, value) in tweaks {
                let own = shell.cvar(name).unwrap().to_string();
                if *name != "r_filmTweakContrast" {
                    shell.execute(&format!("{name} {value}"));
                    assert_eq!(shell.cvar(name), Some(&*own), "{game:?} {name} is a cheat");
                }
                c.on_server_command(&toks(&format!("v {name} {value}")), &mut shell);
                assert_eq!(shell.cvar(name), Some(*value), "{game:?} {name} is set");
                shell.connection_ended();
                assert_eq!(shell.cvar(name), Some(&*own), "{game:?} {name} ends");
            }
            assert_eq!(shell.cvar("fs_game"), Some("sent"), "{game:?} stays");

            // What a `vid_restart` put to use needs another one.
            for (name, restarts, needs) in [
                ("r_texturebits", false, false),
                ("r_texturebits", true, true),
                ("r_mode", true, true),
                ("m_yaw", true, false),
            ] {
                let own = saved(&shell, name);
                c.on_server_command(&toks(&format!("v {name} 2")), &mut shell);
                if restarts {
                    shell.apply_latched_video();
                }
                assert_eq!(
                    shell.connection_ended(),
                    needs,
                    "{game:?} {name} {restarts}"
                );
                assert_eq!(shell.cvar(name), Some(own.as_str()), "{game:?} {name}");
            }
        }
    }

    /// `cl_avidemo` writes a file a frame.
    #[test]
    fn a_server_starts_no_frame_capture() {
        let mut c = ClientCvars::default();
        let mut shell = Shell::new();
        c.on_server_command(&toks("v cl_avidemo 60"), &mut shell);
        c.on_server_command(&toks("v cg_objectiveText x"), &mut shell);
        let mut cs = vec![String::new(); 300];
        for (i, (name, value)) in [("cl_forceavidemo", "1"), ("scr_x", "1")]
            .iter()
            .enumerate()
        {
            cs[140 + i] = name.to_string();
            cs[204 + i] = value.to_string();
        }
        c.apply_mirror(&cs, &mut shell);
        assert_eq!(shell.cvar_f32("cl_avidemo"), 0.0);
        assert_eq!(shell.cvar_f32("cl_forceavidemo"), 0.0);
        assert_eq!(shell.cvar("cg_objectiveText"), Some("x"));
        assert_eq!(shell.cvar("scr_x"), Some("1"));
    }

    #[test]
    fn v_reaches_the_cvars_the_client_reads() {
        let mut c = ClientCvars::default();
        let mut shell = Shell::new();
        assert_eq!(c.get("vc_widescreen", &[], &shell).as_deref(), Some("1"));
        let out = c.on_server_command(&toks("v cg_chatHeight 2"), &mut shell);
        assert_eq!(out, Some(Vec::new()), "nothing to save");
        assert_eq!(shell.cvar("cg_chatheight"), Some("2"));
        c.on_server_command(&toks("v cg_teamChatsOnly 1"), &mut shell);
        assert_eq!(shell.cvar("cg_teamChatsOnly"), Some("1"));
        // Another letter is not this reader's, and a name is read in any case.
        assert_eq!(c.on_server_command(&toks("t 0"), &mut shell), None);
        assert_eq!(c.get("CG_TEAMCHATSONLY", &[], &shell).as_deref(), Some("1"));
        // Forced: a read-only cvar takes it too.
        c.on_server_command(&toks("v vc_vanilla 1"), &mut shell);
        assert_eq!(shell.cvar("vc_vanilla"), Some("1"));
        // A console set after the `v` is what the lookup reads.
        shell.execute("set scr_showweapontab 0");
        c.on_server_command(&toks("v scr_showweapontab 1"), &mut shell);
        shell.execute("set scr_showweapontab 2");
        assert_eq!(
            c.get("scr_showweapontab", &[], &shell).as_deref(),
            Some("2")
        );
    }

    #[test]
    fn v_of_a_userinfo_cvar_asks_for_a_userinfo_push() {
        let mut c = ClientCvars::default();
        let mut shell = Shell::new();
        let out = c
            .on_server_command(&toks("v rate 5000"), &mut shell)
            .unwrap();
        assert!(out.contains(&Effect::Userinfo), "{out:?}");
        assert_eq!(shell.userinfo().rate, "5000");
    }

    #[test]
    fn map_restart_resets_through_the_console() {
        let mut c = ClientCvars::default();
        let mut shell = Shell::new();
        shell.execute("set cl_run 0");
        c.on_server_command(&toks("v cg_objectiveText DM_KILL"), &mut shell);
        c.on_map_restart(&mut shell);
        assert_eq!(shell.cvar("cl_run"), Some("1"));
        assert_eq!(c.get("cg_objectiveText", &[], &shell).as_deref(), Some(""));
        assert_eq!(shell.cvar("cg_thirdperson"), Some("0"));
    }

    #[test]
    fn mirror_lookup() {
        let mut cs = vec![String::new(); 300];
        for (i, name) in cs[140..167].iter_mut().enumerate() {
            *name = format!("scr_pad{i}");
        }
        cs[167] = "scr_allow_m1carbine".into();
        cs[167 + 64] = "0".into();
        let mut shell = Shell::new();
        let mut c = ClientCvars::default();
        assert_eq!(
            c.get("scr_allow_m1carbine", &cs, &shell).as_deref(),
            Some("0")
        );
        assert_eq!(c.get("scr_allow_nope", &cs, &shell), None);
        c.on_server_command(&toks("v SCR_allow_m1carbine 1"), &mut shell);
        assert_eq!(c.all(&cs, &shell)["scr_allow_m1carbine"], "1");
        assert_eq!(
            c.get("scr_allow_m1carbine", &cs, &shell).as_deref(),
            Some("1")
        );
    }

    /// The last write wins.
    #[test]
    fn the_mirror_and_the_console_share_one_store() {
        let mut cs = vec![String::new(); 300];
        cs[140] = "scr_friendlyfire".into();
        cs[204] = "1".into();
        let mut shell = Shell::new();
        let mut c = ClientCvars::default();
        c.apply_mirror(&cs, &mut shell);
        assert_eq!(shell.cvar("scr_friendlyfire"), Some("1"));
        shell.execute("set scr_friendlyfire 2");
        assert_eq!(c.get("scr_friendlyfire", &cs, &shell).as_deref(), Some("2"));
        c.on_server_command(&toks("v scr_friendlyfire 3"), &mut shell);
        cs[204] = "0".into();
        assert!(c.in_mirror(204) && c.in_mirror(140) && c.in_mirror(267));
        assert!(!c.in_mirror(139) && !c.in_mirror(268));
        c.apply_mirror(&cs, &mut shell);
        assert_eq!(c.get("scr_friendlyfire", &cs, &shell).as_deref(), Some("0"));
        assert_eq!(c.all(&cs, &shell)["scr_friendlyfire"], "0");
    }

    #[test]
    fn mirror_stops_at_the_first_empty_name() {
        let mut cs = vec![String::new(); 300];
        cs[140] = "scr_first".into();
        cs[204] = "1".into();
        cs[142] = "scr_past_hole".into();
        cs[206] = "2".into();
        let shell = Shell::new();
        let c = ClientCvars::default();
        assert_eq!(c.get("scr_first", &cs, &shell).as_deref(), Some("1"));
        assert_eq!(c.get("scr_past_hole", &cs, &shell), None);
        let all = c.all(&cs, &shell);
        assert_eq!(all.len(), 1, "{all:?}");
    }
}
