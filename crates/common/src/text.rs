//! The C library's string readers as the retail binaries link them, and
//! the engine's own small string helpers every crate shares.

use crate::game::Game;

/// Runs `f` on `s` with ASCII folded to lowercase, on the stack when it
/// fits in 64 bytes: a by-name lookup in a table keyed by folded names
/// allocates nothing.
pub fn with_ascii_lowercase<R>(s: &str, f: impl FnOnce(&str) -> R) -> R {
    if !s.bytes().any(|c| c.is_ascii_uppercase()) {
        return f(s);
    }
    let mut buf = [0u8; 64];
    match buf.get_mut(..s.len()) {
        Some(dst) => {
            dst.copy_from_slice(s.as_bytes());
            dst.make_ascii_lowercase();
            f(std::str::from_utf8(dst).expect("ASCII folding keeps UTF-8 valid"))
        }
        None => f(&s.to_ascii_lowercase()),
    }
}

/// `atoi` as glibc and Darwin libc read it on i386: 0 with no digits; past `i32`'s range it
/// saturates. The Linux servers' reading and the CoD2 Mac client's.
pub fn atoi(s: &str) -> i32 {
    let (neg, digits) = sign(s);
    let mut n: i64 = 0;
    for b in digits.bytes().take_while(u8::is_ascii_digit) {
        n = (n * 10 + i64::from(b - b'0')).min(i64::from(i32::MAX) + 1);
    }
    let n = if neg { -n } else { n };
    n.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

/// `atol` as the Windows CoD1 modules link it (CoDMP.exe 0x005253bd, cgame_mp_x86.dll 0x3004af56,
/// ui_mp_x86.dll 0x40019b68): as [`atoi`], but with no overflow check, so a long number wraps.
pub fn atoi_msvc(s: &str) -> i32 {
    let (neg, digits) = sign(s);
    let n = digits
        .bytes()
        .take_while(u8::is_ascii_digit)
        .fold(0i32, |n, d| {
            n.wrapping_mul(10).wrapping_add(i32::from(d - b'0'))
        });
    if neg { n.wrapping_neg() } else { n }
}

/// `Cbuf_Execute`'s split (cod11-console.md 10), the same in every game: a
/// `;` outside quotes ends a command, a newline always. Empty commands are
/// dropped.
pub fn split_commands(text: &str) -> Vec<String> {
    let mut quoted = false;
    text.split(|c| {
        quoted ^= c == '"';
        let end = matches!(c, '\n' | '\r') || (c == ';' && !quoted);
        quoted &= !end;
        end
    })
    .filter(|l| !l.trim().is_empty())
    .map(str::to_string)
    .collect()
}

/// `Cmd_TokenizeString` (cod11-console.md 11), what a console line, a
/// client or server command and a query's line are split with.
pub fn cmd_tokenize(game: Game, s: &str) -> Vec<String> {
    let max = if game == Game::Cod1 { 256 } else { 512 };
    let b = s.as_bytes();
    // CoD1 and CoD2 compare a signed `char`: a letter past ASCII, whose byte
    // is past 127 in every code page, separates.
    let gap = |c: u8| match game {
        Game::Cod1 | Game::Cod2 => c <= b' ' || c > 127,
        Game::Cod4 => c <= b' ' && !(0x14..=0x16).contains(&c),
    };
    let comment = |i: usize| b[i] == b'/' && matches!(b.get(i + 1), Some(b'/' | b'*'));
    let mut tokens = Vec::new();
    let mut i = 0;
    while tokens.len() < max {
        while i < b.len() && gap(b[i]) {
            i += 1;
        }
        if i >= b.len() || b[i..].starts_with(b"//") {
            break;
        }
        if comment(i) {
            // The opening `*` may close it (`/*/`), but not in CoD4.
            let from = i + if game == Game::Cod4 { 2 } else { 1 };
            match b[from..].windows(2).position(|w| w == b"*/") {
                Some(p) => i = from + p + 2,
                None => break,
            }
            continue;
        }
        // Every boundary below is an ASCII byte, so the slices are `char` aligned.
        let mut tok = String::new();
        let mut start = i;
        if b[i] == b'"' {
            i += 1;
            start = i;
            while i < b.len() && b[i] != b'"' {
                if game != Game::Cod1 && b[i..].starts_with(b"\\\"") {
                    tok.push_str(&s[start..i]);
                    i += 1;
                    start = i;
                }
                i += 1;
            }
            tok.push_str(&s[start..i]);
            i += 1;
        } else {
            let quote = |c: u8| c == b'"' && game != Game::Cod4;
            while i < b.len() && !gap(b[i]) && !quote(b[i]) && !comment(i) {
                i += 1;
            }
            tok.push_str(&s[start..i]);
        }
        tokens.push(tok);
    }
    tokens
}

/// `src` with its `//` and `/* */` comments out, whichever opens first, as
/// `Com_Parse` skips them (cod_lnxded 0x808170c). Newlines stay, so a scan by
/// line still lines up.
pub fn strip_comments(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let mut rest = src;
    let opens = |w: &[u8]| matches!(w, b"//" | b"/*");
    while let Some(i) = rest.as_bytes().windows(2).position(opens) {
        out.push_str(&rest[..i]);
        // From the second byte, as an opening `*` may close the comment.
        let body = &rest[i + 1..];
        let close = if body.starts_with('/') { "\n" } else { "*/" };
        let end = body.find(close).unwrap_or(body.len());
        out.extend(body[..end].chars().filter(|&c| c == '\n'));
        rest = &body[end..];
        rest = rest.strip_prefix("*/").unwrap_or(rest);
    }
    out.push_str(rest);
    out
}

/// `COM_Parse`'s tokens with the line each starts on: whitespace, `//` and
/// `/* */` comments skipped, a quoted string one token.
fn tokens(text: &str) -> Vec<(usize, String)> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let (mut i, mut line) = (0, 0);
    while i < b.len() {
        let c = b[i];
        if c == b'\n' {
            line += 1;
            i += 1;
        } else if c.is_ascii_whitespace() || c < b' ' {
            i += 1;
        } else if b[i..].starts_with(b"//") {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
        } else if b[i..].starts_with(b"/*") {
            i += 2;
            while i < b.len() && !b[i..].starts_with(b"*/") {
                line += usize::from(b[i] == b'\n');
                i += 1;
            }
            i += 2;
        } else if c == b'"' {
            let start = i + 1;
            i = start;
            while i < b.len() && b[i] != b'"' && b[i] != b'\n' {
                i += 1;
            }
            out.push((line, text[start..i.min(b.len())].to_string()));
            i += usize::from(i < b.len() && b[i] == b'"');
        } else {
            let start = i;
            while i < b.len() && b[i] > b' ' {
                i += 1;
            }
            out.push((line, text[start..i].to_string()));
        }
    }
    out
}

