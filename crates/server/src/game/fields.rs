//! The retail script field tables, transcribed from
//! `tools/re/dump_script_fields.py`. What each column means, and why `light`
//! is absent, is in docs/research/cod11-gsc-object-model.md section 3.

/// The storage conversion each field goes through, from
/// `Scr_GetGenericField`'s jump table (docs/research/cod11-gsc-object-model.md
/// section 4). Type 6 is unused by all three server tables.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum FieldType {
    Int,
    /// Stored as an int, seen by script as one of a fixed set of strings.
    /// Retail spells this as a set/get hook pair on the field record rather
    /// than a storage type: the setter (0x4af80, shared by every such field)
    /// walks the name table, stores the matching index, and raises a script
    /// error naming the whole table when nothing matches; the getter maps
    /// the index back to its name. The slice is that name table, in index
    /// order.
    Enum(&'static [&'static str]),
    Float,
    CString,
    IString,
    Vector,
    Entity,
    YawVector,
    Object,
    ModelIndex,
}

pub struct EngineField {
    pub name: &'static str,
    /// The retail `gentity_t`/`gclient_t` byte offset. Not dereferenced here;
    /// it is the alias key, since retail aliases two names by sharing one.
    pub offset: u16,
    pub ty: FieldType,
}

const fn f(name: &'static str, offset: u16, ty: FieldType) -> EngineField {
    EngineField { name, offset, ty }
}

use FieldType::*;
use std::collections::HashMap;
use std::sync::OnceLock;
use vcod_common::fguard;

pub const ENTITY_FIELDS: &[EngineField] = &[
    f("classname", 374, IString),
    f("origin", 308, Vector),
    f("model", 373, ModelIndex),
    f("spawnflags", 376, Int),
    f("speed", 480, Float),
    f("closespeed", 484, Float),
    f("target", 468, IString),
    f("targetname", 470, IString),
    f("message", 456, IString),
    f("teamname", 472, IString),
    f("wait", 616, Float),
    f("random", 620, Float),
    f("count", 592, Int),
    f("health", 560, Int),
    f("dmg", 568, Int),
    f("angles", 320, Vector),
    f("duration", 636, Float),
    f("rotate", 640, Vector),
    f("degrees", 464, Float),
    f("time", 480, Float),
    f("_color", 668, Vector),
    f("color", 668, Vector),
    f("key", 680, Int),
    f("harc", 684, Float),
    f("varc", 688, Float),
    f("delay", 628, Float),
    f("radius", 624, Int),
    f("missionlevel", 692, Int),
    f("start_size", 700, Int),
    f("end_size", 704, Int),
    f("shard", 592, Int),
    f("spawnitem", 712, IString),
    f("track", 732, IString),
];

/// `Route::Client(i)` indexes this table by raw position, not through
/// `slot_of`'s offset dedup the way `route_entity` does. That is
/// deliberate: five of these entries (`sessionteam`, `sessionstate`,
/// `statusicon`, `headicon`, `headiconteam`) carry `offset: 0` because
/// retail's dump marks them "fully custom get and set"
/// (docs/research/cod11-gsc-object-model.md, "Client fields, 0x72ed4"):
/// they have no struct offset to alias on, not a shared one. Deduping by
/// offset the way `ENTITY_FIELDS` does would silently merge those five
/// distinct fields into one storage cell.
pub const CLIENT_FIELDS: &[EngineField] = &[
    f("name", 8628, CString),
    f("sessionteam", 0, IString),
    f("sessionstate", 0, IString),
    f("maxhealth", 8528, Int),
    f("handicap", 8524, Int),
    f("score", 8416, Int),
    f("deaths", 8420, Int),
    f("statusicon", 0, IString),
    f("headicon", 0, IString),
    f("headiconteam", 0, IString),
    f("spectatorclient", 8404, Int),
    f("archivetime", 8412, Float),
    f("pers", 8424, Object),
];

pub const HUD_FIELDS: &[EngineField] = &[
    f("x", 4, Int),
    f("y", 8, Int),
    f("fontscale", 12, Float),
    f("font", 16, Enum(FONTS)),
    f("alignx", 20, Enum(ALIGN_X)),
    f("aligny", 24, Enum(ALIGN_Y)),
    f("color", 28, Int),
    f("alpha", 28, Int),
    f("label", 44, Int),
    f("sort", 108, Float),
    f("archived", 120, Int),
];

