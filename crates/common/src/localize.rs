//! Localized string tables: `localizedstrings/<language>/*.str` (CoD2:
//! `localizedstrings/*.str`, the language being its pak's), looked up
//! as `<FILE>_<REFERENCE>` the way a `@` reference in a menu or a
//! localized configstring names them.

use std::borrow::Cow;
use std::collections::HashMap;

use crate::asset_source::{Asset, AssetSource, Cached, read_within};
use crate::game::Game;

#[derive(Default)]
pub struct Localized {
    /// Uppercased `<FILE>_<REFERENCE>` to its text.
    strings: HashMap<String, String>,
}

impl Cached for Localized {}

impl Asset for Localized {
    fn find(src: &dyn AssetSource, language: &str) -> anyhow::Result<Self> {
        Ok(Localized::load(src, language))
    }
}

/// The bytes a language's tables may have in all. Those of a stock install have 0.5 MB.
const MAX_TABLES: usize = 8 << 20;

/// The longest file name a table takes, `MAX_QPATH`.
const MAX_STEM: usize = 64;

/// The longest string a table keeps, in bytes. The longest
/// stock one has 469 (CoD1's, UO's and CoD2's alike).
const MAX_VALUE: usize = 8 << 10;

/// A localized message stops growing here: its parts each copy a table
/// string. A big string, the longest text a server sends, holds 8 KB.
const MAX_MESSAGE: usize = 32 << 10;

impl Localized {
    /// Every `.str` of `language`'s directory ([`crate::ui_menu::language_of`] a `cl_language`); a
    /// missing or unreadable file is skipped, so a stripped install resolves what it has.
    pub fn load(fs: &(impl AssetSource + ?Sized), language: &str) -> Localized {
        let dir = match fs.game() {
            Game::Cod1 => format!("localizedstrings/{}/", language.to_ascii_lowercase()),
            Game::Cod2 | Game::Cod4 => "localizedstrings/".to_string(),
        };
        let mut l = Localized::default();
        let mut files = fs.list(&dir, ".str");
        if files.is_empty() && fs.game() == Game::Cod1 {
            log::warn!("{dir} holds no .str file: texts show their keys");
        }
        // `SE_R_ListFiles` (Mac 0x000bc8ec): folders in folders, their files first; a key takes the
        // file's name without its folders (0x000484c4)
        files.sort_by_key(|p| std::cmp::Reverse(p.matches('/').count()));
        let mut left = MAX_TABLES;
        for path in files {
            let Some(stem) = path.strip_suffix(".str").and_then(|p| p.rsplit('/').next()) else {
                continue;
            };
            match read_within(fs, &path, 0, &mut left) {
                Ok(bytes) => l.parse_into(stem, &crate::text::utf8_or_latin1(bytes), language),
                Err(e) => log::warn!("{e}"),
            }
        }
        l
    }

    /// One file's references, each in `language`: its `LANG_<LANGUAGE>`
    /// line, else `LANG_ENGLISH`'s, which `#same` stands for, else the first
    /// line it has (a CoD2 pak of another language, whose folder names none).
    pub fn parse_into(&mut self, file_stem: &str, text: &str, language: &str) {
        // each string's key repeats the name
        if file_stem.len() > MAX_STEM {
            log::warn!("{file_stem:.64}.str: name over {MAX_STEM} bytes, not read");
            return;
        }
        let prefix = file_stem.to_ascii_uppercase();
        // the reference and how well the line it holds fits: 0 without one
        let mut reference: Option<(String, u8)> = None;
        for line in text.lines() {
            let line = line.trim();
            if let Some(name) = line.strip_prefix("REFERENCE") {
                reference = Some((name.trim().to_ascii_uppercase(), 0));
                continue;
            }
            let Some((lang, rest)) = line
                .strip_prefix("LANG_")
                .and_then(|l| l.split_once(char::is_whitespace))
            else {
                continue;
            };
            let (Some((name, held)), Some(value)) = (reference.as_mut(), quoted(rest)) else {
                continue;
            };
            let fit = match lang {
                l if l.eq_ignore_ascii_case(language) => 3,
                l if l.eq_ignore_ascii_case("english") => 2,
                _ => 1,
            };
            if fit <= *held || value.eq_ignore_ascii_case("#same") {
                continue;
            }
            if value.len() > MAX_VALUE {
                log::warn!("{file_stem}.str: {name:.64} is over {MAX_VALUE} bytes, not read");
                continue;
            }
            *held = fit;
            self.strings.insert(format!("{prefix}_{name}"), value);
        }
    }

