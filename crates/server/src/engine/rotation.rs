//! `SV_MapRotate_f`'s walk over `sv_mapRotationCurrent` (cod_lnxded
//! 0x80840c8, cod2_lnxded 0x808c132; cod11-map-cycle.md 5,
//! cod2-map-cycle.md 1.3). Both engines run the same loop and print the
//! same strings; the caller applies the gametype and the ending. UO's
//! adds three words (coduo-diff.md 26.2.1).

/// How the walk reads a word off `sv_mapRotationCurrent`: retail's
/// `NextToken` (cod_lnxded 0x8084014, cod2_lnxded 0x808c0d0), one
/// `Com_Parse` in its default space-delimited mode with the rest written
/// back from where the word ended, delimiter and all (cod11-map-cycle.md
/// 5.1, cod2-map-cycle.md 1.3). The two engines' parsers differ only in a
/// quoted word's escapes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Words {
    /// 1.1d, 1.5b and UO (`Com_ParseExt` cod_lnxded 0x808170c): `\"` in
    /// quotes reads as `"`.
    Cod1,
    /// CoD2 (cod2_lnxded 0x80b67f8): `\"` and `\\` both.
    Cod2,
}

/// Which words the walk knows besides `gametype` and `map`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keywords {
    /// 1.1d, 1.5b, CoD2 and CoD4: none.
    Base,
    /// UO 1.51b (coduo_lnxded 0x8088690..0x8088aea): `exec`,
    /// `allow_jeeps` and `allow_tanks`, each taking one word.
    Uo,
}

/// One of UO's three words, in walk order.
#[derive(Debug, PartialEq, Eq)]
pub enum UoWord {
    /// `exec <file>`: `Cmd_ExecuteString("exec <file>")` at once, and the
    /// walk's `map` then queues as `map <m> noautoexec`.
    Exec(String),
    /// `allow_jeeps` or `allow_tanks`: a forced `Cvar_Set` of this cvar.
    Set(&'static str, String),
}

/// `Com_Parse`'s token buffer holds 1023 characters.
const MAX_TOKEN: usize = 0x3ff;

impl Words {
    /// `NextToken`: the word, and `cur` set to what follows it; `None`, and
    /// `cur` emptied, when only blanks and comments were left.
    fn next(self, cur: &mut String) -> Option<String> {
        let (tok, rest) = match self.parse(cur) {
            Some((tok, rest)) => (Some(tok), rest.to_string()),
            None => (None, String::new()),
        };
        *cur = rest;
        tok
    }

