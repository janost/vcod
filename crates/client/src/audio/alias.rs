//! `soundaliases/*.csv` parser (docs/research/cod11-sound-system.md, section
//! 1). Columns bind by header name; `dialog_generic.csv` shuffles them.

use std::collections::{HashMap, HashSet};
use vcod_common::fguard;

use vcod_common::asset_source::{Asset, AssetSource, Cached, read_within};
use vcod_common::text::{float_prefix, split_csv};

/// Blank `dist_min`; `FUN_00432ad0` @ `CoDMP.exe 0x432ad0` (research doc,
/// section 1c).
pub const DEFAULT_DIST_MIN: f32 = 120.0;
/// Blank or `0` `dist_max` becomes `dist_min * 5` (research doc, section 1c,
/// `_DAT_005690f4`).
pub const DIST_MAX_FACTOR: f32 = 5.0;

/// Channel table order from `CoDMP.exe 0x57acec` (research doc, section 2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Channel {
    Auto,
    Menu,
    Weapon,
    Voice,
    Item,
    Body,
    Local,
    Music,
    Announcer,
    Shellshock,
    /// CoD2's `auto2d`: an `auto` voice heard flat (docs/research/cod2-sound.md
    /// 2). Last so 1.1's channel indices keep their order.
    Auto2d,
}

/// What a voice's channel decides: a [`Channel`]'s, or a CoD4 `channels.def` row's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChannelRow {
    /// Its place in the game's table, and in [`ChannelVolumes`].
    pub index: u8,
    /// Heard from its place; the others are 2D.
    pub spatial: bool,
    /// One sound an entity: a new one ends the last.
    pub restricted: bool,
    /// A full pool gives up no voice of a higher one than the newcomer's.
    pub priority: i32,
    /// At this many voices of the row a new one does not start.
    pub max_voices: u8,
}

impl Channel {
    /// The 2D channels are `menu, local, music, announcer, shellshock` (research doc, section 2)
    /// and `auto2d`.
    pub fn row(self) -> ChannelRow {
        ChannelRow {
            index: self as u8,
            spatial: !matches!(
                self,
                Channel::Menu
                    | Channel::Auto2d
                    | Channel::Local
                    | Channel::Music
                    | Channel::Announcer
                    | Channel::Shellshock
            ),
            restricted: !matches!(self, Channel::Auto | Channel::Auto2d),
            priority: self as i32,
            max_voices: u8::MAX,
        }
    }

    pub fn parse(s: &str) -> Option<Channel> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "" | "auto" => Channel::Auto,
            "menu" => Channel::Menu,
            "weapon" => Channel::Weapon,
            "voice" => Channel::Voice,
            "item" => Channel::Item,
            "body" => Channel::Body,
            "local" => Channel::Local,
            "music" => Channel::Music,
            "announcer" => Channel::Announcer,
            "shellshock" => Channel::Shellshock,
            "auto2d" => Channel::Auto2d,
            _ => return None,
        })
    }
}

/// The volumes a shellshock record mixes with: CoD4's by `channels.def` row, the other games' by
/// [`Channel`], 1 past them.
pub type ChannelVolumes = [f32; 33];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MasterSlave {
    None,
    Master,
    /// Absolute gain cap while a master plays (research doc, section 4). A
    /// bare `slave` is `Slave(0.0)`, the engine's `atof("")`.
    Slave(f32),
}

#[derive(Clone, Debug, PartialEq)]
pub struct AliasRow {
    pub name: String,
    /// Relative to `sound/`, extension included.
    pub file: String,
    /// Sort key within a name group, not a play order.
    pub sequence: i64,
    pub vol: (f32, f32),
    pub pitch: (f32, f32),
    /// `(dist_min, dist_max)`, never `0` (research doc, section 1c fix-up).
    pub dist: (f32, f32),
    pub channel: ChannelRow,
    pub streamed: bool,
    pub looping: bool,
    pub probability: u32,
    pub master_slave: MasterSlave,
    /// United Offensive's `lod_min`, `lod_max`: the listener distances a
    /// pick admits the row at, -1 when blank (`CoDUOMP.exe` column table
    /// 0x5c519c, defaults 0x436770). 1.1's csvs carry neither column.
    pub lod: (f32, f32),
    /// Trimmed, lowercased raw cell; `for_map` matches against it (research
    /// doc, section 1d).
    pub loadspec: String,
    /// CoD2's `volumefalloffcurve`; `None` falls off linearly, as CoD 1 does.
    pub curve: Option<std::sync::Arc<crate::audio::cod2::VfCurve>>,
    /// CoD2's `secondaryaliasname`, started alongside this row.
    pub secondary: Option<String>,
    /// CoD2's `startdelay`, ms.
    pub start_delay_ms: u32,
    /// The csv a row came from, as the file list names it, which settles a
    /// duplicate sequence; empty for CoD4.
    pub csv: String,
    /// CoD 1: the row's place in load order ([`AliasTable::for_map`]).
    pub order: u32,
    /// CoD2's `subtitle.str` key, printed when the row starts
    /// (docs/research/cod2-sound.md 7.11).
    pub subtitle: Option<String>,
}

impl Cached for AliasTable {}

impl Asset for AliasTable {
    fn find(src: &dyn AssetSource, _: &str) -> anyhow::Result<Self> {
        Ok(AliasTable::load(src))
    }
}

/// Whose loader `for_map` follows.
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Rules {
    /// CSVs (`parse_csv`), sorted as the 1.1, 1.5 and UO loaders do ([`sort_cod1`]).
    Cod1,
    /// CoD2's loadspec rule, duplicate sequences dropped ([`crate::audio::cod2`]).
    Cod2,
    /// CoD4's zones, or a table `for_map` filtered already: the loadspec alone.
    #[default]
    Zone,
}