/// The cvar file loader, CoDMP.exe 0x438eb0 (`.sun`, `.shock`) and CoD2's
/// `Com_LoadDvarsFromBuffer`: a line's first token names a cvar, the next is
/// its value. The values in `names`' order, or the names the file left out.
pub fn parse_named(
    text: &str,
    file: &str,
    names: &[&'static str],
) -> Result<Vec<String>, Vec<&'static str>> {
    let mut values: Vec<Option<String>> = vec![None; names.len()];
    let toks = tokens(text);
    let mut i = 0;
    while i < toks.len() {
        let (line, name) = &toks[i];
        let value = toks.get(i + 1).filter(|(l, _)| l == line);
        match names.iter().position(|n| n.eq_ignore_ascii_case(name)) {
            Some(k) => values[k] = Some(value.map_or(String::new(), |(_, v)| v.clone())),
            None => log::warn!("unknown cvar '{name}' in file '{file}'"),
        }
        i += 1;
        while i < toks.len() && toks[i].0 == *line {
            i += 1;
        }
    }
    let missing: Vec<&str> = names
        .iter()
        .zip(&values)
        .filter(|(_, v)| v.is_none())
        .map(|(n, _)| *n)
        .collect();
    if !missing.is_empty() {
        return Err(missing);
    }
    Ok(values.into_iter().map(Option::unwrap_or_default).collect())
}