    /// Adds `key`'s text: a table read off something other than `.str`
    /// files (CoD4's zones carry them as localize assets).
    pub fn insert(&mut self, key: &str, value: &str) {
        if value.len() > MAX_VALUE {
            log::warn!("{key:.64} is over {MAX_VALUE} bytes, not read");
            return;
        }
        self.strings
            .insert(key.to_ascii_uppercase(), value.to_string());
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.strings
            .get(&key.to_ascii_uppercase())
            .map(String::as_str)
    }

    /// `@KEY` to its text, or the bare key when the table lacks it; any other
    /// text passes through.
    pub fn translate<'a>(&'a self, text: &'a str) -> Cow<'a, str> {
        match text.strip_prefix('@') {
            Some(key) => Cow::Borrowed(self.get(key).unwrap_or(key)),
            None => Cow::Borrowed(text),
        }
    }

    /// `SEH_LocalizeTextMessage` (CoDMP.exe 0x4aa040; docs/research/cod11-chat.md): `\x14` opens a
    /// key, `\x15` a literal part. A part fills the first `%s` still open (CoD2, Mac 0x31d6c: the
    /// next of `&&1`..`&&9`) or is appended; `\x16` keeps the next part's `%s` literal.
    pub fn message(&self, text: &str) -> String {
        const ESCAPED: char = '\u{16}';
        let mut out = String::new();
        // CoD2's next `&&n`.
        let mut next_arg = 1u32;
        // `%s` in `out` still waiting for a part.
        let mut open = 0usize;
        let mut translate = true;
        let mut placeholders = true;
        let mut rest = text;
        loop {
            let end = rest
                .find(['\u{14}', '\u{15}', ESCAPED])
                .unwrap_or(rest.len());
            let (part, tail) = rest.split_at(end);
            if !part.is_empty() {
                let text = if translate {
                    self.get(part).unwrap_or(part)
                } else {
                    part
                };
                if out.len() + text.len() > MAX_MESSAGE {
                    log::warn!("message {part:.64} passes {MAX_MESSAGE} bytes, cut");
                    break;
                }
                let mut own = false;
                let mut fixed = String::with_capacity(text.len());
                let mut chars = text.chars().peekable();
                while let Some(c) = chars.next() {
                    if c == '%' && chars.peek() == Some(&'s') {
                        if placeholders && !own {
                            own = true;
                            fixed.push('%');
                        } else {
                            fixed.push(ESCAPED);
                        }
                    } else {
                        fixed.push(c);
                    }
                }
                open += usize::from(own);
                let arg = format!("&&{next_arg}");
                if let Some(at) = out.find(&arg).filter(|_| next_arg <= 9) {
                    out.replace_range(at..at + arg.len(), &fixed);
                    next_arg += 1;
                } else {
                    match out.find("%s") {
                        Some(at) if open > usize::from(own) => {
                            out.replace_range(at..at + 2, &fixed);
                            open -= 1;
                        }
                        _ => out.push_str(&fixed),
                    }
                }
            }
            let mut chars = tail.chars();
            rest = match chars.next() {
                None => break,
                Some('\u{14}') => {
                    translate = true;
                    chars.as_str()
                }
                Some('\u{15}') => {
                    translate = false;
                    chars.as_str()
                }
                Some(_) => tail,
            };
            placeholders = !rest.starts_with(ESCAPED);
            if !placeholders {
                rest = &rest[ESCAPED.len_utf8()..];
            }
        }
        out.replace(ESCAPED, "%")
    }
}