/// The packed RGBA word `color` and `alpha` share (`hudelem_t+0x1c`): byte
/// lanes r, g, b, a from the low byte up, which is the order the two getters
/// read them back in (0x4c1b5 takes +0x1c..+0x1e, 0x4c285 takes +0x1f).
/// White and opaque, `GScr_NewHudElem`'s seed (0x4b1d9).
pub const HUD_WHITE: i32 = -1;

/// One colour lane, script's 0..1 float as retail stores it: clamped, times
/// 255, plus a half, truncated (0x4b090 with the x87 mode set to round to
/// zero at 0x4b09a).
pub fn hud_color_byte(v: f32) -> u32 {
    ((fguard::clamp(v, 0.0, 1.0) * 255.0) + 0.5) as u32
}

/// CoD4's lane (`HudElem_SetColor`): clamped, times 255 on the
/// x87 stack, rounded to nearest. A `glowcolor` of
/// (0.7, 0.3, 0.2) reads 0xb2, 0x4d, 0x33 in the walk capture, VERIFIED
/// live; an `f32` product rounds 0.7's up to 179.
pub fn hud_color_byte_cod4(v: f32) -> u32 {
    (f64::from(fguard::clamp(v, 0.0, 1.0)) * 255.0).round_ties_even() as u32
}

/// The inverse the two getters take: a lane back to 0..1.
pub fn hud_color_float(byte: u32) -> f32 {
    byte as f32 * (1.0 / 255.0)
}

/// The three HUD enum tables, each read in index order from the pointer
/// table its field's setter passes to the shared name-to-index helper:
/// `font` 0x7de04, `alignx` 0x7de10, `aligny` 0x7de1c, three names each.
const FONTS: &[&str] = &["default", "bigfixed", "smallfixed"];
const ALIGN_X: &[&str] = &["left", "center", "right"];
const ALIGN_Y: &[&str] = &["top", "middle", "bottom"];

#[derive(Clone, Copy)]
pub enum Route {
    /// An engine-backed field. `slot` is a dense index over the table's
    /// distinct offsets, so two names sharing a retail offset share a slot.
    Engine { slot: usize, ty: FieldType },
    /// A client field. Index into `CLIENT_FIELDS`. Reaching one needs a
    /// `gclient_t`, which only a client's entity carries (`GEntity::client`).
    Client(usize),
    /// Everything else: a radiant key, or a name a script invented. Both go
    /// to the entity's own struct in the VM heap.
    Script,
}

/// A dense slot per distinct retail offset, in first-appearance order, so
/// two names sharing an offset in retail share a cell here.
fn slot_of(table: &[EngineField], i: usize) -> usize {
    let off = table[i].offset;
    let first = table.iter().position(|f| f.offset == off).unwrap();
    table[..first]
        .iter()
        .map(|f| f.offset)
        .collect::<std::collections::BTreeSet<_>>()
        .len()
}

pub fn engine_slot_count() -> usize {
    slot_count(ENTITY_FIELDS)
}

/// A client field's position in [`CLIENT_FIELDS`], the index of its cell in
/// a client's store.
pub fn client_index(name: &str) -> usize {
    CLIENT_FIELDS
        .iter()
        .position(|f| f.name == name)
        .expect("a CLIENT_FIELDS name")
}

fn slot_count(table: &[EngineField]) -> usize {
    table
        .iter()
        .map(|f| f.offset)
        .collect::<std::collections::BTreeSet<_>>()
        .len()
}

/// Every engine and client field by name, routed once: `route_entity` and
/// `route_hud` run on every script field access.
struct Routes {
    entity: HashMap<&'static str, Route>,
    hud: HashMap<&'static str, Route>,
    cod2_hud: HashMap<&'static str, Route>,
    cod4_hud: HashMap<&'static str, Route>,
}

fn routes() -> &'static Routes {
    static ROUTES: OnceLock<Routes> = OnceLock::new();
    ROUTES.get_or_init(|| {
        let engine = |table: &'static [EngineField]| {
            (0..table.len()).map(move |i| {
                (
                    table[i].name,
                    Route::Engine {
                        slot: slot_of(table, i),
                        ty: table[i].ty,
                    },
                )
            })
        };
        let mut entity: HashMap<&'static str, Route> = HashMap::new();
        // A client name never shadows an entity one: the entity table wins.
        for (i, f) in CLIENT_FIELDS.iter().enumerate() {
            entity.insert(f.name, Route::Client(i));
        }
        entity.extend(engine(ENTITY_FIELDS));
        Routes {
            entity,
            hud: engine(HUD_FIELDS).collect(),
            cod2_hud: engine(COD2_HUD_FIELDS).collect(),
            cod4_hud: engine(COD4_HUD_FIELDS).collect(),
        }
    })
}

