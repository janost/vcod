//! The C library's string readers as the retail binaries link them, and
//! the engine's own small string helpers every crate shares.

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

/// `atoi` as glibc and Darwin libc read it on i386, `(int)strtol(s, 0,
/// 10)`: leading blanks, a sign, then digits up to the first non-digit, 0
/// with none; past `i32`'s range it saturates. The Linux servers' reading
/// (1.1d, 1.5b, UO 1.51b, CoD2 lnxded) and the CoD2 Mac client's.
pub fn atoi(s: &str) -> i32 {
    let (neg, digits) = sign(s);
    let mut n: i64 = 0;
    for b in digits.bytes().take_while(u8::is_ascii_digit) {
        n = (n * 10 + i64::from(b - b'0')).min(i64::from(i32::MAX) + 1);
    }
    let n = if neg { -n } else { n };
    n.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

/// `atol` as the Windows CoD1 modules link it (Visual Studio 2003 CRT:
/// CoDMP.exe 0x005253bd, cgame_mp_x86.dll 0x3004af56, ui_mp_x86.dll
/// 0x40019b68): the same prefix as [`atoi`], but the digits accumulate in
/// an `int` with no overflow check, so a long number wraps.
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

/// C's `atof` over the decimal forms the games' files and commands use:
/// leading blanks, a sign, digits with at most one point, then an exponent
/// only when digits follow it; the longest such prefix, 0 with none. The
/// result is the double `atof` returns; a caller that stores a float casts
/// it, as the binaries do. `inf`, `nan` and hex forms read as 0.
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
    s[..end].parse().ok().filter(|v: &f32| v.is_finite())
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