#[derive(Default, Debug)]
pub struct AliasTable {
    pub(crate) rows: HashMap<String, Vec<AliasRow>>,
    /// Rows dropped for a missing name or file.
    pub skipped: usize,
    pub(crate) rules: Rules,
    /// What CoD2's loader would print as `^1ERROR` lines, one per message.
    pub errors: Vec<String>,
    /// United Offensive's `soundloadspecs/mp/<map>.csv` by map, `default`
    /// among them: the alias files a level loads, in order
    /// ([`Self::for_uo_map`]).
    pub(crate) load_specs: HashMap<String, Vec<String>>,
}

/// What the csvs of a search path may take in memory in all. CoD2's, the most, take 16 MB.
pub(super) const MAX_CSVS: usize = 128 << 20;
/// What a csv's line takes as a row, about, beside its text.
pub(super) const A_ROW: usize = 400;

/// A load spec's file names (`CoDUOMP.exe` 0x437d70): a line's first token,
/// lowercased, each once; one that opens with `#` lists nothing.
fn parse_load_spec(text: &str) -> Vec<String> {
    let mut files: Vec<String> = Vec::new();
    let mut listed = HashSet::new();
    for line in text.lines() {
        let token = line.trim_start().trim_start_matches('"');
        let token = token.split_whitespace().next().unwrap_or("");
        let token = token.trim_end_matches('"').to_ascii_lowercase();
        if !token.is_empty() && !token.starts_with('#') && listed.insert(token.clone()) {
            files.push(token);
        }
    }
    files
}

/// Upper bound for a row's `probability` weight.
pub const MAX_PROBABILITY: u32 = 1_000_000;