    /// One `Com_Parse`: blanks (any byte up to a space, and bytes from 0x80,
    /// which the signed `char` compare reads as negative) and `//` and
    /// `/* */` comments skipped, then a quoted string up to its closing
    /// quote or a run of non-blanks. The rest starts past a closing quote,
    /// else at the blank that ended the word.
    fn parse(self, s: &str) -> Option<(String, &str)> {
        let s = s.split('\0').next().unwrap_or("");
        let b = s.as_bytes();
        let blank = |c: u8| !(b'!'..0x80).contains(&c);
        let mut i = 0;
        loop {
            while i < b.len() && blank(b[i]) {
                i += 1;
            }
            match (b.get(i), b.get(i + 1)) {
                (None, _) => return None,
                (Some(b'/'), Some(b'/')) => {
                    while i < b.len() && b[i] != b'\n' {
                        i += 1;
                    }
                }
                // Both engines look for the `*/` from the `*` that opened
                // it, so `/*/` is a whole comment.
                (Some(b'/'), Some(b'*')) => {
                    i = match s[i + 1..].find("*/") {
                        Some(at) => i + 1 + at + 2,
                        None => b.len(),
                    };
                }
                _ => break,
            }
        }
        let mut tok = Vec::new();
        let mut push = |c: u8| {
            if tok.len() < MAX_TOKEN {
                tok.push(c);
            }
        };
        let rest = if b[i] == b'"' {
            let mut j = i + 1;
            loop {
                let Some(&c) = b.get(j) else {
                    // Retail's rest starts past the terminator here, in
                    // whatever the string's memory holds next.
                    break "";
                };
                let next = b.get(j + 1).copied();
                if c == b'\\'
                    && (next == Some(b'"') || (self == Words::Cod2 && next == Some(b'\\')))
                {
                    push(next.unwrap_or(0));
                    j += 2;
                } else if c == b'"' {
                    break &s[j + 1..];
                } else {
                    push(c);
                    j += 1;
                }
            }
        } else {
            let mut j = i;
            while j < b.len() && !blank(b[j]) {
                push(b[j]);
                j += 1;
            }
            &s[j..]
        };
        Some((String::from_utf8_lossy(&tok).into_owned(), rest))
    }
}

/// How a walk ended.
#[derive(Debug, PartialEq, Eq)]
pub enum End {
    /// `map <m>`: the engine runs `map m`.
    Map(String),
    /// No word left: `No map specified in sv_mapRotation`.
    NoMap,
    /// `gametype` with nothing after it.
    NoGametype,
    /// `map` with nothing after it.
    NoMapAfterMap,
    /// UO: `exec`, `allow_jeeps` or `allow_tanks` with nothing after it;
    /// the line it prints.
    NoValue(&'static str),
    /// Every map named is missing ([`next_map`]).
    NoneExists,
}

impl End {
    /// The line retail prints before its `map_restart`; `None` for a map.
    pub fn warning(&self) -> Option<&'static str> {
        match self {
            End::Map(_) => None,
            End::NoMap => Some("No map specified in sv_mapRotation - forcing map_restart."),
            End::NoGametype => Some(
                "No gametype specified after 'gametype' keyword in sv_mapRotation - forcing map_restart.",
            ),
            End::NoMapAfterMap => Some(
                "No map specified after 'map' keyword in sv_mapRotation - forcing map_restart.",
            ),
            End::NoValue(line) => Some(line),
            End::NoneExists => Some("sv_mapRotation names no map this server has"),
        }
    }
}

/// One `map_rotate`'s walk.
#[derive(Debug, PartialEq, Eq)]
pub struct Walk {
    /// The last `gametype` read, which retail has written to `g_gametype`
    /// by the end.
    pub gametype: Option<String>,
    /// The words skipped as `Unknown keyword '%s' in sv_mapRotation.`, in
    /// order; they print before the ending's line.
    pub unknown: Vec<String>,
    /// UO's words, in order; always empty under [`Keywords::Base`].
    pub uo: Vec<UoWord>,
    pub end: End,
}

impl Walk {
    /// UO: an `exec` anywhere in the walk queues its map as `map <m>
    /// noautoexec` (0x8088a73).
    pub fn noautoexec(&self) -> bool {
        self.uo.iter().any(|w| matches!(w, UoWord::Exec(_)))
    }
}

/// `SV_MapRotate_f`'s loop: `current` refilled from `rotation` when it is
/// the empty string, and again when its first word comes back none; `gametype <g>`
/// sets the gametype and reads on, `map <m>` ends the walk, any other word
/// is skipped, unless `keywords` knows it. `current` keeps what the walk
/// left.
pub fn rotate(rotation: &str, current: &mut String, words: Words, keywords: Keywords) -> Walk {
    if current.is_empty() {
        *current = rotation.to_string();
    }
    let mut word = words.next(current);
    if word.is_none() {
        *current = rotation.to_string();
        word = words.next(current);
    }
    let mut walk = Walk {
        gametype: None,
        unknown: Vec::new(),
        uo: Vec::new(),
        end: End::NoMap,
    };
    while let Some(w) = word {
        if w.eq_ignore_ascii_case("gametype") {
            match words.next(current) {
                Some(g) => walk.gametype = Some(g),
                None => {
                    walk.end = End::NoGametype;
                    return walk;
                }
            }
        } else if w.eq_ignore_ascii_case("map") {
            walk.end = match words.next(current) {
                Some(m) => End::Map(m),
                None => End::NoMapAfterMap,
            };
            return walk;
        } else if let Some((_, cvar, missing)) = UO_WORDS
            .into_iter()
            .find(|(k, ..)| keywords == Keywords::Uo && w.eq_ignore_ascii_case(k))
        {
            let Some(v) = words.next(current) else {
                walk.end = End::NoValue(missing);
                return walk;
            };
            walk.uo.push(match cvar {
                Some(cvar) => UoWord::Set(cvar, v),
                None => UoWord::Exec(v),
            });
        } else {
            walk.unknown.push(w);
        }
        word = words.next(current);
    }
    walk
}

/// [`rotate`] past the maps `exists` does not find, a skipped entry's
/// `gametype` kept, one pass at most over what is left of `current` and all
/// of `rotation`. vcod's (cod11-map-cycle.md 5.4.1).
pub fn next_map(
    rotation: &str,
    current: &mut String,
    words: Words,
    keywords: Keywords,
    exists: impl Fn(&str) -> bool,
) -> Walk {
    let maps = |s: &str| entries(s, words, keywords).len();
    let mut left = (maps(current) + maps(rotation)).saturating_sub(1);
    let mut walk = rotate(rotation, current, words, keywords);
    let mut skipped: Vec<String> = Vec::new();
    loop {
        match &walk.end {
            End::Map(m) if !exists(m) => {
                if !skipped.contains(m) {
                    log::warn!(
                        "sv_mapRotation: no map {m:?} on this server, trying the next entry"
                    );
                    skipped.push(m.clone());
                }
            }
            End::Map(_) => return walk,
            _ if skipped.is_empty() => return walk,
            _ => {}
        }
        if left == 0 {
            walk.end = End::NoneExists;
            return walk;
        }
        left -= 1;
        let next = rotate(rotation, current, words, keywords);
        walk.gametype = next.gametype.or(walk.gametype);
        walk.unknown.extend(next.unknown);
        walk.uo.extend(next.uo);
        walk.end = next.end;
    }
}

/// The walks one pass over `rotation` takes, one a `map` word and one for
/// words left behind the last.
fn entries(rotation: &str, words: Words, keywords: Keywords) -> Vec<Walk> {
    let mut rest = rotation.to_string();
    let mut out = Vec::new();
    while !rest.is_empty() {
        out.push(rotate("", &mut rest, words, keywords));
    }
    out
}

/// What of `rotation` this server cannot run, a line each: the maps and
/// gametypes it does not have and the words `map_rotate` skips, by the
/// number of the `map` they lead to.
pub fn check(
    rotation: &str,
    words: Words,
    keywords: Keywords,
    map_exists: impl Fn(&str) -> bool,
    gametype_exists: impl Fn(&str) -> bool,
) -> Vec<String> {
    let mut out = Vec::new();
    for (i, walk) in entries(rotation, words, keywords).iter().enumerate() {
        let mut say = |what: String| out.push(format!("entry {}: {what}", i + 1));
        for w in &walk.unknown {
            say(format!("unknown word {w:?}"));
        }
        if let Some(g) = walk.gametype.as_ref().filter(|g| !gametype_exists(g)) {
            say(format!("no gametype {g:?}"));
        }
        if let End::Map(m) = &walk.end
            && !map_exists(m)
        {
            say(format!("no map {m:?}"));
        }
    }
    out
}

/// The entries `map_rotate` tries in a row before the server goes back to
/// the last map that ran.
const ROTATE_TRIES: u32 = 3;

/// The map loads of a server's life, for the choice after one that failed.
/// vcod's: retail raises `Com_Error` and stops there (docs/usage.md, "A map
/// that does not load").
#[derive(Default)]
pub struct Loads {
    /// The map and gametype of the last level that came up.
    good: Option<(String, String)>,
    /// A level came up once, as none does on a test's bare server.
    pub ran: bool,
    /// `map_rotate`'s loads failed since.
    failed: u32,
    /// The load under way is a `map_rotate`'s.
    pub rotating: bool,
    /// The `sv_mapRotation` last checked.
    pub checked: String,
}

/// What follows a failed load.
#[derive(Debug, PartialEq, Eq)]
pub enum Next {
    /// The level that was up runs on.
    Keep,
    /// `map_rotate` to the next entry.
    Rotate,
    /// The level that is still up starts over: its one `exitLevel` is spent.
    Restart,
    /// The last map that ran, under its gametype.
    Map { map: String, gametype: String },
    /// No level, and no map left to try.
    End,
}

impl std::fmt::Display for Next {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Next::Keep => write!(f, "the level runs on"),
            Next::Rotate => write!(f, "trying the next entry"),
            Next::Restart => write!(f, "restarting the map"),
            Next::Map { map, .. } => write!(f, "loading {map} instead"),
            Next::End => write!(f, "no map to go back to"),
        }
    }
}

