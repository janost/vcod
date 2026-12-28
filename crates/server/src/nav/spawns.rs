//! Spawn points by side and gametype: where each side's players start, for
//! the bots' idea of where the enemy comes from.

use vcod_common::bsp::EntityBlock;

/// Every spawn point in an ents lump: the gametypes' `mp_*_spawn*` classes
/// and `info_player_start`.
pub fn spawn_points(blocks: &[EntityBlock]) -> Vec<[f32; 3]> {
    blocks
        .iter()
        .filter(|b| {
            b.get("classname").is_some_and(|c| {
                c == "info_player_start" || (c.starts_with("mp_") && c.contains("_spawn"))
            })
        })
        .filter_map(|b| vcod_common::bsp::parse_vec3(b.get("origin")?))
        .collect()
}

/// Which side a spawn class belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpawnSide {
    /// Either side's, or a free-for-all spawn.
    Any,
    Axis,
    Allies,
    /// The attacking team's, whichever it is this round (CoD2's and CoD4's sd).
    Attack,
    /// The defending team's.
    Defend,
}

/// A spawn point of an ents lump.
#[derive(Clone, Debug, PartialEq)]
pub struct Spawn {
    pub at: [f32; 3],
    pub side: SpawnSide,
    pub class: String,
}

/// The engine family whose stock gametype scripts name the spawn classes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpawnGame {
    /// CoD 1.1, 1.5 and United Offensive: one table, UO only adds gametypes.
    Cod1,
    Cod2,
    Cod4,
}

/// A spawn class: a gametype's `mp_*_spawn*` or `info_player_start`.
fn is_spawn_class(class: &str) -> bool {
    class == "info_player_start" || (class.starts_with("mp_") && class.contains("_spawn"))
}

/// The side a spawn class names, by a token anywhere after `mp_`: `axis`,
/// `allies` or `allied`, `attacker`, `defender`. CoD4's `_start` spawns, the
/// round's first placement, serve either side.
pub fn spawn_side(class: &str) -> SpawnSide {
    let Some(rest) = class.strip_prefix("mp_") else {
        return SpawnSide::Any;
    };
    if rest.ends_with("_start") {
        return SpawnSide::Any;
    }
    rest.split('_')
        .find_map(|t| match t {
            "axis" => Some(SpawnSide::Axis),
            "allies" | "allied" => Some(SpawnSide::Allies),
            "attacker" => Some(SpawnSide::Attack),
            "defender" => Some(SpawnSide::Defend),
            _ => None,
        })
        .unwrap_or(SpawnSide::Any)
}

/// The spawn an entity of `class` at `origin` (an ents lump's "x y z") is.
pub fn spawn_of(class: &str, origin: &str) -> Option<Spawn> {
    if !is_spawn_class(class) {
        return None;
    }
    Some(Spawn {
        at: vcod_common::bsp::parse_vec3(origin)?,
        side: spawn_side(class),
        class: class.to_string(),
    })
}

/// Every spawn point in an ents lump, with its side.
pub fn spawns(blocks: &[EntityBlock]) -> Vec<Spawn> {
    blocks
        .iter()
        .filter_map(|b| spawn_of(b.get("classname")?, b.get("origin")?))
        .collect()
}

/// The class prefixes a stock gametype spawns from, from each engine's
/// `maps/mp/gametypes/*.gsc` spawn lookups; empty for a gametype with none.
pub fn gametype_prefixes(game: SpawnGame, gametype: &str) -> &'static [&'static str] {
    match (game, gametype) {
        (SpawnGame::Cod1, "dm") => &["mp_deathmatch_spawn"],
        (SpawnGame::Cod1, "tdm" | "bel" | "hq") => &["mp_teamdeathmatch_spawn"],
        (SpawnGame::Cod1, "sd") => &["mp_searchanddestroy_spawn_"],
        (SpawnGame::Cod1, "re") => &["mp_retrieval_spawn_"],
        (SpawnGame::Cod1, "bas") => &["mp_gmi_bas_"],
        (SpawnGame::Cod1, "ctf" | "dom") => &["mp_uo_spawn_"],
        (SpawnGame::Cod2, "dm") => &["mp_dm_spawn"],
        (SpawnGame::Cod2, "tdm" | "hq") => &["mp_tdm_spawn"],
        (SpawnGame::Cod2, "sd") => &["mp_sd_spawn_"],
        (SpawnGame::Cod2, "ctf") => &["mp_ctf_spawn_"],
        (SpawnGame::Cod4, "dm") => &["mp_dm_spawn"],
        (SpawnGame::Cod4, "war" | "koth") => &["mp_tdm_spawn"],
        (SpawnGame::Cod4, "dom") => &["mp_dom_spawn"],
        (SpawnGame::Cod4, "sab") => &["mp_sab_spawn_"],
        (SpawnGame::Cod4, "sd") => &["mp_sd_spawn_"],
        _ => &[],
    }
}

/// The mean of each typed side's spawns of one gametype.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SideMeans {
    axis: Option<[f32; 3]>,
    allies: Option<[f32; 3]>,
    attack: Option<[f32; 3]>,
    defend: Option<[f32; 3]>,
}

impl SideMeans {
    /// The means over the spawns whose class starts with one of `prefixes`;
    /// a map holds every gametype's spawns and only these count.
    pub fn of(spawns: &[Spawn], prefixes: &[&str]) -> SideMeans {
        let mean = |side: SpawnSide| {
            let mut at = spawns
                .iter()
                .filter(|s| s.side == side && prefixes.iter().any(|p| s.class.starts_with(p)))
                .map(|s| s.at)
                .peekable();
            at.peek()?;
            let (sum, n) = at.fold(([0.0f32; 3], 0.0f32), |(sum, n), p| {
                (std::array::from_fn(|i| sum[i] + p[i]), n + 1.0)
            });
            Some(sum.map(|c| c / n))
        };
        SideMeans {
            axis: mean(SpawnSide::Axis),
            allies: mean(SpawnSide::Allies),
            attack: mean(SpawnSide::Attack),
            defend: mean(SpawnSide::Defend),
        }
    }

