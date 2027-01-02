//! The console's cvar commands, and the configs CoD2 and CoD4 run
//! (cod11-server-handshake.md, "Console commands over rcon";
//! cod2-protocol.md 17.9, cod4-handshake.md 14.1).

use std::path::PathBuf;

use crate::cvars::{Cvars, Domain};
use crate::engine::Engine;
use crate::engine::conn::ConnGame;
use crate::engine::console::ConsoleGame;
use crate::rcon::Redirect;

/// `COM_DefaultExtension(name, ".cfg")`.
pub fn default_cfg(name: &str) -> String {
    match std::path::Path::new(name).extension() {
        None => format!("{name}.cfg"),
        Some(_) => name.to_string(),
    }
}

/// The two values `toggle` steps dvar `name` between with no list to go by
/// (CoD2 0x8063174), `None` for a string. A dvar vcod registers without its
/// domain counts as a bool while it reads as one.
fn toggle_ends(dvars: &Cvars, name: &str) -> Option<[String; 2]> {
    let bit = ["0".to_string(), "1".to_string()];
    match dvars.domain(name) {
        Some(Domain::Bool) => Some(bit),
        Some(Domain::Int(lo, hi)) if lo > 0 || hi < 1 => Some([lo.to_string(), hi.to_string()]),
        Some(Domain::Float(lo, hi)) if lo > 0.0 || hi < 1.0 => {
            Some([lo, hi].map(vcod_gsc::format_g))
        }
        Some(Domain::Int(..) | Domain::Float(..)) => Some(bit),
        Some(Domain::Color | Domain::Vec2(..)) => None,
        None => {
            let (_, value, default) = dvars.lookup(name)?;
            let reads = [value, default].iter().all(|v| matches!(*v, "0" | "1"));
            (reads && !dvars.user_created(name)).then_some(bit)
        }
    }
}