pub fn route_entity(folded: &str) -> Route {
    debug_assert!(
        !folded.chars().any(|c| c.is_ascii_uppercase()),
        "field names arrive folded; caller should use Cx::resolve_folded"
    );
    routes()
        .entity
        .get(folded)
        .copied()
        .unwrap_or(Route::Script)
}

pub fn route_hud(folded: &str) -> Route {
    debug_assert!(
        !folded.chars().any(|c| c.is_ascii_uppercase()),
        "field names arrive folded; caller should use Cx::resolve_folded"
    );
    routes().hud.get(folded).copied().unwrap_or(Route::Script)
}

/// CoD2 1.3's entity field table, `GScr_AddFieldsForEntity` (cod2_lnxded
/// 0x811ac48) over 0x815e820: ten of 1.1's names, VERIFIED
/// (cod2-gsc-diff.md 2.1). Each keeps 1.1's storage slot and type; a name
/// 1.1 has and CoD2 dropped (`speed`, `wait`, `radius`, ...) is a script
/// field on CoD2, or a Radiant key's.
const COD2_ENTITY_FIELDS: &[&str] = &[
    "classname",
    "origin",
    "model",
    "spawnflags",
    "target",
    "targetname",
    "count",
    "dmg",
    "health",
    "angles",
];

/// CoD2 1.3's hudelem table (0x8103dca over 0x8159ee0, 15 fields,
/// cod2-gsc-diff.md 2.3). The names 1.1 has keep 1.1's offsets, so their
/// storage slots (a slot is the offset's first-appearance rank, so they
/// lead in 1.1's order), with `x` and `y` now floats; `z`, `horzalign`,
/// `vertalign` and `foreground` follow at offsets past 1.1's table (CoD2's
/// own are `+12`, `+28` packed twice and `+124`), on slots of their own.
pub const COD2_HUD_FIELDS: &[EngineField] = &[
    f("x", 4, Float),
    f("y", 8, Float),
    f("fontscale", 12, Float),
    f("font", 16, Enum(FONTS)),
    f("alignx", 20, Enum(ALIGN_X)),
    f("aligny", 24, Enum(ALIGN_Y)),
    f("color", 28, Int),
    f("alpha", 28, Int),
    f("label", 44, Int),
    f("sort", 108, Float),
    f("archived", 120, Int),
    f("z", 1012, Float),
    f("horzalign", 1028, Enum(HORZ_ALIGN)),
    f("vertalign", 1029, Enum(VERT_ALIGN)),
    f("foreground", 1124, Int),
];

/// CoD2's `horzalign` and `vertalign` names, in index order: the pointer
/// tables at cod2_lnxded 0x8187cc0 and 0x8187ce0, VERIFIED. Its `font`,
/// `alignx` and `aligny` tables (0x8187c80, 0x8187c8c, 0x8187c98) hold 1.1's
/// three names each.
const HORZ_ALIGN: &[&str] = &[
    "subleft",
    "left",
    "center",
    "right",
    "fullscreen",
    "noscale",
    "alignto640",
    "center_safearea",
];
const VERT_ALIGN: &[&str] = &[
    "subtop",
    "top",
    "middle",
    "bottom",
    "fullscreen",
    "noscale",
    "alignto480",
    "center_safearea",
];

/// The HUD engine slots an element carries: enough for either game's table.
pub fn hud_slot_count_any() -> usize {
    slot_count(HUD_FIELDS)
        .max(slot_count(COD2_HUD_FIELDS))
        .max(slot_count(COD4_HUD_FIELDS))
}

