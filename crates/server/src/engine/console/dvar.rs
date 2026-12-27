//! The dvar commands CoD2 and CoD4 share, and the configs they run
//! (cod2-protocol.md 17.9, cod4-handshake.md 14.1).

use std::path::PathBuf;

use crate::cvars::{Cvars, Domain, flag};
use crate::engine::Engine;
use crate::engine::conn::ConnGame;
use crate::rcon::Redirect;

/// `COM_DefaultExtension(name, ".cfg")`.
pub(crate) fn default_cfg(name: &str) -> String {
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
        Some(Domain::Color) => None,
        None => {
            let (_, value, default) = dvars.lookup(name)?;
            let reads = [value, default].iter().all(|v| matches!(*v, "0" | "1"));
            (reads && !dvars.user_created(name)).then_some(bit)
        }
    }
}

impl<G: ConnGame> Engine<G> {
    /// The commands on dvars and configs. False for any other.
    pub(crate) fn dvar_command(&mut self, args: &[String], out: &mut Redirect) -> bool {
        match args[0].to_ascii_lowercase().as_str() {
            "set" | "seta" | "sets" | "setu" => self.set_command(args, out),
            "toggle" | "togglep" => self.toggle(args, out),
            "reset" => self.reset(args, out),
            "setfromdvar" => self.set_from_dvar(args, out),
            "dvar_bool" | "dvar_int" | "dvar_float" => self.dvar_typed(args, out),
            "vstr" => self.vstr(args, out),
            "exec" => self.exec_file(args, out),
            "wait" => self.wait(args, out),
            "touchfile" => self.touch_file(args, out),
            _ => return false,
        }
        true
    }

    /// `set`, `sets`, `setu` and `seta`, which archives its dvar whatever the
    /// set did (CoD2 0x8063a3c, CoD4 0x8127c5c).
    fn set_command(&mut self, args: &[String], out: &mut Redirect) {
        let Some((name, value)) = crate::cvars::set_args(args) else {
            out.print(&crate::cvars::dvar_set_usage(&args[0]));
            return;
        };
        self.console_set(name, &value, out);
        if args[0].eq_ignore_ascii_case("seta") {
            G::dvars_mut(self).add_flags(name, flag::ARCHIVE);
        }
    }

    /// `Dvar_Toggle_f` (CoD2 0x80633b0): with a value list the value after its
    /// own, the first when its own is last or missing; else
    /// [`toggle_ends`]. `togglep` prints what the dvar then reads.
    fn toggle(&mut self, args: &[String], out: &mut Redirect) {
        let [cmd, name, list @ ..] = args else {
            let cmd = &args[0];
            out.print(&format!(
                "USAGE: {cmd} <variable> <optional value sequence>\n"
            ));
            return;
        };
        let dvars = G::dvars(self);
        let Some((name, value, _)) = dvars.lookup(name) else {
            out.print(&format!("toggle failed: dvar '{name}' not found.\n"));
            return;
        };
        let ends = if list.is_empty() {
            toggle_ends(dvars, name)
        } else {
            None
        };
        let list = ends.as_ref().map_or(list, |e| e);
        if list.is_empty() {
            out.print(&format!(
                "'toggle' with no arguments makes no sense for dvar '{name}'\n"
            ));
            return;
        }
        let at = list.iter().position(|v| v.eq_ignore_ascii_case(value));
        let next = list[at.map_or(0, |i| (i + 1) % list.len())].clone();
        let name = name.to_string();
        self.console_set(&name, &next, out);
        if cmd.eq_ignore_ascii_case("togglep") {
            let value = G::cvar(self, &name);
            out.print(&format!("{name} toggled to {value}\n"));
        }
    }

    /// `Dvar_Reset_f` (CoD2 0x8063b1a).
    fn reset(&mut self, args: &[String], out: &mut Redirect) {
        let [_, name] = args else {
            out.print("USAGE: reset <variable>\n");
            return;
        };
        if let Some((name, _, default)) = G::dvars(self).lookup(name) {
            let (name, default) = (name.to_string(), default.to_string());
            self.console_set(&name, &default, out);
        }
    }

    /// `Dvar_SetFromDvar_f` (CoD2 0x8063a94).
    fn set_from_dvar(&mut self, args: &[String], out: &mut Redirect) {
        let [_, dest, source] = args else {
            out.print("USAGE: setfromdvar <dest_dvar> <source_dvar>\n");
            return;
        };
        match G::dvars(self).lookup(source) {
            Some((_, value, _)) => {
                let value = value.to_string();
                self.console_set(dest, &value, out);
            }
            None => out.print(&format!("dvar '{source}' doesn't exist\n")),
        }
    }

    /// `dvar_bool <name> <default>`, `dvar_int` and `dvar_float <name>
    /// <default> <min> <max>`: a dvar of that domain, made at the default when
    /// it does not exist.
    fn dvar_typed(&mut self, args: &[String], out: &mut Redirect) {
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
        G::dvars_mut(self).register_domain(name, default, domain, 0);
    }

    /// `Cmd_Vstr_f` (CoD2 0x80600f6): a string dvar's value ahead of the
    /// buffer.
    fn vstr(&mut self, args: &[String], out: &mut Redirect) {
        let [_, name] = args else {
            out.print("vstr <variablename> : execute a variable command\n");
            return;
        };
        if let Some(line) = self.core.over_execs(&format!("vstr {name}")) {
            out.print(&line);
            return;
        }
        let dvars = G::dvars(self);
        match dvars.lookup(name) {
            None => out.print(&format!("{name} doesn't exist\n")),
            Some((name, ..)) if dvars.domain(name).is_some() => {
                out.print(&format!("{name} is not a string-based dvar\n"));
            }
            Some((_, text, _)) => {
                self.core.inserted = vcod_common::text::split_commands(text);
            }
        }
    }

    /// `Cmd_Exec_f` (CoD2 0x806006a, CoD4 0x81121a2): the lines of a config
    /// ([`ConnGame::read_config`]) ahead of the buffer.
    fn exec_file(&mut self, args: &[String], out: &mut Redirect) {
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

    /// `wait` holds the rest of the buffer a frame.
    fn wait(&mut self, _: &[String], _: &mut Redirect) {
        self.core.console_waits = true;
    }

    /// `touchFile` marks a file referenced and prints nothing (VERIFIED live:
    /// no file written).
    fn touch_file(&mut self, args: &[String], out: &mut Redirect) {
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
            .map(|d| G::cvar(self, d))
            .filter(|d| !d.is_empty())
            .collect();
        roots.dedup();
        let games: Vec<&str> = match G::cvar(self, "fs_game") {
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