#[derive(Debug)]
pub enum Pick<'a> {
    Unknown,
    /// A `null.wav` row (research doc, section 1f), which still counts for the
    /// no-repeat rule, so its index comes back like any pick; `None` with no row.
    Silent(Option<&'a AliasRow>),
    Row(&'a AliasRow),
}

fn is_null_file(file: &str) -> bool {
    file.eq_ignore_ascii_case("null.wav") || file.eq_ignore_ascii_case("null2.wav")
}

/// Whole-word match with the engine's boundary test, bytes `< b'!'`
/// (research doc, section 1d).
fn contains_whole_word(cell: &str, word: &str) -> bool {
    if word.is_empty() || word.len() > cell.len() {
        return false;
    }
    let cell = cell.as_bytes();
    let word = word.as_bytes();
    (0..=cell.len() - word.len()).any(|start| {
        let end = start + word.len();
        cell[start..end] == *word
            && (start == 0 || cell[start - 1] < b'!')
            && (end == cell.len() || cell[end] < b'!')
    })
}

/// Whether a `loadspec` cell admits `map` (research doc, section 1d,
/// `FUN_00432d20`). Both arguments are already lowercased.
fn loadspec_admits(cell: &str, map: &str) -> bool {
    if cell.is_empty() {
        // Blank defaults to included on the map path (research doc, section
        // 1c).
        return true;
    }
    if let Some(rest) = cell.strip_prefix('!') {
        let remainder = rest.trim_start_matches(|c: char| c <= ' ');
        if remainder == map {
            return false;
        }
        // `!all_mp` excludes everywhere; `!all_sp` falls through to admitted.
        return remainder != "all_mp";
    }
    if contains_whole_word(cell, map) {
        return true;
    }
    // Not found as a whole word; only the literal cell `all_mp` still admits.
    cell == "all_mp"
}

/// `Q_stricmpn` with no limit: ASCII case folded, the sign only.
fn stricmp(a: &str, b: &str) -> std::cmp::Ordering {
    let fold = |s: &str| {
        s.bytes()
            .map(|c| c.to_ascii_lowercase())
            .collect::<Vec<u8>>()
    };
    fold(a).cmp(&fold(b))
}

/// The CoD 1 loaders' merge sort (1.1 CoDMP.exe 0x433750, 1.5 0x435970, UO CoDUOMP.exe
/// 0x4375d0): by name, then `sequence`; of a tie across csvs the later csv name wins,
/// within one the row order stays (research doc, section 1e).
fn sort_cod1(mut rows: Vec<AliasRow>) -> Vec<AliasRow> {
    use std::cmp::Ordering::*;
    if rows.len() <= 1 {
        return rows;
    }
    let right = sort_cod1(rows.split_off(rows.len() / 2));
    let left = sort_cod1(rows);
    let mut out = Vec::with_capacity(left.len() + right.len());
    let (mut l, mut r) = (left.into_iter().peekable(), right.into_iter().peekable());
    while let (Some(a), Some(b)) = (l.peek(), r.peek()) {
        let by_key = stricmp(&a.name, &b.name)
            .then((a.sequence as i32).wrapping_sub(b.sequence as i32).cmp(&0));
        match (by_key, stricmp(&a.csv, &b.csv)) {
            (Less, _) => out.extend(l.next()),
            (Greater, _) => out.extend(r.next()),
            (Equal, Less) => drop(l.next()),
            (Equal, Greater) => drop(r.next()),
            (Equal, Equal) => {
                log::debug!("sound alias file {}: duplicate alias '{}'", a.csv, a.name);
                out.extend(r.next());
            }
        }
    }
    out.extend(l);
    out.extend(r);
    out
}

impl AliasTable {
    /// `source` labels warnings and names the rows' csv.
    pub fn parse_csv(text: &str, source: &str) -> AliasTable {
        let mut table = AliasTable {
            rules: Rules::Cod1,
            ..AliasTable::default()
        };
        let csv = source.rsplit('/').next().unwrap_or(source);
        let mut order = 0;
        let mut cols: Option<HashMap<String, usize>> = None;
        let mut warned_channel = false;
        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with("\"#") {
                continue;
            }
            let cells = split_csv(line);
            if cells[0].trim().is_empty() {
                // The engine skips a row with a blank first cell like a `#` row
                // (research doc, section 1b); not counted in `skipped`.
                continue;
            }
            let Some(cols) = &cols else {
                // First data-looking line is the header.
                let map = cells
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| !c.trim().is_empty())
                    .map(|(i, c)| (c.trim().to_ascii_lowercase(), i))
                    .collect();
                cols = Some(map);
                continue;
            };
            let cell = |key: &str| -> &str {
                cols.get(key)
                    .and_then(|&i| cells.get(i))
                    .map(|s| s.trim())
                    .unwrap_or("")
            };
            let f = |key: &str| float_prefix(cell(key));
            let name = cell("name").to_ascii_lowercase();
            let file = cell("file").to_string();
            if name.is_empty() || file.is_empty() {
                table.skipped += 1;
                continue;
            }

            let mut vol_min = f("vol_min").unwrap_or(1.0);
            let mut vol_max = f("vol_max").unwrap_or(vol_min);
            let mut pitch_min = f("pitch_min").unwrap_or(1.0);
            let mut pitch_max = f("pitch_max").unwrap_or(pitch_min);
            if pitch_max < pitch_min {
                std::mem::swap(&mut pitch_max, &mut pitch_min);
            }
            if vol_max < vol_min {
                std::mem::swap(&mut vol_max, &mut vol_min);
            }

            let dist_min = f("dist_min").unwrap_or(DEFAULT_DIST_MIN);
            let mut dist_max = f("dist_max").unwrap_or(0.0);
            if dist_max == 0.0 {
                dist_max = dist_min * DIST_MAX_FACTOR;
            }

            let channel = match Channel::parse(cell("channel")) {
                Some(c) => c,
                None => {
                    if !warned_channel {
                        log::warn!(
                            "{source}: unknown sound channel '{}': treating as auto (further \
                             unknown channels in this file are not logged)",
                            cell("channel")
                        );
                        warned_channel = true;
                    }
                    Channel::Auto
                }
            };

            let ms = cell("masterslave").to_ascii_lowercase();
            let master_slave = match ms.as_str() {
                "" => MasterSlave::None,
                "master" => MasterSlave::Master,
                other => MasterSlave::Slave(float_prefix(other).unwrap_or(0.0)),
            };

            let probability = f("probability")
                .map_or(1, |p| p.round().max(1.0).min(MAX_PROBABILITY as f32) as u32);

            let row = AliasRow {
                name: name.clone(),
                file,
                sequence: cell("sequence").parse::<i64>().unwrap_or(0),
                vol: (vol_min, vol_max),
                pitch: (pitch_min, pitch_max),
                dist: (dist_min, dist_max),
                channel: channel.row(),
                streamed: cell("type").eq_ignore_ascii_case("streamed"),
                looping: cell("loop").eq_ignore_ascii_case("looping"),
                probability,
                master_slave,
                lod: (f("lod_min").unwrap_or(-1.0), f("lod_max").unwrap_or(-1.0)),
                loadspec: cell("loadspec").to_ascii_lowercase(),
                curve: None,
                secondary: None,
                start_delay_ms: 0,
                csv: csv.to_string(),
                order,
                subtitle: None,
            };
            order += 1;
            table.rows.entry(name).or_default().push(row);
        }
        table
    }

    /// Appends `other`'s rows after this table's in load order.
    pub fn merge(&mut self, other: AliasTable) {
        let base = self.rows.values().map(Vec::len).sum::<usize>() as u32;
        if other.rules == Rules::Cod1 {
            self.rules = Rules::Cod1;
        }
        for (name, rows) in other.rows {
            let entry = self.rows.entry(name).or_default();
            entry.extend(rows.into_iter().map(|r| AliasRow {
                order: base + r.order,
                ..r
            }));
        }
        self.skipped += other.skipped;
        self.errors.extend(other.errors);
    }

    /// Every `soundaliases/*.csv` in `FS_GetFileList`'s order, a name in
    /// two paks read from the later one (research doc, section 1a).
    pub fn load(fs: &(impl AssetSource + ?Sized)) -> AliasTable {
        let mut table = AliasTable {
            rules: Rules::Cod1,
            ..AliasTable::default()
        };
        let mut left = MAX_CSVS;
        let mut read = |path: &str| {
            let bytes = read_within(fs, path, A_ROW, &mut left);
            bytes.inspect_err(|e| log::warn!("{e}")).ok()
        };
        for path in fs.file_list("soundloadspecs/mp", ".csv") {
            let Some(bytes) = read(&path) else {
                continue;
            };
            let map = path.rsplit('/').next().unwrap_or(&path);
            let map = map.trim_end_matches(".csv").to_ascii_lowercase();
            let files = parse_load_spec(&vcod_common::text::latin1(&bytes));
            table.load_specs.insert(map, files);
        }
        for path in fs.file_list("soundaliases", ".csv") {
            let Some(bytes) = read(&path) else {
                continue;
            };
            let t = AliasTable::parse_csv(&vcod_common::text::latin1(&bytes), &path);
            if t.skipped > 0 {
                log::warn!("{path}: skipped {} rows without name/file", t.skipped);
            }
            table.merge(t);
        }
        table
    }

    pub fn get(&self, name: &str) -> Option<&[AliasRow]> {
        vcod_common::text::with_ascii_lowercase(name, |n| self.rows.get(n)).map(Vec::as_slice)
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Rows that apply on `map`, a file of `maps/mp/` by its name, or of `maps/` with that in
    /// front; group order is preserved. CoD 1's loader compares an MP map as `mp/<map>` (1.1
    /// CoDMP.exe 0x402861, 1.5 0x4028c7; research doc, section 1d).
    pub fn for_map(&self, map: &str) -> AliasTable {
        // No level loaded (the front end, after a disconnect) is the menu's.
        let map = if map.is_empty() {
            "menu".to_string()
        } else {
            map.to_ascii_lowercase()
        };
        match self.rules {
            Rules::Cod2 => crate::audio::cod2::for_map(self, &map),
            Rules::Cod1 if map != "menu" => self.for_level(&match map.strip_prefix("maps/") {
                Some(level) => level.to_string(),
                None => format!("mp/{map}"),
            }),
            _ => self.for_level(&map),
        }
    }

    /// The rows whose `loadspec` admits `level`, the name the loader compares.
    fn for_level(&self, level: &str) -> AliasTable {
        let mut out = AliasTable {
            skipped: self.skipped,
            ..AliasTable::default()
        };
        if self.rules == Rules::Cod1 {
            let mut loaded: Vec<AliasRow> = self
                .rows
                .values()
                .flatten()
                .filter(|r| loadspec_admits(&r.loadspec, level))
                .cloned()
                .collect();
            loaded.sort_by_key(|r| std::cmp::Reverse(r.order));
            for r in sort_cod1(loaded) {
                out.rows.entry(r.name.clone()).or_default().push(r);
            }
            return out;
        }
        for (name, rows) in &self.rows {
            let kept: Vec<AliasRow> = rows
                .iter()
                .filter(|r| loadspec_admits(&r.loadspec, level))
                .cloned()
                .collect();
            if !kept.is_empty() {
                out.rows.insert(name.clone(), kept);
            }
        }
        out
    }

    /// The rows a United Offensive level loads (coduo-diff.md 16): of the files `map`'s load
    /// spec lists, else `default.csv`'s, in the spec's order, those whose `loadspec` admits the
    /// bare map name. With no spec at all every file loads.
    pub fn for_uo_map(&self, map: &str) -> AliasTable {
        let key = map.to_ascii_lowercase();
        let files = self
            .load_specs
            .get(&key)
            .or_else(|| self.load_specs.get("default"));
        let (Some(files), false) = (files, key.is_empty()) else {
            return self.for_level(if key.is_empty() { "menu" } else { &key });
        };
        let ranks: HashMap<&str, usize> =
            (files.iter().enumerate().map(|(i, f)| (f.as_str(), i))).collect();
        let rank = |csv: &str| {
            let base = csv.rsplit('/').next().unwrap_or(csv);
            vcod_common::text::with_ascii_lowercase(base, |b| ranks.get(b).copied())
        };
        let mut kept: Vec<(usize, &AliasRow)> = self
            .rows
            .values()
            .flatten()
            .filter_map(|r| Some((rank(&r.csv)?, r)))
            .collect();
        kept.sort_by_key(|&(i, r)| (i, r.order));
        let mut spec = AliasTable {
            skipped: self.skipped,
            rules: self.rules,
            ..AliasTable::default()
        };
        for (order, (_, r)) in kept.into_iter().enumerate() {
            let row = AliasRow {
                order: order as u32,
                ..r.clone()
            };
            spec.rows.entry(r.name.clone()).or_default().push(row);
        }
        spec.for_level(&key)
    }

    /// `roll` is uniform in `[0, 1)`. With 3+ rows `last` is excluded and the
    /// weights renormalise (research doc, section 1e). The returned index is
    /// into the full group, `Silent` included, so it feeds back as `last`.
    pub fn pick(&self, name: &str, roll: f32, last: Option<usize>) -> (Pick<'_>, Option<usize>) {
        let Some(rows) = self.get(name) else {
            return (Pick::Unknown, None);
        };
        let exclude = last.filter(|&i| rows.len() >= 3 && i < rows.len());
        draw(rows, roll, |i| Some(i) != exclude)
    }

    /// United Offensive's pick (`CoDUOMP.exe` 0x438300; coduo-diff.md, "Lod pick"): only
    /// the rows whose `lod` admits `dist` (-1 for an emitter at the origin) count.
    /// `counts` are the group's pick counters, which it advances.
    pub fn pick_lod(&self, name: &str, roll: f32, counts: &mut Vec<u32>, dist: f32) -> Pick<'_> {
        let Some(rows) = self.get(name) else {
            return Pick::Unknown;
        };
        counts.resize(rows.len(), 0);
        let admitted: Vec<usize> = (0..rows.len())
            .filter(|&i| lod_admits(rows[i].lod, dist))
            .collect();
        let Some(max) = admitted.iter().map(|&i| counts[i]).max() else {
            // No row admits the distance: the lookup (0x436710) comes back
            // empty and nothing plays.
            return Pick::Silent(None);
        };
        let fresh = |i: usize| counts[i] != max;
        let skip_max = admitted.len() > 2 && admitted.iter().any(|&i| fresh(i));
        let open = |i: usize| lod_admits(rows[i].lod, dist) && (!skip_max || fresh(i));
        let (pick, index) = draw(rows, roll, open);
        if let Some(i) = index {
            counts[i] = max + 1;
        }
        pick
    }
}