/// CoD4 1.7's hudelem fields, the 28-byte rows `{name, offset, type, mask,
/// shift, setter, getter}` at cod4_lnxded 0x8215a20 (19 rows, VERIFIED off
/// the binary; cod4-gsc.md 3). Type 1 is a float, 0 an int or a setter's
/// own. `foreground`, `hidewhendead` and `hidewheninmenu` are bits of the
/// one word at 0x9c and `color`/`alpha`, `glowcolor`/`glowalpha` share a
/// word each; the three flags sit at offsets of their own here so each
/// keeps its own slot.
pub const COD4_HUD_FIELDS: &[EngineField] = &[
    f("x", 0x4, Float),
    f("y", 0x8, Float),
    f("z", 0xc, Float),
    f("fontscale", 0x14, Float),
    f("font", 0x18, Enum(COD4_FONTS)),
    f("alignx", 0x1c, Enum(ALIGN_X)),
    f("aligny", 0x1d, Enum(ALIGN_Y)),
    f("horzalign", 0x20, Enum(HORZ_ALIGN)),
    f("vertalign", 0x21, Enum(VERT_ALIGN)),
    f("color", 0x24, Int),
    f("alpha", 0x24, Int),
    f("label", 0x34, Int),
    f("sort", 0x80, Float),
    f("foreground", 0x9c, Int),
    f("hidewhendead", 0x9d, Int),
    f("hidewheninmenu", 0x9e, Int),
    f("glowcolor", 0x84, Int),
    f("glowalpha", 0x84, Int),
    f("archived", 0xa8, Int),
];

/// CoD4's `font` names in index order, the pointer table at cod4_lnxded
/// 0x826ce18, VERIFIED. Its align tables (0x826cdc0 .. 0x826ce14) hold
/// CoD2's names.
const COD4_FONTS: &[&str] = &[
    "default",
    "bigfixed",
    "smallfixed",
    "objective",
    "big",
    "small",
];

/// [`route_hud`] under CoD4's table.
pub fn route_hud_cod4(folded: &str) -> Route {
    routes()
        .cod4_hud
        .get(folded)
        .copied()
        .unwrap_or(Route::Script)
}

/// [`route_entity`] under CoD2's table: its ten entity fields and its
/// client fields, 1.1's minus `handicap`, plus `psoffsettime` (an int,
/// cod2-gsc-diff.md 2.2), which takes the cell `handicap` leaves free.
pub fn route_entity_cod2(folded: &str) -> Route {
    match folded {
        "handicap" => Route::Script,
        "psoffsettime" => Route::Client(client_index("handicap")),
        n if COD2_ENTITY_FIELDS.contains(&n) => route_entity(n),
        n => match route_entity(n) {
            Route::Client(i) => Route::Client(i),
            _ => Route::Script,
        },
    }
}

/// [`route_hud`] under CoD2's table.
pub fn route_hud_cod2(folded: &str) -> Route {
    routes()
        .cod2_hud
        .get(folded)
        .copied()
        .unwrap_or(Route::Script)
}

/// A `radiant/keys.txt` as `GScr_AddFieldsForRadiant` reads one: `<type>
/// <name>` per line, `//` comments, types `int`, `float`, `string` and
/// `vector` (CoD2's `iw_07.iwd`, 256 lines). Names fold.
pub fn parse_radiant_keys(text: &str) -> HashMap<String, FieldType> {
    text.lines()
        .filter_map(|line| {
            let line = line.split("//").next()?;
            let mut it = line.split_whitespace();
            let ty = match it.next()? {
                "int" => Int,
                "float" => Float,
                "string" => CString,
                "vector" => Vector,
                _ => return None,
            };
            Some((it.next()?.to_ascii_lowercase(), ty))
        })
        .collect()
}

