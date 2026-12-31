//! The shared host's entities as CoD4 1.7 sends them: the host builds an entity in CoD2's field names
//! ([`super::COD4_HOST_PROTO`]), and [`ent4`] moves each field into the
//! word of CoD4's `entityState_t` of the same meaning (`lerp.` before the
//! trajectories and `eFlags`, `leanf` in the player union). The types 1.7
//! shares with CoD2's numbering (0 general .. 9 loop fx) go through; the
//! level builds its other types' entities itself.

use vcod_cod4::net::delta::{EntityState, HudElem, MAX_HUDELEMS, Objective, word_named};
use vcod_cod4::net::fields::{HUDELEM, OBJECTIVE};
use vcod_common::net::msg;
use vcod_common::net::msg::EsField;

use crate::game::entity::{GEntity, HudState};
use crate::game::host::GameHost;

/// CoD2's field name and CoD4's for the same word.
fn cod4_name(cod2: &str) -> Option<String> {
    let lerp = ["eFlags", "pos.", "apos."];
    if lerp.iter().any(|p| cod2.starts_with(p)) {
        return Some(format!("lerp.{cod2}"));
    }
    match cod2 {
        "leanf" => Some("lerp.u.player.leanf".into()),
        "time2" | "otherEntityNum" | "attackerEntityNum" | "groundEntityNum" | "loopSound"
        | "surfType" | "index" | "clientNum" | "iHeadIcon" | "iHeadIconTeam" | "solid"
        | "eventParm" | "eventSequence" | "weapon" | "legsAnim" | "torsoAnim" | "fTorsoPitch"
        | "fWaistPitch" => Some(cod2.into()),
        n if n.starts_with("events[") || n.starts_with("eventParms[") => Some(n.into()),
        _ => None,
    }
}

/// The highest `eType` CoD4 and CoD2 number alike: `ET_LOOP_FX` (9), which
/// the host builds only as CoD2's turret. The walk capture's script models
/// are 6 and its brush entities 0 in both.
const LAST_SHARED_TYPE: i32 = 9;
/// The host's turret type, CoD2's number, which no other CoD4 entity takes.
const COD2_ET_TURRET: i32 = 9;

/// One host entity in CoD4's words, `None` for a type 1.7 numbers
/// otherwise.
pub fn ent4(e: &msg::EntityState) -> Option<EntityState> {
    let words = host_words();
    let etype = words.etype.map_or(0, |i| e.fields[i]);
    if !(0..=LAST_SHARED_TYPE).contains(&etype) {
        return None;
    }
    // CoD2's `ET_TURRET` (9) is 1.7's `ET_MG42` (11), on the general
    // table (the mp_backlot capture's SAWs, cod4-gsc.md 9.2).
    let etype = if etype == COD2_ET_TURRET {
        super::turret::ET_MG42
    } else {
        etype as u32
    };
    let mut out = EntityState::default();
    out.0[0] = e.number;
    out.0[1] = etype;
    let map = &words.by_type[etype as usize];
    for (to, &v) in map.iter().zip(&e.fields) {
        let Some((word, tr_type)) = *to else {
            continue;
        };
        if v == 0 {
            continue;
        }
        let v = if tr_type { tr_type4(v) } else { v };
        out.0[word] = v as u32;
    }
    Some(out)
}

/// [`ent4`]'s field moves, found by name once: per CoD4 `eType` that
/// [`ent4`] builds, each host field's CoD4 word and whether it is a
/// `trType`.
struct HostWords {
    etype: Option<usize>,
    by_type: Vec<Vec<Option<(usize, bool)>>>,
}

fn host_words() -> &'static HostWords {
    static WORDS: std::sync::OnceLock<HostWords> = std::sync::OnceLock::new();
    WORDS.get_or_init(|| {
        let p = &super::COD4_HOST_PROTO;
        let last = (LAST_SHARED_TYPE as u32).max(super::turret::ET_MG42);
        let by_type = (0..=last)
            .map(|etype| {
                let table = EntityState::table(etype);
                p.entity_fields
                    .iter()
                    .map(|f| {
                        let name = cod4_name(f.name)?;
                        let t = table.iter().find(|t| t.name == name)?;
                        Some((t.word(), name.ends_with(".trType")))
                    })
                    .collect()
            })
            .collect();
        HostWords {
            etype: EsField::EType.slot(p),
            by_type,
        }
    })
}

/// A host `trType` (CoD2's numbering) as 1.7 numbers it: CoD4 has no `TR_GRAVITY_PAUSED`, so
/// accelerate and decelerate are 6 and 7, not 7 and 8 (cod4-gsc.md 3.2).
fn tr_type4(t: i32) -> i32 {
    use vcod_cod2::trajectory::{TR_ACCELERATE, TR_DECELERATE};
    match t {
        TR_ACCELERATE => 6,
        TR_DECELERATE => 7,
        t => t,
    }
}

