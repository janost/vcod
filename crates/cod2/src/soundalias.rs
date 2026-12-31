//! What the server and the client's audio both read of `soundaliases/*.csv`
//! (docs/research/cod2-sound.md 1 and 6).

use std::collections::HashSet;
use vcod_common::asset_source::AssetSource;
use vcod_common::text::{latin1, split_csv};

/// The alias names in lower case that `Com_LoadSoundAliases` (lnxded 0x80ad0aa) keeps on `map`: a
/// row with a name and a file that its `loadspec` admits. Its range checks fail no stock row.
pub fn names(fs: &dyn AssetSource, map: &str) -> HashSet<String> {
    let map = map.to_ascii_lowercase();
    let mut out = HashSet::new();
    for path in fs.list("soundaliases", ".csv") {
        let text = fs.read(&path).map(|b| latin1(&b)).unwrap_or_default();
        let mut lines = text.lines().map(split_csv).filter(|cells| {
            let first = cells[0].trim();
            !first.is_empty() && !first.starts_with('#')
        });
        let head = lines.next().unwrap_or_default();
        let column = |name: &str| {
            head.iter()
                .position(|c| c.trim().eq_ignore_ascii_case(name))
        };
        let (Some(name), Some(file)) = (column("name"), column("file")) else {
            continue;
        };
        let loadspec = column("loadspec");
        for cells in lines {
            let cell = |i: usize| cells.get(i).map_or("", |c| c.trim());
            // A row that lacks either ends the file.
            if cell(name).is_empty() || cell(file).is_empty() {
                break;
            }
            let spec = loadspec.map_or("", cell).to_ascii_lowercase();
            if loadspec_admits(&spec, &map) {
                out.insert(cell(name).to_ascii_lowercase());
            }
        }
    }
    out
}

/// Case 16 of `Com_LoadSoundAliasField` (on the client `all_mp`, Mac 0x17ae88).
/// A `!` cell starts out excluding, any other including; `map` as a whole word
/// keeps that, else it flips, unless the rest of the cell is `all_mp`.
pub fn loadspec_admits(cell: &str, map: &str) -> bool {
    if cell.is_empty() {
        return map != "menu";
    }
    // An empty name would match at every byte and walk off the cell.
    let map = if map.is_empty() { "menu" } else { map };
    let (b, m) = (cell.as_bytes(), map.as_bytes());
    let mut admit = !cell.starts_with('!') || map == "menu";
    let mut pos = 0;
    // On bytes: `i + 1` can lie inside a character.
    while let Some(off) = b[pos..].windows(m.len()).position(|w| w == m) {
        let i = pos + off;
        let end = i + m.len();
        if (i == 0 || b[i - 1] < b'"') && (end == b.len() || b[end] < b'!') {
            return admit;
        }
        pos = i + 1;
    }
    if map == "menu" || b[pos..] != *b"all_mp" {
        admit = !admit;
    }
    admit
}