/// `radiant/keys.txt` (pak4.pk3), the keys `Scr_FindField` answers for so
/// `G_ParseField`'s second stage stores them on the entity's script struct.
/// A BSP key in neither this list nor `ENTITY_FIELDS` is dropped at load and
/// script never sees it (docs/research/cod11-gsc-object-model.md section 7).
const RADIANT_KEYS: &[(&str, FieldType)] = &[
    ("script_wait", Float),
    ("script_additive_delay", Float),
    ("script_delay", Float),
    ("script_delay_min", Float),
    ("script_delay_max", Float),
    ("script_burst_min", Float),
    ("script_burst_max", Float),
    ("delay", Float),
    ("script_prespawn_delay", Float),
    ("script_accuracy", Float),
    ("script_accuracystationarymod", Float),
    ("script_suppression", Float),
    ("script_firefxdelay", Float),
    ("script_firefxtimeout", Float),
    ("script_health", Int),
    ("script_health_easy", Int),
    ("script_ignoreme", Int),
    ("script_fxstart", Int),
    ("script_fxstop", Int),
    ("script_delete", Int),
    ("script_increment", Int),
    ("script_patroller", Int),
    ("script_offtime", Int),
    ("script_offradius", Int),
    ("script_autosave", Int),
    ("count", Int),
    ("script_timer", Int),
    ("script_delayed_playerseek", Int),
    ("script_playerseek", Int),
    ("script_seekgoal", Int),
    ("radius", Int),
    ("script_start", Int),
    ("script_radius", Int),
    ("script_followmin", Int),
    ("script_followmax", Int),
    ("script_startinghealth", Int),
    ("script_fallback", Int),
    ("script_grenades", Int),
    ("script_moveoverride", Int),
    ("script_killspawner", Int),
    ("script_mg42auto", Int),
    ("script_turret", Int),
    ("script_min_friendlies", Int),
    ("script_requires_player", Int),
    ("script_sightrange", Int),
    ("spawnflags", Int),
    ("script_fallback_group", Int),
    ("script_vehiclegroup", Int),
    ("script_exploder", Int),
    ("script_balcony", Int),
    ("export", Int),
    ("script_mg42", Int),
    ("script_plane", Int),
    ("script_explode", Int),
    ("script_speed", Int),
    ("dontdropweapon", Int),
    ("dontdrawoncompass", Int),
    ("script_nodeathmessage", Int),
    ("script_order", Int),
    ("script_usemg42", Int),
    ("script_pacifist", Int),
    ("script_parachutegroup", Int),
    ("script_damage", Int),
    ("script_idnumber", Int),
    ("script_dawnville_fast", Int),
    ("script_fixbasepose", Int),
    ("script_tree", CString),
    ("target", CString),
    ("targetname", CString),
    ("groupname", CString),
    ("name", CString),
    ("script_objective", CString),
    ("script_friendname", CString),
    ("script_noteworthy", CString),
    ("script_path", CString),
    ("script_uniquename", CString),
    ("script_chain", CString),
    ("script_triggername", CString),
    ("script_kill_chain", CString),
    ("script_hint", CString),
    ("script_fxcommand", CString),
    ("script_fxid", CString),
    ("weaponinfo", CString),
    ("script_hidden", CString),
    ("vehicletype", CString),
    ("script_personality", CString),
    ("script_squadname", CString),
    ("script_namenumber", CString),
    ("script_commonname", CString),
    ("script_nodestate", CString),
    ("script_assaultnode", CString),
    ("script_team", CString),
    ("script_mortargroup", CString),
    ("ambient", CString),
    ("script_flaktype", CString),
    ("script_waittill", CString),
    ("script_animation", CString),
    ("script_favoriteenemy", CString),
    ("script_gameobjectname", CString),
    ("script_objective_name", CString),
    ("script_topfloor", CString),
    ("script_bottomfloor", CString),
    ("script_sound", CString),
    ("script_animname", CString),
    ("script_firefx", CString),
    ("script_earthquake", CString),
    ("script_presound", CString),
    ("script_ender", CString),
    ("script_firefxsound", CString),
    ("script_scatter", Int),
    ("script_linked", Int),
    ("script_hillgroup", Int),
    ("script_chaintarget", Int),
];