/// `name`'s word in a `hudelem_s`, looked up at compile time through
/// [`hw!`]: a name `HUDELEM` lacks fails the build.
const fn hud_word(name: &str) -> usize {
    let mut i = 0;
    while i < HUDELEM.len() {
        if eq(HUDELEM[i].name, name) {
            return HUDELEM[i].offset as usize / 4;
        }
        i += 1;
    }
    panic!("no such hudelem field")
}

const fn eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut k = 0;
    while k < a.len() && a[k] == b[k] {
        k += 1;
    }
    k == a.len()
}

macro_rules! hw {
    ($name:literal) => {
        const { hud_word($name) }
    };
}

/// The script fields of a hud element the wire reads, by [`hf!`] index.
const HUD_READS: [&str; 17] = [
    "archived",
    "alignx",
    "aligny",
    "horzalign",
    "vertalign",
    "x",
    "y",
    "z",
    "fontscale",
    "font",
    "color",
    "label",
    "sort",
    "glowcolor",
    "foreground",
    "hidewhendead",
    "hidewheninmenu",
];

const fn hud_read(name: &str) -> usize {
    let mut i = 0;
    while i < HUD_READS.len() {
        if eq(HUD_READS[i], name) {
            return i;
        }
        i += 1;
    }
    panic!("not in HUD_READS")
}

macro_rules! hf {
    ($name:literal) => {
        const { hud_read($name) }
    };
}

/// Whether the element goes into the archival array, which a follower copies.
pub fn hud_archived(e: &GEntity) -> bool {
    hud_i32(e, hf!("archived")) != 0
}

/// The current elements `team` or the client may see, the rest never built.
pub fn hud_current(host: &GameHost, slot: usize, team: i32) -> impl Iterator<Item = HudElem> {
    crate::game::wire::hud_visible(host, slot, team, true)
        .filter(|(_, e, _)| !hud_archived(e))
        .map(|(_, e, state)| hud_elem(e, &state))
}

/// Clears an array's records from `used` on. The used ones are its first, so an unused one ends it.
pub fn clear_huds(huds: &mut [HudElem; MAX_HUDELEMS], used: usize) {
    for old in &mut huds[used..] {
        if old.0[hw!("type")] == 0 {
            break;
        }
        *old = HudElem::default();
    }
}

/// One record of the level's table as its `objective_t` words.
pub fn objective(o: &msg::Objective) -> Objective {
    macro_rules! ow {
        ($name:literal) => {
            const { word_named(&OBJECTIVE, $name) }
        };
    }
    let mut w = Objective {
        state: o.state as u32,
        ..Default::default()
    };
    w.words[ow!("origin[0]")] = o.origin[0] as u32;
    w.words[ow!("origin[1]")] = o.origin[1] as u32;
    w.words[ow!("origin[2]")] = o.origin[2] as u32;
    w.words[ow!("icon")] = o.icon as u32;
    w.words[ow!("entNum")] = o.ent_num as u32;
    w.words[ow!("teamNum")] = o.team_num as u32;
    w
}

