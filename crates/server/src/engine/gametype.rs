//! `Scr_IsValidGameType` at a level load: every retail server runs `dm`
//! for a `g_gametype` its list of gametype scripts lacks (cod11-votes.md 2,
//! cod2-protocol.md 15.4.1.3, cod4-map-cycle.md 1). vcod asks whether the
//! script reads, so a probe's overlaid one counts.

/// Where the gametype scripts live.
pub const DIR: &str = "maps/mp/gametypes/";

/// The gametype a load falls back to.
pub const FALLBACK: &str = "dm";

/// Whether `reads` finds `gametype`'s script, asked by its canonical path
/// (no extension). A name with a leading `_` is a helper script's, which
/// `Scr_ParseGameTypeList` leaves out.
pub fn is_valid(gametype: &str, reads: impl FnOnce(&str) -> bool) -> bool {
    !gametype.is_empty()
        && !gametype.starts_with('_')
        && !gametype.contains(['/', '\\'])
        && reads(&format!("{DIR}{}", gametype.to_ascii_lowercase()))
}

/// The gametypes among the scripts `files`, paths under [`DIR`].
pub fn names(files: &[String]) -> Vec<String> {
    files
        .iter()
        .filter_map(|f| f.get(DIR.len()..)?.rsplit_once('.'))
        .map(|(stem, _)| stem.to_ascii_lowercase())
        .filter(|stem| !stem.starts_with('_'))
        .collect()
}

/// Retail's line for a load of `gametype` that runs `dm`, logged with the
/// gametypes the install has.
pub fn fall_back(gametype: &str, have: &[String]) -> String {
    let line = format!("g_gametype {gametype} is not a valid gametype, defaulting to {FALLBACK}");
    log::warn!("{line} (this install has {})", have.join(", "));
    line + "\n"
}