pub fn radiant_key(folded: &str) -> Option<FieldType> {
    RADIANT_KEYS
        .iter()
        .find(|(n, _)| *n == folded)
        .map(|(_, t)| *t)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The dumped counts. `light` is type 9, which
    /// `GScr_AddFieldsForEntity` rejects, so it is not a script field and is
    /// not in the table below: 34 records, 33 fields.
    #[test]
    fn the_tables_have_the_dumped_shape() {
        assert_eq!(ENTITY_FIELDS.len(), 33);
        assert_eq!(CLIENT_FIELDS.len(), 13);
        assert_eq!(HUD_FIELDS.len(), 11);
        assert!(!ENTITY_FIELDS.iter().any(|f| f.name == "light"));
    }

    /// Retail aliases fields by sharing a struct offset: `speed`/`time`,
    /// `count`/`shard` and `_color`/`color` are three pairs of names over
    /// three storage slots, so a write through one name is visible through
    /// the other. Slots are dense indices over the distinct offsets.
    #[test]
    fn aliased_names_share_one_storage_slot() {
        let slot = |n: &str| match route_entity(n) {
            Route::Engine { slot, .. } => slot,
            _ => panic!("{n} is not an engine field"),
        };
        assert_eq!(slot("speed"), slot("time"));
        assert_eq!(slot("count"), slot("shard"));
        assert_eq!(slot("color"), slot("_color"));
        assert_ne!(slot("origin"), slot("angles"));
        assert_eq!(engine_slot_count(), 30);
    }

    /// Field names arrive already folded: `Cx::resolve_folded` lowercases,
    /// and so does the map load's key walk, so the table compares exactly.
    /// The engine-level folding this rests on is covered where it happens,
    /// in `host.rs`'s `field_access_folds_case`.
    #[test]
    fn the_table_matches_folded_names_exactly() {
        assert!(matches!(route_entity("targetname"), Route::Engine { .. }));
        assert!(matches!(route_entity("classname"), Route::Engine { .. }));
        assert!(matches!(route_hud("fontscale"), Route::Engine { .. }));
    }

    /// The three-way split. `sessionteam` is a client field, so it routes to
    /// the client table; `script_exploder` is in radiant/keys.txt and every
    /// unknown name is script-defined, and both land on the entity's own
    /// struct.
    #[test]
    fn the_split_is_three_ways() {
        assert!(matches!(route_entity("origin"), Route::Engine { .. }));
        assert!(matches!(route_entity("sessionteam"), Route::Client(_)));
        assert!(matches!(route_entity("script_exploder"), Route::Script));
        assert!(matches!(route_entity("no_such_field"), Route::Script));
    }

    /// CoD2's tables: ten entity fields, `psoffsettime` in `handicap`'s
    /// cell, and the shared HUD names on 1.1's slots.
    #[test]
    fn cod2_routes_its_own_tables() {
        assert!(matches!(route_entity_cod2("origin"), Route::Engine { .. }));
        assert!(matches!(route_entity_cod2("speed"), Route::Script));
        assert!(matches!(route_entity("speed"), Route::Engine { .. }));
        assert!(matches!(route_entity_cod2("handicap"), Route::Script));
        assert!(matches!(
            route_entity_cod2("psoffsettime"),
            Route::Client(i) if i == client_index("handicap")
        ));
        assert!(matches!(route_entity("psoffsettime"), Route::Script));
        let slot = |r: Route| match r {
            Route::Engine { slot, ty } => (slot, ty),
            _ => panic!("not an engine field"),
        };
        assert_eq!(slot(route_hud_cod2("x")), (slot(route_hud("x")).0, Float));
        assert_eq!(slot(route_hud_cod2("color")).0, slot(route_hud("color")).0);
        assert!(slot(route_hud_cod2("foreground")).0 < hud_slot_count_any());
        assert!(matches!(route_hud("horzalign"), Route::Script));
        assert_eq!(COD2_HUD_FIELDS.len(), 15);
        let keys = parse_radiant_keys("// x\nvector\torigin\nint radius // r\nfloat\tdelay\n");
        assert_eq!(keys.get("radius"), Some(&Int));
        assert_eq!(keys.get("origin"), Some(&Vector));
        assert_eq!(keys.len(), 3);
    }

    /// The radiant keys that decide what survives a map load. `light` is not
    /// one: it is an entity-table record the engine rejects, so a `light`
    /// key on a BSP block reaches neither store.
    #[test]
    fn radiant_keys_carry_their_declared_type() {
        assert!(matches!(
            radiant_key("script_exploder"),
            Some(FieldType::Int)
        ));
        assert!(matches!(
            radiant_key("script_noteworthy"),
            Some(FieldType::CString)
        ));
        assert!(matches!(
            radiant_key("script_delay"),
            Some(FieldType::Float)
        ));
        assert!(radiant_key("light").is_none());
        assert!(radiant_key("no_such_key").is_none());
    }

    /// 113 keys: 56 int, 43 string, 14 float
    /// (docs/research/cod11-gsc-object-model.md section 6).
    #[test]
    fn the_radiant_key_set_is_complete() {
        assert_eq!(RADIANT_KEYS.len(), 113);
        let n = |t: FieldType| RADIANT_KEYS.iter().filter(|(_, x)| *x == t).count();
        assert_eq!(n(FieldType::Int), 56);
        assert_eq!(n(FieldType::CString), 43);
        assert_eq!(n(FieldType::Float), 14);
    }
}
