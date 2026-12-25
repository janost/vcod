//! The retail script field tables, transcribed from
//! `tools/re/dump_script_fields.py`. What each column means, and why `light`
//! is absent, is in docs/research/cod11-gsc-object-model.md section 3.

/// The storage conversion each field goes through, from
/// `Scr_GetGenericField`'s jump table (docs/research/cod11-gsc-object-model.md
/// section 4). Type 6 is unused by all three server tables.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum FieldType {
    Int,
    /// Stored as an int, seen by script as one of these strings, in index order. The shared setter
    /// (0x4af80) raises an error that names the whole table when nothing matches.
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

/// Routed by raw position, not by offset: five of these (`sessionteam`, `sessionstate`,
/// `statusicon`, `headicon`, `headiconteam`) carry `offset: 0` because they have none, and deduping
/// would merge them (object model doc, "Client fields, 0x72ed4").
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

/// The packed word `color` and `alpha` share (`hudelem_t+0x1c`): lanes r, g, b, a from the low byte
/// up. White and opaque, `GScr_NewHudElem`'s seed (0x4b1d9).
pub const HUD_WHITE: i32 = -1;

/// One colour lane, script's 0..1 float as retail stores it: clamped, times
/// 255, plus a half, truncated (0x4b090 with the x87 mode set to round to
/// zero at 0x4b09a).
pub fn hud_color_byte(v: f32) -> u32 {
    ((fguard::clamp(v, 0.0, 1.0) * 255.0) + 0.5) as u32
}

/// CoD4's lane (`HudElem_SetColor`): the product is on the x87 stack, rounded to nearest. An `f32`
/// product rounds a `glowcolor`'s 0.7 up to 179, where the walk capture reads 178.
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

/// CoD2 1.3's entity fields (`GScr_AddFieldsForEntity` 0x811ac48; cod2-gsc-diff.md 2.1), on 1.1's
/// slots and types. A name CoD2 dropped (`speed`, `wait`, `radius`, ...) is a script field or a
/// Radiant key's.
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

/// CoD2 1.3's hudelem table (0x8159ee0; cod2-gsc-diff.md 2.3). The names 1.1 has keep 1.1's
/// offsets, so their slots; the four new ones sit past 1.1's table, not at CoD2's own offsets.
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

/// CoD2's `horzalign` and `vertalign` names, in index order (0x8187cc0, 0x8187ce0). Its `font`,
/// `alignx` and `aligny` tables hold 1.1's names.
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

/// CoD4 1.7's hudelem fields (0x8215a20; cod4-gsc.md 3). `foreground`, `hidewhendead` and
/// `hidewheninmenu` are bits of the one word at 0x9c; they sit at offsets of their own here so each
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

/// CoD4's `font` names in index order (0x826ce18). Its align tables hold CoD2's names.
const COD4_FONTS: &[&str] = &[
    "default",
    "bigfixed",
    "smallfixed",
    "objective",
    "big",
    "small",
];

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

#[cfg(test)]
mod tests {
    use super::*;

    /// `light` is type 9, which `GScr_AddFieldsForEntity` rejects: 34 records, 33 fields.
    #[test]
    fn the_tables_have_the_dumped_shape() {
        assert_eq!(ENTITY_FIELDS.len(), 33);
        assert_eq!(CLIENT_FIELDS.len(), 13);
        assert_eq!(HUD_FIELDS.len(), 11);
        assert!(!ENTITY_FIELDS.iter().any(|f| f.name == "light"));
    }

    /// `speed`/`time`, `count`/`shard` and `_color`/`color` share struct offsets.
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

    /// `Cx::resolve_folded` and the map load's key walk lowercase ahead of the table.
    #[test]
    fn the_table_matches_folded_names_exactly() {
        assert!(matches!(route_entity("targetname"), Route::Engine { .. }));
        assert!(matches!(route_entity("classname"), Route::Engine { .. }));
        assert!(matches!(route_hud("fontscale"), Route::Engine { .. }));
    }

    #[test]
    fn the_split_is_three_ways() {
        assert!(matches!(route_entity("origin"), Route::Engine { .. }));
        assert!(matches!(route_entity("sessionteam"), Route::Client(_)));
        assert!(matches!(route_entity("script_exploder"), Route::Script));
        assert!(matches!(route_entity("no_such_field"), Route::Script));
    }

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
}
