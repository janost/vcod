//! CoD2's script files (cod2-gsc-diff.md 1.5): one at a time, always number 0, under
//! `scriptdata/` of the mod's folder in the home path. CoD1 has none and CoD4's are empty.

use std::io::Write;

use super::args::{int, string};
use super::{Builtin, Recv, Ret};
use crate::engine::gamelog::home_file;
use crate::game::host::GameHost;
use vcod_common::text::{latin1, latin1_bytes};
use vcod_gsc::{Cx, Value};

pub const NAMES: &[(&str, Builtin)] = &[
    ("openfile", open_file),
    ("closefile", close_file),
    ("fprintln", fprintln),
    ("freadln", freadln),
    ("fgetarg", fgetarg),
];

const FAILED: Value = Value::Int(-1);

/// The open script file, closed with the level.
pub enum ScriptFile {
    Write(std::io::BufWriter<std::fs::File>),
    /// The text's lines and the one `fReadLn` last read.
    Read {
        lines: Vec<String>,
        at: Option<usize>,
    },
}

/// `openFile(name, mode)` (0x8117120): the file's number, or -1. A name that would leave
/// `scriptdata/` opens nothing.
fn open_file(host: &mut GameHost, cx: &mut Cx, _: Recv, args: &[Value]) -> Ret {
    let usage = "openFile takes a name and a mode";
    let name = format!("scriptdata/{}", string(cx, args.first(), usage)?);
    let mode = string(cx, args.get(1), usage)?;
    if matches!(host.script_file, Some(ScriptFile::Write(_))) {
        log::info!("OpenFile failed.  1 files already open");
        return Ok(FAILED);
    }
    if !matches!(&*mode, "read" | "write" | "append") {
        log::info!("Valid openfile modes are 'write', 'read', and 'append'");
        return Ok(FAILED);
    }
    let home = std::path::Path::new(host.cvars.get("fs_homepath"));
    let Some(path) = home_file(home, host.cvars.get("fs_game"), &name) else {
        log::warn!("openFile: {name:?} is outside the mod's folder");
        return Ok(FAILED);
    };
    let file = if mode == "read" {
        let text = std::fs::read(&path).ok();
        let text = text.or_else(|| host.fs.as_ref()?.read(&name));
        text.map(|t| ScriptFile::Read {
            lines: latin1(&t).split('\n').map(str::to_string).collect(),
            at: None,
        })
    } else {
        let mut options = std::fs::OpenOptions::new();
        match &*mode {
            "write" => options.write(true).truncate(true),
            _ => options.append(true),
        };
        path.parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| options.create(true).open(&path))
            .inspect_err(|e| log::warn!("openFile: {}: {e}", path.display()))
            .ok()
            .map(|f| ScriptFile::Write(std::io::BufWriter::new(f)))
    };
    let Some(file) = file else {
        return Ok(FAILED);
    };
    host.script_file = Some(file);
    Ok(Value::Int(0))
}

/// `closeFile(file)` (0x81173b4): 1, or -1 when it is not open.
fn close_file(host: &mut GameHost, cx: &mut Cx, _: Recv, args: &[Value]) -> Ret {
    let n = int(cx, args.first(), "closeFile takes a file number")?;
    if n != 0 || host.script_file.is_none() {
        log::info!("CloseFile failed, file number {n} was not open");
        return Ok(FAILED);
    }
    host.script_file = None;
    Ok(Value::Int(1))
}

/// `fPrintLn(file, text, ...)` (0x811749c): each text and a `,`, no line end. The count of texts
/// written, or -1.
fn fprintln(host: &mut GameHost, cx: &mut Cx, _: Recv, args: &[Value]) -> Ret {
    let n = int(cx, args.first(), "fPrintLn takes a file number")?;
    let texts = args[1..]
        .iter()
        .map(|a| string(cx, Some(a), "fPrintLn takes strings").map(|s| latin1_bytes(&s)))
        .collect::<Result<Vec<_>, _>>()?;
    let (0, false, Some(ScriptFile::Write(out))) = (n, texts.is_empty(), &mut host.script_file)
    else {
        log::info!("FPrintln failed, file number {n} was not open for writing");
        return Ok(FAILED);
    };
    for t in &texts {
        if let Err(e) = out.write_all(t).and_then(|()| out.write_all(b",")) {
            log::warn!("fPrintLn: {e}");
            return Ok(FAILED);
        }
    }
    Ok(Value::Int(texts.len() as i32))
}