impl<G: ConsoleGame> Engine<G> {
    /// `set`, `seta`, `sets` and `setu`.
    pub(crate) fn set_command(&mut self, args: &[String], out: &mut Redirect) {
        let cmd = args[0].to_ascii_lowercase();
        let takes = G::DVARS || cmd == "set" || args.len() == 3;
        let Some((name, value)) = crate::cvars::set_args(args).filter(|_| takes) else {
            self.cvar_usage(&cmd, "<variable> <value>", out);
            return;
        };
        // `Dvar_IsValidName` (CoD2 0x80b12ea, CoD4 0x819dba8).
        if G::DVARS && !(name.bytes()).all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            out.print(&format!("invalid variable name: {name}\n"));
            return;
        }
        G::console_set(self, name, &value, out);
        G::add_cvar_flags(self, name, crate::cvars::set_flags(&cmd));
        let left_out = |cvars: &Cvars| {
            let (name, value, _) = cvars.lookup(name)?;
            let shown = value.is_empty() || cvars.serverinfo().get(name).is_some();
            (!shown).then(|| name.to_string())
        };
        if cmd == "sets"
            && let Some(name) = G::cvars(self).and_then(left_out)
        {
            out.print(&format!(
                "Info string length exceeded: {name} is not in the server info\n"
            ));
        }
    }

    fn cvar_usage(&self, cmd: &str, takes: &str, out: &mut Redirect) {
        let usage = if G::DVARS { "USAGE" } else { "usage" };
        out.print(&format!("{usage}: {cmd} {takes}\n"));
    }

    /// `Cvar_Toggle_f` (UO 0x8073cd5), `Dvar_Toggle_f` (CoD2 0x80633b0): the value after its own in
    /// the list, the first when its own is last or missing. Without a list CoD1 writes
    /// `!(int)value`, the others go by [`toggle_ends`]. `togglep` prints what the dvar then reads.
    pub(crate) fn toggle(&mut self, args: &[String], out: &mut Redirect) {
        let [cmd, name, list @ ..] = args else {
            self.cvar_usage(&args[0], "<variable> <optional value sequence>", out);
            return;
        };
        let cvars = G::cvars(self);
        let (name, value) = match cvars.and_then(|c| c.lookup(name)) {
            Some((name, value, _)) => (name, value),
            None if G::DVARS => {
                out.print(&format!("toggle failed: dvar '{name}' not found.\n"));
                return;
            }
            None => (name.as_str(), ""),
        };
        let ends = match cvars {
            _ if !list.is_empty() => None,
            Some(dvars) if G::DVARS => toggle_ends(dvars, name),
            _ => {
                let off = crate::game::builtins::cvar::atof(value) as i32 == 0;
                Some([value.to_string(), u8::from(off).to_string()])
            }
        };
        let list = ends.as_ref().map_or(list, |e| e);
        if list.is_empty() {
            out.print(&format!(
                "'toggle' with no arguments makes no sense for dvar '{name}'\n"
            ));
            return;
        }
        let at = list.iter().position(|v| match G::DVARS {
            true => v.eq_ignore_ascii_case(value),
            false => v == value,
        });
        let next = list[at.map_or(0, |i| (i + 1) % list.len())].clone();
        let name = name.to_string();
        G::console_set(self, &name, &next, out);
        if cmd.eq_ignore_ascii_case("togglep") {
            let value = G::cvars(self).map_or("", |c| c.get(&name));
            out.print(&format!("{name} toggled to {value}\n"));
        }
    }

    /// `Cvar_Reset_f` (UO 0x8074077), `Dvar_Reset_f` (CoD2 0x8063b1a).
    pub(crate) fn reset(&mut self, args: &[String], out: &mut Redirect) {
        let [_, name] = args else {
            self.cvar_usage("reset", "<variable>", out);
            return;
        };
        if let Some((name, _, default)) = G::cvars(self).and_then(|c| c.lookup(name)) {
            let (name, default) = (name.to_string(), default.to_string());
            G::console_set(self, &name, &default, out);
        }
    }

    /// `setfromcvar` (UO 0x8074003), where a missing source reads empty, and
    /// `setfromdvar` (CoD2 0x8063a94).
    pub(crate) fn set_from_cvar(&mut self, args: &[String], out: &mut Redirect) {
        let [_, dest, source] = args else {
            match G::DVARS {
                true => self.cvar_usage("setfromdvar", "<dest_dvar> <source_dvar>", out),
                false => self.cvar_usage("setfromcvar", "<variable> <variablein>", out),
            }
            return;
        };
        match G::cvars(self).and_then(|c| c.lookup(source)) {
            Some((_, value, _)) => {
                let value = value.to_string();
                G::console_set(self, dest, &value, out);
            }
            None if G::DVARS => out.print(&format!("dvar '{source}' doesn't exist\n")),
            None => G::console_set(self, dest, "", out),
        }
    }

    /// `Cmd_Vstr_f` (UO 0x805fe83, CoD2 0x80600f6): a cvar's value ahead of the
    /// buffer; a dvar only as a string.
    pub(crate) fn vstr(&mut self, args: &[String], out: &mut Redirect) {
        let [_, name] = args else {
            out.print("vstr <variablename> : execute a variable command\n");
            return;
        };
        if let Some(line) = self.core.over_execs(&format!("vstr {name}")) {
            out.print(&line);
            return;
        }
        let Some((cvars, (name, text, _))) =
            G::cvars(self).and_then(|c| Some((c, c.lookup(name)?)))
        else {
            if G::DVARS {
                out.print(&format!("{name} doesn't exist\n"));
            }
            return;
        };
        if G::DVARS && cvars.domain(name).is_some() {
            out.print(&format!("{name} is not a string-based dvar\n"));
        } else {
            self.core.inserted = vcod_common::text::split_commands(text);
        }
    }

    /// `Cmd_Wait_f` (UO 0x805f9a0, CoD2 0x805fc62) holds the rest of the buffer
    /// for one frame, or for as many as it is told.
    pub(crate) fn wait(&mut self, args: &[String], _: &mut Redirect) {
        self.core.console_waits = match args {
            [_, n] => crate::game::builtins::cvar::atoi(n).max(0) as u32,
            _ => 1,
        };
    }
}