/// How many letters to insert, drop or change to get from `a` to `b`,
/// ASCII case folded.
pub fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut diagonal = std::mem::replace(&mut row[0], i + 1);
        for (j, y) in b.iter().enumerate() {
            let change = diagonal + usize::from(!x.eq_ignore_ascii_case(y));
            diagonal = row[j + 1];
            row[j + 1] = change.min(diagonal + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}

/// Bytes as a Latin-1 `String`, one char per byte, so nothing is lost
/// and a byte's glyph index survives the round trip.
pub fn latin1(b: &[u8]) -> String {
    b.iter().map(|&c| char::from(c)).collect()
}

/// The text of the cfgs one start runs, in bytes, each run counted: a cfg may exec itself. The
/// largest cfg of an install or a mod has 17 KB.
const MAX_STARTUP_TEXT: usize = 1 << 20;

/// The cvars `default_mp.cfg` and the cfgs it execs set, in order, as (name, rest of the tokens):
/// every game runs it ahead of its config (CoD4 `iw3mp.exe` 0x4ff130, cod4-hud.md 12.2).
pub fn startup_cvars(game: Game, read: impl Fn(&str) -> Option<Vec<u8>>) -> Vec<(String, String)> {
    fn exec(
        game: Game,
        name: &str,
        read: &dyn Fn(&str) -> Option<Vec<u8>>,
        depth: u32,
        left: &mut usize,
        out: &mut Vec<(String, String)>,
    ) {
        // `Cbuf_Execute`'s alias loop guard is 1024 deep; a cfg chain
        // past a handful is a loop.
        if depth > 8 || *left == 0 {
            return;
        }
        let Some(data) = read(name) else {
            return;
        };
        let Some(rest) = left.checked_sub(data.len()) else {
            *left = 0;
            log::warn!("{name}: not run, the startup cfgs pass {MAX_STARTUP_TEXT} bytes");
            return;
        };
        *left = rest;
        for line in split_commands(&utf8_or_latin1(data)) {
            let t = cmd_tokenize(game, &line);
            match t.first().map(|w| w.to_ascii_lowercase()).as_deref() {
                Some("set" | "seta" | "sets") if t.len() >= 2 => {
                    out.push((t[1].clone(), t[2..].join(" ")));
                }
                Some("exec") if t.len() >= 2 => exec(game, &t[1], read, depth + 1, left, out),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    let mut left = MAX_STARTUP_TEXT;
    exec(game, "default_mp.cfg", &read, 0, &mut left, &mut out);
    out
}

/// A text file's bytes: UTF-8 when they are, else [`latin1`], so a file
/// in the engine's byte strings (a retail config's `ö`) loses nothing.
pub fn utf8_or_latin1(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap_or_else(|e| latin1(e.as_bytes()))
}

/// [`latin1`]'s inverse: one byte per char, a char above U+00FF as `.`, as
/// `write_big_string` sends one. Its low byte could be a NUL or a `\`.
pub fn latin1_bytes(s: &str) -> Vec<u8> {
    s.chars().map(|c| u8::try_from(c).unwrap_or(b'.')).collect()
}

/// The bytes a client sends a reliable command as: [`latin1_bytes`] with
/// 0x92 as `'`, which is how the server's reader keeps it. Both sides key
/// the scramble on this copy (cod2-protocol.md 2.4).
pub fn client_command_bytes(s: &str) -> Vec<u8> {
    let mut bytes = latin1_bytes(s);
    for b in bytes.iter_mut().filter(|b| **b == 0x92) {
        *b = b'\'';
    }
    bytes
}

/// What `Com_Parse`'s buffer keeps of a token (cod_lnxded 0x808170c, cod2_lnxded 0x80b67f8).
pub const MAX_TOKEN: usize = 1023;

/// Bytes `start..end` of a retail string, one char here each, clamped to
/// its length.
pub fn byte_slice(s: &str, start: usize, end: usize) -> &str {
    let at = |n: usize| s.char_indices().nth(n).map_or(s.len(), |(i, _)| i);
    &s[at(start)..at(end.max(start))]
}

/// Cuts `s` to its first `n` retail bytes ([`byte_slice`]).
pub fn truncate_bytes(s: &mut String, n: usize) {
    s.truncate(byte_slice(s, 0, n).len());
}

/// `Q_CleanStr` (CoD2's `I_CleanStr`): colour codes out (`^` and the
/// character after it, unless that is another `^`), then anything outside
/// printable ASCII.
pub fn clean_str(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '^' && chars.peek().is_some_and(|&n| n != '^') {
            chars.next();
        } else if (' '..='~').contains(&c) {
            out.push(c);
        }
    }
    out
}

/// Text bound for a terminal or a log file with every control character
/// but newline and tab (C0, DEL, C1) shown as `\xNN`, so a peer's string
/// cannot move the cursor, clear the screen or start a forged line with CR.
pub fn escape_controls(s: &str) -> std::borrow::Cow<'_, str> {
    let bad = |c: char| c.is_control() && c != '\n' && c != '\t';
    if !s.chars().any(bad) {
        return std::borrow::Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        if bad(c) {
            out.push_str(&format!("\\x{:02x}", c as u32));
        } else {
            out.push(c);
        }
    }
    std::borrow::Cow::Owned(out)
}

/// C's `atof` over the decimal forms the games use: the longest prefix that is a number, 0 with
/// none. The result is a double, as `atof`'s; a caller that stores a float casts it. `inf`, `nan`
/// and hex forms read as 0.
pub fn atof(s: &str) -> f64 {
    let t = s.trim_start();
    let b = t.as_bytes();
    let mut end = 0;
    if matches!(b.first(), Some(b'-' | b'+')) {
        end = 1;
    }
    let digits = |end: &mut usize| {
        while b.get(*end).is_some_and(u8::is_ascii_digit) {
            *end += 1;
        }
    };
    digits(&mut end);
    if b.get(end) == Some(&b'.') {
        end += 1;
        digits(&mut end);
    }
    let mut best = t[..end].parse::<f64>().unwrap_or(0.0);
    if matches!(b.get(end), Some(b'e' | b'E')) {
        let mut e = end + 1;
        if matches!(b.get(e), Some(b'-' | b'+')) {
            e += 1;
        }
        let start = e;
        digits(&mut e);
        if e > start
            && let Ok(v) = t[..e].parse::<f64>()
        {
            best = v;
        }
    }
    best
}

/// `%f` on one word: the longest leading float, `None` without one. Like
/// retail's it knows no `inf` or `nan`; one past an `f32` is `None` too.
pub fn float_prefix(s: &str) -> Option<f32> {
    leading_float(s).map(|(v, _)| v)
}

/// `sscanf("%f %f ...")`: the numbers up to the first text that is none.
pub fn scan_floats(s: &str) -> Vec<f32> {
    let mut rest = s.trim_ascii_start();
    let mut out = Vec::new();
    while let Some((v, len)) = leading_float(rest) {
        out.push(v);
        rest = rest[len..].trim_ascii_start();
    }
    out
}

/// [`float_prefix`] and its length.
fn leading_float(s: &str) -> Option<(f32, usize)> {
    let b = s.as_bytes();
    let digits = |mut i: usize| {
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        i
    };
    let start = usize::from(matches!(b.first(), Some(b'+' | b'-')));
    let mut end = digits(start);
    let mut seen = end > start;
    if b.get(end) == Some(&b'.') {
        let frac_end = digits(end + 1);
        seen |= frac_end > end + 1;
        end = frac_end;
    }
    if !seen {
        return None;
    }
    if matches!(b.get(end), Some(b'e' | b'E')) {
        let exp = end + 1 + usize::from(matches!(b.get(end + 1), Some(b'+' | b'-')));
        let exp_end = digits(exp);
        if exp_end > exp {
            end = exp_end;
        }
    }
    let v: f32 = s[..end].parse().ok()?;
    v.is_finite().then_some((v, end))
}

/// A cvar's text as a float, as `Cvar_Set2` fills `value`: [`atof`], and 0
/// for one no float holds (`1e39`), where retail stores an infinity.
pub fn cvar_float(s: &str) -> f32 {
    crate::fguard::finite(atof(s) as f32)
}

/// The text after leading blanks and one sign, and whether that sign was `-`.
fn sign(s: &str) -> (bool, &str) {
    let s = s.trim_start();
    match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    }
}

/// Splits on commas outside double quotes; quotes are stripped, so `""` is an
/// empty cell. An unterminated quote swallows the rest of the line. A csv
/// line as `Com_Parse` reads it under `Com_SetCSV(1)`, CoD1's and CoD2's.
pub fn split_csv(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    for c in line.chars() {
        match c {
            '"' => quoted = !quoted,
            ',' if !quoted => out.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    out.push(cur);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_str_drops_colours_and_controls() {
        assert_eq!(clean_str("^1Able^7\u{7f}"), "Able");
        assert_eq!(clean_str("a^^b"), "a^");
    }

    #[test]
    fn float_prefix_takes_the_longest_finite_number() {
        for (word, want) in [
            ("1", Some(1.0)),
            ("-2.5", Some(-2.5)),
            ("+.5", Some(0.5)),
            ("5.", Some(5.0)),
            ("1.25''", Some(1.25)),
            ("12;", Some(12.0)),
            ("1.2.3", Some(1.2)),
            ("1e5", Some(1e5)),
            ("1e+", Some(1.0)),
            ("1E-3x", Some(1e-3)),
            ("0x10", Some(0.0)),
            ("1\u{e9}", Some(1.0)),
            ("1e39", None),
            ("nan", None),
            ("-inf", None),
            ("infinity", None),
            (".", None),
            ("-", None),
            ("", None),
            ("\u{e9}1", None),
        ] {
            assert_eq!(float_prefix(word), want, "{word:?}");
        }
        let long = format!("0.{}{}", "1".repeat(500_000), "x".repeat(500_000));
        let took = crate::testing::fastest(|| assert!(float_prefix(&long).is_some()));
        assert!(took < std::time::Duration::from_secs(1), "{took:?}");
    }

    #[test]
    fn atof_takes_the_c_prefix() {
        assert_eq!(atof(" 1.5e2x"), 150.0);
        assert_eq!(atof(".25"), 0.25);
        assert_eq!(atof("-.5"), -0.5);
        assert_eq!(atof("1.5.3"), 1.5);
        for zero in ["", ".", "-.", "+", "x1", "inf"] {
            assert_eq!(atof(zero), 0.0, "{zero:?}");
        }
        // An exponent with no digits is not read.
        assert_eq!(atof("3e"), 3.0);
        assert_eq!(atof("1e+"), 1.0);
        assert_eq!(atof("2E-1x"), 0.2);
    }

    #[test]
    fn escape_controls_shows_c0_del_and_c1_and_keeps_newline_and_tab() {
        assert_eq!(
            escape_controls("a\x1b[2J\rb\x7f\u{9b}c\n\td"),
            "a\\x1b[2J\\x0db\\x7f\\x9bc\n\td"
        );
        assert!(matches!(
            escape_controls("plain é"),
            std::borrow::Cow::Borrowed("plain é")
        ));
    }

    #[test]
    fn semicolons_outside_quotes_and_every_newline_split() {
        assert_eq!(
            split_commands("bind k \"a; b\"; echo x\nquit;;"),
            ["bind k \"a; b\"", " echo x", "quit"]
        );
        assert_eq!(split_commands("say \"a\nb; c"), ["say \"a", "b", " c"]);
    }

    #[test]
    fn a_line_tokenizes_by_its_games_rule() {
        use Game::*;
        let rows: &[(&[Game], &str, &[&str])] = &[
            (
                &[Cod1, Cod2, Cod4],
                "bind  K \"say hi there\" // note",
                &["bind", "K", "say hi there"],
            ),
            (&[Cod1, Cod2, Cod4], "a/* b */c /**/ d/*", &["a", "c", "d"]),
            (
                &[Cod1, Cod2, Cod4],
                "\"a // b\" \"/* c */\"",
                &["a // b", "/* c */"],
            ),
            (
                &[Cod1, Cod2, Cod4],
                "\"\" \"\u{e9}\" \"b",
                &["", "\u{e9}", "b"],
            ),
            (
                &[Cod1],
                r#"bind F "say \"a b\"""#,
                &["bind", "F", r"say \", "a", r"b\", ""],
            ),
            (
                &[Cod2, Cod4],
                r#"bind F "say \"a b\"""#,
                &["bind", "F", r#"say "a b""#],
            ),
            (&[Cod2, Cod4], r#""\a\\" b" c"#, &[r#"\a\" b"#, "c"]),
            (&[Cod1, Cod2], "a\"b c\"d", &["a", "b c", "d"]),
            (&[Cod4], "a\"b c\"d", &["a\"b", "c\"d"]),
            (&[Cod1, Cod2], "x /*/ y", &["x", "y"]),
            (&[Cod4], "x /*/ y", &["x"]),
            (&[Cod1, Cod2], "a\u{e9}b \u{15}c", &["a", "b", "c"]),
            (&[Cod4], "a\u{e9}b \u{15}c", &["a\u{e9}b", "\u{15}c"]),
            // Letters no Latin-1 byte holds, as a UTF-8 config gives them.
            (
                &[Cod1, Cod2],
                "a\u{436}\u{142}b \"\u{436}\"",
                &["a", "b", "\u{436}"],
            ),
            (&[Cod4], "a\u{436}\u{142}b", &["a\u{436}\u{142}b"]),
        ];
        for (games, line, want) in rows {
            for &game in *games {
                assert_eq!(cmd_tokenize(game, line), *want, "{game:?} {line}");
            }
        }
        for (game, most) in [(Cod1, 256), (Cod2, 512), (Cod4, 512)] {
            assert_eq!(cmd_tokenize(game, &"x ".repeat(600)).len(), most);
        }
    }

    #[test]
    fn atoi_reads_the_c_prefix() {
        for f in [atoi, atoi_msvc] {
            assert_eq!(f("  -42.9x"), -42);
            assert_eq!(f("+7"), 7);
            assert_eq!(f("12abc"), 12);
            assert_eq!(f("x1"), 0);
            assert_eq!(f("-"), 0);
            assert_eq!(f("+-5"), 0);
            assert_eq!(f(""), 0);
        }
    }

    #[test]
    fn strtol_saturates_where_msvc_wraps() {
        assert_eq!(atoi("2147483648"), i32::MAX);
        assert_eq!(atoi("-2147483649"), i32::MIN);
        assert_eq!(atoi("99999999999999999999"), i32::MAX);
        assert_eq!(atoi_msvc("2147483648"), i32::MIN);
        assert_eq!(atoi_msvc("-2147483648"), i32::MIN);
        assert_eq!(atoi_msvc("4294967297"), 1);
    }

    #[test]
    fn comments_come_out_in_one_pass() {
        assert_eq!(
            strip_comments("a/b /*/ c\n*/d // e /*\nf"),
            "a/b  c\n*/d \nf"
        );
        let start = std::time::Instant::now();
        let many = strip_comments(&"//\n".repeat(1 << 20));
        assert!(many.len() == 1 << 20 && start.elapsed().as_secs() < 5);
    }

    #[test]
    fn startup_cvars_follow_the_execs() {
        let read = |n: &str| {
            Some(
                match n {
                    "default_mp.cfg" => {
                        "bind TAB \"+scores\"\nexec gs.cfg // the rules\nset ui_buildLocation -60 460\n"
                    }
                    "gs.cfg" => {
                        "set scr_game_spectatetype\t\t1 // free\nseta a 2; sets b \"x \u{fc}\"\n"
                    }
                    _ => return None,
                }
                .to_string(),
            )
        };
        let want = [
            ("scr_game_spectatetype".to_string(), "1".to_string()),
            ("a".into(), "2".into()),
            ("b".into(), "x \u{fc}".into()),
            ("ui_buildLocation".into(), "-60 460".into()),
        ];
        let latin1 = |n: &str| read(n).map(|t| latin1_bytes(&t));
        assert_eq!(startup_cvars(Game::Cod4, latin1), want, "Latin-1 files");
        let utf8 = |n: &str| read(n).map(String::into_bytes);
        assert_eq!(startup_cvars(Game::Cod4, utf8), want, "UTF-8 files");
        let itself = format!("set a 1\n{}", "exec default_mp.cfg\n".repeat(100));
        let sets = startup_cvars(Game::Cod4, |_| Some(itself.clone().into_bytes()));
        let most = MAX_STARTUP_TEXT / itself.len();
        assert_eq!(sets.len(), most, "a cfg that execs itself");
    }
}