impl Loads {
    /// The map and gametype of the last level that came up.
    pub fn good(&self) -> Option<&(String, String)> {
        self.good.as_ref()
    }

    /// A level came up.
    pub fn up(&mut self, map: &str, gametype: &str) {
        self.good = Some((map.to_string(), gametype.to_string()));
        self.ran = true;
        self.failed = 0;
    }

    /// The load of `map` under `gametype` failed; `level_up` when the old
    /// level still runs, `rotating` when `map_rotate` asked for it. Bounded:
    /// at most [`ROTATE_TRIES`] entries, then the last good map once.
    pub fn failed(&mut self, rotating: bool, map: &str, gametype: &str, level_up: bool) -> Next {
        if rotating {
            self.failed += 1;
            if self.failed < ROTATE_TRIES {
                return Next::Rotate;
            }
            self.failed = 0;
        }
        if level_up {
            return if rotating { Next::Restart } else { Next::Keep };
        }
        match self.good.take() {
            Some((m, g)) if !(m.eq_ignore_ascii_case(map) && g.eq_ignore_ascii_case(gametype)) => {
                Next::Map {
                    map: m,
                    gametype: g,
                }
            }
            _ => Next::End,
        }
    }
}

/// UO's words (`strcasecmp`): the keyword, the cvar it sets (`None` for
/// `exec`) and the line a missing value prints (0x80e36bb..0x80e3857).
const UO_WORDS: [(&str, Option<&str>, &str); 3] = [
    (
        "exec",
        None,
        "No value specified after 'exec' keyword in sv_mapRotation - forcing map_restart.",
    ),
    (
        "allow_jeeps",
        Some("scr_allow_jeeps"),
        "No value specified after 'allow_jeeps' keyword in sv_mapRotation - forcing map_restart.",
    ),
    (
        "allow_tanks",
        Some("scr_allow_tanks"),
        "No value specified after 'allow_tanks' keyword in sv_mapRotation - forcing map_restart.",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn next(words: Words, s: &str) -> (Option<String>, String) {
        let mut cur = s.to_string();
        (words.next(&mut cur), cur)
    }

    fn word(w: &str, rest: &str) -> (Option<String>, String) {
        (Some(w.to_string()), rest.to_string())
    }

    /// cod11-map-cycle.md 5.1, cod2-map-cycle.md 1.3: the rest starts at the
    /// blank that ended the word (retail printed `" map mp_brecourt"`), and
    /// blanks or comments alone read as no word and empty the cursor.
    #[test]
    fn a_word_leaves_its_delimiter_in_the_rest() {
        for w in [Words::Cod1, Words::Cod2] {
            assert_eq!(
                next(w, "map mp_harbor map x"),
                word("map", " mp_harbor map x")
            );
            assert_eq!(next(w, "  \tmap\n x"), word("map", "\n x"));
            assert_eq!(next(w, "mp_harbor"), word("mp_harbor", ""));
            assert_eq!(next(w, "mp_harbor  "), word("mp_harbor", "  "));
            assert_eq!(next(w, "   "), (None, String::new()));
            assert_eq!(next(w, ""), (None, String::new()));
            assert_eq!(next(w, "// map x\nmap y"), word("map", " y"));
            assert_eq!(next(w, "/*/ map */ dm"), word("map", " */ dm"));
            assert_eq!(next(w, "/* open"), (None, String::new()));
            // Bytes from 0x80 are blanks to the signed compare.
            assert_eq!(next(w, "\u{a0}dm"), word("dm", ""));
        }
    }

    /// A quoted word runs to its closing quote and the rest starts past it;
    /// `""` is a word. 1.1 unescapes `\"` only, CoD2 `\\` too.
    #[test]
    fn a_quoted_word_ends_past_its_quote() {
        for w in [Words::Cod1, Words::Cod2] {
            assert_eq!(next(w, "\"mp a\"b c"), word("mp a", "b c"));
            assert_eq!(next(w, " \"\" map"), word("", " map"));
            assert_eq!(next(w, "\"a\\\"b\""), word("a\"b", ""));
            assert_eq!(next(w, "\"open"), word("open", ""));
        }
        assert_eq!(next(Words::Cod1, "\"a\\\\b\""), word("a\\\\b", ""));
        assert_eq!(next(Words::Cod2, "\"a\\\\b\""), word("a\\b", ""));
    }

    /// Retail's two-map walk (both engines, live): the cursor keeps the
    /// blank before the next `map`, an empty `""` map name is a map, and a
    /// cursor of blanks only is not refilled up front but reads no word and
    /// is refilled then.
    #[test]
    fn the_walk_keeps_retail_s_cursor() {
        for w in [Words::Cod1, Words::Cod2] {
            let rot = "gametype dm map mp_harbor map mp_brecourt";
            let mut cur = String::new();
            let walk = rotate(rot, &mut cur, w, Keywords::Base);
            assert_eq!(walk.end, End::Map("mp_harbor".into()));
            assert_eq!(walk.gametype.as_deref(), Some("dm"));
            assert_eq!(cur, " map mp_brecourt");
            assert_eq!(
                rotate(rot, &mut cur, w, Keywords::Base).end,
                End::Map("mp_brecourt".into())
            );
            assert_eq!(cur, "");
            let mut cur = "   ".to_string();
            assert_eq!(
                rotate(rot, &mut cur, w, Keywords::Base).end,
                End::Map("mp_harbor".into())
            );
            let mut cur = String::new();
            assert_eq!(
                rotate("map \"\" x", &mut cur, w, Keywords::Base).end,
                End::Map(String::new())
            );
            assert_eq!(cur, " x");
            let mut cur = String::new();
            let walk = rotate("\"\" map x", &mut cur, w, Keywords::Base);
            assert_eq!(walk.unknown, vec![String::new()]);
        }
    }

    /// Each ending without a map logs its own line (cod2_lnxded 0x81494e0,
    /// 0x8149540, 0x81495c0); a map logs none.
    #[test]
    fn the_three_endings() {
        let end = |rot: &str| rotate(rot, &mut String::new(), Words::Cod2, Keywords::Base).end;
        assert_eq!(end(""), End::NoMap);
        for (rot, ending, line) in [
            (
                "bogus",
                End::NoMap,
                "No map specified in sv_mapRotation - forcing map_restart.",
            ),
            (
                "gametype",
                End::NoGametype,
                "No gametype specified after 'gametype' keyword in sv_mapRotation - forcing map_restart.",
            ),
            (
                "gametype tdm map",
                End::NoMapAfterMap,
                "No map specified after 'map' keyword in sv_mapRotation - forcing map_restart.",
            ),
        ] {
            assert_eq!(end(rot), ending);
            assert_eq!(ending.warning(), Some(line));
        }
        assert_eq!(end("map mp_toujane").warning(), None);
    }

    fn uo(rot: &str, cur: &mut String) -> Walk {
        rotate(rot, cur, Words::Cod1, Keywords::Uo)
    }

    /// coduo-diff.md 26.2.1, the live walk: `exec` takes one word, any
    /// `exec` queues the map as `noautoexec`, a missing value is a restart.
    #[test]
    fn uo_exec_takes_a_word_and_marks_the_map() {
        let mut cur = String::new();
        let rot = "EXEC rot_a exec rot_b map mp_arnhem map mp_foy exec";
        let walk = uo(rot, &mut cur);
        assert_eq!(
            walk.uo,
            vec![UoWord::Exec("rot_a".into()), UoWord::Exec("rot_b".into())]
        );
        assert!(walk.noautoexec());
        assert_eq!(walk.end, End::Map("mp_arnhem".into()));
        let walk = uo(rot, &mut cur);
        assert!(!walk.noautoexec());
        assert_eq!(walk.end, End::Map("mp_foy".into()));
        let walk = uo(rot, &mut cur);
        assert_eq!(
            walk.end.warning(),
            Some(
                "No value specified after 'exec' keyword in sv_mapRotation - forcing map_restart."
            )
        );
    }

    #[test]
    fn uo_allow_jeeps_sets_scr_allow_jeeps() {
        let walk = uo("allow_jeeps 0 Allow_Jeeps \"\" map x", &mut String::new());
        assert_eq!(
            walk.uo,
            vec![
                UoWord::Set("scr_allow_jeeps", "0".into()),
                UoWord::Set("scr_allow_jeeps", String::new())
            ]
        );
        assert!(!walk.noautoexec());
        let end = uo("allow_jeeps", &mut String::new()).end;
        assert_eq!(
            end.warning(),
            Some(
                "No value specified after 'allow_jeeps' keyword in sv_mapRotation - forcing map_restart."
            )
        );
    }

    #[test]
    fn uo_allow_tanks_sets_scr_allow_tanks() {
        let walk = uo("allow_tanks 0 gametype sd map x", &mut String::new());
        assert_eq!(walk.uo, vec![UoWord::Set("scr_allow_tanks", "0".into())]);
        assert_eq!(walk.gametype.as_deref(), Some("sd"));
        let end = uo("allow_tanks", &mut String::new()).end;
        assert_eq!(
            end.warning(),
            Some(
                "No value specified after 'allow_tanks' keyword in sv_mapRotation - forcing map_restart."
            )
        );
    }

    /// 1.1d and 1.5b have none of UO's words (1.5b live: each word and
    /// value an `Unknown keyword`); neither have CoD2 and CoD4.
    #[test]
    fn base_keywords_skip_uo_s_words() {
        let walk = rotate(
            "exec rot_a allow_jeeps 0 allow_tanks 0 map mp_harbor",
            &mut String::new(),
            Words::Cod1,
            Keywords::Base,
        );
        assert_eq!(
            walk.unknown,
            ["exec", "rot_a", "allow_jeeps", "0", "allow_tanks", "0"]
        );
        assert!(walk.uo.is_empty());
        assert_eq!(walk.end, End::Map("mp_harbor".into()));
    }

    /// Past a missing map the walk reads on, the skipped entry's gametype
    /// kept, through the end of the rotation; with none of the maps there
    /// it ends after one pass.
    #[test]
    fn the_walk_goes_past_maps_that_are_missing() {
        let go = |rot: &str, cur: &str| {
            let mut cur = cur.to_string();
            let walk = next_map(rot, &mut cur, Words::Cod1, Keywords::Base, |m| {
                m.starts_with("mp_")
            });
            (walk.end, walk.gametype, cur)
        };
        let map = |m: &str| End::Map(m.into());
        let rot = "gametype sd map ship map mp_a gametype tdm map mp_b";
        let rest = " gametype tdm map mp_b";
        assert_eq!(go(rot, ""), (map("mp_a"), Some("sd".into()), rest.into()));
        assert_eq!(
            go("map mp_a map ship", " map ship gametype dm"),
            (map("mp_a"), Some("dm".into()), " map ship".into())
        );
        for rot in ["map ship", "map ship map boat gametype dm", "map ship map"] {
            assert_eq!(go(rot, "").0, End::NoneExists, "{rot}");
            assert_eq!(go(rot, " map gone").0, End::NoneExists, "{rot}");
        }
        assert_eq!(go("gametype dm", "").0, End::NoMap);
        assert_eq!(go("", "").0, End::NoMap);
    }

    #[test]
    fn a_rotation_s_bad_entries_are_named_by_their_number() {
        let rot = "map mp_a gametype zom map mp_b bogus map ship allow_jeeps 1 map mp_c junk";
        let bad = |keywords| {
            check(
                rot,
                Words::Cod1,
                keywords,
                |m| m.starts_with("mp_"),
                |g| g != "zom",
            )
        };
        let mut want = vec![
            "entry 2: no gametype \"zom\"",
            "entry 3: unknown word \"bogus\"",
            "entry 3: no map \"ship\"",
            "entry 5: unknown word \"junk\"",
        ];
        assert_eq!(bad(Keywords::Uo), want);
        want.insert(3, "entry 4: unknown word \"allow_jeeps\"");
        want.insert(4, "entry 4: unknown word \"1\"");
        assert_eq!(bad(Keywords::Base), want);
        assert!(check("", Words::Cod1, Keywords::Base, |_| false, |_| false).is_empty());
    }

    /// The choices after failed loads end: three entries of the rotation,
    /// the last good map once, then none.
    #[test]
    fn failed_loads_end_at_the_last_good_map() {
        let good = || Next::Map {
            map: "mp_a".into(),
            gametype: "dm".into(),
        };
        let mut l = Loads::default();
        assert_eq!(l.failed(false, "mp_b", "dm", false), Next::End);
        l.up("mp_a", "dm");
        assert_eq!(l.failed(false, "mp_a", "dm", true), Next::Keep);
        for up in [false, true] {
            l.up("mp_a", "dm");
            assert_eq!(l.failed(true, "mp_b", "dm", up), Next::Rotate);
            assert_eq!(l.failed(true, "mp_c", "dm", up), Next::Rotate);
            let last = if up { Next::Restart } else { good() };
            assert_eq!(l.failed(true, "mp_d", "dm", up), last);
        }
        l.up("mp_a", "dm");
        assert_eq!(l.failed(false, "mp_a", "broken", false), good());
        assert_eq!(l.failed(false, "mp_a", "dm", false), Next::End);
        l.up("mp_a", "dm");
        assert_eq!(l.failed(false, "mp_a", "dm", false), Next::End);
    }
}