impl<G: ConnGame> Engine<G> {
    /// [`super::ConsoleGame::cvar_command`] on a dvar, `query` its print.
    pub(crate) fn dvar_line(
        &mut self,
        args: &[String],
        query: Option<String>,
        out: &mut Redirect,
    ) -> bool {
        let Some((name, ..)) = self.game.dvars().lookup(&args[0]) else {
            return false;
        };
        match &args[1..] {
            [] => out.print(&query.unwrap_or_default()),
            words => {
                let name = name.to_string();
                self.console_set(&name, &words.join(" "), out);
            }
        }
        true
    }

    /// `dvar_bool <name> <default>`, `dvar_int` and `dvar_float <name>
    /// <default> <min> <max>`: a dvar of that domain, made at the default when
    /// it does not exist.
    pub(crate) fn dvar_typed(&mut self, args: &[String], out: &mut Redirect) {
        let num = |v: &String| crate::game::builtins::cvar::atof(v);
        let is_bool = args[0].eq_ignore_ascii_case("dvar_bool");
        let (name, default, domain) = match args {
            [_, name, default] if is_bool => (name, default, Domain::Bool),
            [cmd, name, default, lo, hi] if !is_bool => {
                let domain = if cmd.eq_ignore_ascii_case("dvar_int") {
                    Domain::Int(num(lo) as i32, num(hi) as i32)
                } else {
                    Domain::Float(num(lo), num(hi))
                };
                (name, default, domain)
            }
            _ => {
                let range = if is_bool { "" } else { " <min> <max>" };
                let cmd = &args[0];
                out.print(&format!("USAGE: {cmd} <name> <default>{range}\n"));
                return;
            }
        };
        self.game
            .dvars_mut()
            .register_domain(name, default, domain, 0);
    }

    /// `Cmd_Exec_f` (CoD2 0x806006a, CoD4 0x81121a2): the lines of a config
    /// ([`ConnGame::read_config`]) ahead of the buffer.
    pub(crate) fn exec_file(&mut self, args: &[String], out: &mut Redirect) {
        let [_, file] = args else {
            out.print("exec <filename> : execute a script file\n");
            return;
        };
        if let Some(line) = self.core.over_execs(&format!("exec {file}")) {
            out.print(&line);
            return;
        }
        let name = default_cfg(file);
        match G::read_config(self, &name) {
            Some((text, from)) => {
                out.print(&format!("execing {name}{from}\n"));
                let text = vcod_common::text::utf8_or_latin1(text);
                self.core.inserted = vcod_common::text::split_commands(&text);
            }
            None => out.print(&G::no_config(&name, file)),
        }
    }

    /// `touchFile` marks a file referenced and prints nothing (VERIFIED live:
    /// no file written).
    pub(crate) fn touch_file(&mut self, args: &[String], out: &mut Redirect) {
        if args.len() != 2 {
            out.print("Usage: touchFile <file>\n");
        }
    }

    /// `FS_ReadFile` off the search path: the `fs_game` directory then
    /// `main/`, each under the home path then the base path, a directory's iwds
    /// ahead of its loose files, the `localized_*` iwds last. A name that
    /// would leave those directories reads nothing.
    pub(crate) fn read_disk(&self, name: &str) -> Option<Vec<u8>> {
        let mut roots: Vec<&str> = ["fs_homepath", "fs_basepath"]
            .iter()
            .map(|d| self.game.dvars().get(d))
            .filter(|d| !d.is_empty())
            .collect();
        roots.dedup();
        let games: Vec<&str> = match self.game.dvars().get("fs_game") {
            "" => vec!["main"],
            g => vec![g, "main"],
        };
        let dirs: Vec<PathBuf> = games
            .iter()
            .flat_map(|g| {
                roots.iter().map(move |r| {
                    let g = std::path::Path::new(g);
                    vcod_common::game_dir::resolve_ci(std::path::Path::new(r), g)
                })
            })
            .collect();
        vcod_common::pk3::read_search(&dirs, vcod_common::pk3::ArchiveKind::Iwd, name)
    }
}