/// The text between the first and the last `"`, with `\n` and `\"` unescaped.
fn quoted(s: &str) -> Option<String> {
    let start = s.find('"')?;
    let end = s.rfind('"')?;
    (end > start).then(|| s[start + 1..end].replace("\\n", "\n").replace("\\\"", "\""))
}

/// CoD2's `CG_ReplaceDirective` (Mac 0x143e74) and 1.7's (`iw3mp.exe` 0x4380d0, cod4-hud.md 8): each `[{directive}]` becomes
/// `binding(directive)`, the search going on past what it put in. An empty directive, an unclosed
/// `[{` or a text over [`MAX_MESSAGE`] ends the search.
pub fn replace_directives(text: &str, binding: &dyn Fn(&str) -> String) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, tail)) = rest.split_once("[{") {
        let Some((directive, after)) = tail.split_once("}]") else {
            break;
        };
        if directive.is_empty() {
            break;
        }
        let b = binding(directive);
        if out.len() + before.len() + b.len() > MAX_MESSAGE {
            break;
        }
        out.push_str(before);
        out.push_str(&b);
        rest = after;
    }
    out + rest
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) const SAMPLE: &str = "// comment\r\nVERSION \"1\"\r\nCONFIG \"C:\\x\\y.cfg\"\r\nFILENOTES \"\"\r\n\r\nREFERENCE MAIN_MENU\r\nLANG_ENGLISH \"Main Menu\"\r\n\r\nREFERENCE 1_AMERICAN\r\nLANG_ENGLISH \"1. American\"\r\n";

    #[test]
    fn parses_references_under_the_file_prefix() {
        let mut l = Localized::default();
        l.parse_into("mpmenu", SAMPLE, "english");
        assert_eq!(l.get("MPMENU_1_AMERICAN"), Some("1. American"));
        assert_eq!(l.get("mpmenu_main_menu"), Some("Main Menu"));
        assert_eq!(l.get("MPMENU_NOPE"), None);
    }

    #[test]
    fn directives_become_their_bindings() {
        let bind = |d: &str| match d {
            "+activate" => "F".to_string(),
            d => format!("<{d}>"),
        };
        assert_eq!(
            replace_directives("Press [{+activate}] to respawn", &bind),
            "Press F to respawn"
        );
        assert_eq!(
            replace_directives("[{+attack}][{+activate}] x", &bind),
            "<+attack>F x"
        );
        // A binding that spells a directive is not read again.
        let echo = |d: &str| format!("[{{{d}}}]");
        assert_eq!(replace_directives("[{a}]", &echo), "[{a}]");
        // No end token, or an empty directive: the rest stays.
        assert_eq!(replace_directives("a [{b c", &bind), "a [{b c");
        assert_eq!(replace_directives("[{}] [{x}]", &bind), "[{}] [{x}]");
        let many = "[{a}]".repeat(800_000);
        let start = std::time::Instant::now();
        assert_eq!(replace_directives(&many, &|_| String::new()), "");
        assert!(start.elapsed().as_secs() < 2, "a long text in one pass");
        let long = replace_directives(&many[..5000], &|_| "x".repeat(MAX_VALUE));
        assert!(long.len() < MAX_MESSAGE + 5000, "long bindings");
    }

    #[test]
    fn translate_resolves_only_an_at_reference() {
        let mut l = Localized::default();
        l.parse_into("mpmenu", SAMPLE, "english");
        assert_eq!(l.translate("@MPMENU_MAIN_MENU"), "Main Menu");
        assert_eq!(l.translate("plain"), "plain");
        // An unknown reference shows its key, as retail does.
        assert_eq!(l.translate("@MPMENU_NOPE"), "MPMENU_NOPE");
    }

    /// The shapes the retail captures in docs/research/cod11-chat.md carry.
    #[test]
    fn a_server_message_localizes_part_by_part() {
        let mut l = Localized::default();
        l.parse_into(
            "game",
            "REFERENCE DEAD\nLANG_ENGLISH \"Dead\"\nREFERENCE ALLIES\nLANG_ENGLISH \"Allies\"\n",
            "english",
        );
        l.parse_into(
            "mpscript",
            "REFERENCE WINS\nLANG_ENGLISH \"%s WINS!\"\n",
            "english",
        );
        l.parse_into(
            "x",
            "REFERENCE TWO\nLANG_ENGLISH \"%s and %s\"\n",
            "english",
        );
        // `say`: two literal openers and the line.
        assert_eq!(l.message("\u{15}\u{15}vcod^7: ^7hi"), "vcod^7: ^7hi");
        assert_eq!(
            l.message("\u{15}\u{15}(\u{14}GAME_DEAD\u{15})(\u{14}GAME_ALLIES\u{15})Bob^7: ^5go"),
            "(Dead)(Allies)Bob^7: ^5go"
        );
        // A key and the player that fills it.
        assert_eq!(l.message("MPSCRIPT_WINS\u{15}vcod^7"), "vcod^7 WINS!");
        // `sayAll("plain words")`: a key nothing translates shows as itself.
        assert_eq!(l.message("\u{14}plain words"), "plain words");
        // Only a part's first `%s` opens; the second stays literal.
        assert_eq!(l.message("X_TWO\u{15}a"), "a and %s");
        // A `\x16` keeps a literal part's `%s` out of the count.
        assert_eq!(l.message("\u{15}\u{16}100%s"), "100%s");
    }

    #[test]
    fn a_cod2_message_fills_its_numbered_slots() {
        let mut l = Localized::default();
        l.parse_into(
            "cgame",
            "REFERENCE SB_PLAYERS\nLANG_ENGLISH \"&&1 players\"\n",
            "english",
        );
        l.parse_into(
            "x",
            "REFERENCE KILL\nLANG_ENGLISH \"&&1 killed &&2\"\n",
            "english",
        );
        assert_eq!(l.message("CGAME_SB_PLAYERS\u{15}2"), "2 players");
        assert_eq!(l.message("X_KILL\u{15}a\u{15}b"), "a killed b");
    }

    #[test]
    fn a_hostile_table_stays_bounded() {
        let mut l = Localized::default();
        let row = |name: &str, n: usize| {
            format!("REFERENCE {name}\nLANG_ENGLISH \"{}\"\n", "x".repeat(n))
        };
        l.parse_into(
            "t",
            &(row("A", MAX_VALUE) + &row("B", MAX_VALUE + 1)),
            "english",
        );
        l.parse_into(&"n".repeat(MAX_STEM + 1), &row("C", 1), "english");
        l.insert("D", &"x".repeat(MAX_VALUE + 1));
        assert_eq!(l.strings.len(), 1);
        let out = l.message(&"T_A\u{14}".repeat(500));
        assert_eq!(out.len(), MAX_MESSAGE);
    }

    /// Never another language's lines over them.
    #[test]
    fn a_table_loads_in_the_installs_language() {
        let mut fs = crate::pk3::Pk3Fs::empty();
        // one byte a character, as the retail files
        let file = |text: &str| text.chars().map(|c| c as u8).collect::<Vec<u8>>();
        fs.overlay(
            "localizedstrings/german/mpmenu.str",
            file(
                "REFERENCE BACK\nLANG_ENGLISH \"Back\"\nLANG_GERMAN \"Zur\u{fc}ck\"\n\
                 REFERENCE OK\nLANG_ENGLISH \"OK\"\nLANG_GERMAN \"#same\"\n\
                 REFERENCE NEW\nLANG_FRENCH \"Nouveau\"\nLANG_ENGLISH \"New\"\n",
            ),
        );
        fs.overlay(
            "localizedstrings/german/game.str",
            "REFERENCE T\u{dc}R\nLANG_GERMAN \"T\u{fc}r\"\nLANG_ENGLISH \"Door\"\n"
                .as_bytes()
                .to_vec(),
        );
        fs.overlay(
            "localizedstrings/english/mpmenu.str",
            file("REFERENCE BACK\nLANG_ENGLISH \"Back\"\n"),
        );
        let german = Localized::load(&fs, crate::ui_menu::language_of("2"));
        let texts = ["MPMENU_BACK", "MPMENU_OK", "MPMENU_NEW", "GAME_T\u{dc}R"];
        assert_eq!(
            texts.map(|k| german.get(k).unwrap_or(k)),
            ["Zur\u{fc}ck", "OK", "New", "T\u{fc}r"]
        );
        let english = Localized::load(&fs, crate::ui_menu::language_of("0"));
        assert_eq!(english.get("MPMENU_BACK"), Some("Back"));
        let long = " ".repeat(MAX_TABLES / 2) + "\nREFERENCE A\nLANG_ENGLISH \"a\"\n";
        for stem in ["x1", "x2"] {
            fs.overlay(&format!("localizedstrings/english/{stem}.str"), file(&long));
        }
        let full = Localized::load(&fs, "english");
        let read = ["MPMENU_BACK", "X1_A", "X2_A"].map(|k| full.get(k).is_some());
        assert_eq!(read, [true, true, false]);
        // CoD2 names no language: a file without English lines still reads
        let mut cod2 = Localized::default();
        cod2.parse_into("m", "REFERENCE A\nLANG_GERMAN \"Ja\"\n", "english");
        assert_eq!(cod2.get("M_A"), Some("Ja"));
    }

    /// CoD2's `Force DirectX\u{ae} 7`: the stock files are not UTF-8.
    #[test]
    fn stock_cod2_tables_keep_their_signs() {
        let Some(fs) = crate::testing::cod2_fs() else {
            return;
        };
        let l = Localized::load(&fs, "english");
        assert!(l.strings.values().any(|v| v.contains("DirectX\u{ae}")));
        assert!(!l.strings.values().any(|v| v.contains('\u{fffd}')));
    }

    /// `w <key>`, a bare `w`, an OOB `error` message and vcod's own text, as `NetClient` hands them
    /// on.
    #[test]
    fn stock_tables_localize_drop_reasons() {
        let Some(fs) = crate::testing::game_fs() else {
            return;
        };
        let l = Localized::load(&fs, "english");
        let cases = [
            (
                "EXE_SERVERDISCONNECTREASON\u{14}EXE_TIMEDOUT",
                "Server Disconnected - Timed out",
            ),
            (
                "EXE_SERVERDISCONNECTREASON\u{14}kicked by admin",
                "Server Disconnected - kicked by admin",
            ),
            ("EXE_SERVER_DISCONNECTED", "Server Disconnected"),
            ("GAME_INVALIDPASSWORD", "Invalid Password."),
            ("EXE_SERVERISFULL", "Server is full."),
            (
                "EXE_SERVER_IS_DIFFERENT_VER\u{15}1.1",
                "Server is a different version:\n1.1",
            ),
            ("no key at all", "no key at all"),
            // `CL_ParseDownload`'s refusals (CoDMP.exe 0x416394,
            // cod11-server-handshake.md, downloads).
            (
                "EXE_AUTODL_FILENOTONSERVER\u{15}main/z.pk3",
                "File main/z.pk3 not found on server for autodownloading.",
            ),
            (
                "EXE_CANTAUTODLGAMEPAK\u{15}main/pak0.pk3",
                "Can not auto-download game pk3 file main/pak0.pk3.",
            ),
        ];
        for (wire, text) in cases {
            assert_eq!(l.message(wire), text, "{wire:?}");
        }
    }

    #[test]
    fn stock_tables_localize_cd_key_refusals() {
        let keys = [
            "EXE_AWAITINGCDKEYAUTH",
            "EXE_ERR_INVALID_CD_KEY",
            "EXE_ERR_CDKEY_IN_USE",
            "EXE_ERR_BAD_CDKEY",
        ];
        let installs = [
            crate::testing::game_fs().map(|fs| Localized::load(&fs, "english")),
            crate::testing::cod2_fs().map(|fs| Localized::load(&fs, "english")),
        ];
        for l in installs.iter().flatten() {
            for k in keys {
                assert_ne!(l.message(k), k, "{k} not in the tables");
            }
        }
        if let Some(fs) = crate::testing::game_fs_11() {
            let l = Localized::load(&fs, "english");
            assert_eq!(
                l.message("EXE_AWAITINGCDKEYAUTH"),
                "Awaiting CD key authorization"
            );
        }
    }
}