    /// Where the enemy of a bot on `axis` or the allies starts, `attacking`
    /// whether its team attacks (for an attack and defend gametype); `None`
    /// with no typed spawns, or a side or role not known.
    pub fn enemy(&self, axis: bool, attacking: Option<bool>) -> Option<[f32; 3]> {
        if self.attack.is_some() || self.defend.is_some() {
            return if attacking? { self.defend } else { self.attack };
        }
        if axis { self.allies } else { self.axis }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spawn_classnames_carry_their_side() {
        for (class, side) in [
            ("mp_searchanddestroy_spawn_allied", SpawnSide::Allies),
            ("mp_searchanddestroy_spawn_axis", SpawnSide::Axis),
            ("mp_sd_spawn_attacker", SpawnSide::Attack),
            ("mp_sd_spawn_defender", SpawnSide::Defend),
            ("mp_gmi_bas_axis_spawn", SpawnSide::Axis),
            ("mp_gmi_bas_allied_secondary_spawn", SpawnSide::Allies),
            ("mp_uo_spawn_allies_secondary", SpawnSide::Allies),
            ("mp_sab_spawn_axis_start", SpawnSide::Any),
            ("mp_tdm_spawn", SpawnSide::Any),
            ("info_player_start", SpawnSide::Any),
        ] {
            assert_eq!(spawn_side(class), side, "{class}");
        }
    }

    fn lump() -> Vec<Spawn> {
        let ents = r#"
{
"classname" "mp_searchanddestroy_spawn_allied"
"origin" "0 0 0"
}
{
"classname" "mp_searchanddestroy_spawn_allied"
"origin" "100 200 0"
}
{
"classname" "mp_searchanddestroy_spawn_axis"
"origin" "1000 0 30"
}
{
"classname" "mp_gmi_bas_allies_spawn"
"origin" "-5000 0 0"
}
{
"classname" "mp_gmi_bas_axis_spawn"
"origin" "5000 0 0"
}
{
"classname" "mp_searchanddestroy_intermission"
"origin" "7 7 7"
}
{
"classname" "trigger_hurt"
"origin" "9 9 9"
}
"#;
        spawns(&vcod_common::bsp::entity_blocks(ents).collect::<Vec<_>>())
    }

    #[test]
    fn only_the_gametypes_spawns_count() {
        let all = lump();
        assert_eq!(all.len(), 5, "intermission and triggers are no spawns");
        let sd = SideMeans::of(&all, gametype_prefixes(SpawnGame::Cod1, "sd"));
        assert_eq!(sd.enemy(true, None), Some([50.0, 100.0, 0.0]));
        assert_eq!(sd.enemy(false, None), Some([1000.0, 0.0, 30.0]));
        let bas = SideMeans::of(&all, gametype_prefixes(SpawnGame::Cod1, "bas"));
        assert_eq!(bas.enemy(true, None), Some([-5000.0, 0.0, 0.0]));
        let tdm = SideMeans::of(&all, gametype_prefixes(SpawnGame::Cod1, "tdm"));
        assert_eq!(tdm.enemy(true, None), None);
    }

    /// The class prefixes against the stock maps' lumps: each finds both
    /// sides, apart.
    #[test]
    fn a_stock_map_holds_both_sides_spawns() {
        use vcod_common::testing::{game_fs_11, stock_file, uo_fs};
        for (fs, rows) in [
            (game_fs_11(), [("mp_carentan", "sd"), ("mp_brecourt", "re")]),
            (uo_fs(), [("mp_foy", "bas"), ("mp_cassino", "ctf")]),
        ] {
            let Some(fs) = fs else { continue };
            for (map, gametype) in rows {
                let bsp = stock_file(&fs, &format!("maps/mp/{map}.bsp"));
                let bsp = vcod_common::bsp::parse(&bsp).unwrap();
                let blocks: Vec<_> = vcod_common::bsp::entity_blocks(&bsp.entities).collect();
                let all = spawns(&blocks);
                let means = SideMeans::of(&all, gametype_prefixes(SpawnGame::Cod1, gametype));
                let (axis, allies) = (means.enemy(false, None), means.enemy(true, None));
                assert!(
                    axis.is_some() && allies.is_some(),
                    "{map} {gametype}: {means:?}"
                );
                assert_ne!(axis, allies, "{map} {gametype}");
            }
        }
    }

    #[test]
    fn attack_and_defend_resolve_through_the_role() {
        let ents = r#"
{
"classname" "mp_sd_spawn_attacker"
"origin" "0 0 0"
}
{
"classname" "mp_sd_spawn_defender"
"origin" "400 0 0"
}
{
"classname" "mp_tdm_spawn"
"origin" "9 9 9"
}
"#;
        let all = spawns(&vcod_common::bsp::entity_blocks(ents).collect::<Vec<_>>());
        let m = SideMeans::of(&all, gametype_prefixes(SpawnGame::Cod2, "sd"));
        assert_eq!(m.enemy(true, Some(true)), Some([400.0, 0.0, 0.0]));
        assert_eq!(m.enemy(false, Some(false)), Some([0.0; 3]));
        assert_eq!(m.enemy(true, None), None);
    }
}