/// A `probability`-weighted row of `rows` among those `open` lets in, off
/// `roll` uniform in `[0, 1)`, with its index.
fn draw(rows: &[AliasRow], roll: f32, open: impl Fn(usize) -> bool) -> (Pick<'_>, Option<usize>) {
    // In u64: a mod's group may hold more than 4294 rows at MAX_PROBABILITY.
    let total: u64 = rows
        .iter()
        .enumerate()
        .filter(|&(i, _)| open(i))
        .map(|(_, r)| u64::from(r.probability))
        .sum();
    if total == 0 {
        // No row admits the distance: retail's pick is empty and nothing plays
        // (0x436710).
        return (Pick::Silent(None), None);
    }
    let mut target = (fguard::clamp(roll, 0.0, 0.999_999) * total as f32) as u64;
    for (i, r) in rows.iter().enumerate() {
        if !open(i) {
            continue;
        }
        if target < u64::from(r.probability) {
            let pick = if is_null_file(&r.file) {
                Pick::Silent(Some(r))
            } else {
                Pick::Row(r)
            };
            return (pick, Some(i));
        }
        target -= u64::from(r.probability);
    }
    (Pick::Unknown, None)
}

/// `CoDUOMP.exe` 0x4366b0: a negative `lod_min` admits every distance;
/// else a distance in `[lod_min, lod_max)` does, and the origin's -1 only
/// a `lod_min` of 0.
pub fn lod_admits(lod: (f32, f32), dist: f32) -> bool {
    if lod.0 < 0.0 {
        return true;
    }
    if dist >= 0.0 {
        lod.0 <= dist && dist < lod.1
    } else {
        lod.0 == 0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &str = "name,sequence,file,vol_min,vol_max,pitch_min,pitch_max,dist_min,dist_max,channel,type,probability,loop,masterslave,loadspec,subtitle";

    #[test]
    fn parses_a_weapon_row() {
        let text = format!(
            "# legend line, ignored\n\"# quoted, legend, line\"\n{HEADER}\nweap_thompson_fire,,weapons/thompson/thompson_01.wav,1.25,1.35,0.9,1.05,7,7800,weapon,,,,,,\n"
        );
        let t = AliasTable::parse_csv(&text, "test");
        assert!(!t.is_empty());
        let rows = t.get("WEAP_THOMPSON_FIRE").unwrap();
        assert_eq!(rows.len(), 1);
        let r = &rows[0];
        assert_eq!(r.file, "weapons/thompson/thompson_01.wav");
        assert_eq!(r.vol, (1.25, 1.35));
        assert_eq!(r.pitch, (0.9, 1.05));
        assert_eq!(r.dist, (7.0, 7800.0));
        assert_eq!(r.channel, Channel::Weapon.row());
        assert!(!r.streamed && !r.looping);
        assert_eq!(r.probability, 1);
        assert_eq!(r.master_slave, MasterSlave::None);
        assert!(r.loadspec.is_empty());
        assert_eq!(t.skipped, 0);
    }

    #[test]
    fn defaults_and_flags() {
        let text = format!(
            "{HEADER}\nambient_mp_carentan,,ambient/amb_brecourt_ext.mp3,0.7,,,,,,local,streamed,,looping,,all_mp,\nrocket_fuel_pump_loop,,misc/pump.wav,1,,,,100,1000,auto,,,looping,slave,rocket,\nwhizby,16,null.wav,0.85,1,0.8,1.1,100,700,auto,,5,,,!airfield,\nx,,y.wav,1,,,,,,,,,,25,! Airfield,"
        );
        let t = AliasTable::parse_csv(&text, "test");
        let amb = &t.get("ambient_mp_carentan").unwrap()[0];
        assert_eq!(amb.vol, (0.7, 0.7)); // vol_max blank = vol_min
        assert_eq!(amb.pitch, (1.0, 1.0));
        assert_eq!(amb.dist, (120.0, 600.0)); // dist_min blank -> 120, dist_max blank -> 5x
        assert_eq!(amb.channel, Channel::Local.row());
        assert!(amb.streamed && amb.looping);
        assert_eq!(amb.loadspec, "all_mp");
        let pump = &t.get("rocket_fuel_pump_loop").unwrap()[0];
        assert_eq!(pump.master_slave, MasterSlave::Slave(0.0)); // bare "slave" = atof("") = 0
        let wb = &t.get("whizby").unwrap()[0];
        assert_eq!(wb.probability, 5);
        assert_eq!(wb.loadspec, "!airfield");
        let x = &t.get("x").unwrap()[0];
        assert_eq!(x.master_slave, MasterSlave::Slave(25.0));
        assert_eq!(x.loadspec, "! airfield");
    }

    /// 0x437d70: a UO level loads only its spec's files, `default.csv`'s
    /// for a map with none, in the spec's order; with no spec, all.
    #[test]
    fn a_uo_level_loads_only_its_load_specs_files() {
        let mut fs = vcod_common::pk3::Pk3Fs::empty();
        fs.overlay(
            "soundaliases/a.csv",
            b"name,file\nshared,a.wav\nonly_a,a.wav\nt\xfcr,a.wav\n".to_vec(),
        );
        fs.overlay(
            "soundaliases/b.csv",
            b"name,file\nshared,b.wav\nonly_b,b.wav\n".to_vec(),
        );
        fs.overlay(
            "soundloadspecs/mp/mp_one.csv",
            b"# the spec\n\"# quoted \"\"comment\"\"\"\nb.csv\na.csv\nB.csv\n".to_vec(),
        );
        fs.overlay("soundloadspecs/mp/default.csv", b"a.csv\n".to_vec());
        let many = "name,file\n".to_string() + &"only_c,c.wav\n".repeat(MAX_CSVS / A_ROW);
        fs.overlay("soundaliases/c.csv", many.into_bytes());
        let all = AliasTable::load(&fs);
        assert!(all.get("only_c").is_none(), "a csv of too many rows");
        assert_eq!(all.load_specs["mp_one"], ["b.csv", "a.csv"]);
        let files = |t: &AliasTable, n: &str| -> Vec<String> {
            t.get(n)
                .map_or(Vec::new(), |r| r.iter().map(|r| r.file.clone()).collect())
        };
        let one = all.for_uo_map("mp_one");
        assert_eq!(files(&one, "only_b"), ["b.wav"]);
        // Two csvs' rows of one name and sequence keep the later csv name's.
        assert_eq!(files(&one, "shared"), ["b.wav"]);
        assert_eq!(files(&one, "t\u{fc}r"), ["a.wav"], "a Latin-1 name");
        let two = all.for_uo_map("MP_Two");
        assert_eq!(files(&two, "shared"), ["a.wav"]);
        assert!(two.get("only_b").is_none());
        // The front end and an install with no specs load everything.
        assert!(all.for_uo_map("").get("only_b").is_some());
        let bare = AliasTable {
            load_specs: HashMap::new(),
            ..AliasTable::load(&fs)
        };
        assert!(bare.for_uo_map("mp_two").get("only_b").is_some());
    }

    /// 0x438300: two near rows of a four-row group may repeat, three may not.
    #[test]
    fn a_lod_pick_repeats_by_the_admitted_rows_alone() {
        let csv = |near: usize| {
            let mut t = String::from("name,file,lod_min,lod_max\n");
            for i in 0..near {
                t += &format!("s,n{i}.wav,0,1000\n");
            }
            t + "s,f0.wav,1000,9000\ns,f1.wav,1000,9000\n"
        };
        let file = |t: &AliasTable, counts: &mut Vec<u32>, dist: f32| match t
            .pick_lod("s", 0.0, counts, dist)
        {
            Pick::Row(r) => r.file.clone(),
            _ => String::new(),
        };
        let two = AliasTable::parse_csv(&csv(2), "test");
        let mut counts = Vec::new();
        assert_eq!(file(&two, &mut counts, 10.0), "n0.wav");
        assert_eq!(file(&two, &mut counts, 10.0), "n0.wav");
        let three = AliasTable::parse_csv(&csv(3), "test");
        let mut counts = Vec::new();
        assert_eq!(file(&three, &mut counts, 10.0), "n0.wav");
        assert_eq!(file(&three, &mut counts, 10.0), "n1.wav");
        assert_eq!(file(&three, &mut counts, 5000.0), "f0.wav");
        assert_eq!(file(&three, &mut counts, 10.0), "n0.wav");
    }

    /// `weap_mg42_loop` in UO's `gmi_mp_vehicles_ge.csv`, split at 1800 units.
    #[test]
    fn a_lod_pick_takes_the_row_for_the_distance() {
        let text = "name,sequence,file,vol_min,vol_max,pitch_min,pitch_max,dist_min,dist_max,lod_min,lod_max,channel,type,probability,loop\n\
            weap_mg42_loop,1,weapons/mg42/mg42_loop02.wav,1.25,1.4,1,1.07,10,3500,0,1800,weapon,,,looping\n\
            weap_mg42_loop,2,weapons/mg42/mg42_loop.wav,1,1.2,1,1.07,10,8500,1800,8500,weapon,,,looping\n\
            panzeriv_idle_low,,vehicles/tank_02_idle.wav,0,,1,,300,3500,,,,,,looping\n";
        let t = AliasTable::parse_csv(text, "test");
        let file = |dist: f32| match t.pick_lod("weap_mg42_loop", 0.99, &mut Vec::new(), dist) {
            Pick::Row(r) => r.file.clone(),
            _ => String::new(),
        };
        assert_eq!(file(0.0), "weapons/mg42/mg42_loop02.wav");
        assert_eq!(file(1799.0), "weapons/mg42/mg42_loop02.wav");
        assert_eq!(file(1800.0), "weapons/mg42/mg42_loop.wav");
        assert_eq!(file(-1.0), "weapons/mg42/mg42_loop02.wav");
        assert!(matches!(
            t.pick_lod("weap_mg42_loop", 0.5, &mut Vec::new(), 9000.0),
            Pick::Silent(_)
        ));
        let idle = &t.get("panzeriv_idle_low").unwrap()[0];
        assert_eq!(idle.lod, (-1.0, -1.0));
        assert!(lod_admits(idle.lod, 9000.0) && lod_admits(idle.lod, -1.0));
    }

    #[test]
    fn binds_columns_by_header_name() {
        // dialog_generic.csv order: probability before file, blank vol_max header.
        let text = "name,sequence,probability,file,vol_min,,pitch_min,pitch_max,dist_min,dist_max,channel,type,loop,masterslave,loadspec,subtitle\nsay_hi,1,3,voice/hi.wav,0.5,,,,,,voice,,,,,\n";
        let t = AliasTable::parse_csv(text, "test");
        let r = &t.get("say_hi").unwrap()[0];
        assert_eq!(r.probability, 3);
        assert_eq!(r.file, "voice/hi.wav");
        assert_eq!(r.vol, (0.5, 0.5));
        assert_eq!(r.channel, Channel::Voice.row());
    }

    #[test]
    fn skips_rows_without_name_or_file_and_unknown_channels() {
        let text = format!(
            "{HEADER}\n,,a.wav,,,,,,,,,,,,,\nnofile,,,,,,,,,,,,,,,\nbadchan,,a.wav,,,,,,,bogus,,,,,,\nok,,a.wav,,,,,,,,,,,,,\n"
        );
        let t = AliasTable::parse_csv(&text, "test");
        assert_eq!(t.len(), 2); // badchan keeps the row with Channel::Auto, ok too
        assert_eq!(t.get("badchan").unwrap()[0].channel, Channel::Auto.row());
        // A blank first cell is ignored like a comment; only "nofile" counts.
        assert_eq!(t.skipped, 1);
    }

    #[test]
    fn swaps_inverted_vol_and_pitch_and_rounds_probability() {
        let text = format!(
            "{HEADER}\ninverted,,a.wav,1.2,0.8,1.1,0.9,,,,,,,,\nround_up,,a.wav,,,,,,,,,2.6,,,,\nround_to_min,,a.wav,,,,,,,,,0.4,,,,\n"
        );
        let t = AliasTable::parse_csv(&text, "test");
        let inv = &t.get("inverted").unwrap()[0];
        assert_eq!(inv.vol, (0.8, 1.2));
        assert_eq!(inv.pitch, (0.9, 1.1));
        assert_eq!(t.get("round_up").unwrap()[0].probability, 3);
        assert_eq!(t.get("round_to_min").unwrap()[0].probability, 1);
    }

    #[test]
    fn huge_probabilities_are_clamped_and_still_pick() {
        let text =
            format!("{HEADER}\nbig,1,a.wav,,,,,,,,,1e30,,,,\nbig,2,b.wav,,,,,,,,,1e30,,,,\n");
        let t = AliasTable::parse_csv(&text, "test");
        let rows = t.get("big").unwrap();
        assert_eq!(rows[0].probability, MAX_PROBABILITY);
        assert_eq!(rows[1].probability, MAX_PROBABILITY);
        assert!(matches!(t.pick("big", 0.0, None).0, Pick::Row(r) if r.file == "a.wav"));
        assert!(matches!(t.pick("big", 0.75, None).0, Pick::Row(r) if r.file == "b.wav"));
    }

    #[test]
    fn two_rows_at_u32_max_weight_pick_without_overflow() {
        let text = format!("{HEADER}\nbig,1,a.wav,,,,,,,,,1,,,,\nbig,2,b.wav,,,,,,,,,1,,,,\n");
        let t = AliasTable::parse_csv(&text, "test");
        let mut rows = t.get("big").unwrap().to_vec();
        for r in &mut rows {
            r.probability = u32::MAX;
        }
        assert!(matches!(draw(&rows, 0.0, |_| true).0, Pick::Row(r) if r.file == "a.wav"));
        assert!(matches!(draw(&rows, 0.75, |_| true).0, Pick::Row(r) if r.file == "b.wav"));
    }

    /// 1.1's merge sort (CoDMP.exe 0x433750).
    #[test]
    fn a_level_keeps_one_csvs_rows_for_a_name_and_sequence() {
        let mut t = AliasTable::parse_csv(
            &format!("{HEADER}\nfire,,a1.wav,,,,,,,,,,,,,\nfire,1,a3.wav,,,,,,,,,,,,,\n"),
            "soundaliases/Zed.csv",
        );
        t.merge(AliasTable::parse_csv(
            &format!("{HEADER}\nfire,,b1.wav,,,,,,,,,,,,,\nfire,,b2.wav,,,,,,,,,,,,,\nfire,,b3.wav,,,,,,,,,,,,,\n"),
            "soundaliases/zoo.csv",
        ));
        t.merge(AliasTable::parse_csv(
            &format!("{HEADER}\nfire,,c1.wav,,,,,,,,,,,,,\nfire,1,c3.wav,,,,,,,,,,,,,\n"),
            "soundaliases/a_mod.csv",
        ));
        let files: Vec<_> = t
            .for_map("mp_carentan")
            .get("fire")
            .unwrap()
            .iter()
            .map(|r| r.file.clone())
            .collect();
        assert_eq!(files, ["b1.wav", "b2.wav", "b3.wav", "a3.wav"]);
    }

    #[test]
    fn for_map_applies_loadspec() {
        // Raw cells, not a token list.
        let text = format!(
            "{HEADER}\nfire,1,a.wav,,,,,,,,,,,,! Airfield,\nfire,2,b.wav,,,,,,,,,,,,airfield,\nany,,c.wav,,,,,,,,,,,,,\nmp,,d.wav,,,,,,,,,,,,all_mp,\nsp,,e.wav,,,,,,,,,,,,all_sp,\nmenu,,f.wav,,,,,,,,,,,,menu,\nnotsp,,g.wav,,,,,,,,,,,,!all_sp,\nmulti,,h.wav,,,,,,,,,,,,airfield mp/mp_carentan,\nsubstr,,i.wav,,,,,,,,,,,,mp/mp_carentanx,\nnomp,,j.wav,,,,,,,,,,,,!all_mp,\nprefixthenword,,k.wav,,,,,,,,,,,,mp/mp_carentanx mp/mp_carentan,\nbare,,l.wav,,,,,,,,,,,,mp_carentan,\nnotmap,,m.wav,,,,,,,,,,,,! mp/mp_carentan,\nnotbare,,n.wav,,,,,,,,,,,,!mp_carentan,\n"
        );
        let t = AliasTable::parse_csv(&text, "test");

        let carentan = t.for_map("mp_carentan");
        assert_eq!(carentan.get("fire").unwrap()[0].file, "a.wav");
        assert!(carentan.get("any").is_some());
        assert!(carentan.get("mp").is_some());
        assert!(carentan.get("sp").is_none());
        assert!(carentan.get("menu").is_none());
        assert!(carentan.get("notsp").is_some());
        assert!(carentan.get("multi").is_some());
        assert!(carentan.get("substr").is_none());
        // `!all_mp` excludes everywhere, unlike `!all_sp`.
        assert!(carentan.get("nomp").is_none());
        // A first-hit-only `strstr` port would miss the later whole-word
        // occurrence.
        assert!(carentan.get("prefixthenword").is_some());
        // An MP map is `mp/<map>` to the loader.
        assert!(carentan.get("bare").is_none());
        assert!(carentan.get("notmap").is_none());
        assert!(carentan.get("notbare").is_some());
        let uo = t.for_uo_map("mp_carentan");
        assert!(
            uo.get("bare").is_some() && uo.get("multi").is_none(),
            "UO's is bare"
        );

        let airfield = t.for_map("maps/airfield");
        assert_eq!(airfield.get("fire").unwrap()[0].file, "b.wav");
        // Only the literal cell `all_mp` gets the not-found fallback; `all_sp`
        // is excluded on any map.
        assert!(airfield.get("mp").is_some());
        assert!(airfield.get("sp").is_none());
        assert!(airfield.get("notsp").is_some());
        assert!(airfield.get("multi").is_some());
        assert!(airfield.get("nomp").is_none());
    }

    #[test]
    fn pick_weights_variants_and_reports_silence() {
        let text = format!(
            "{HEADER}\nw,1,a.wav,,,,,,,,,1,,,,\nw,2,b.wav,,,,,,,,,1,,,,\nw,3,null.wav,,,,,,,,,2,,,,\n"
        );
        let t = AliasTable::parse_csv(&text, "test");

        let (p, idx) = t.pick("w", 0.0, None);
        assert!(matches!(p, Pick::Row(r) if r.file == "a.wav"));
        assert_eq!(idx, Some(0));

        let (p, idx) = t.pick("w", 0.26, None);
        assert!(matches!(p, Pick::Row(r) if r.file == "b.wav"));
        assert_eq!(idx, Some(1));

        let (p, idx) = t.pick("w", 0.5, None);
        assert!(matches!(p, Pick::Silent(_)));
        assert_eq!(idx, Some(2));

        let (p, idx) = t.pick("w", 0.999, None);
        assert!(matches!(p, Pick::Silent(_)));
        assert_eq!(idx, Some(2));

        // With 3+ rows the last-played row is excluded and the weights
        // renormalise.
        let (p, idx) = t.pick("w", 0.999, Some(2));
        assert!(matches!(p, Pick::Row(r) if r.file == "b.wav"));
        assert_eq!(idx, Some(1));

        let (p, idx) = t.pick("w", 0.0, Some(2));
        assert!(matches!(p, Pick::Row(r) if r.file == "a.wav"));
        assert_eq!(idx, Some(0));

        let (p, idx) = t.pick("nope", 0.3, None);
        assert!(matches!(p, Pick::Unknown));
        assert_eq!(idx, None);
    }

    #[test]
    fn pick_ignores_last_with_fewer_than_three_rows() {
        let text = format!("{HEADER}\nxy,1,x.wav,,,,,,,,,1,,,,\nxy,2,y.wav,,,,,,,,,1,,,,\n");
        let t = AliasTable::parse_csv(&text, "test");
        let (p, idx) = t.pick("xy", 0.0, Some(0));
        assert!(matches!(p, Pick::Row(r) if r.file == "x.wav"));
        assert_eq!(idx, Some(0));
    }

    #[test]
    fn retail_tables_parse() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let t = AliasTable::load(&fs);
        assert!(t.len() > 1500, "{} names", t.len());
        let th = &t.get("weap_thompson_fire").unwrap()[0];
        assert_eq!(
            (th.dist, th.channel),
            ((7.0, 7800.0), Channel::Weapon.row())
        );
        let wb = t.get("whizby").unwrap();
        assert!(
            wb.iter()
                .any(|r| r.file == "null.wav" && r.probability == 5)
        );
        let amb = &t.get("ambient_mp_carentan").unwrap()[0];
        assert!(amb.streamed && amb.looping && amb.channel == Channel::Local.row());
        // pak1 has a `local` row on every install; the Deluxe paks add an
        // `auto` one (iw_sound2.csv). See `AudioSystem::crossfade_ambient`.
        let ooa = t.get("player_out_of_ammo").unwrap();
        assert!(ooa.iter().any(|r| r.channel == Channel::Local.row()));
        if ooa.len() > 1 {
            assert!(ooa.iter().any(|r| r.channel == Channel::Auto.row()));
        }
        // Retail csvs carry blank-first-cell rows after the header; those are
        // comments, not `skipped`.
        assert_eq!(t.skipped, 0, "retail rows should all parse");
    }

    #[test]
    fn retail_mp40_per_map_override() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let t = AliasTable::load(&fs);
        let mp = t.for_map("mp_carentan");
        let rows = mp.get("weap_mp40_fire").unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].dist, (7.0, 7800.0));
        let af = t.for_map("maps/airfield");
        assert_eq!(af.get("weap_mp40_fire").unwrap()[0].dist, (7.0, 3000.0));
    }

    #[test]
    fn a_hostile_alias_table_never_panics() {
        let good = format!(
            "{HEADER}\nweap_fire,1,weapons/a.wav,1.25,1.35,0.9,1.05,7,7800,weapon,streamed,2,looping,master,mp_x,\nweap_fire,2,weapons/b.wav,1,1,1,1,0,0,body,,,,slave,,\n"
        );
        vcod_common::testing::fuzz("aliases", good.as_bytes(), 3000, |b| {
            AliasTable::parse_csv(&vcod_common::text::latin1(b), "test");
        });
    }
}