/// One element as its `hudelem_s` words. `targetEntNum` reads `ENTITYNUM_NONE` until
/// `setTargetEnt`; `fromAlignOrg` and `fromAlignScreen` are 0 until `moveOverTime`, which vcod
/// snapshots as the current alignment (not measured).
pub fn hud_elem(e: &GEntity, s: &HudState) -> HudElem {
    let mut h = HudElem::default();
    let f = |v: f32| v.to_bits();
    let org = (hud_i32(e, hf!("alignx")) << 2 | hud_i32(e, hf!("aligny"))) as u32;
    let screen = (hud_i32(e, hf!("horzalign")) << 3 | hud_i32(e, hf!("vertalign"))) as u32;
    // 1.7's `he_type_t` is CoD2's (cod4-hud.md 5).
    h.0[hw!("type")] = crate::game::cod2_wire::cod2_elem_type(s.elem_type) as u32;
    h.0[hw!("x")] = f(hud_f32(e, hf!("x")));
    h.0[hw!("y")] = f(hud_f32(e, hf!("y")));
    h.0[hw!("z")] = f(hud_f32(e, hf!("z")));
    h.0[hw!("targetEntNum")] = s.target_ent;
    h.0[hw!("offscreenMaterialIdx")] = s.offscreen_material as u32;
    h.0[hw!("fontScale")] = f(hud_f32(e, hf!("fontscale")));
    h.0[hw!("font")] = hud_i32(e, hf!("font")) as u32;
    h.0[hw!("alignOrg")] = org;
    h.0[hw!("alignScreen")] = screen;
    h.0[hw!("color.rgba")] = hud_i32(e, hf!("color")) as u32;
    h.0[hw!("fromColor.rgba")] = s.from_color as u32;
    h.0[hw!("fadeStartTime")] = s.fade_start as u32;
    h.0[hw!("fadeTime")] = s.fade_ms as u32;
    h.0[hw!("label")] = hud_i32(e, hf!("label")) as u32;
    h.0[hw!("width")] = s.width as u32;
    h.0[hw!("height")] = s.height as u32;
    h.0[hw!("materialIndex")] = s.shader as u32;
    h.0[hw!("fromWidth")] = s.from_width as u32;
    h.0[hw!("fromHeight")] = s.from_height as u32;
    h.0[hw!("scaleStartTime")] = s.scale_start as u32;
    h.0[hw!("scaleTime")] = s.scale_ms as u32;
    h.0[hw!("fromX")] = f(s.from_x as f32);
    h.0[hw!("fromY")] = f(s.from_y as f32);
    if s.move_start != 0 {
        h.0[hw!("fromAlignOrg")] = org;
        h.0[hw!("fromAlignScreen")] = screen;
    }
    h.0[hw!("moveStartTime")] = s.move_start as u32;
    h.0[hw!("moveTime")] = s.move_ms as u32;
    h.0[hw!("time")] = s.time as u32;
    h.0[hw!("duration")] = s.duration as u32;
    h.0[hw!("value")] = f(s.value);
    h.0[hw!("text")] = s.text as u32;
    h.0[hw!("sort")] = f(hud_f32(e, hf!("sort")));
    h.0[hw!("glowColor.rgba")] = hud_i32(e, hf!("glowcolor")) as u32;
    h.0[hw!("fxBirthTime")] = s.pulse[0] as u32;
    h.0[hw!("fxLetterTime")] = s.pulse[1] as u32;
    h.0[hw!("fxDecayStartTime")] = s.pulse[2] as u32;
    h.0[hw!("fxDecayDuration")] = s.pulse[3] as u32;
    h.0[hw!("soundID")] = s.sound_id as u32;
    // `flags`: `foreground` 1, `hidewhendead` 2, `hidewheninmenu` 4.
    let flags = u32::from(hud_i32(e, hf!("foreground")) != 0)
        | u32::from(hud_i32(e, hf!("hidewhendead")) != 0) << 1
        | u32::from(hud_i32(e, hf!("hidewheninmenu")) != 0) << 2;
    h.0[hw!("flags")] = flags;
    h
}

/// Each of [`HUD_READS`]' engine cell (`route_hud_cod4`), resolved once:
/// every frame reads them for each element.
fn hud_value(e: &GEntity, read: usize) -> Option<vcod_gsc::Value> {
    static SLOTS: std::sync::OnceLock<[Option<usize>; HUD_READS.len()]> =
        std::sync::OnceLock::new();
    let slots = SLOTS.get_or_init(|| {
        HUD_READS.map(|n| match crate::game::fields::route_hud_cod4(n) {
            crate::game::fields::Route::Engine { slot, .. } => Some(slot),
            _ => None,
        })
    });
    slots[read].map(|slot| e.engine[slot])
}

fn hud_i32(e: &GEntity, read: usize) -> i32 {
    hud_value(e, read)
        .and_then(vcod_gsc::Value::as_i32)
        .unwrap_or(0)
}

fn hud_f32(e: &GEntity, read: usize) -> f32 {
    hud_value(e, read)
        .and_then(vcod_gsc::Value::as_f32)
        .unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_script_model_keeps_its_place_and_model() {
        let p = &super::super::COD4_HOST_PROTO;
        let mut e = msg::EntityState::null(p);
        e.number = 77;
        let set = |e: &mut msg::EntityState, n: &str, v: i32| {
            let i = msg::EntityState::field_index(p, n).unwrap();
            e.fields[i] = v;
        };
        set(&mut e, "eType", 6);
        set(&mut e, "pos.trBase[0]", (-235.0f32).to_bits() as i32);
        set(&mut e, "index", 2);
        let c4 = ent4(&e).unwrap();
        assert_eq!(c4.number(), 77);
        assert_eq!(c4.etype(), 6);
        assert_eq!(c4.origin()[0], -235.0);
        let w = EntityState::table(6)
            .iter()
            .find(|f| f.name == "index")
            .unwrap()
            .word();
        assert_eq!(c4.0[w], 2);
    }
}