/// `fReadLn(file)` (0x81175c0): goes to the next line. How many fields it has, or -1 past the last.
fn freadln(host: &mut GameHost, cx: &mut Cx, _: Recv, args: &[Value]) -> Ret {
    let n = int(cx, args.first(), "fReadLn takes a file number")?;
    let (0, Some(ScriptFile::Read { lines, at })) = (n, &mut host.script_file) else {
        log::info!("freadln failed, file number {n} was not open for reading");
        return Ok(FAILED);
    };
    let line = at.map_or(0, |i| i + 1);
    let rest = lines.get(line..).unwrap_or_default();
    // Retail peeks past blank lines for a field that is not empty.
    let next = rest.iter().find(|l| !l.trim_matches('\r').is_empty());
    if at.is_some() && next.is_none_or(|l| fields(l).is_empty()) {
        return Ok(FAILED);
    }
    *at = Some(line);
    Ok(Value::Int(
        rest.first().map_or(0, |l| fields(l).len()) as i32
    ))
}

/// `fGetArg(file, n)` (0x8117778): field `n` of the line `fReadLn` read, or "".
fn fgetarg(host: &mut GameHost, cx: &mut Cx, _: Recv, args: &[Value]) -> Ret {
    let n = int(cx, args.first(), "fGetArg takes a file number")?;
    let i = int(cx, args.get(1), "fGetArg takes a field number")?;
    let field = match &host.script_file {
        Some(ScriptFile::Read {
            lines,
            at: Some(at),
        }) if n == 0 => usize::try_from(i)
            .ok()
            .and_then(|i| fields(lines.get(*at)?).into_iter().nth(i)),
        _ => None,
    };
    if field.is_none() {
        log::info!("freadline failed, file number {n} has no argument {i} on this line");
    }
    Ok(Value::String(cx.intern_exact(&field.unwrap_or_default())))
}

/// A line's comma-separated fields up to its first empty one, which ends the line on retail
/// (`Com_ParseCSV` 0x80b6664). `""` inside quotes is a quote.
fn fields(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = line.chars().filter(|&c| c != '\r').peekable();
    loop {
        let (mut field, mut quoted) = (String::new(), false);
        while let Some(c) = chars.next() {
            match c {
                '"' if quoted && chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' => quoted = !quoted,
                ',' if !quoted => break,
                c => field.push(c),
            }
        }
        if field.is_empty() {
            return out;
        }
        out.push(field);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::profile::COD2;

    #[test]
    fn a_script_file_stays_in_the_mods_folder_and_reads_back_what_was_written() {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(home.path().join("secret"), "x").unwrap();
        let mut vm = vcod_gsc::Vm::new();
        let mut host = GameHost::new(&COD2, vec![String::new(); 2048]);
        host.cvars.set("fs_homepath", home.path().to_str().unwrap());
        host.cvars.set("fs_game", "mods/m");
        vm.with_cx(|cx| {
            let mut call = |f: Builtin, args: &[&str]| {
                let args: Vec<Value> = args
                    .iter()
                    .map(|a| match a.parse() {
                        Ok(n) => Value::Int(n),
                        Err(_) => Value::String(cx.intern_exact(a)),
                    })
                    .collect();
                match f(&mut host, cx, None, &args).unwrap() {
                    Value::String(s) => cx.resolve(s).to_string(),
                    Value::Int(n) => n.to_string(),
                    v => panic!("{v:?}"),
                }
            };
            for name in ["../../../secret", "..\\x", "c:\\x", "a::b"] {
                for mode in ["read", "write", "append"] {
                    assert_eq!(call(open_file, &[name, mode]), "-1", "{mode} {name:?}");
                }
            }
            assert_eq!(std::fs::read(home.path().join("secret")).unwrap(), b"x");

            assert_eq!(call(open_file, &["d/ranks.csv", "write"]), "0");
            assert_eq!(call(open_file, &["other.csv", "write"]), "-1", "one open");
            assert_eq!(call(freadln, &["0"]), "-1", "open for writing");
            assert_eq!(call(fprintln, &["0", "J\u{f6}rg", "7 \n\n"]), "2");
            assert_eq!(call(close_file, &["0"]), "1");
            assert_eq!(call(close_file, &["0"]), "-1");
            let path = home.path().join("mods/m/scriptdata/d/ranks.csv");
            assert_eq!(std::fs::read(&path).unwrap(), b"J\xf6rg,7 \n\n,");

            std::fs::write(&path, "a,\"b,\"\"c\",,d\r\n\r\ne\n").unwrap();
            assert_eq!(call(open_file, &["d/ranks.csv", "read"]), "0");
            assert_eq!(call(freadln, &["0"]), "2", "an empty field ends the line");
            assert_eq!(call(fgetarg, &["0", "1"]), "b,\"c");
            assert_eq!(call(fgetarg, &["0", "2"]), "");
            assert_eq!(call(freadln, &["0"]), "0", "a blank line");
            assert_eq!(call(freadln, &["0"]), "1");
            assert_eq!(call(fgetarg, &["0", "0"]), "e");
            assert_eq!(call(freadln, &["0"]), "-1");
            assert_eq!(call(fprintln, &["0", "x"]), "-1", "open for reading");
        });
    }
}
