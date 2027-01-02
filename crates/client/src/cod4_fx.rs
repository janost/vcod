//! CoD4 1.7 effects in the client (docs/research/cod4-effects.md): each `FxEffectDef` of the zones
//! as CoD2 primitives (`vcod_cod2::efx::Primitive`), and `CG_EntityEvent`'s effect arms.

use glam::{Quat, Vec3};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use vcod_cod2::efx::{Channel, ChannelDef, Curve, Kind, Primitive, attr, spawn};
use vcod_cod4::anim::BodySource;
use vcod_cod4::assets::Assets;
use vcod_cod4::assets::fx::{Fx, FxVisual};
use vcod_cod4::es_word;
use vcod_cod4::fx::{ElemDef, ElemType, Range, Role, flags, roles};
use vcod_cod4::map::stub_name;
use vcod_cod4::net::events::Event;
use vcod_cod4::net::flags::EF_EXPLOSION_RUNS;
use vcod_cod4::net::parse::Snapshot;
use vcod_common::net::events::byte_to_dir;

use crate::cod4_audio::WeaponAv;
use crate::cod4_hud::in_killcam;
use crate::fx::efx::{self, Effect};
use crate::fx::sim::{
    self, FxLight, FxSound, FxSystem, FxWorld, On, Parent, SAME_MS_S, SpawnAt, TagBolt, TagPose,
    due, offset_frame,
};
use crate::fx::tags::axis_of;
use crate::play::cod4::{ET_EVENTS, ET_FX, ET_GENERAL, ET_LOOP_FX, Fired, ent_f32, origin_of};
use crate::play::cod4_players::{Cod4Players, WeaponTags};
use vcod_common::asset_source::AssetSource;
use vcod_common::vis::Frustum;

/// Configstring `CS_EFFECT_NAMES` (cod4-handshake.md 5): effect `n` of
/// `EV_PLAY_FX` is slot `1598 + n`.
pub const CS_EFFECT_NAMES: u16 = 1598;
/// `CS_EFFECT_TAGS`: `playFxOnTag`'s `"%02d%s"`, the effect's number and
/// the tag, which `EV_PLAY_FX_ON_TAG`'s parm indexes (cod4-gsc.md 3.2).
pub const CS_EFFECT_TAGS: u16 = 1698;

/// The effect's number (two digits) and the tag of a [`CS_EFFECT_TAGS`] string (`CG_PlayFxOnTag`).
/// `None` for a string too short or not led by digits.
pub fn effect_on_tag(cs: &str) -> Option<(u16, &str)> {
    let digits = cs.get(..2)?;
    let tag = &cs[2..];
    let id: u16 = digits.parse().ok()?;
    (!tag.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())).then_some((id, tag))
}
/// The key of the effect 0x43ef02 registers for [`Cod4Effects::smoke_grenades`].
const SMOKE_GRENADE: &str = "props/american_smoke_grenade_mp.efx";
/// Most looping elements running at once; a new one past it ends the
/// oldest.
const MAX_LOOPERS: usize = 1024;
/// Past it what is due in a frame is skipped. vcod's own bound, far over any stock map's settled
/// start.
const MAX_LOOP_SPAWNS: usize = 16 * crate::fx::sim::MAX_PARTICLES;
/// Seconds: a longer update of `FX_SpawnLoopingElems` starts its spawns late.
const CATCH_UP_S: f64 = 0.128;

/// As the fx system's chains name effect `name` (`efx::chained_path`); asset names are case-blind
/// (`FX_Register`).
pub fn key(name: &str) -> String {
    efx::chained_path(&stub_name(name).to_ascii_lowercase())
}

/// The key of the one-shot elements of a looping effect `key`.
pub(crate) fn one_shot_key(key: &str) -> String {
    format!("{key}#oneshot")
}

/// The key of effect `key`'s looping element `i`, one element a spawn.
fn loop_key(key: &str, i: usize) -> String {
    format!("{key}#loop{i}")
}

fn ends(r: Range) -> (f32, f32) {
    r.ends()
}

fn degrees(r: Range) -> (f32, f32) {
    let (a, b) = r.ends();
    (a.to_degrees(), b.to_degrees())
}

/// The channel of the values at `i / (len - 1)`.
fn channel(vals: &[f32]) -> ChannelDef {
    let n = (vals.len() - 1) as f32;
    let keys = match vals {
        [v] => vec![0.0, *v, 1.0, *v],
        _ => vals
            .iter()
            .enumerate()
            .flat_map(|(i, v)| [i as f32 / n, *v])
            .collect(),
    };
    ChannelDef {
        curve: Curve::new(1, &keys),
        scale: (1.0, 1.0),
    }
}

/// A channel and its rand curve.
fn put(p: &mut Primitive, c: Channel, base: &[f32], rand: &[f32]) {
    p.channels[c as usize] = channel(base);
    p.channels[c as usize + 1] = channel(rand);
}

/// The colour channel pair from the visual samples' bytes.
fn put_rgb(p: &mut Primitive, base: &[[f32; 3]], rand: &[[f32; 3]]) {
    let curve = |vals: &[[f32; 3]]| {
        let n = (vals.len().max(2) - 1) as f32;
        let keys: Vec<f32> = vals
            .iter()
            .enumerate()
            .flat_map(|(i, v)| [i as f32 / n, v[0], v[1], v[2]])
            .collect();
        Curve::new(3, &keys)
    };
    p.channels[Channel::Rgb as usize].curve = curve(base);
    p.channels[Channel::RgbRand as usize].curve = curve(rand);
}

/// What an element converts as, or why it does not.
pub enum Converted {
    Primitive(Box<Primitive>, (u32, u32)),
    /// An element vcod's fx system has no counterpart for (its type).
    Gap(&'static str),
}

/// Element `index` of effect `fx` as a CoD2 primitive and its atlas grid
/// `(rows, columns)` (cod4-effects.md 4). A looping one is a single spawn of its loop.
pub fn primitive(a: &Assets, fx: &Fx, role: Role, d: &ElemDef, e_index: usize) -> Converted {
    let e = &fx.elems[e_index];
    let Some(t) = d.elem_type else {
        return Converted::Gap("unknown type");
    };
    let kind = match t {
        ElemType::BillboardSprite => Kind::Particle,
        ElemType::OrientedSprite => Kind::OrientedParticle,
        ElemType::Tail => Kind::Tail,
        ElemType::Cloud => Kind::Cloud,
        ElemType::Model => Kind::Emitter,
        ElemType::OmniLight | ElemType::SpotLight => Kind::Light,
        ElemType::Decal => Kind::Decal,
        ElemType::Runner => Kind::FxRunner,
        // `fx::cod4_trail` draws it off the element's channels.
        ElemType::Trail if e.trail.is_some() => Kind::Particle,
        ElemType::Trail => return Converted::Gap("trail"),
        ElemType::Sound => return Converted::Gap("sound"),
    };
    let mut p = Primitive::new(kind, e_index);
    p.name = fx.name.clone();
    p.life = range_ms(d.life_span_msec);
    p.delay = range_ms(d.spawn_delay_msec);
    p.count = match role {
        Role::OneShot => range_ms(d.spawn),
        _ => (1.0, 1.0),
    };
    // A trail is one play that drops its own cross-sections, each after
    // the element's delay (cod4-effects.md 16).
    if t == ElemType::Trail {
        p.count = (1.0, 1.0);
        p.delay = (0.0, 0.0);
    }
    // FX_CullElemForSpawn: outside `[base, base + amplitude]` of the
    // camera, when the amplitude is set.
    if d.spawn_range.amplitude != 0.0 {
        p.spawn_range = ends(d.spawn_range);
    } else {
        p.spawn_range = (0.0, 0.0);
    }
    p.origin = d.spawn_origin.map(ends);
    // Without 0x2 the offset adds to the effect's origin in the world's
    // axes, which CoD2's `cheapOrgCalc` does (cod4-effects.md 2).
    if d.flags & flags::SPAWN_RELATIVE_TO_EFFECT == 0 {
        p.spawn_flags |= spawn::CHEAP_ORG_CALC;
    }
    match d.flags & flags::SPAWN_OFFSET_MASK {
        flags::SPAWN_OFFSET_SPHERE => {
            p.spawn_flags |= spawn::ORG_ON_SPHERE;
            p.radius = ends(d.spawn_offset_radius);
        }
        flags::SPAWN_OFFSET_CYLINDER => {
            p.spawn_flags |= spawn::ORG_ON_CYLINDER;
            p.radius = ends(d.spawn_offset_radius);
            p.height = ends(d.spawn_offset_height);
        }
        _ => {}
    }
    p.angle = d.spawn_angles.map(degrees);
    // Radians per ms to degrees per second.
    p.angle_delta = d.angular_velocity.map(|r| {
        let (a, b) = degrees(r);
        (a * 1000.0, b * 1000.0)
    });
    p.rotation = degrees(d.initial_rotation);
    // `0.5 * gravity * 800 * t^2` down (FX_NextElementPosition).
    let (g0, g1) = ends(d.gravity);
    p.gravity = (-800.0 * g0, -800.0 * g1);
    if d.flags & flags::USE_COLLISION != 0 {
        p.bounce = Some(ends(d.reflection_factor));
        if d.flags & flags::DIE_ON_TOUCH != 0 {
            p.flags |= attr::IMPACT_KILLS;
        }
    }
    if d.flags & flags::RUN_MASK == flags::RUN_RELATIVE_TO_EFFECT {
        p.flags |= attr::RELATIVE;
    }
    if d.flags & flags::BLOCKS_SIGHT != 0 {
        p.flags |= attr::BLOCKS_SIGHT;
    }
    if d.flags & flags::SPAWN_FRUSTUM_CULL != 0 {
        p.spawn_flags |= spawn::FRUSTUM_CULL;
        p.spawn_frustum_cull_radius = d.spawn_frustum_cull_radius;
    }
    p.fade_ranges = [d.fade_in_range, d.fade_out_range].map(|r| (r.base, r.amplitude));
    p.non_uniform_scale = d.flags & flags::NONUNIFORM_SCALE != 0;
    p.flags |= attr::USE_ALPHA
        | attr::USE_RANDOM_COLORS
        | attr::USE_RANDOM_ALPHA
        | attr::USE_RANDOM_SIZE
        | attr::USE_RANDOM_SIZE2
        | attr::USE_RANDOM_LENGTH
        | attr::USE_RANDOM_ROTATION_DELTA
        | attr::USE_RANDOM_VELOCITY
        | attr::USE_RANDOM_VELOCITY2
        | attr::ABSOLUTE_VEL2;
    // The visual graph.
    if !d.vis.is_empty() {
        let n = d.vis_intervals().max(1) as f32;
        // The colour bytes are a `D3DCOLOR` (B, G, R, A), and the amplitude's colour is the far end
        // of the random lerp, not an offset (cod4-effects.md 4).
        let col = |s: &vcod_cod4::fx::VisSample, k: usize, rand: bool| {
            let c = if rand {
                s.amplitude.color
            } else {
                s.base.color
            };
            f32::from(c[k]) / 255.0
        };
        let rgb = |rand: bool| -> Vec<[f32; 3]> {
            d.vis
                .iter()
                .map(|s| [2, 1, 0].map(|k| col(s, k, rand)))
                .collect()
        };
        put_rgb(&mut p, &rgb(false), &rgb(true));
        let ch = |f: &dyn Fn(&vcod_cod4::fx::VisState) -> f32| {
            let base: Vec<f32> = d.vis.iter().map(|s| f(&s.base)).collect();
            let rand: Vec<f32> = d.vis.iter().map(|s| f(&s.base) + f(&s.amplitude)).collect();
            (base, rand)
        };
        let (a, ar) = (
            d.vis.iter().map(|s| col(s, 3, false)).collect::<Vec<_>>(),
            d.vis.iter().map(|s| col(s, 3, true)).collect::<Vec<_>>(),
        );
        put(&mut p, Channel::Alpha, &a, &ar);
        let (s0, s0r) = ch(&|v| v.size[0]);
        let (s1, s1r) = ch(&|v| v.size[1]);
        if kind == Kind::Cloud {
            // `FX_DrawElem_Cloud`: the cube is the visual state's scale, a flake `size[0]` wide and
            // `size[1]` long, or square (cod4-effects.md 5).
            let (sc, scr) = ch(&|v| v.scale);
            put(&mut p, Channel::Size, &sc, &scr);
            put(&mut p, Channel::Size2, &s0, &s0r);
            put(&mut p, Channel::Length, &s1, &s1r);
            p.use_length = p.non_uniform_scale;
            p.non_uniform_scale = true;
        } else if kind == Kind::Emitter {
            // `FX_DrawElem_Model` (iw3mp.exe 0x498380) scales the model by
            // the visual state's scale and draws none at 0.
            let (sc, scr) = ch(&|v| v.scale);
            put(&mut p, Channel::Size, &sc, &scr);
        } else {
            // Sizes are half-extents (0x496ef0, cod4-effects.md 9); a tail
            // runs `2 * size[1]` back from its head (0x497e60).
            let (l, lr) = if kind == Kind::Tail {
                ch(&|v| 2.0 * v.size[1])
            } else {
                (s1.clone(), s1r.clone())
            };
            put(&mut p, Channel::Size, &s0, &s0r);
            put(&mut p, Channel::Size2, &s1, &s1r);
            put(&mut p, Channel::Length, &l, &lr);
        }
        // Radians per ms of life over the interval count, to degrees per
        // 100 ms.
        let (r, rr) = ch(&|v| v.rotation_delta * n * 100.0 * (180.0 / std::f32::consts::PI));
        put(&mut p, Channel::RotationDelta, &r, &rr);
    }
    // The velocity graphs: units per ms over the interval count, to units
    // per second of life (cod4-effects.md 3).
    if !d.vel.is_empty() {
        let n = d.vel_intervals().max(1) as f32 * 1000.0;
        for (first, world) in [(Channel::VelocityX, false), (Channel::Velocity2X, true)] {
            for k in 0..3 {
                let r = |s: &vcod_cod4::fx::VelSample| {
                    let v = if world { s.world } else { s.local };
                    v.velocity[k]
                };
                let base: Vec<f32> = d.vel.iter().map(|s| r(s).base * n).collect();
                let rand: Vec<f32> = d
                    .vel
                    .iter()
                    .map(|s| (r(s).base + r(s).amplitude) * n)
                    .collect();
                let c = first as usize + k;
                p.channels[c] = channel(&base);
                p.channels[c + 3] = channel(&rand);
            }
        }
    }
    // Sequences: `FxElemAtlas` (cod4-effects.md 4).
    let at = d.atlas;
    p.sequence_start_frame_mode = u32::from(at.behavior & 3);
    p.sequence_fixed_frame = i32::from(at.index) + 1;
    if at.behavior & 4 != 0 {
        p.sequence_play_rate_mode = 1;
    } else {
        p.sequence_play_rate_mode = 0;
        p.sequence_fixed_fps = f32::from(at.fps);
    }
    if at.behavior & 8 != 0 {
        p.sequence_loop_mode = 1;
        p.sequence_loop_times = i32::from(at.loop_count);
    }
    let grid = (1u32 << at.row_bits.min(8), 1u32 << at.col_bits.min(8));
    for v in &e.visuals {
        match v {
            // a mark on the world takes the second (cod4-effects.md 21)
            FxVisual::Material(Some(id)) | FxVisual::Mark([_, Some(id)]) => p
                .materials
                .push(stub_name(&a.materials[id.index()].name).to_string()),
            FxVisual::Model(Some(id)) => {
                p.models
                    .push(stub_name(&a.xmodels[id.index()].name).to_string());
                p.flags |= attr::USE_MODEL;
            }
            FxVisual::Effect(Some(n)) => p.play_fx.push(n.clone()),
            _ => {}
        }
    }
    let named = |n: &Option<String>| n.iter().filter(|s| !s.is_empty()).cloned().collect();
    // The fx system traces every element that names one.
    if d.flags & flags::USE_COLLISION != 0 {
        p.impact_fx = named(&e.effect_on_impact);
    }
    if !p.impact_fx.is_empty() {
        p.flags |= attr::IMPACT_FX;
    }
    p.death_fx = named(&e.effect_on_death);
    if !p.death_fx.is_empty() {
        p.flags |= attr::DEATH_FX;
    }
    p.emit_fx = named(&e.effect_emitted);
    if !p.emit_fx.is_empty() {
        p.flags |= attr::EMIT_FX;
    }
    Converted::Primitive(Box::new(p), grid)
}

/// One spawn every `interval_ms` from the effect's start, `count` in all (`i32::MAX` for ever;
/// cod4-effects.md 5). Past `reach_ms`, its longest delay plus life, a spawn shows nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoopSpec {
    pub interval_ms: i32,
    pub count: i32,
    pub reach_ms: i32,
    /// Each spawn starts where the effect was played, not where its tag is by then: run bits 0x40
    /// and 0xc0 (iw3mp.exe 0x4a2220), which the types of 0x4a265b..0x4a26ca do not reach.
    pub at_play: bool,
}

impl LoopSpec {
    /// Seconds from the effect's start to spawn `n`.
    fn spawn_s(&self, n: i32) -> f64 {
        f64::from(n) * (f64::from(self.interval_ms) / 1000.0)
    }

    /// Seconds from the effect's start to the last spawn.
    fn last_s(&self) -> f64 {
        match self.count {
            i32::MAX => f64::INFINITY,
            n => self.spawn_s(n - 1),
        }
    }
}

/// Its one-shot elements, and each looping element alone with its schedule.
pub struct Parts {
    pub one_shot: Effect,
    pub loops: Vec<(Effect, LoopSpec)>,
    /// The element types left out.
    pub gaps: Vec<&'static str>,
}

/// The angle falloff constants of a trail's material, when its set is a falloff one
/// (cod4-effects.md 16).
fn trail_falloff(
    a: &Assets,
    e: &vcod_cod4::assets::fx::FxElem,
) -> Option<crate::fx::cod4_trail::Falloff> {
    let m = e.visuals.iter().find_map(|v| match v {
        FxVisual::Material(Some(id)) => Some(&a.materials[id.index()]),
        _ => None,
    })?;
    let set = &a.techsets[m.techset?.index()].name;
    if !set.contains("falloff") || set.contains("distfalloff") {
        return None;
    }
    let constant = |name: &[u8]| {
        m.constants
            .iter()
            .find(|c| c.name.starts_with(name))
            .map(|c| c.literal)
    };
    let parms = constant(b"falloffParms")?;
    Some(crate::fx::cod4_trail::Falloff {
        parms: [parms[2], parms[3]],
        begin: constant(b"falloffBegin").unwrap_or([1.0; 4]),
        end: constant(b"falloffEndCo").unwrap_or([1.0; 4]),
    })
}

/// An `FxIntRange`'s (base, amplitude) as its two ends.
fn range_ms((base, amp): (i32, i32)) -> (f32, f32) {
    (base as f32, base.saturating_add(amp) as f32)
}

/// `d` is the element, `e` its zone element.
fn emitter(
    a: &Assets,
    p: Primitive,
    grid: (u32, u32),
    d: &ElemDef,
    e: &vcod_cod4::assets::fx::FxElem,
    effect_sort: u8,
) -> crate::fx::efx::Emitter {
    let range_i = |r| {
        let (a, b) = range_ms(r);
        crate::fx::efx::R1 { a, b }
    };
    let mut em = crate::fx::cod2::to_emitter(p, &|_| grid);
    if d.elem_type == Some(ElemType::Trail)
        && let Some(t) = &e.trail
    {
        em.cod4_trail = Some(crate::fx::cod4_trail::TrailDef {
            def: Arc::new(t.clone()),
            life_ms: range_i(d.life_span_msec),
            delay_ms: range_i(d.spawn_delay_msec),
            falloff: trail_falloff(a, e),
        });
    }
    em.cod4 = true;
    em.light_frac = f32::from(d.lighting_frac) / 255.0;
    em.sort_order = [d.sort_order, effect_sort];
    em.cod4_phys = vcod_cod4::fx_phys::is_physics(d);
    let bbox = [d.coll_mins.into(), d.coll_maxs.into()];
    em.bbox = crate::fx::efx::trace_box(attr::USE_BBOX, bbox);
    em.cod4_frame = Some(match d.flags & flags::RUN_MASK {
        0 => efx::Cod4Frame::World,
        flags::RUN_MASK => efx::Cod4Frame::Offset {
            sphere: d.flags & flags::SPAWN_OFFSET_MASK == flags::SPAWN_OFFSET_SPHERE,
        },
        _ => efx::Cod4Frame::Effect,
    });
    if !em.emit_fx.is_empty() {
        let (a, b) = ends(d.emit_dist);
        em.cod4_emit = Some(crate::fx::efx::Cod4Emit {
            dist: crate::fx::efx::R1 { a, b },
            variance_base: d.emit_dist_variance.base,
            variance_amp: d.emit_dist_variance.amplitude,
        });
    }
    // The runner names effects as the chains look them up.
    let lists = [
        &mut em.play_fx,
        &mut em.impact_fx,
        &mut em.death_fx,
        &mut em.emit_fx,
    ];
    lists.into_iter().flatten().for_each(|n| *n = key(n).into());
    em
}

/// 0x4a15d0: an element rides, or a trail drops its sections along the tag's way
/// (cod4-effects.md 10).
fn rides_a_tag(fx: &Fx) -> bool {
    roles(fx).any(|(role, e)| {
        let d = ElemDef::of(e);
        role != Role::Emitted
            && (d.flags & flags::RUN_MASK == flags::RUN_RELATIVE_TO_EFFECT
                || d.elem_type == Some(ElemType::Trail))
    })
}

/// 0x49f9a0: the mean of the elements' sort orders, the runners' left out, at most 254.
fn mean_sort_order(fx: &Fx) -> u8 {
    let of = |e| {
        let d = ElemDef::of(e);
        (d.elem_type != Some(ElemType::Runner)).then_some(u32::from(d.sort_order))
    };
    let orders: Vec<u32> = fx.elems.iter().filter_map(of).collect();
    let mean = orders.iter().sum::<u32>() / orders.len().max(1) as u32;
    mean.min(254) as u8
}

pub fn parts(a: &Assets, fx: &Fx) -> Parts {
    let mut out = Parts {
        one_shot: Effect {
            emitters: Vec::new(),
        },
        loops: Vec::new(),
        gaps: Vec::new(),
    };
    let effect_sort = mean_sort_order(fx);
    for (i, (role, e)) in roles(fx).enumerate() {
        // Copies of the one-shot elements of an element's `effectEmitted`, which plays as its own
        // effect; no play of this one spawns them (cod4-effects.md 15).
        if role == Role::Emitted {
            continue;
        }
        let d = ElemDef::of(e);
        let em = match primitive(a, fx, role, &d, i) {
            Converted::Primitive(p, grid) => emitter(a, *p, grid, &d, e, effect_sort),
            Converted::Gap(why) => {
                out.gaps.push(why);
                continue;
            }
        };
        // A looping trail drops sections by distance, not by interval: its
        // one play starts with the effect's one-shot elements.
        if role == Role::OneShot || d.elem_type == Some(ElemType::Trail) {
            out.one_shot.emitters.push(em);
            continue;
        }
        let spec = LoopSpec {
            interval_ms: d.spawn.0.max(1),
            count: d.spawn.1.max(0),
            reach_ms: d
                .spawn_delay_msec
                .0
                .max(0)
                .saturating_add(d.spawn_delay_msec.1.max(0))
                .saturating_add(d.life_span_msec.0.max(0))
                .saturating_add(d.life_span_msec.1.max(0)),
            at_play: matches!(
                d.flags & flags::RUN_MASK,
                flags::RUN_RELATIVE_TO_SPAWN | flags::RUN_MASK
            ) && !matches!(
                d.elem_type,
                Some(ElemType::Sound | ElemType::Decal | ElemType::Runner)
            ),
        };
        // `Cod4Physics::run_loops` runs a physics element's loop, off one play with the one-shot
        // elements; here its schedule only counts into the effect's looping life.
        let emitters = if em.cod4_phys {
            out.one_shot.emitters.push(em);
            Vec::new()
        } else {
            vec![em]
        };
        out.loops.push((Effect { emitters }, spec));
    }
    out
}

/// `[fxType][surface]` for what is not flesh, `[fxType][fleshType]` for flesh.
#[derive(Clone, Debug, Default)]
pub struct ImpactTable {
    pub nonflesh: Vec<Vec<Option<String>>>,
    pub flesh: Vec<Vec<Option<String>>>,
    /// `cg_blood` 0: a flesh hit plays [`FLESH_NOBLOOD`].
    pub no_blood: bool,
}

/// The flesh hit of `cg_blood` 0 (iw3mp.exe 0x43efd1, 0x458ad9; cod4-effects.md 6).
pub const FLESH_NOBLOOD: &str = "impacts/flesh_hit_noblood";

/// Its key in the fx system, where, and the tag it rides (cod4-effects.md 10).
#[derive(Clone, Debug)]
pub struct Play {
    pub key: String,
    pub at: SpawnAt,
    pub bolt: Option<TagBolt>,
    /// [`Parent::struck`].
    pub struck: Option<u32>,
}

/// The tags a CoD4 effect is bolted to, keyed in the fx system's
/// [`TagBolt`] by entity number and one of these slots.
pub mod slot {
    /// A drawn body's held weapon's `tag_flash` and `tag_brass`.
    pub const FLASH: i32 = 0;
    pub const BRASS: i32 = 1;
    /// The view weapon's, keyed by the drawn view's client.
    pub const VIEW_FLASH: i32 = 2;
    pub const VIEW_BRASS: i32 = 3;
}

/// A looping element running (`FX_SpawnLoopingElems`): spawn `next` falls
/// at `begin + next * interval`.
#[derive(Clone, Debug)]
struct Looper {
    key: String,
    spec: LoopSpec,
    at: SpawnAt,
    bolt: Option<TagBolt>,
    /// The effect's start, on the fx clock (seconds).
    begin: f64,
    next: i32,
    parent: Parent,
    /// The `ET_FX` / `ET_LOOP_FX` entity that started it.
    owner: Option<u32>,
}

/// `cent->pose.fx`: the `time2` its effect started at, or the next retrigger, and the play as the
/// fx system numbers it.
#[derive(Clone, Copy, Debug)]
struct EntFx {
    trigger: i32,
    play: u64,
}

/// What plays since the round began; [`Cod4Effects::restart`] drops all of it.
#[derive(Default)]
struct Running {
    loopers: Vec<Looper>,
    /// This frame's bolted tags.
    tags: HashMap<TagBolt, TagPose>,
    ents: HashMap<u32, EntFx>,
    /// The plays of [`SMOKE_GRENADE`], as the fx system numbers them.
    smokes: Vec<u64>,
    /// The map's createfx effects started.
    ambience: bool,
}

/// The zones' effects converted, the impact table, the weapons, the looping elements running and
/// the map's createfx ambience.
pub(crate) struct Cod4Effects {
    /// Waiting for the fx system, which takes them on the first frame.
    effects: Option<HashMap<String, Effect>>,
    /// The level's light, which the fx system takes with them.
    pub(crate) light: Option<vcod_cod4::mapworld::PointLight>,
    names: HashSet<String>,
    /// By effect key; the `i`th schedule plays as [`loop_key`].
    loops: HashMap<String, Vec<LoopSpec>>,
    /// The effects that ride a tag they play on ([`rides_a_tag`]), by key.
    riding: HashSet<String>,
    impacts: ImpactTable,
    pub(crate) weapons: Arc<HashMap<String, WeaponAv>>,
    /// Element types no effect played, counted by kind.
    pub(crate) gaps: HashMap<&'static str, usize>,
    /// Effects the events played that a zone holds, and the names of those none does.
    pub(crate) spawned: usize,
    pub(crate) missing: HashSet<String>,
    pub(crate) named: HashSet<String>,
    running: Running,
    /// Looping spawns made, for the gates.
    pub(crate) loop_spawns: usize,
    /// `CG_StartClientSideEffects`, started on a round's first frame, and the map's client sounds.
    ambience: Vec<(Play, f32)>,
    /// The last snapshot is the killcam's (0x79e864); `None` before the first.
    killcam: Option<bool>,
    pub(crate) client_sounds: Vec<(Vec3, String)>,
    /// The tracer rolls' `rand()` state, and tracers spawned.
    rand: vcod_common::rng::MsvcRand,
    pub(crate) tracers: usize,
}

impl Cod4Effects {
    /// The first zone holding an effect whole wins, as does the first with an impact table.
    pub(crate) fn new(
        zones: &[&Assets],
        weapons: Arc<HashMap<String, WeaponAv>>,
        map: &str,
    ) -> Cod4Effects {
        let mut effects = HashMap::new();
        let mut loops = HashMap::new();
        let mut riding = HashSet::new();
        let mut names = HashSet::new();
        let mut gaps: HashMap<&'static str, usize> = HashMap::new();
        for a in zones {
            for fx in a.fx.iter().filter(|f| !f.name.starts_with(',')) {
                let k = key(&fx.name);
                if !names.insert(k.clone()) {
                    continue;
                }
                if rides_a_tag(fx) {
                    riding.insert(k.clone());
                }
                let p = parts(a, fx);
                for why in p.gaps {
                    *gaps.entry(why).or_default() += 1;
                }
                if p.loops.is_empty() {
                    effects.insert(k, p.one_shot);
                    continue;
                }
                let mut specs = Vec::new();
                for (i, (e, spec)) in p.loops.into_iter().enumerate() {
                    effects.insert(loop_key(&k, i), e);
                    specs.push(spec);
                }
                effects.insert(one_shot_key(&k), p.one_shot);
                loops.insert(k, specs);
            }
        }
        let impacts = zones
            .iter()
            .find_map(|a| {
                let t = a.impact_fx.iter().find(|t| !t.table.is_empty())?;
                let name = |id: &Option<vcod_cod4::assets::Id<Fx>>| {
                    id.map(|id| stub_name(&a.fx[id.index()].name).to_string())
                };
                Some(ImpactTable {
                    nonflesh: t
                        .table
                        .iter()
                        .map(|e| e.nonflesh.iter().map(name).collect())
                        .collect(),
                    flesh: t
                        .table
                        .iter()
                        .map(|e| e.flesh.iter().map(name).collect())
                        .collect(),
                    no_blood: false,
                })
            })
            .unwrap_or_default();
        let (ambience, client_sounds) = createfx(zones, map);
        Cod4Effects {
            light: None,
            names,
            effects: Some(effects),
            loops,
            riding,
            impacts,
            weapons,
            gaps,
            spawned: 0,
            missing: HashSet::new(),
            named: HashSet::new(),
            running: Running::default(),
            loop_spawns: 0,
            ambience,
            killcam: None,
            client_sounds,
            rand: Default::default(),
            tracers: 0,
        }
    }

    /// `CG_MapRestart` (cod4-world.md 13.7): no looping element and no entity's effect runs on, and
    /// the createfx effects start again.
    pub(crate) fn restart(&mut self) {
        self.running = Running::default();
    }

    /// `cg_blood`, read on every hit.
    pub(crate) fn set_blood(&mut self, on: bool) {
        self.impacts.no_blood = !on;
    }

    /// The effects went to the fx system ([`Self::take_effects`]).
    #[cfg(test)]
    pub(crate) fn taken(&self) -> bool {
        self.effects.is_none()
    }

    pub(crate) fn take_effects(&mut self) -> Option<HashMap<String, Effect>> {
        self.effects.take()
    }

    /// `f`'s effects.
    pub(crate) fn plays(
        &mut self,
        f: &Fired,
        weapons: &[String],
        configstring: &dyn Fn(u16) -> String,
        tags: &HashMap<u32, WeaponTags>,
        view: Option<&(u32, WeaponTags)>,
    ) -> Vec<Play> {
        let mut out = Vec::new();
        let fx = event_effects(
            f,
            weapons,
            &self.weapons,
            &self.impacts,
            configstring,
            tags,
            view,
        );
        for (name, at, bolt) in fx {
            if let Some(mut play) = self.play_named(&name, at, bolt) {
                play.at = self.rolled(at);
                out.push(play);
            }
        }
        out
    }

    /// Counted into [`Self::spawned`] when a zone holds effect `name`, else into
    /// [`Self::missing`].
    pub(crate) fn play_named(
        &mut self,
        name: &str,
        at: SpawnAt,
        bolt: Option<TagBolt>,
    ) -> Option<Play> {
        match self.resolve(name) {
            Some(key) => {
                self.spawned += 1;
                self.named.insert(name.to_string());
                Some(Play {
                    key,
                    at,
                    bolt,
                    struck: None,
                })
            }
            None => {
                self.missing.insert(name.to_string());
                None
            }
        }
    }

    /// `extra` are drawn models' tags, which `cod4_vehicles` poses.
    pub(crate) fn add_tags(&mut self, fx: &mut FxSystem, extra: &HashMap<TagBolt, TagPose>) {
        if extra.is_empty() {
            return;
        }
        self.running
            .tags
            .extend(extra.iter().map(|(&b, &p)| (b, p)));
        fx.set_tag_bolts(&self.running.tags);
    }

    /// The tags the looping effects ride.
    pub(crate) fn looper_bolts(&self) -> impl Iterator<Item = TagBolt> + '_ {
        self.running.loopers.iter().filter_map(|l| l.bolt)
    }

    /// The fx system's key of effect `name`, when a zone holds it.
    fn resolve(&self, name: &str) -> Option<String> {
        let k = key(name);
        self.names.contains(&k).then_some(k)
    }

    /// A looping effect on a tag gone ends (cod4-effects.md 10).
    pub(crate) fn set_tags(
        &mut self,
        fx: &mut FxSystem,
        bodies: &HashMap<u32, WeaponTags>,
        view: Option<&(u32, WeaponTags)>,
    ) {
        self.running.tags = tag_poses(bodies, view);
        fx.set_tag_bolts(&self.running.tags);
    }

    /// `begin` and `now` are seconds on the fx clock; `begin` may lie in the past: only the loop
    /// spawns that still show are made (`FX_LimitStabilizeTimeForElemDef`'s catch-up).
    pub(crate) fn start(
        &mut self,
        fx: &mut FxSystem,
        fs: &dyn AssetSource,
        play: &Play,
        begin: f64,
        owner: Option<u32>,
    ) -> Vec<FxSound> {
        if play.key == SMOKE_GRENADE {
            self.running.smokes.push(self.next_play(fx, play));
        }
        let play = &Play {
            bolt: play.bolt.filter(|_| self.riding.contains(&play.key)),
            ..play.clone()
        };
        let mut parent = Parent {
            struck: play.struck,
            ..Parent::default()
        };
        let Some(specs) = self.loops.get(&play.key) else {
            return self.spawn_one(fx, fs, &play.key, play.at, play.bolt, parent, begin);
        };
        // `msecLoopingLife` (cod4-effects.md 5)
        parent.stop = begin + specs.iter().map(LoopSpec::last_s).fold(0.0, f64::max);
        let key = one_shot_key(&play.key);
        let sounds = self.spawn_one(fx, fs, &key, play.at, play.bolt, parent, begin);
        self.start_loops(play, parent, begin, owner);
        sounds
    }

    fn start_loops(&mut self, play: &Play, parent: Parent, begin: f64, owner: Option<u32>) {
        let specs = self.loops.get(&play.key).cloned().unwrap_or_default();
        for (i, spec) in specs.into_iter().enumerate() {
            if spec.count <= 0 {
                continue;
            }
            if self.running.loopers.len() >= MAX_LOOPERS {
                self.running.loopers.remove(0);
            }
            let tag = play.bolt.and_then(|b| self.running.tags.get(&b));
            self.running.loopers.push(Looper {
                key: loop_key(&play.key, i),
                spec,
                at: tag.map_or(play.at, |&pose| pose.into()),
                bolt: play.bolt,
                begin,
                next: 0,
                parent,
                owner,
            });
        }
    }

    /// `t` is on the fx clock; nothing plays on a `bolt` whose tag does not pose this frame.
    fn spawn_one(
        &mut self,
        fx: &mut FxSystem,
        fs: &dyn AssetSource,
        key: &str,
        at: SpawnAt,
        bolt: Option<TagBolt>,
        parent: Parent,
        t: f64,
    ) -> Vec<FxSound> {
        let tag = bolt.and_then(|b| Some(On::Tag(b, *self.running.tags.get(&b)?)));
        let play = sim::Play {
            parent,
            ..sim::Play::new(key, tag.unwrap_or(On::At(at)))
        };
        fx.play(fs, &play, t)
    }

    /// `now` is on the fx clock, seconds. A looper ends past its count, or once its tag stops
    /// posing, or with the loops of the effect that started it ([`Parent::stop`]). The loops that
    /// chains started since the last call run from here on.
    pub(crate) fn run_loops(
        &mut self,
        fx: &mut FxSystem,
        fs: &dyn AssetSource,
        now: f64,
    ) -> Vec<FxSound> {
        for c in fx.take_chained_loops() {
            self.start_loops(&c.play, c.parent, c.begin, None);
        }
        let mut sounds = Vec::new();
        let mut left = MAX_LOOP_SPAWNS;
        let mut loopers = std::mem::take(&mut self.running.loopers);
        loopers.retain_mut(|l| {
            if l.bolt.is_some_and(|b| !self.running.tags.contains_key(&b)) {
                return false;
            }
            let interval = f64::from(l.spec.interval_ms) / 1000.0;
            // A catch-up longer than `FX_SpawnLoopingElems`' 128 ms skips
            // the spawns whose elements are already gone.
            let settled = now - l.begin - f64::from(l.spec.reach_ms) / 1000.0 - CATCH_UP_S;
            if settled > 0.0 {
                let skip = ((settled + SAME_MS_S) / interval)
                    .floor()
                    .min(f64::from(i32::MAX)) as i32;
                l.next = l.next.max(skip.min(l.spec.count));
            }
            while l.next < l.spec.count {
                let t = l.begin + l.spec.spawn_s(l.next);
                if !due(t, now.min(l.parent.stop)) {
                    break;
                }
                if left == 0 {
                    let last = ((now - l.begin + SAME_MS_S) / interval) as i32;
                    l.next = last.saturating_add(1).min(l.spec.count);
                    break;
                }
                let bolt = l.bolt.filter(|_| !l.spec.at_play);
                sounds.extend(self.spawn_one(fx, fs, &l.key, l.at, bolt, l.parent, t.min(now)));
                left = left.saturating_sub(fx.last_cost().max(1));
                self.loop_spawns += 1;
                l.next += 1;
            }
            l.next < l.spec.count && due(l.begin + l.spec.spawn_s(l.next), l.parent.stop)
        });
        // Loopers started while these ran go after them.
        loopers.append(&mut self.running.loopers);
        self.running.loopers = loopers;
        sounds
    }

    /// Looping elements running, for F3 and the gates.
    pub(crate) fn loopers(&self) -> usize {
        self.running.loopers.len()
    }

    /// The number of the play that [`Self::start`] of `play` begins.
    fn next_play(&self, fx: &FxSystem, play: &Play) -> u64 {
        match self.loops.contains_key(&play.key) {
            true => fx.next_play(&one_shot_key(&play.key), play.at),
            false => fx.next_play(&play.key, play.at),
        }
    }

    /// The loops that the effects of the entities `gone` picks run or started through a runner end
    /// (iw3mp.exe 0x4a19a0).
    fn end_entity_loops(&mut self, gone: impl Fn(u32) -> bool) {
        let ended = self.running.ents.extract_if(|n, _| gone(*n));
        let plays: Vec<u64> = ended.map(|(_, e)| e.play).collect();
        let ends = |l: &Looper| l.owner.is_some_and(&gone) || l.parent.is_of(&plays);
        self.running.loopers.retain(|l| !ends(l));
    }

    /// `CG_Fx` and `CG_LoopFx` (cod4-effects.md 11). `render_ms` is the drawn server time, `now`
    /// the fx clock at it. An entity gone from the snapshot ends its looping elements; those
    /// spawned live out.
    pub(crate) fn entity_fx(
        &mut self,
        fx: &mut FxSystem,
        fs: &dyn AssetSource,
        ents: &[vcod_cod4::net::delta::EntityState],
        configstring: &dyn Fn(u16) -> String,
        (render_ms, now): (i32, f64),
        eye: Vec3,
    ) -> Vec<FxSound> {
        let mut sounds = Vec::new();
        let seen: HashSet<u32> = ents
            .iter()
            .filter(|e| matches!(e.etype(), ET_FX | ET_LOOP_FX))
            .map(|e| e.number())
            .collect();
        self.end_entity_loops(|n| !seen.contains(&n));
        // Snapshot times wrap as retail's ints do.
        let at_ms = |t: i32| now + f64::from(t.wrapping_sub(render_ms)) / 1000.0;
        for e in ents {
            let (etype, num) = (e.etype(), e.number());
            if !matches!(etype, ET_FX | ET_LOOP_FX) {
                continue;
            }
            let Some(play) = self.entity_play(e, configstring) else {
                continue;
            };
            if etype == ET_FX {
                let time2 = e.0[es_word!(ET_GENERAL, "time2")] as i32;
                if self
                    .running
                    .ents
                    .get(&num)
                    .is_some_and(|s| s.trigger == time2)
                {
                    continue;
                }
                // `FX_ThroughWithEffect` on the last one.
                self.end_entity_loops(|n| n == num);
                let started = EntFx {
                    trigger: time2,
                    play: self.next_play(fx, &play),
                };
                self.running.ents.insert(num, started);
                sounds.extend(self.start(fx, fs, &play, at_ms(time2), Some(num)));
                continue;
            }
            let cull = ent_f32(e, es_word!(ET_LOOP_FX, "lerp.u.loopFx.cullDist"));
            if cull != 0.0 && (origin_of(e) - eye).length_squared() >= cull * cull {
                continue;
            }
            let period = (e.0[es_word!(ET_LOOP_FX, "lerp.u.loopFx.period")] as i32).max(1);
            let due = match self.running.ents.get(&num) {
                None => Some(render_ms),
                Some(s) if render_ms >= s.trigger => {
                    // Only the last of several due retriggers outlives the
                    // frame.
                    let since = render_ms.wrapping_sub(s.trigger);
                    Some(s.trigger.wrapping_add(since / period * period))
                }
                Some(_) => None,
            };
            if let Some(t) = due {
                self.end_entity_loops(|n| n == num);
                let started = EntFx {
                    trigger: t.wrapping_add(period),
                    play: self.next_play(fx, &play),
                };
                self.running.ents.insert(num, started);
                sounds.extend(self.start(fx, fs, &play, at_ms(t), Some(num)));
            }
        }
        sounds
    }

    /// `CG_PlaySmokeGrenadesAtTime` (0x43f570, cod4-effects.md 22): on the first snapshot and at both
    /// ends of the killcam the smoke grenades' clouds end, and each that burns starts at its own time.
    pub(crate) fn smoke_grenades(
        &mut self,
        fx: &mut FxSystem,
        fs: &dyn AssetSource,
        snap: &Snapshot,
        (render_ms, now): (i32, f64),
    ) -> Vec<FxSound> {
        let killcam = in_killcam(snap);
        if self.killcam.replace(killcam) == Some(killcam) || !self.names.contains(SMOKE_GRENADE) {
            return Vec::new();
        }
        let ended = std::mem::take(&mut self.running.smokes);
        fx.end_plays(&ended);
        self.running.loopers.retain(|l| !l.parent.is_of(&ended));
        let mut sounds = Vec::new();
        let at = snap.server_time.raw();
        for e in &snap.entities {
            let lit = e.0[es_word!(ET_GENERAL, "lerp.u.anonymous.data[0]")] as i32;
            let burns = lit <= at && at <= e.0[es_word!(ET_GENERAL, "time2")] as i32;
            if e.0[es_word!(ET_GENERAL, "lerp.eFlags")] & EF_EXPLOSION_RUNS == 0 || !burns {
                continue;
            }
            let last = e.0[es_word!(ET_GENERAL, "eventSequence")].wrapping_sub(1) & 3;
            let normal =
                byte_to_dir(e.0[es_word!(ET_GENERAL, 4 "eventParms")[last as usize]] as i32);
            let play = Play {
                key: SMOKE_GRENADE.into(),
                at: SpawnAt::Oriented {
                    pos: origin_of(e),
                    axis: offset_frame(normal.into(), true),
                },
                bolt: None,
                struck: None,
            };
            let begin = now + f64::from(lit.wrapping_sub(render_ms)) / 1000.0;
            sounds.extend(self.start(fx, fs, &play, begin, None));
        }
        sounds.extend(fx.spawn_chained(fs, now));
        sounds
    }

    /// `CG_StartFx`: configstring [`CS_EFFECT_NAMES`] + `un1`, on the entity's origin and
    /// `AnglesToAxis` of its angles.
    fn entity_play(
        &mut self,
        e: &vcod_cod4::net::delta::EntityState,
        configstring: &dyn Fn(u16) -> String,
    ) -> Option<Play> {
        let id = e.0[es_word!(ET_FX, "un1")];
        let name = configstring(CS_EFFECT_NAMES + id as u16);
        if id == 0 || name.is_empty() {
            return None;
        }
        let Some(key) = self.resolve(&name) else {
            self.missing.insert(name);
            return None;
        };
        Some(Play {
            key,
            at: on_axes(origin_of(e), angles_of(e)),
            bolt: None,
            struck: None,
        })
    }

    /// The map's createfx effects, once a round, each at its `delay` (`CG_ParseEffect`).
    /// `render_ms` is the drawn server time, `now` the fx clock at it.
    pub(crate) fn start_ambience(
        &mut self,
        fx: &mut FxSystem,
        fs: &dyn AssetSource,
        (render_ms, now): (i32, f64),
    ) -> Vec<FxSound> {
        let mut sounds = Vec::new();
        if std::mem::replace(&mut self.running.ambience, true) {
            return sounds;
        }
        for (play, delay) in self.ambience.clone() {
            if !self.names.contains(&play.key) {
                self.missing.insert(play.key);
                continue;
            }
            let begin = now + (f64::from(delay) * 1000.0 - f64::from(render_ms)) / 1000.0;
            sounds.extend(self.start(fx, fs, &play, begin, None));
        }
        sounds
    }
}

fn angles_of(e: &vcod_cod4::net::delta::EntityState) -> [f32; 3] {
    es_word!(ET_GENERAL, 3 "lerp.apos.trBase").map(|w| ent_f32(e, w))
}

/// An effect on `AnglesToAxis(angles)` at `pos`.
fn on_axes(pos: Vec3, angles: [f32; 3]) -> SpawnAt {
    on_tag((pos, vcod_common::turretpose::angles_quat(angles)))
}

/// Each drawn body's weapon tags and the view weapon's.
fn tag_poses(
    bodies: &HashMap<u32, WeaponTags>,
    view: Option<&(u32, WeaponTags)>,
) -> HashMap<TagBolt, TagPose> {
    let pose = |(origin, q): (Vec3, glam::Quat)| TagPose {
        origin,
        axis: axis_of(q),
    };
    let mut out = HashMap::new();
    let mut put = |entity: u32, t: &WeaponTags, (flash, brass): (i32, i32)| {
        if let Some(f) = t.flash {
            out.insert(
                TagBolt {
                    entity,
                    slot: flash,
                },
                pose(f),
            );
        }
        if let Some(b) = t.brass {
            out.insert(
                TagBolt {
                    entity,
                    slot: brass,
                },
                pose(b),
            );
        }
    };
    for (&n, t) in bodies {
        put(n, t, (slot::FLASH, slot::BRASS));
    }
    if let Some((c, t)) = view {
        put(*c, t, (slot::VIEW_FLASH, slot::VIEW_BRASS));
    }
    out
}

/// The createfx effects with their delays (seconds), and the client sounds.
type Ambience = (Vec<(Play, f32)>, Vec<(Vec3, String)>);

/// `maps/mp/<map>_fx.gsc` names the effects, `maps/createfx/<map>_fx.gsc` places them; the first
/// zone holding the rawfiles wins.
fn createfx(zones: &[&Assets], map: &str) -> Ambience {
    use vcod_cod4::fx::createfx;
    let raw = |name: String| {
        zones.iter().find_map(|a| {
            let r = a
                .raw_files
                .iter()
                .find(|r| r.name.eq_ignore_ascii_case(&name))?;
            Some(createfx::text(&r.data))
        })
    };
    let (Some(names), Some(placed)) = (
        raw(format!("maps/mp/{map}_fx.gsc")),
        raw(format!("maps/createfx/{map}_fx.gsc")),
    ) else {
        return (Vec::new(), Vec::new());
    };
    let names = createfx::effect_map(&names);
    let placed = createfx::placed(&placed);
    if let Some(e) = &placed.error {
        log::warn!("cod4: maps/createfx/{map}_fx.gsc: {e}");
    }
    let plays = placed
        .effects
        .iter()
        .filter_map(|e| {
            let Some((_, file)) = names.iter().find(|(n, _)| *n == e.fxid) else {
                log::warn!("cod4: createfx: no _fx.gsc mapping for {:?}", e.fxid);
                return None;
            };
            let play = Play {
                key: key(file),
                at: on_axes(Vec3::from(e.origin), e.angles),
                bolt: None,
                struck: None,
            };
            Some((play, e.delay))
        })
        .collect();
    let sounds = placed
        .sounds
        .into_iter()
        .map(|(o, a)| (Vec3::from(o), a))
        .collect();
    (plays, sounds)
}

/// `CG_ImpactEffectForWeapon`; surface 7 reads the flesh column.
fn impact_effect(t: &ImpactTable, impact_type: u32, surf: u32, flags: u32) -> Option<String> {
    let exit = u32::from(flags & 4 != 0) as usize;
    let row = match impact_type {
        1 => exit,
        2 => 2 + exit,
        3 => 6 + exit,
        4 => 4 + exit,
        5 => 8,
        6 => 9,
        7 => 10,
        8 => 11,
        _ => return None,
    };
    if surf == 7 {
        let col = match (flags & 2 != 0, flags & 1 != 0) {
            (true, true) => 3,
            (true, false) => 1,
            (false, true) => 2,
            (false, false) => 0,
        };
        let name = t.flesh.get(row)?.get(col)?.clone()?;
        Some(if t.no_blood {
            FLESH_NOBLOOD.to_string()
        } else {
            name
        })
    } else {
        t.nonflesh.get(row)?.get(surf as usize)?.clone()
    }
}

/// An effect axis from a forward direction.
fn directed(pos: Vec3, dir: Vec3) -> SpawnAt {
    if dir.length_squared() > 0.0 {
        SpawnAt::Directed { pos, dir }
    } else {
        SpawnAt::Point { pos }
    }
}

/// An effect along the normal of a bounce or a blast, which no chance turns (0x436af0, 0x436b9b,
/// 0x55fa30).
fn on_normal(pos: Vec3, normal: Vec3) -> SpawnAt {
    SpawnAt::Oriented {
        pos,
        axis: offset_frame(normal, true),
    }
}

/// Over a body's origin, where its weapon flash plays when no posed body gives a `tag_flash`.
const FLASH_HEIGHT: f32 = 56.0;

/// An effect on a tag's own axes.
fn on_tag((pos, q): (Vec3, glam::Quat)) -> SpawnAt {
    SpawnAt::Oriented {
        pos,
        axis: axis_of(q),
    }
}

/// `CG_EntityEvent`'s effect arms for one fired event. `view` is the drawn view weapon's client and
/// its tags in the world: a shot of that client plays the weapon's view effects on them
/// (cod4-effects.md 10).
pub fn event_effects(
    f: &Fired,
    weapons: &[String],
    defs: &HashMap<String, WeaponAv>,
    impacts: &ImpactTable,
    configstring: &dyn Fn(u16) -> String,
    tags: &HashMap<u32, WeaponTags>,
    view: Option<&(u32, WeaponTags)>,
) -> Vec<(String, SpawnAt, Option<TagBolt>)> {
    let weapon = crate::play::cod4::weapon_name(weapons, f.weapon).and_then(|w| defs.get(w));
    let state_u32 = |w: usize| f.state.as_ref().map_or(0, |e| e.0[w]);
    let normal = Vec3::from(byte_to_dir(f.parm as i32));
    let mut out = Vec::new();
    match f.event {
        Event::FireWeapon | Event::FireWeaponLastshot | Event::FireWeaponMg42 => {
            let yaw = f
                .state
                .as_ref()
                .map_or(0.0, |e| {
                    ent_f32(e, es_word!(ET_GENERAL, "lerp.apos.trBase[1]"))
                })
                .to_radians();
            let dir = Vec3::new(yaw.cos(), yaw.sin(), 0.0);
            // A body not posed flashes over its origin and ejects nothing.
            let own = view.filter(|(c, _)| f.entity.is_none_or(|n| n == *c));
            let t = match own {
                Some((_, t)) => Some(t),
                None => f.entity.and_then(|n| tags.get(&n)),
            };
            // The tags the effects ride while they play.
            let bolt = |s: i32| {
                let (entity, s) = match own {
                    Some((c, _)) => (*c, s + slot::VIEW_FLASH),
                    None => (f.entity?, s),
                };
                Some(TagBolt { entity, slot: s })
            };
            let (flash, shell, last_shell) = match own {
                Some(_) => (
                    "viewFlashEffect",
                    "viewShellEjectEffect",
                    "viewLastShotEjectEffect",
                ),
                None => (
                    "worldFlashEffect",
                    "worldShellEjectEffect",
                    "worldLastShotEjectEffect",
                ),
            };
            if let Some(n) = weapon.and_then(|w| w.effects.get(flash)) {
                match t.and_then(|t| t.flash) {
                    Some(tag) => out.push((n.clone(), on_tag(tag), bolt(slot::FLASH))),
                    None => out.push((
                        n.clone(),
                        directed(f.origin + Vec3::Z * FLASH_HEIGHT, dir),
                        None,
                    )),
                }
            }
            // `CG_EjectWeaponBrass`: the last shot's own eject when the
            // weapon has one.
            let last = f.event == Event::FireWeaponLastshot
                && weapon.is_some_and(|w| w.effects.contains_key(last_shell));
            let eject = if last { last_shell } else { shell };
            if let (Some(n), Some(tag)) = (
                weapon.and_then(|w| w.effects.get(eject)),
                t.and_then(|t| t.brass),
            ) {
                out.push((n.clone(), on_tag(tag), bolt(slot::BRASS)));
            }
        }
        Event::BulletHit => {
            if let Some(n) = weapon.and_then(|w| {
                impact_effect(
                    impacts,
                    w.impact_type,
                    state_u32(es_word!(ET_EVENTS, "surfType")),
                    state_u32(es_word!(ET_EVENTS, "un1")),
                )
            }) {
                out.push((n, directed(f.origin, normal), None));
            }
        }
        Event::GrenadeBounce => {
            let surf = state_u32(es_word!(ET_EVENTS, "surfType")) as usize;
            if let Some(Some(n)) = impacts.nonflesh.get(8).and_then(|r| r.get(surf)) {
                out.push((n.clone(), on_normal(f.origin, normal), None));
            }
        }
        e if e.is_blast() || e == Event::FlashbangExplode => {
            if e != Event::FlashbangExplode
                && let Some(n) = weapon.and_then(|w| {
                    impact_effect(
                        impacts,
                        w.impact_type,
                        state_u32(es_word!(ET_EVENTS, "surfType")),
                        0,
                    )
                })
            {
                out.push((n, on_normal(f.origin, normal), None));
            }
            if let Some(n) = weapon.and_then(|w| w.effects.get("projExplosionEffect")) {
                out.push((n.clone(), on_normal(f.origin, normal), None));
            }
        }
        Event::PlayFx => {
            let name = configstring(CS_EFFECT_NAMES + f.parm as u16);
            if !name.is_empty() {
                let angles = f.state.as_ref().map_or([0.0; 3], angles_of);
                out.push((name, on_axes(f.origin, angles), None));
            }
        }
        _ => {}
    }
    out
}

/// A client-side bullet (cod4-effects.md 12): where a player's shot meets the world.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BulletHit {
    /// The shooter's `tag_flash`, or the drawn view's eye for its own shot.
    pub start: Vec3,
    /// Where a tracer and the whizby line start: the `tag_flash`, the view weapon's for the own
    /// shot.
    pub muzzle: Vec3,
    /// The world point the trace stopped at, or the range's end.
    pub end: Vec3,
    pub normal: Vec3,
    /// The struck surface type (`surfaceFlags` bits 20-24).
    pub surf: u32,
    pub hit: bool,
    /// The drawn view's own shot.
    pub own: bool,
    /// The player whose box the first contact is: nothing plays for it here, the server's
    /// `EV_BULLET_HIT` plays the flesh hit (cod4-effects.md 12.2).
    pub body: Option<u32>,
    /// The contacts past the first, in order.
    pub pierced: [Option<Pierce>; PIERCE_MAX],
    /// The entity the first contact is, a player's included: a launched part takes the round's push
    /// (0x48df10, called at 0x455b92).
    pub entity: Option<u32>,
    /// The legs the map's dynamic entities see: the first when it met something (0x455bbe), then
    /// each penetration leg to an entry it plays, a player's included (0x456183).
    pub dyn_legs: [Option<(Vec3, Vec3)>; DYN_LEGS],
}

impl BulletHit {
    /// Another's round on something at `point`, and nothing past it.
    pub fn at(point: Vec3, normal: Vec3, surf: u32) -> BulletHit {
        BulletHit {
            start: point,
            muzzle: point,
            end: point,
            normal,
            surf,
            hit: true,
            own: false,
            body: None,
            pierced: [None; PIERCE_MAX],
            entity: None,
            dyn_legs: [None; DYN_LEGS],
        }
    }
}

/// The first leg and five penetrations.
pub const DYN_LEGS: usize = 6;

/// A contact past the first surface (`iw3mp.exe` 0x455a20..0x4561a6): the far side of what the
/// round passed (an exit, impact flag 4, along the round), or the next surface it entered (along
/// that surface's normal).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pierce {
    pub at: Vec3,
    pub normal: Vec3,
    pub surf: u32,
    pub exit: bool,
    /// [`BulletHit::entity`] of this contact.
    pub entity: Option<u32>,
}

/// Five penetrations, an exit and an entry each.
pub const PIERCE_MAX: usize = 10;

/// `specialty_bulletpenetration` (Deep Impact) in `perks`, and `perk_bulletPenetrationMultiplier`'s
/// default (`iw3mp.exe` 0x40de65, read at 0x455c93).
const PERK_BULLET_PENETRATION: u32 = 0x20;
const PERK_PENETRATION_MULTIPLIER: f32 = 2.0;
/// `bullet_penetrationMinFxDist`'s default (`iw3mp.exe` 0x40b993, read at
/// 0x455e8b): a further contact this close to the last plays nothing.
const PENETRATION_MIN_FX_DIST: f32 = 30.0;
use vcod_common::contents::{SURF_FLESH, SURF_NOPENETRATE, SURF_SKY};

/// `CM_Trace` on model 0 under the mask of 0x4a4301 (cod4-effects.md 2.1).
impl FxWorld for vcod_cod4::collision::ClipMap {
    fn fx_trace(
        &self,
        start: Vec3,
        end: Vec3,
        [mins, maxs]: [Vec3; 2],
    ) -> vcod_common::collision::Trace {
        let t = self.trace_client(start, end, mins, maxs, 0x811);
        let mut out = vcod_common::collision::Trace::clear(start.lerp(end, t.fraction));
        out.fraction = t.fraction;
        out.normal = t.normal;
        (out.startsolid, out.allsolid) = (t.startsolid, t.allsolid);
        out
    }
}

/// What a client-side round meets under 0x2806831. A player is its packed `solid` box, never his
/// hit boxes: `CG_LocationalTraceDObj` (iw3mp.exe 0x459250) hands a DObj only to an entity with no
/// `solid` of type 6, 12 or 14 (cod4-effects.md 12.2).
#[derive(Clone, Copy)]
pub struct ShotWorld<'a> {
    pub clip: &'a vcod_cod4::collision::ClipMap,
    pub solids: &'a [crate::play::cod4_predict::Solid],
}

/// Where one leg of a round stopped and what it met.
#[derive(Clone, Copy, Debug, Default)]
struct Leg {
    hit: bool,
    pos: Vec3,
    normal: Vec3,
    flags: u32,
    startsolid: bool,
    allsolid: bool,
    /// The surface type its depth is read for ([`depth_surface`]).
    depth: usize,
    /// The entity it met, `None` the world.
    entity: Option<u32>,
    /// That entity is a player (the player test): no client-side impact.
    player: bool,
}

/// One leg of a round: the entity it passes and where it runs.
#[derive(Clone, Copy, Debug)]
struct Params {
    ignore: Option<u32>,
    start: Vec3,
    end: Vec3,
    dir: Vec3,
}

/// `BulletTrace` (iw3mp.exe 0x4558e0): a body's contact with no surface
/// flags reads flesh (0x700000, 0x4559c4).
fn leg(w: ShotWorld, bp: &Params, last: usize) -> Leg {
    use crate::play::cod4_predict::SolidKind;
    use vcod_common::contents::cod4::MASK_SHOT;
    let (start, end) = (bp.start, bp.end);
    let mut tr = w.clip.trace(start, end, Vec3::ZERO, Vec3::ZERO, MASK_SHOT);
    w.clip.trace_static_models(start, end, MASK_SHOT, &mut tr);
    let (mut fraction, mut normal, mut flags) = (tr.fraction, tr.normal, tr.surface_flags);
    let (mut startsolid, mut allsolid) = (tr.startsolid, tr.allsolid);
    let (mut entity, mut player) = (None, false);
    for s in w.solids.iter().filter(|s| Some(s.number) != bp.ignore) {
        match &s.kind {
            // Its model's triangles in its frame, a hidden part's skipped (cod4-combat.md 13.1).
            SolidKind::Model { surfs, hidden } => {
                let axis = vcod_common::x87::angles_to_axis(s.angles);
                let local = |p: Vec3| {
                    let d = p - s.origin;
                    Vec3::new(d.dot(axis[0]), d.dot(axis[1]), d.dot(axis[2]))
                };
                let (a, b) = (local(start), local(end));
                let mut c = vcod_common::clipmap::ClipTrace::clear();
                c.fraction = fraction;
                let mut met = false;
                for surf in surfs.iter() {
                    let bone = surf.bone.max(0) as usize;
                    if bone < 128 && hidden[bone / 32] & (0x8000_0000 >> (bone % 32)) != 0 {
                        continue;
                    }
                    met |= vcod_cod4::collision::trace_line(
                        std::slice::from_ref(surf),
                        a,
                        b,
                        MASK_SHOT,
                        &mut c,
                    );
                }
                if met && c.fraction < fraction {
                    let n = c.normal;
                    fraction = c.fraction;
                    normal = axis[0] * n.x + axis[1] * n.y + axis[2] * n.z;
                    flags = c.surface_flags;
                    (startsolid, allsolid) = (false, false);
                    (entity, player) = (Some(s.number), false);
                }
            }
            &SolidKind::Box {
                mins,
                maxs,
                contents,
            } => {
                if contents & MASK_SHOT == 0 {
                    continue;
                }
                let mut c = vcod_common::collision::Trace::clear(end);
                c.fraction = fraction;
                vcod_common::collision::clip_entity_box(
                    &mut c,
                    start,
                    end,
                    Vec3::ZERO,
                    Vec3::ZERO,
                    s.origin + mins,
                    s.origin + maxs,
                    contents,
                    s.number,
                    vcod_common::patch::Arith::Stored,
                );
                if c.fraction < fraction {
                    let body = contents & vcod_cod4::pmove::CONTENTS_BODY != 0;
                    (fraction, normal) = (c.fraction, c.normal);
                    flags = if body { SURF_FLESH } else { 0 };
                    (startsolid, allsolid) = (c.startsolid, c.allsolid);
                    (entity, player) = (Some(s.number), body);
                }
            }
            &SolidKind::Brush(model) => {
                if model >= w.clip.submodels.len() {
                    continue;
                }
                let q = vcod_common::turretpose::angles_quat(s.angles.to_array());
                let local = |p: Vec3| q.inverse() * (p - s.origin);
                let c = w.clip.trace_model(
                    model,
                    local(start),
                    local(end),
                    Vec3::ZERO,
                    Vec3::ZERO,
                    MASK_SHOT,
                );
                if c.fraction < fraction {
                    (fraction, normal, flags) = (c.fraction, q * c.normal, c.surface_flags);
                    (startsolid, allsolid) = (c.startsolid, c.allsolid);
                    (entity, player) = (Some(s.number), false);
                }
            }
        }
    }
    let hit = fraction < 1.0;
    Leg {
        hit,
        pos: start.lerp(end, fraction),
        normal,
        flags,
        startsolid,
        allsolid,
        depth: depth_surface(hit, flags, last),
        entity: entity.filter(|_| hit),
        player: player && hit,
    }
}

/// Where a round past `ignore` stops, the entity it meets and whether that is a player.
pub(crate) fn first_contact(
    w: ShotWorld,
    start: Vec3,
    end: Vec3,
    ignore: Option<u32>,
) -> (Vec3, Option<u32>, bool) {
    let bp = Params {
        ignore,
        start,
        end,
        dir: (end - start).normalize_or_zero(),
    };
    let l = leg(w, &bp, 0);
    (l.pos, l.entity, l.player)
}

/// The surface type in `surfaceFlags` bits 20-24.
fn surface_type(flags: u32) -> u32 {
    (flags >> 20) & 0x1f
}

/// The surface a leg's penetration depth is read for (cod4-combat.md 3.1): none past a miss or on a
/// `SURF_NOPENETRATE` face, the last leg's on an untyped face.
fn depth_surface(hit: bool, flags: u32, last: usize) -> usize {
    if !hit || flags & SURF_NOPENETRATE != 0 {
        return 0;
    }
    match surface_type(flags) as usize {
        0 => last,
        typed => typed,
    }
}

/// `BG_AdvanceTrace` (cod4-effects.md 12.1): where the next leg starts and whether the round grazed
/// the face. Off an entity it starts at the contact; off the world `gap` on over the cosine to the
/// face, at least 0.125.
fn step_past(at: &Leg, face: Vec3, dir: Vec3, gap: f32) -> (Vec3, bool) {
    if at.entity.is_some() {
        return (at.pos, false);
    }
    let cos = -face.dot(dir);
    let grazed = cos < 0.125;
    let cos = if grazed { 0.125 } else { cos };
    (at.pos + dir * (gap / cos), grazed)
}

/// A surface's thickness, the far leg, and whether the trace back stayed in solid (no far face to
/// play).
struct FarSide {
    thick: f32,
    far: Leg,
    buried: bool,
}

/// Traces from `next` (or the round's end) to 0.01 short of `entry`; `None` when it meets no far
/// face and is not buried in solid.
fn far_side(w: ShotWorld, round: &Params, entry: &Leg, next: &Leg) -> Option<FarSide> {
    let back = -round.dir;
    let to = entry.pos - round.dir * 0.01;
    let (from, ignore) = if next.hit {
        (step_past(next, -next.normal, back, 0.01).0, next.entity)
    } else {
        (round.end, entry.entity)
    };
    let tr = Params {
        ignore,
        start: from,
        end: to,
        dir: back,
    };
    let far = leg(w, &tr, next.depth);
    let buried = far.hit && far.allsolid || next.startsolid && far.startsolid;
    if !far.hit && !buried {
        return None;
    }
    let span = if buried {
        to.distance(from)
    } else {
        entry.pos.distance(far.pos)
    };
    Some(FarSide {
        thick: span.max(1.0),
        far,
        buried,
    })
}

/// The contacts a walk plays, a player's left out, and the legs to each entry it plays, a player's
/// kept.
#[derive(Default)]
struct Played {
    list: [Option<Pierce>; PIERCE_MAX],
    len: usize,
    legs: [Option<(Vec3, Vec3)>; DYN_LEGS - 1],
    legs_len: usize,
}

impl Played {
    /// The dynamic entities see the leg from `from` (0x456183, after the entry's hit event).
    fn entry(&mut self, from: Vec3, next: &Leg) {
        if self.legs_len < self.legs.len() {
            self.legs[self.legs_len] = Some((from, next.pos));
            self.legs_len += 1;
        }
        self.add(next, next.pos, next.normal, false);
    }

    fn add(&mut self, l: &Leg, at: Vec3, normal: Vec3, exit: bool) {
        if l.player || self.len == PIERCE_MAX {
            return;
        }
        let surf = surface_type(l.flags);
        self.list[self.len] = Some(Pierce {
            at,
            normal,
            surf,
            exit,
            entity: l.entity,
        });
        self.len += 1;
    }
}

/// What [`penetrate`] played, and the legs to the entries it played.
type Walk = (
    [Option<Pierce>; PIERCE_MAX],
    [Option<(Vec3, Vec3)>; DYN_LEGS - 1],
);

/// The penetration walk past a round's first contact (iw3mp.exe 0x455a20..0x4561a6, cod4-effects.md
/// 12.1) and the legs to the entries it plays.
fn penetrate(w: ShotWorld, wav: &WeaponAv, perks: u32, first: Leg, mut round: Params) -> Walk {
    let mut played = Played::default();
    if first.startsolid || !first.hit {
        return (played.list, played.legs);
    }
    let perk = match perks & PERK_BULLET_PENETRATION {
        0 => 1.0,
        _ => PERK_PENETRATION_MULTIPLIER,
    };
    let depth = |l: &Leg| wav.penetration.get(l.depth).map_or(0.0, |d| d * perk);
    let near = PENETRATION_MIN_FX_DIST * PENETRATION_MIN_FX_DIST;
    let mut share = 1.0f32;
    let mut entry = first;
    for _ in 0..5 {
        let mut room = depth(&entry);
        if room <= 0.0 {
            break;
        }
        let (start, grazed) = step_past(&entry, entry.normal, round.dir, 0.135);
        round.start = start;
        round.ignore = entry.entity;
        if grazed {
            break;
        }
        let next = leg(w, &round, entry.depth);
        match far_side(w, &round, &entry, &next) {
            Some(side) => {
                if side.far.hit {
                    room = room.min(depth(&side.far));
                    if room <= 0.0 {
                        break;
                    }
                }
                share -= side.thick / room;
                if share <= 0.0 {
                    break;
                }
                let spaced = side.far.pos.distance_squared(next.pos) > near;
                if !side.buried && spaced {
                    let into_sky = next.hit && next.flags & SURF_SKY != 0;
                    if !into_sky {
                        played.add(&side.far, side.far.pos, round.dir, true);
                    }
                    if next.hit {
                        played.entry(round.start, &next);
                    }
                }
            }
            None => {
                let spaced = entry.pos.distance_squared(next.pos) > near;
                if next.hit && !next.allsolid && spaced {
                    played.entry(round.start, &next);
                }
            }
        }
        if !next.hit {
            break;
        }
        entry = next;
    }
    (played.list, played.legs)
}

/// The drawn view for [`client_bullets`]: angles in degrees, pitch down, `tag_flash` the view
/// weapon's.
#[derive(Clone, Copy, Debug)]
pub struct OwnView {
    pub client: Option<u32>,
    pub eye: Vec3,
    pub angles: Vec3,
    pub flash: Option<Vec3>,
    pub third_person: bool,
}

/// How a shot's rounds leave the gun (cod4-effects.md 12.2): the first round's spread seed (the
/// next round's one more), the spread in degrees, the rounds and their range.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Aim {
    pub seed: i32,
    pub spread: f32,
    pub shots: i32,
    pub range: f32,
    /// An own shot's eye and gun pitch and yaw, the server's for the cmd that fired; `None` leaves
    /// the view's.
    pub from: Option<crate::play::cod4_predict::ShotAim>,
    /// Another's origin and angles as the event lerps them (0x4375f6); `None` when his body starts
    /// over at the event's snapshot, which plays him no event in 1.7 (0x44d343).
    pub body: Option<(Vec3, Vec3)>,
}

/// The shooters' `tag_flash` as the last frame's anims left it, which another's round leaves from:
/// 1.7 plays an event before the frame steps them (0x4a4be0; cod4-effects.md 12.2.1).
#[derive(Default)]
pub struct LastFlash {
    /// A player's, in his body's frame.
    bodies: HashMap<u32, Vec3>,
    /// A mounted gun's, in the world.
    pub guns: HashMap<u32, (Vec3, Quat)>,
}

impl LastFlash {
    /// The shooters' of `fired`, `tags` the guns'. Runs before the frame poses anything.
    pub fn of(
        fired: &[Fired],
        players: &mut Cod4Players,
        src: Option<&BodySource>,
        tags: &HashMap<u32, WeaponTags>,
    ) -> LastFlash {
        let mut out = LastFlash::default();
        let shots = fired.iter().filter(|f| f.event.is_shot());
        for n in shots.filter_map(|f| f.entity) {
            let body = src.and_then(|src| players.flash_in_body(src, n));
            out.bodies.extend(body.map(|at| (n, at)));
            out.guns
                .extend(tags.get(&n).and_then(|t| Some((n, t.flash?))));
        }
        out
    }
}

impl Aim {
    /// No spread: one round straight along the view.
    pub const STRAIGHT: Aim = Aim {
        seed: 0,
        spread: 0.0,
        shots: 1,
        range: BULLET_RANGE,
        from: None,
        body: None,
    };

    /// The drawn view's own shot (iw3mp.exe 0x456659..0x4566cc, cod4-effects.md 12.2). `seed` is
    /// the time of the cmd that fired, the predicted `commandTime` (0x456ca2), `steady_aim` the
    /// client's own `perk_weapSpreadMultiplier`.
    pub fn own(
        ps: &vcod_cod4::pmove::PlayerState,
        def: &vcod_cod4::pmove::weapon::WeaponDef,
        last_scale: f32,
        seed: i32,
        steady_aim: f32,
    ) -> Aim {
        use vcod_cod4::bullet::{shots_and_range, spread_amount, spread_for_weapon};
        let spread = spread_amount(
            def,
            spread_for_weapon(ps, def, steady_aim),
            last_scale / 255.0,
            ps.weapon_pos_frac == 1.0,
        );
        let (shots, range) = shots_and_range(def);
        Aim {
            seed,
            spread,
            shots,
            range,
            from: None,
            body: None,
        }
    }

    /// Another's shot (0x456854..0x456949, cod4-effects.md 12.2): the hip ends of the stance his
    /// legs anim reads (0x456250), by his speed over 255, `adsSpread` near when it is a walk
    /// (0x456200). `seed` is our own `commandTime`.
    pub fn other(
        def: &vcod_cod4::pmove::weapon::WeaponDef,
        legs: vcod_cod4::pmove::anim::LegsPose,
        speed: f32,
        seed: i32,
    ) -> Aim {
        let ends = if legs.prone {
            (def.hip_spread_prone_min, def.hip_spread_prone_max)
        } else if legs.crouched {
            (def.hip_spread_ducked_min, def.hip_spread_ducked_max)
        } else {
            (def.hip_spread_stand_min, def.hip_spread_stand_max)
        };
        let scale = speed.min(255.0) / 255.0;
        let (shots, range) = vcod_cod4::bullet::shots_and_range(def);
        Aim {
            seed,
            spread: vcod_cod4::bullet::spread_amount(def, ends, scale, legs.sighted),
            shots,
            range,
            from: None,
            body: None,
        }
    }

    /// A turret's shot (`eType` 11, iw3mp.exe 0x456a12..0x456a4e): its weapon's `playerSpread` at
    /// both ends. `seed` is our own `commandTime`, not the server's `level.time`.
    pub fn turret(def: &vcod_cod4::pmove::weapon::WeaponDef, seed: i32) -> Aim {
        let (shots, range) = vcod_cod4::bullet::shots_and_range(def);
        Aim {
            seed,
            spread: def.player_spread,
            shots,
            range,
            from: None,
            body: None,
        }
    }
}

/// `DrawBulletImpacts`' rounds for a fire event (iw3mp.exe 0x456620, cod4-effects.md 12.2),
/// straight without an [`Aim`]. Empty for a weapon firing no bullets (`impactType` 1 to 4) or a
/// body not posed, as retail draws nothing without the tag.
pub fn client_bullets(
    f: &Fired,
    weapons: &[String],
    defs: &HashMap<String, WeaponAv>,
    flash: &LastFlash,
    own: Option<&OwnView>,
    world: ShotWorld,
) -> Vec<BulletHit> {
    if !f.event.is_shot() {
        return Vec::new();
    }
    let Some(w) = crate::play::cod4::weapon_name(weapons, f.weapon).and_then(|w| defs.get(w))
    else {
        return Vec::new();
    };
    if !(1..=4).contains(&w.impact_type) {
        return Vec::new();
    }
    // A mounted gun's round leaves its `tag_flash` along the tag
    // (`DrawBulletImpacts`' `ET_MG42` arm), manned by us or not.
    let gun = f
        .state
        .as_ref()
        .is_some_and(|e| e.etype() == crate::play::cod4::ET_MG42);
    let mine = own.filter(|v| !gun && (f.entity.is_none() || f.entity == v.client));
    let shooter = match mine {
        Some(v) => v.client,
        None => f.entity,
    };
    let (start, axis, muzzle) = match mine {
        Some(v) => {
            let (start, axis) = match f.aim.and_then(|a| a.from) {
                Some(a) => (
                    a.eye,
                    vcod_common::x87::angle_vectors(Vec3::new(a.gun[0], a.gun[1], v.angles.z)),
                ),
                None => (v.eye, vcod_common::x87::angle_vectors(v.angles)),
            };
            (start, axis, own_muzzle(v, start, axis[0]))
        }
        None if gun => {
            let Some(&(pos, q)) = f.entity.and_then(|n| flash.guns.get(&n)) else {
                return Vec::new();
            };
            (pos, axis_of(q), pos)
        }
        None => {
            let Some(e) = f.state.as_ref() else {
                return Vec::new();
            };
            if e.etype() != crate::play::cod4::ET_PLAYER {
                return Vec::new();
            }
            let (Some(&at), Some((origin, angles))) = (
                f.entity.and_then(|n| flash.bodies.get(&n)),
                f.aim.and_then(|a| a.body),
            ) else {
                return Vec::new();
            };
            let start = origin + Quat::from_rotation_z(angles.y.to_radians()) * at;
            (start, vcod_common::x87::angle_vectors(angles), start)
        }
    };
    let aim = f.aim.unwrap_or(Aim::STRAIGHT);
    (0..aim.shots.max(1))
        .map(|shot| {
            let end =
                vcod_cod4::bullet::bullet_end(aim.seed + shot, aim.spread, start, &axis, aim.range);
            let bp = Params {
                ignore: shooter,
                start,
                end,
                dir: (end - start).normalize_or_zero(),
            };
            let first = leg(world, &bp, 0);
            let (pierced, legs) = penetrate(world, w, f.perks, first, bp);
            let mut dyn_legs = [None; DYN_LEGS];
            if first.hit {
                dyn_legs[0] = Some((start, first.pos));
                dyn_legs[1..].copy_from_slice(&legs);
            }
            BulletHit {
                start,
                muzzle,
                end: first.pos,
                normal: first.normal,
                surf: surface_type(first.flags),
                hit: first.hit,
                own: mine.is_some(),
                body: first.entity.filter(|_| first.player),
                pierced,
                entity: first.entity,
                dyn_legs,
            }
        })
        .collect()
}

/// Per fired event its client-side rounds, none under `sv_clientSideBullets` 0 (0x457cec), and its
/// [`ServerRound`], the shooter looked up in `entities`, the snapshot's.
pub fn frame_rounds(
    fired: &[Fired],
    weapons: &[String],
    defs: &HashMap<String, WeaponAv>,
    tags: &HashMap<u32, WeaponTags>,
    flash: &LastFlash,
    own: Option<&OwnView>,
    world: ShotWorld,
    client_side: bool,
    entities: &[vcod_cod4::net::delta::EntityState],
) -> (Vec<Vec<BulletHit>>, Vec<Option<ServerRound>>) {
    fired
        .iter()
        .map(|f| {
            let hits = if client_side {
                client_bullets(f, weapons, defs, flash, own, world)
            } else {
                Vec::new()
            };
            let shooter = |n: u32| entities.iter().find(|e| e.number() == n);
            (hits, server_round(f, tags, own, client_side, &shooter))
        })
        .unzip()
}

/// `sv_clientSideBullets`: a systeminfo without it reads 1, `iw3mp.exe`'s own default (0x5300d7,
/// 0x530102; cod4-effects.md 12.4).
pub fn client_side_bullets(systeminfo: Option<&str>) -> bool {
    systeminfo.is_none_or(|v| vcod_common::text::atoi(v) != 0)
}

/// The round a server's bullet hit event carries (0x436a0f, 0x436a62; the trajectory arm at
/// 0x458790, 0x458cf0), whatever `sv_clientSideBullets` says (cod4-effects.md 12.4).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ServerRound {
    /// `otherEntityNum`.
    pub shooter: u32,
    /// 0x4585f0: the shooter's `tag_flash`, the drawn eye for the drawn view's own client.
    pub muzzle: Vec3,
    /// The event's origin.
    pub end: Vec3,
    /// What the dynamic entities and a launched part see under `sv_clientSideBullets` 0 (0x4587de,
    /// 0x458d93): from `lerp.u` words 0 to 2, which 1.7's server never sets. `None` under 1 and for
    /// an exit (`un1` bit 4, 0x4587d7).
    pub leg: Option<(Vec3, Vec3)>,
}

/// `None` when `fired` is no bullet hit event. A shooter with no posed body (0x45864e) gets
/// nothing, the tracer, whizby and pushes included (0x4587ac); one without a `tag_flash` starts at
/// [`muzzle_of`].
pub fn server_round<'a>(
    f: &Fired,
    tags: &HashMap<u32, WeaponTags>,
    own: Option<&OwnView>,
    client_side: bool,
    shooter_state: &dyn Fn(u32) -> Option<&'a vcod_cod4::net::delta::EntityState>,
) -> Option<ServerRound> {
    let exit_flag = match f.event {
        Event::BulletHit => 4,
        Event::BulletHitClientSmall | Event::BulletHitClientLarge => 0,
        _ => return None,
    };
    let e = f.state.as_ref()?;
    let shooter = e.0[es_word!(ET_EVENTS, "otherEntityNum")];
    let muzzle = match own.filter(|v| v.client == Some(shooter)) {
        Some(v) => v.eye,
        None => match tags.get(&shooter)?.flash {
            Some((at, _)) => at,
            None => muzzle_of(shooter, shooter_state(shooter)?),
        },
    };
    let start = Vec3::from(es_word!(ET_EVENTS, 3 "lerp.u.anonymous.data").map(|w| ent_f32(e, w)));
    let leg = (!client_side && e.0[es_word!(ET_EVENTS, "un1")] & exit_flag == 0)
        .then_some((start, f.origin));
    Some(ServerRound {
        shooter,
        muzzle,
        end: f.origin,
        leg,
    })
}

/// 0x45867f..0x458704: the state's `lerp.pos.trBase`, a client's raised by stance, 11 prone, 40
/// crouched, else 60 (the doubles at 0x70b370, 0x70b380, 0x70b2f8).
fn muzzle_of(n: u32, e: &vcod_cod4::net::delta::EntityState) -> Vec3 {
    let at = crate::play::cod4::origin_of(e);
    if n >= 64 {
        return at;
    }
    let flags = e.0[es_word!(ET_GENERAL, "lerp.eFlags")];
    let up = if flags & 0x8 != 0 {
        11.0
    } else if flags & 0x4 != 0 {
        40.0
    } else {
        60.0
    };
    Vec3::new(at.x, at.y, (f64::from(at.z) + up) as f32)
}

/// 0x48e060: a trace over the leg past the shooter, under the bullet mask; a launched part there
/// takes the push (0x48df10).
pub fn server_round_entity(world: ShotWorld, r: &ServerRound) -> Option<(u32, BulletHit)> {
    let (start, end) = r.leg?;
    let bp = Params {
        ignore: Some(r.shooter),
        start,
        end,
        dir: (end - start).normalize_or_zero(),
    };
    let l = leg(world, &bp, 0);
    let hit = BulletHit {
        start,
        muzzle: start,
        hit: l.hit,
        entity: l.entity,
        ..BulletHit::at(l.pos, l.normal, surface_type(l.flags))
    };
    Some((l.entity?, hit))
}

/// Where the own shot's tracer starts (0x456743..0x4567eb): the view weapon's `tag_flash`, or in
/// third person 30 along the way from the eye (0x70b438, cod4-effects.md 12.3).
fn own_muzzle(v: &OwnView, start: Vec3, forward: Vec3) -> Vec3 {
    if v.third_person {
        let k = |s: f32, d: f32| (f64::from(d) * 30.0 + f64::from(s)) as f32;
        return Vec3::new(
            k(start.x, forward.x),
            k(start.y, forward.y),
            k(start.z, forward.z),
        );
    }
    v.flash.unwrap_or(start)
}

/// `cg_firstPersonTracerChance` and `cg_tracerchance` (iw3mp.exe 0x43c4f1, 0x43c99d).
const FIRST_PERSON_TRACER_CHANCE: f32 = 0.5;
const TRACER_CHANCE: f32 = 0.2;

/// A single bullet's range (`DrawBulletImpacts`).
const BULLET_RANGE: f32 = 8192.0;

impl Cod4Effects {
    /// Own shot: one roll for all its rounds (0x4567f2..0x456816). Another's: one per contact
    /// (0x458720), none for a miss or a body (cod4-effects.md 12.2). Returns the number spawned.
    pub(crate) fn tracers(
        &mut self,
        fx: &mut FxSystem,
        hits: &[BulletHit],
        now: f64,
        frame_ms: i32,
    ) -> usize {
        let own = hits.first().is_some_and(|h| h.own);
        if own && self.roll() >= FIRST_PERSON_TRACER_CHANCE {
            return 0;
        }
        let mut spawned = 0;
        for hit in hits {
            let ends: Vec<Vec3> = if own {
                vec![hit.end]
            } else {
                let first = (hit.hit && hit.body.is_none()).then_some(hit.end);
                first
                    .into_iter()
                    .chain(hit.pierced.iter().flatten().map(|p| p.at))
                    .collect()
            };
            for end in ends {
                if !own && self.roll() >= TRACER_CHANCE {
                    continue;
                }
                self.spawn_tracer(fx, (hit.muzzle, end), now, frame_ms);
                spawned += 1;
            }
        }
        spawned
    }

    /// 0x458720: none for the drawn view's own client (0x45873b..0x458747) or the gun we man
    /// (0x458749..0x458758), else `cg_tracerchance`'s roll.
    pub(crate) fn server_tracer(
        &mut self,
        fx: &mut FxSystem,
        r: &ServerRound,
        own: bool,
        now: f64,
        frame_ms: i32,
    ) {
        if own || self.roll() >= TRACER_CHANCE {
            return;
        }
        self.spawn_tracer(fx, (r.muzzle, r.end), now, frame_ms);
    }

    /// Back-dated half a draw of the frame's ms (0x458110).
    fn spawn_tracer(
        &mut self,
        fx: &mut FxSystem,
        (from, to): (Vec3, Vec3),
        now: f64,
        frame_ms: i32,
    ) {
        let back = if frame_ms > 0 {
            (self.rand.next() % frame_ms as u32) as i32 / 2
        } else {
            0
        };
        fx.spawn_local_tracer(crate::fx::cod2_tracer::COD4, from, to, now, back);
        self.tracers += 1;
    }

    /// `rand() / 32768`.
    fn roll(&mut self) -> f32 {
        self.rand.unit()
    }

    /// 0x458810: a bullet's impact is turned about the normal by chance.
    fn rolled(&mut self, at: SpawnAt) -> SpawnAt {
        let SpawnAt::Directed { pos, dir } = at else {
            return at;
        };
        let side = Vec3::new(-dir.z, dir.x, -dir.y);
        let side = (side - dir * side.dot(dir)).normalize();
        let left = glam::Quat::from_axis_angle(dir, self.roll() * std::f32::consts::TAU) * side;
        let axis = [dir, left, dir.cross(left)];
        SpawnAt::Oriented { pos, axis }
    }

    /// `CG_BulletHitEvent`'s effects for a client-side bullet that met the world, along the surface
    /// normal.
    pub(crate) fn bullet_plays(
        &mut self,
        f: &Fired,
        weapons: &[String],
        hit: &BulletHit,
    ) -> Vec<Play> {
        let w = crate::play::cod4::weapon_name(weapons, f.weapon).and_then(|w| self.weapons.get(w));
        let Some(impact_type) = w.filter(|_| hit.hit).map(|w| w.impact_type) else {
            return Vec::new();
        };
        // The first contact, then the penetration's exits (impact flag 4)
        // and entries.
        let first = hit
            .body
            .is_none()
            .then_some((hit.end, hit.normal, hit.surf, 0, hit.entity));
        let contacts = first.into_iter().chain(
            hit.pierced
                .iter()
                .flatten()
                .map(|p| (p.at, p.normal, p.surf, if p.exit { 4 } else { 0 }, p.entity)),
        );
        let mut out = Vec::new();
        for (at, normal, surf, flags, struck) in contacts {
            let Some(name) = impact_effect(&self.impacts, impact_type, surf, flags) else {
                continue;
            };
            let at = directed(at, normal);
            if let Some(play) = self.play_named(&name, at, None) {
                out.push(Play {
                    at: self.rolled(at),
                    struck,
                    ..play
                });
            }
        }
        out
    }
}

/// The lights 1.7 draws of a frame's (0x60b620, 0x634db0; cod4-world.md 3.7): those with a part of
/// their sphere in the view, past `limit` the ones nearest to `eye` by their own radius.
pub fn drawn_lights(
    mut lights: Vec<FxLight>,
    eye: Vec3,
    view_proj: glam::Mat4,
    limit: usize,
) -> Vec<FxLight> {
    let view = Frustum::from_view_proj(view_proj);
    lights.retain(|l| {
        let p = Vec3::from(l.pos);
        l.radius > 0.0 && view.planes.iter().all(|(n, d)| n.dot(p) + d >= -l.radius)
    });
    let radii = |l: &FxLight| Vec3::from(l.pos).distance(eye) / l.radius;
    lights.sort_by(|a, b| radii(a).total_cmp(&radii(b)));
    lights.truncate(limit);
    lights
}

/// `CG_StartShakeCamera`: `lerp.u.earthquake` is float scale, float radius, int duration ms
/// (cod4-effects.md 7).
pub fn earthquake(f: &Fired) -> Option<crate::play::quake::Quake> {
    if f.event != Event::Earthquake {
        return None;
    }
    let e = f.state.as_ref()?;
    Some(crate::play::quake::Quake {
        start_ms: 0,
        scale: ent_f32(e, es_word!(ET_EVENTS, "lerp.u.anonymous.data[0]")),
        radius: ent_f32(e, es_word!(ET_EVENTS, "lerp.u.anonymous.data[1]")),
        duration_ms: e.0[es_word!(ET_EVENTS, "lerp.u.anonymous.data[2]")] as i32 as f32,
        origin: f.origin,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use vcod_common::fguard;

    #[test]
    fn a_far_explosion_keeps_its_light_beside_near_sparks() {
        let view = crate::camera::view_proj_from(Vec3::ZERO, 0.0, 0.0, 0.0, 80.0, 4.0 / 3.0);
        let light = |x: f32, radius: f32| FxLight {
            pos: [x, 0.0, 0.0],
            radius,
            rgb: [1.0; 3],
        };
        let kept = |lights: Vec<FxLight>, limit: usize| -> Vec<(f32, f32)> {
            let l = drawn_lights(lights, Vec3::ZERO, view, limit);
            l.iter().map(|l| (l.pos[0], l.radius)).collect()
        };
        let frame = || {
            vec![
                light(-300.0, 200.0),
                light(100.0, 35.0),
                light(150.0, 35.0),
                light(-50.0, 200.0),
                light(200.0, 0.0),
                light(1500.0, 1750.0),
            ]
        };
        let (behind, helicopter) = ((-50.0, 200.0), (1500.0, 1750.0));
        assert_eq!(kept(frame(), 2), [behind, helicopter]);
        let sparks = [(100.0, 35.0), (150.0, 35.0)];
        assert_eq!(kept(frame(), 4), [behind, helicopter, sparks[0], sparks[1]]);
        assert_eq!(kept(frame(), 0), []);
    }

    /// Through mp_crash's walls and two boxes (a player's and a solid's), with and without Deep
    /// Impact (cod4-effects.md 12.1).
    #[test]
    fn the_penetration_walk_holds_on_mp_crash() {
        use crate::play::cod4_predict::{Solid, SolidKind};
        let Some(world) = crate::play::cod4::live::crash_world() else {
            return;
        };
        let solids = [
            Solid {
                number: 3,
                origin: Vec3::new(207.0, 2380.0, 296.0),
                angles: Vec3::ZERO,
                kind: SolidKind::Box {
                    mins: Vec3::new(-15.0, -15.0, 0.0),
                    maxs: Vec3::new(15.0, 15.0, 70.0),
                    contents: vcod_cod4::pmove::CONTENTS_BODY,
                },
            },
            Solid {
                number: 40,
                origin: Vec3::new(260.0, 2200.0, 300.0),
                angles: Vec3::ZERO,
                kind: SolidKind::Box {
                    mins: Vec3::splat(-20.0),
                    maxs: Vec3::splat(20.0),
                    contents: 1,
                },
            },
        ];
        let w = ShotWorld {
            clip: &world.clip,
            solids: &solids,
        };
        let mut wav = WeaponAv::default();
        for (s, d) in wav.penetration.iter_mut().enumerate().skip(1) {
            *d = ((s * 37) % 60) as f32;
        }
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        let mut eat = |x: u32| {
            for b in x.to_le_bytes() {
                hash = (hash ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
            }
        };
        let (mut dump, mut contacts, mut entry_legs) = (String::new(), 0, 0);
        let eyes = [
            Vec3::new(207.0, 2250.0, 356.0),
            Vec3::new(207.0, 2380.0, 356.0),
            Vec3::new(0.0, 0.0, 100.0),
            Vec3::new(-300.0, 1200.0, 200.0),
        ];
        for eye in eyes {
            for yaw in (0..360).step_by(10) {
                for pitch in [-20.0f32, -5.0, 0.0, 7.5, 30.0] {
                    for perks in [0, PERK_BULLET_PENETRATION] {
                        let axis =
                            vcod_common::x87::angle_vectors(Vec3::new(pitch, yaw as f32, 0.0));
                        let end = eye + axis[0] * 8192.0;
                        let bp = Params {
                            ignore: Some(0),
                            start: eye,
                            end,
                            dir: (end - eye).normalize_or_zero(),
                        };
                        let first = leg(w, &bp, 0);
                        let (walk, legs) = penetrate(w, &wav, perks, first, bp);
                        // Each entry played has its leg, ending on it.
                        let ends: Vec<Vec3> = legs.iter().flatten().map(|l| l.1).collect();
                        for p in walk.iter().flatten().filter(|p| !p.exit) {
                            assert!(ends.contains(&p.at), "{eye} {yaw} {pitch}: {p:?}");
                        }
                        entry_legs += ends.len();
                        for p in walk.iter().flatten() {
                            contacts += 1;
                            dump += &format!("{eye} {yaw} {pitch} {perks} {p:?}\n");
                            p.at.to_array()
                                .into_iter()
                                .chain(p.normal.to_array())
                                .for_each(|x| eat(x.to_bits()));
                            eat(p.surf);
                            eat(u32::from(p.exit));
                        }
                    }
                }
            }
        }
        if let Some(path) = std::env::var_os("PIERCE_PIN_DUMP") {
            std::fs::write(path, dump).unwrap();
        }
        assert_eq!(
            (contacts, hash),
            (301, 0x4e97_3932_7d86_83bc),
            "{contacts} {hash:#x}"
        );
        println!("{entry_legs} penetration legs the dynamic entities see");
        assert!(entry_legs > 0);
    }
    use vcod_cod4::walk::{Keep, walk_file};

    /// cod4-effects.md 12.2.
    #[test]
    fn tracers_roll_once_a_shot_and_on_each_contact_of_anothers() {
        let mut e = Cod4Effects::new(&[], Arc::new(HashMap::new()), "");
        let mut fx = FxSystem::new();
        let round = BulletHit {
            start: Vec3::ZERO,
            muzzle: Vec3::ZERO,
            own: true,
            ..BulletHit::at(Vec3::X * 100.0, -Vec3::X, 1)
        };
        let pellets = [round; 8];
        let drawn: Vec<usize> = (0..20)
            .map(|_| e.tracers(&mut fx, &pellets, 0.0, 16))
            .collect();
        assert!(drawn.iter().all(|&n| n == 0 || n == 8), "{drawn:?}");
        assert!(drawn.contains(&0) && drawn.contains(&8), "{drawn:?}");
        let theirs = BulletHit {
            own: false,
            ..round
        };
        let miss = BulletHit {
            hit: false,
            ..theirs
        };
        let body = BulletHit {
            body: Some(3),
            ..theirs
        };
        for _ in 0..50 {
            assert_eq!(e.tracers(&mut fx, &[miss, body], 0.0, 16), 0);
        }
        let mut pierced = theirs;
        pierced.pierced[0] = Some(Pierce {
            at: Vec3::X * 108.0,
            normal: Vec3::X,
            surf: 1,
            exit: true,
            entity: None,
        });
        let most = (0..200)
            .map(|_| e.tracers(&mut fx, &[pierced], 0.0, 16))
            .max();
        assert_eq!(most, Some(2), "one roll a contact");
    }

    /// iw3mp.exe 0x458ad9.
    #[test]
    fn cg_blood_off_plays_the_no_blood_flesh_hit() {
        let mut t = ImpactTable {
            nonflesh: vec![vec![Some("impacts/small_concrete".into()); 8]],
            flesh: vec![vec![Some("impacts/flesh_hit".into()); 4]],
            no_blood: false,
        };
        assert_eq!(
            impact_effect(&t, 1, 7, 0).as_deref(),
            Some("impacts/flesh_hit")
        );
        t.no_blood = true;
        assert_eq!(impact_effect(&t, 1, 7, 0).as_deref(), Some(FLESH_NOBLOOD));
        assert_eq!(
            impact_effect(&t, 1, 3, 0).as_deref(),
            Some("impacts/small_concrete")
        );
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let z = install.zone("english", "common_mp");
        let a = walk_file(&z, Keep::None).unwrap().assets;
        assert!(a.fx.iter().any(|f| f.name == FLESH_NOBLOOD));
    }

    /// `common_mp`'s effects as the fx system holds them, and the walked zone.
    fn common_fx() -> Option<(FxSystem, Arc<Assets>)> {
        let (fx, _, a) = common_effects()?;
        Some((fx, a))
    }

    pub(crate) fn common_effects() -> Option<(FxSystem, Cod4Effects, Arc<Assets>)> {
        let install = vcod_cod4::testing::cod4_install()?;
        let z = install.zone("english", "common_mp");
        let a = walk_file(&z, Keep::All).unwrap().assets;
        let mut e = Cod4Effects::new(&[&a], Arc::new(HashMap::new()), "");
        let mut fx = FxSystem::new();
        for (k, v) in e.take_effects().unwrap() {
            fx.insert(&k, v);
        }
        Some((fx, e, a))
    }

    /// Every element `fx` spawns, a looping one once.
    fn elements(a: &Assets, fx: &Fx) -> Effect {
        let p = parts(a, fx);
        let loops = p.loops.into_iter().flat_map(|(e, _)| e.emitters);
        let emitters = p.one_shot.emitters.into_iter().chain(loops).collect();
        Effect { emitters }
    }

    /// `impacts/large_brick`'s one-shot model emits `impacts/brickimpact_em2` (`emitDist` 4,
    /// variance 1 + 0..11); the hit itself spawns no emission copies (cod4-effects.md 15).
    #[test]
    fn brick_hit_chunks_emit_their_dust_along_their_flight() {
        let Some((mut fx, a)) = common_fx() else {
            return;
        };
        let hit =
            a.fx.iter()
                .find(|f| f.name == "impacts/large_brick")
                .unwrap();
        let p = parts(&a, hit);
        assert!(p.gaps.is_empty(), "{:?}", p.gaps);
        let all = elements(&a, hit).emitters;
        let em = all
            .iter()
            .find(|e| e.cod4_emit.is_some())
            .expect("an emitting element");
        let c = em.cod4_emit.unwrap();
        assert_eq!(
            (c.dist.a, c.dist.b, c.variance_base, c.variance_amp),
            (4.0, 4.0, 1.0, 11.0)
        );
        assert_eq!(em.emit_fx, [key("impacts/brickimpact_em2").into()]);
        // One emitter an element: the copies stay out.
        assert_eq!(all.len(), hit.looping as usize + hit.one_shot as usize);
        let fs = vcod_common::pk3::Pk3Fs::empty();
        let at = SpawnAt::Directed {
            pos: Vec3::ZERO,
            dir: Vec3::X,
        };
        fx.play(&fs, &sim::Play::at(&key("impacts/large_brick"), at), 0.0);
        for i in 1..=60 {
            let now = f64::from(i) / 60.0;
            fx.step(1.0 / 60.0, now, None);
            fx.spawn_chained(&fs, now);
        }
        let dust = key("impacts/brickimpact_em2");
        let emits = fx.chained.iter().filter(|p| ***p == *dust).count();
        println!("{emits} dust plays");
        assert!(emits > 0, "the chunks emitted nothing");
    }

    /// One stock element a row, 20 units over mp_crash's ground (0x4a42e0, cod4-effects.md 2.1).
    #[test]
    fn only_a_colliding_element_that_dies_on_touch_ends_at_the_floor() {
        let Some((_, a)) = common_fx() else {
            return;
        };
        let world = crate::play::cod4::live::crash_world().unwrap();
        let sky = Vec3::new(0.0, 0.0, 1000.0);
        let floor = world
            .clip
            .fx_trace(sky, sky - Vec3::Z * 4000.0, [Vec3::ZERO; 2])
            .endpos
            .z;
        for (name, index, flags, frames, ends, falls_through) in [
            (
                "explosions/small_vehicle_explosion",
                0,
                0x300,
                69,
                true,
                false,
            ),
            ("impacts/small_gravel", 1, 0x100, 69, false, false),
            (
                "explosions/grenadeexp_concrete_1",
                7,
                0x200,
                90,
                false,
                true,
            ),
            // It names an impact effect all the same.
            (
                "shellejects/pistol_view_blurred02",
                1,
                0x200,
                69,
                false,
                true,
            ),
        ] {
            let def = a.fx.iter().find(|f| f.name == name).unwrap();
            let (role, e) = roles(def).nth(index).unwrap();
            let d = ElemDef::of(e);
            assert_eq!(d.flags & 0x300, flags, "{name}");
            let Converted::Primitive(p, grid) = primitive(&a, def, role, &d, index) else {
                panic!("{name} not converted");
            };
            let effect = Effect {
                emitters: vec![emitter(&a, *p, grid, &d, e, 0)],
            };
            let mut fx = FxSystem::new();
            let at = SpawnAt::Directed {
                pos: Vec3::new(sky.x, sky.y, floor + 20.0),
                dir: Vec3::Z,
            };
            let fs = vcod_common::pk3::Pk3Fs::empty();
            fx.insert("fx/test.efx", effect);
            fx.play(&fs, &sim::Play::at("fx/test.efx", at), 0.0);
            let (mut lowest, mut last) = (f32::MAX, 0);
            for i in 1..=frames {
                let now = f64::from(i) / 60.0;
                fx.step(1.0 / 60.0, now, Some(&*world.clip));
                last = fx.counts().0;
                let quads = fx.build_quads(sky, Vec3::X, Vec3::Y, now);
                let sprites = quads.iter().map(|q| (q.verts[0][2] + q.verts[2][2]) / 2.0);
                let models = fx.models(now);
                let z = sprites.chain(models.iter().map(|m| m.origin.z));
                lowest = z.fold(lowest, f32::min);
            }
            println!("{name}: {last} left, lowest {}", lowest - floor);
            assert_eq!(last == 0, ends, "{name}: ended");
            assert_eq!(lowest < floor - 5.0, falls_through, "{name}: fell through");
            fx.spawn_chained(&vcod_common::pk3::Pk3Fs::empty(), f64::from(frames) / 60.0);
            let impact = fx
                .chained
                .contains(&key("fire/firelp_small_pm_spawner").into());
            assert_eq!(impact, ends, "{name}: impact effect");
        }
    }

    /// `smoke/smoke_geotrail_rpg` (cod4-effects.md 16): `splitDist` 100, `repeatDist` 128, over two
    /// crossed cuts and two diagonal ones, on a tag flying 1003 units a second.
    #[test]
    fn rpg_trail_drops_a_section_every_split_distance_on_its_tag() {
        let Some((mut fx, a)) = common_fx() else {
            return;
        };
        let rpg =
            a.fx.iter()
                .find(|f| f.name == "smoke/smoke_geotrail_rpg")
                .unwrap();
        assert!(parts(&a, rpg).gaps.is_empty());
        let fs = vcod_common::pk3::Pk3Fs::empty();
        let bolt = TagBolt {
            entity: 300,
            slot: 0,
        };
        let pose = |x: f32| TagPose {
            origin: Vec3::new(x, 0.0, 100.0),
            axis: [Vec3::X, Vec3::Y, Vec3::Z],
        };
        fx.set_tag_bolts(&HashMap::from([(bolt, pose(0.0))]));
        let trail_key = one_shot_key(&key("smoke/smoke_geotrail_rpg"));
        fx.play(
            &fs,
            &sim::Play::new(&trail_key, On::Tag(bolt, pose(0.0))),
            0.0,
        );
        let trail = |fx: &FxSystem, now: f64| -> Vec<crate::fx::sim::FxQuad> {
            fx.build_quads(Vec3::new(500.0, -500.0, 100.0), Vec3::X, Vec3::Z, now)
                .into_iter()
                .filter(|q| q.shader.contains("smoke_trail02"))
                .collect()
        };
        for i in 1..=60 {
            let now = f64::from(i) / 60.0;
            fx.set_tag_bolts(&HashMap::from([(bolt, pose(1003.0 * now as f32))]));
            fx.step(1.0 / 60.0, now, None);
        }
        let q = trail(&fx, 1.0);
        // Two cuts at the start, then one at 100, .. 1000: eleven segments.
        assert_eq!(q.len(), 8 * 11, "{}", q.len());
        // The quads come sorted back to front: the cuts' `u`s, in order.
        let mut us: Vec<f32> = q.iter().flat_map(|q| q.uvs.map(|uv| uv[0])).collect();
        us.sort_by(f32::total_cmp);
        us.dedup_by(|a, b| (*a - *b).abs() < 1e-4);
        assert_eq!(us.len(), 11, "{us:?}");
        for w in us.windows(2) {
            assert!((w[1] - w[0] - 100.0 / 128.0).abs() < 1e-3, "{us:?}");
        }
        // Every point within the trail's size of the line it flew.
        let reach = q
            .iter()
            .flat_map(|q| q.verts)
            .map(|v| Vec3::from(v).truncate().y.abs().max((v[2] - 100.0).abs()))
            .fold(0.0f32, f32::max);
        println!("cuts reach {reach} off the line");
        assert!(reach > 0.0);
        // `gfx_smoke_trail02_godray` is an `effect_falloff` set: from the side at the trail's
        // height the flat cut is edge-on, the upright one face-on.
        let alphas: Vec<f32> = q.iter().flat_map(|q| q.rgba.map(|c| c[3])).collect();
        assert!(alphas.contains(&0.0), "{alphas:?}");
        assert!(alphas.iter().any(|&a| a > 0.1), "{alphas:?}");
        fx.set_tag_bolts(&HashMap::new());
        fx.step(1.0 / 60.0, 1.02, None);
        assert!(!trail(&fx, 1.02).is_empty(), "the sections live on");
        fx.step(1.0 / 60.0, 9.5, None);
        assert!(trail(&fx, 9.5).is_empty(), "the sections never went");
    }

    /// cod4-effects.md 4, 6, 17: the colour keys are `D3DCOLOR` bytes, the amplitude's colour the
    /// random end.
    #[test]
    fn the_grenade_explode_draws_the_zones_colours_and_its_haze() {
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let z = install.zone("english", "common_mp");
        let a = walk_file(&z, Keep::All).unwrap().assets;
        let fx =
            a.fx.iter()
                .find(|f| f.name == "explosions/grenadeexp_concrete_1")
                .unwrap();
        assert!(
            elements(&a, fx).emitters.iter().any(|em| em
                .cod2
                .as_ref()
                .is_some_and(|el| el.atlas.keys().any(|m| m == "gfx_distortion_heat_far"))),
            "no haze element"
        );
        // Every drawn colour key against the zone's bytes, B G R A.
        let mut checked = 0;
        for (i, (role, e)) in roles(fx).enumerate() {
            let d = ElemDef::of(e);
            let Converted::Primitive(p, _) = primitive(&a, fx, role, &d, i) else {
                continue;
            };
            if d.vis.is_empty() {
                continue;
            }
            let rgb = &p.channels[Channel::Rgb as usize].curve;
            let rand = &p.channels[Channel::RgbRand as usize].curve;
            for (k, s) in d.vis.iter().enumerate() {
                let want = |c: [u8; 4]| [c[2], c[1], c[0]].map(|b| f32::from(b) / 255.0);
                assert_eq!(
                    rgb.keys[4 * k + 1..4 * k + 4],
                    want(s.base.color),
                    "{i} {k}"
                );
                assert_eq!(
                    rand.keys[4 * k + 1..4 * k + 4],
                    want(s.amplitude.color),
                    "{i} {k}"
                );
                checked += 1;
            }
        }
        assert!(checked > 20, "{checked}");
        // The m16's flash light is warm: bytes (158, 182, 255) are B G R.
        let flash =
            a.fx.iter()
                .find(|f| f.name == "muzzleflashes/m16_flash_wv_a")
                .unwrap();
        let (role, e) = roles(flash).next().unwrap();
        let d = ElemDef::of(e);
        assert_eq!(d.elem_type, Some(ElemType::OmniLight));
        let Converted::Primitive(p, _) = primitive(&a, flash, role, &d, 0) else {
            panic!("light not converted");
        };
        let k = &p.channels[Channel::Rgb as usize].curve.keys;
        assert!(k[1] > k[3], "{:?}", &k[..4]);
    }

    /// iw3mp.exe 0x497e60, 0x498380 (cod4-effects.md 9).
    #[test]
    fn tails_run_twice_their_size_and_models_take_the_scale() {
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let z = install.zone("english", "common_mp");
        let a = walk_file(&z, Keep::All).unwrap().assets;
        let (mut tails, mut models, mut decals) = (0, 0, 0);
        for fx in &a.fx {
            for (i, (role, e)) in roles(fx).enumerate() {
                let d = ElemDef::of(e);
                let Some(v) = d.vis.first().map(|v| v.base) else {
                    continue;
                };
                let Converted::Primitive(p, _) = primitive(&a, fx, role, &d, i) else {
                    continue;
                };
                let key = |c: Channel| p.channels[c as usize].curve.keys[1];
                match d.elem_type {
                    Some(ElemType::Tail) => {
                        tails += 1;
                        assert_eq!(key(Channel::Length), 2.0 * v.size[1], "{}", fx.name);
                        assert_eq!(key(Channel::Size), v.size[0], "{}", fx.name);
                    }
                    Some(ElemType::Model) => {
                        models += 1;
                        assert_eq!(key(Channel::Size), v.scale, "{}", fx.name);
                    }
                    Some(ElemType::Decal) => {
                        let em = crate::fx::cod2::to_emitter(*p, &|_| (1, 1));
                        let (a, b) = (v.size[0], v.size[0] + d.vis[0].amplitude.size[0]);
                        decals += usize::from(a != b);
                        let want = crate::fx::efx::R1 { a, b };
                        assert_eq!(em.size.start, want, "a decal's random size, {}", fx.name);
                    }
                    _ => {}
                }
            }
        }
        assert!(
            tails > 10 && models > 10 && decals > 10,
            "{tails} tails, {models} models, {decals} decals"
        );
    }

    /// cod4-effects.md 9.1.1.4: a looping one's bodies are due off the one play too.
    #[test]
    fn an_effect_with_physics_models_plays_once_in_world_1() {
        let Some((mut sim, mut e, a)) = common_effects() else {
            return;
        };
        let fs = vcod_common::pk3::Pk3Fs::empty();
        let physics = vcod_cod4::fx_phys::effects(&[&a]);
        assert!(physics.values().any(|p| p.elems.iter().any(|e| e.looping)));
        for (name, effect) in &physics {
            let play = Play {
                key: key(name),
                at: SpawnAt::Point { pos: Vec3::ZERO },
                bolt: None,
                struck: None,
            };
            e.start(&mut sim, &fs, &play, 0.0, None);
            e.run_loops(&mut sim, &fs, 0.05);
            let plays = sim.take_phys_plays();
            let of: Vec<_> = (plays.iter())
                .map(|p| p.path.strip_suffix("#oneshot").unwrap_or(&p.path))
                .collect();
            assert_eq!(of, [key(name)], "{name}");
            let last = (e.loops.get(&key(name)).into_iter().flatten())
                .map(|l| l.interval_ms * (l.count - 1))
                .max();
            assert_eq!(last.unwrap_or(0), effect.looping_life, "{name}");
        }
    }

    /// The grenade's runner starts `explosions/grenade_flash`: 15 grains 5 ms apart from 100 ms on,
    /// 30 sparks 3 ms apart from 50 ms on, these outward (run bits 0xc0, cod4-effects.md 3, 5).
    #[test]
    fn a_grenades_sparks_fly_outward_from_the_floor_and_from_a_wall() {
        let Some((mut sim, mut e, _)) = common_effects() else {
            return;
        };
        let fs = vcod_common::pk3::Pk3Fs::empty();
        for dir in [Vec3::Z, Vec3::X] {
            sim.clear();
            let play = Play {
                key: key("explosions/grenadeexp_concrete_1"),
                at: SpawnAt::Directed {
                    pos: Vec3::ZERO,
                    dir,
                },
                bolt: None,
                struck: None,
            };
            e.start(&mut sim, &fs, &play, 0.0, None);
            let mut grains = Vec::new();
            for i in 1..=10 {
                let now = f64::from(i) * 0.025;
                e.run_loops(&mut sim, &fs, now);
                sim.step(0.025, now, None);
                let quads = sim.build_quads(Vec3::ONE * 900.0, Vec3::Y, Vec3::Z, now);
                let grain = |q: &&crate::fx::sim::FxQuad| q.shader.contains("gfx_snow_sheet_add");
                grains.push(quads.iter().filter(grain).count());
            }
            assert_eq!(grains[..8], [0, 0, 0, 1, 6, 11, 15, 15], "{dir}");
            let quads = sim.build_quads(Vec3::ONE * 900.0, Vec3::Y, Vec3::Z, 0.25);
            let sparks: Vec<Vec3> = (quads.iter())
                .filter(|q| q.shader.contains("gfx_spark_atlas"))
                .map(|q| q.verts.iter().map(|v| Vec3::from(*v)).sum::<Vec3>() / 4.0)
                .collect();
            assert_eq!(sparks.len(), 30, "{dir}");
            for p in sparks {
                let up = p.dot(dir);
                assert!(up > 40.0 && (p - dir * up).length() > 35.0, "{dir}: {p}");
            }
        }
    }

    /// `muzzleflashes/saw_flshview_a`: five flames around the muzzle, 12 long and gone in 20 ms, so
    /// most show at age 0 only.
    #[test]
    fn a_muzzle_flash_spreads_its_flames_in_the_shots_own_frame() {
        let Some((mut sim, _, _)) = common_effects() else {
            return;
        };
        let fs = vcod_common::pk3::Pk3Fs::empty();
        let tag = TagBolt {
            entity: 1,
            slot: slot::FLASH,
        };
        let pose = TagPose::along(Vec3::new(1700.0, 1800.0, 20.0), Vec3::X);
        sim.set_tag_bolts(&HashMap::from([(tag, pose)]));
        let flash = key("muzzleflashes/saw_flshview_a");
        sim.play(&fs, &sim::Play::new(&flash, On::Tag(tag, pose)), 1.0);
        sim.step(0.05, 1.0, None);
        let quads = sim.build_quads(pose.origin - Vec3::X * 40.0, -Vec3::Y, Vec3::Z, 1.0);
        let out: Vec<f32> = (quads.iter())
            .filter(|q| q.shader.contains("gfx_muzflash_m16"))
            .map(|q| q.verts.iter().map(|v| Vec3::from(*v)).sum::<Vec3>() / 4.0 - pose.origin)
            .map(|c| c.y.hypot(c.z))
            .collect();
        assert_eq!(out.len(), 5);
        assert!(out.iter().all(|&d| d > 3.5), "{out:?}");
    }

    /// 0x4a15d0: the C4's light rides its tag and ends with it, the smoke stays where the tag was.
    #[test]
    fn a_play_on_a_tag_rides_it_only_with_an_element_that_does() {
        let Some((mut sim, mut e, _)) = common_effects() else {
            return;
        };
        let fs = vcod_common::pk3::Pk3Fs::empty();
        let bolt = TagBolt { entity: 1, slot: 9 };
        for (name, x, now, more) in [
            ("misc/light_c4_blink", 1000.0, 0.0, 0),
            ("smoke/thin_black_smoke_m", 0.0, 0.0, 2),
            // run bits 0xc0, once; then 0x40 and 0xc0, looping (0x4a5dcc, 0x4a2220)
            ("impacts/cloth_hit", 0.0, 0.1, 0),
            ("muzzleflashes/at4_flash", 0.0, 0.5, 0),
        ] {
            sim.clear();
            let pose = |x: f32| TagPose::along(Vec3::X * x, Vec3::X);
            e.add_tags(&mut sim, &HashMap::from([(bolt, pose(0.0))]));
            let play = Play {
                key: key(name),
                at: SpawnAt::Point { pos: Vec3::ZERO },
                bolt: Some(bolt),
                struck: None,
            };
            e.start(&mut sim, &fs, &play, 0.0, None);
            e.add_tags(&mut sim, &HashMap::from([(bolt, pose(1000.0))]));
            e.run_loops(&mut sim, &fs, now);
            sim.step(0.0, now, None);
            let quads = sim.build_quads(Vec3::new(x, -300.0, 0.0), Vec3::X, Vec3::Z, now);
            assert!(!quads.is_empty(), "{name}");
            for q in quads {
                assert!(
                    (q.verts[0][0] - x).abs() < 300.0,
                    "{name}: {:?}",
                    q.verts[0]
                );
            }
            // the body gone, 2 s on
            e.set_tags(&mut sim, &HashMap::new(), None);
            let before = e.loop_spawns;
            e.run_loops(&mut sim, &fs, 2.0);
            assert_eq!(
                e.loop_spawns - before,
                more,
                "{name}: spawns once the tag is gone"
            );
        }
    }

    /// `explosions/grenadeexp_blacktop` loops 90 ms itself and then ends the 11.2 s of smoke it
    /// started, `grenadeexp_concrete_1` does not loop (0x4a4edf, cod4-effects.md 5).
    #[test]
    fn an_effect_ends_the_loops_it_started_with_its_own() {
        let Some((mut sim, mut e, _)) = common_effects() else {
            return;
        };
        let fs = vcod_common::pk3::Pk3Fs::empty();
        for (name, want) in [
            ("explosions/grenadeexp_concrete_1", [1, 1, 0]),
            ("explosions/grenadeexp_blacktop", [0, 0, 0]),
        ] {
            sim.clear();
            let play = Play {
                key: key(name),
                at: SpawnAt::Point { pos: Vec3::ZERO },
                bolt: None,
                struck: None,
            };
            e.start(&mut sim, &fs, &play, 0.0, None);
            let loopers = [0.5, 11.1, 11.3].map(|now| {
                sim.spawn_chained(&fs, now);
                e.run_loops(&mut sim, &fs, now);
                e.loopers()
            });
            assert_eq!(loopers, want, "{name}");
        }
        // Off an entity, which a new `time2` starts again and the last snapshot leaves out, beside a
        // play that no entity owns.
        let concrete = "explosions/grenadeexp_concrete_1";
        for name in [concrete, "props/barrelexp"] {
            sim.clear();
            e.restart();
            let play = Play {
                key: key(concrete),
                at: SpawnAt::Point { pos: Vec3::X },
                bolt: None,
                struck: None,
            };
            e.start(&mut sim, &fs, &play, 0.0, None);
            let entity = |time2| [ent(ET_FX, 42, &[("un1", 3), ("time2", time2)])];
            let frames = [(&entity(1)[..], 400), (&entity(500), 900), (&[], 1000)];
            let loopers = frames.map(|(ents, ms)| {
                let now = f64::from(ms) / 1000.0;
                e.entity_fx(&mut sim, &fs, ents, &|_| name.into(), (ms, now), Vec3::ZERO);
                e.run_loops(&mut sim, &fs, now);
                sim.spawn_chained(&fs, now);
                e.run_loops(&mut sim, &fs, now);
                e.loopers()
            });
            assert!(loopers[0] > 1, "{name}: {loopers:?}");
            assert_eq!(loopers[2], 1, "{name}: its entity is gone, {loopers:?}");
            if name == concrete {
                assert_eq!(loopers[1], 2, "{name}: started again, {loopers:?}");
            }
        }
    }

    /// The entity of a smoke grenade that burns at `at` since `lit`.
    pub(crate) fn smoke(at: Vec3, lit: i32) -> vcod_cod4::net::delta::EntityState {
        let base = |k: usize| at[k].to_bits();
        let fields = [
            ("lerp.eFlags", EF_EXPLOSION_RUNS),
            ("lerp.pos.trBase[0]", base(0)),
            ("lerp.pos.trBase[1]", base(1)),
            ("lerp.pos.trBase[2]", base(2)),
            ("lerp.u.anonymous.data[0]", lit as u32),
            ("time2", lit as u32 + 61_000),
            ("eventSequence", 1),
        ];
        ent(0, 70, &fields)
    }

    /// 0x43f570: a burning smoke grenade's cloud stands as far along as its entity says on the first
    /// snapshot and at both ends of the killcam. Other effects run on.
    #[test]
    fn the_killcam_sets_a_smoke_grenades_cloud_to_its_time() {
        let Some((_, _, a)) = common_effects() else {
            return;
        };
        let fs = vcod_common::pk3::Pk3Fs::empty();
        let fresh = || {
            let (mut fx, mut e) = (
                FxSystem::new(),
                Cod4Effects::new(&[&*a], Default::default(), ""),
            );
            e.take_effects()
                .unwrap()
                .into_iter()
                .for_each(|(k, v)| fx.insert(&k, v));
            (fx, e)
        };
        let play = |x: f32| Play {
            key: SMOKE_GRENADE.into(),
            at: SpawnAt::Point { pos: Vec3::X * x },
            bolt: None,
            struck: None,
        };
        let run = |fx: &mut FxSystem, e: &mut Cod4Effects, ms: i32| {
            let now = f64::from(ms) / 1000.0;
            e.run_loops(fx, &fs, now);
            fx.step(0.05, now, None);
            fx.spawn_chained(&fs, now);
        };
        // sprites near `x`, and the grenades lying there
        let seen = |fx: &FxSystem, ms: i32, x: f32| {
            let now = f64::from(ms) / 1000.0;
            let near = |at: f32| (at - x).abs() < 2000.0;
            let quads = fx.build_quads(Vec3::Y * -900.0, Vec3::X, Vec3::Z, now);
            let models = fx.models(now);
            (
                quads.iter().filter(|q| near(q.verts[0][0])).count(),
                models.iter().filter(|m| near(m.origin.x)).count(),
            )
        };
        let burnt = |age: i32| {
            let (mut fx, mut e) = fresh();
            e.start(&mut fx, &fs, &play(0.0), 0.0, None);
            (0..=age / 50).for_each(|i| run(&mut fx, &mut e, i * 50));
            seen(&fx, age, 0.0)
        };
        let (mut fx, mut e) = fresh();
        for (what, ms, back, lit) in [
            ("the first snapshot", 20_000, 0, Some(16_000)),
            ("no end of the killcam", 20_050, 0, Some(16_000)),
            ("its start", 26_000, 8000, Some(25_000)),
            ("its end, a new grenade", 34_000, 0, Some(31_000)),
            ("another's start, before the throw", 36_000, 8000, None),
            ("its end, burnt out", 95_100, 0, Some(34_000)),
        ] {
            let mut ps = vcod_cod4::net::delta::PlayerState::default();
            ps.words[vcod_cod4::ps_word!("deltaTime")] = back;
            let snap = Snapshot {
                server_time: vcod_common::net::Msec::from_raw(ms),
                ps,
                entities: lit.map(|t| smoke(Vec3::ZERO, t)).into_iter().collect(),
                ..crate::cod4_scoreboard::tests::snapshot(Vec::new())
            };
            if what == "its start" {
                let far = Play {
                    key: key("smoke/smoke_grenade"),
                    ..play(9000.0)
                };
                e.start(&mut fx, &fs, &far, 25.0, None);
            }
            e.smoke_grenades(&mut fx, &fs, &snap, (ms, f64::from(ms) / 1000.0));
            run(&mut fx, &mut e, ms);
            let want = lit.map_or((0, 0), |lit| burnt(ms - lit));
            let got = seen(&fx, ms, 0.0);
            assert!(
                got.0.abs_diff(want.0) <= 12 && got.1 == want.1,
                "{what}: {got:?} of {want:?}"
            );
            let other = (26_000..60_000).contains(&ms);
            assert_eq!(
                seen(&fx, ms, 9000.0).0 > 20,
                other,
                "{what}: the other effect"
            );
        }
    }

    /// The runner of 1 puts its smoke (1, 2) and debris (10) under the explosion, mean order 7, at
    /// the same point (cod4-effects.md 20).
    #[test]
    fn a_car_explosions_fireball_draws_over_the_smoke_it_starts() {
        // the first and last places of a material's sprites after `plays` at one spot
        let ends = |plays: usize, name: &str| {
            let (mut sim, _) = common_fx()?;
            let fs = vcod_common::pk3::Pk3Fs::empty();
            let at = SpawnAt::Directed {
                pos: Vec3::ZERO,
                dir: Vec3::Z,
            };
            for _ in 0..plays {
                let name = key("explosions/small_vehicle_explosion");
                sim.play(&fs, &sim::Play::at(&name, at), 0.0);
            }
            for i in 1..=6 {
                let now = f64::from(i) * 0.025;
                sim.step(0.025, now, None);
                sim.spawn_chained(&fs, now);
            }
            // nearer than the blast, yet queued before it (0x4990ad)
            let (rules, from) = (crate::fx::cod2_tracer::COD4, Vec3::new(400.0, -900.0, 0.0));
            sim.spawn_local_tracer(rules, from, from + Vec3::Y * 2000.0, 0.05, 0);
            let quads = sim.build_quads(Vec3::X * 800.0, Vec3::Y, Vec3::Z, 0.15);
            assert_eq!(&*quads[0].shader, "gfx_tracer");
            let is = |q: &crate::fx::sim::FxQuad| q.shader.contains(name);
            Some((quads.iter().position(is)?, quads.iter().rposition(is)?))
        };
        let (smoke, debris, fire) = (
            "gfx_smk_white_atlas",
            "gfx_debris_conc",
            "gfx_fire_ball_atlas",
        );
        let Some(first_smoke) = ends(1, smoke) else {
            return;
        };
        let (first_debris, first_fire) = (ends(1, debris).unwrap(), ends(1, fire).unwrap());
        assert!(
            first_smoke.1 < first_debris.0,
            "{first_smoke:?} {first_debris:?}"
        );
        assert!(
            first_debris.1 < first_fire.0,
            "{first_debris:?} {first_fire:?}"
        );
        // another play's smoke, of another owner, stays over the older fireball
        assert!(ends(2, fire).unwrap().0 < ends(2, smoke).unwrap().1);
    }

    /// `smoke/smoke_grenade_11sec_mp`'s smoke takes 89 parts of 255 of the light where it starts, five
    /// bits a channel: 88 of 255 is 90 (cod4-effects.md 19).
    #[test]
    fn a_smoke_grenades_cloud_takes_the_light_where_it_starts() {
        let Some((_, a)) = common_fx() else {
            return;
        };
        let name = "smoke/smoke_grenade_11sec_mp";
        let def = a.fx.iter().find(|f| f.name == name).unwrap();
        let first = |light: Option<[u8; 3]>| {
            let mut sim = FxSystem::new();
            sim.light = light.map(|l| -> vcod_cod4::mapworld::PointLight { Arc::new(move |_| l) });
            let at = SpawnAt::Point { pos: Vec3::ZERO };
            sim.insert("fx/test.efx", elements(&a, def));
            let fs = vcod_common::pk3::Pk3Fs::empty();
            sim.play(&fs, &sim::Play::at("fx/test.efx", at), 0.0);
            sim.step(0.5, 0.5, None);
            let quads = sim.build_quads(Vec3::X * 500.0, Vec3::Y, Vec3::Z, 0.5);
            let smoke = quads.iter().find(|q| q.rgba[0][0] < 1.0);
            smoke.expect("the lit smoke").rgba[0]
        };
        let (plain, dark) = (first(None), first(Some([88, 80, 64])));
        let want = 1.0 + 89.0 / 255.0 * (2.0 * 90.0 / 255.0 - 1.0);
        assert!(
            (dark[0] / plain[0] - want).abs() < 1e-3,
            "{dark:?} of {plain:?}"
        );
        assert!(
            dark[2] < dark[0] && dark[3] == plain[3],
            "{dark:?} of {plain:?}"
        );
    }

    /// The first cloud `name`'s elements draw 100 ms in, seen looking along -x.
    fn cloud_of(zone: &str, name: &str) -> Option<crate::fx::cod2_cloud::FxCloud> {
        let install = vcod_cod4::testing::cod4_install()?;
        let z = install.zone("english", zone);
        let a = walk_file(&z, Keep::All).unwrap().assets;
        let fx = a.fx.iter().find(|f| f.name == name).unwrap();
        let mut sim = FxSystem::new();
        let at = SpawnAt::Point { pos: Vec3::ZERO };
        sim.insert("fx/test.efx", elements(&a, fx));
        let fs = vcod_common::pk3::Pk3Fs::empty();
        sim.play(&fs, &sim::Play::at("fx/test.efx", at), 0.0);
        sim.step(0.1, 0.1, None);
        let clouds = sim.clouds(Vec3::X * 100.0, Vec3::Y, Vec3::Z, 0.1);
        Some(clouds.list.into_iter().next().expect("a cloud"))
    }

    /// mp_cargoship's rain drifts by an eighth to a quarter of its fall: flakes 1.5 by 150 in a cube
    /// of 1000. A vehicle explosion's sparks have one size: squares (cod4-effects.md 5).
    #[test]
    fn rain_slants_with_its_fall_and_one_sized_sparks_are_squares() {
        let Some(c) = cloud_of("mp_cargoship", "weather/rain_mp_cargoship") else {
            return;
        };
        assert!((c.axis[0].length() - 1000.0).abs() < 0.01, "{:?}", c.axis);
        let [a, b, x, y] = c.matrix;
        assert!((a.hypot(b) - 1.5).abs() < 0.01, "{:?}", c.matrix);
        assert!(
            x > 15.0 && y > 140.0,
            "up and against the drift: {:?}",
            c.matrix
        );
        assert!((140.0..150.1).contains(&x.hypot(y)), "{:?}", c.matrix);

        let c = cloud_of("common_mp", "explosions/small_vehicle_explosion").unwrap();
        let [a, b, x, y] = c.matrix;
        assert!((a.hypot(b) - x.hypot(y)).abs() < 1e-3, "{:?}", c.matrix);
    }

    /// Without the tag it is his state's origin raised by his stance (0x45867f..0x458704).
    #[test]
    fn server_rounds_leave_the_shooters_muzzle() {
        let f = |shooter: u32| Fired {
            event: Event::BulletHit,
            entity: Some(300),
            server_time: 0,
            parm: 0,
            origin: Vec3::new(0.0, 500.0, 50.0),
            state: Some(ent(17 + 41, 300, &[("otherEntityNum", shooter)])),
            weapon: 0,
            perks: 0,
            aim: None,
            ps_eflags: 0,
        };
        let z = |v: f32| v.to_bits();
        let bodies = [
            ent(
                1,
                3,
                &[("lerp.pos.trBase[2]", z(100.0)), ("lerp.eFlags", 0x4)],
            ),
            ent(1, 4, &[("lerp.pos.trBase[2]", z(100.0))]),
            ent(6, 70, &[("lerp.pos.trBase[2]", z(100.0))]),
        ];
        let state = |n: u32| bodies.iter().find(|e| e.number() == n);
        let flash = (Vec3::new(1.0, 2.0, 3.0), glam::Quat::IDENTITY);
        let tags = HashMap::from([
            (
                2,
                WeaponTags {
                    flash: Some(flash),
                    brass: None,
                },
            ),
            (3, WeaponTags::default()),
            (4, WeaponTags::default()),
            (70, WeaponTags::default()),
        ]);
        let own = OwnView {
            client: Some(1),
            eye: Vec3::new(9.0, 9.0, 9.0),
            angles: Vec3::ZERO,
            flash: None,
            third_person: false,
        };
        let muzzle = |n| server_round(&f(n), &tags, Some(&own), true, &state).map(|r| r.muzzle);
        assert_eq!(muzzle(1), Some(own.eye));
        assert_eq!(muzzle(2), Some(flash.0));
        assert_eq!(muzzle(3), Some(Vec3::new(0.0, 0.0, 140.0)));
        assert_eq!(muzzle(4), Some(Vec3::new(0.0, 0.0, 160.0)));
        assert_eq!(muzzle(70), Some(Vec3::new(0.0, 0.0, 100.0)));
        assert_eq!(muzzle(5), None);
        // Under 1 no leg; under 0 the leg from `lerp.u`, none for an exit.
        let leg = |un1: u32, client_side: bool| {
            let mut e = f(2);
            e.state = Some(ent(17 + 41, 300, &[("otherEntityNum", 2), ("un1", un1)]));
            server_round(&e, &tags, None, client_side, &state)
                .unwrap()
                .leg
        };
        assert_eq!(leg(0, true), None);
        assert_eq!(
            leg(0, false),
            Some((Vec3::ZERO, Vec3::new(0.0, 500.0, 50.0)))
        );
        assert_eq!(leg(4, false), None);
    }

    /// An entity state of `etype` numbered `num`, the named fields set.
    fn ent(etype: u32, num: u32, fields: &[(&str, u32)]) -> vcod_cod4::net::delta::EntityState {
        use vcod_cod4::net::delta::EntityState;
        let mut e = EntityState::default();
        e.0[0] = num;
        e.0[1] = etype;
        for (name, v) in fields {
            let f = EntityState::table(etype)
                .iter()
                .find(|f| f.name == *name)
                .unwrap_or_else(|| panic!("{name}"));
            e.0[f.word()] = *v;
        }
        e
    }

    /// `EV_PLAY_FX` hands on all three axes of its entity's angles; the others have a normal alone.
    /// Chance turns a bullet's impact about it (0x458810), no bounce or blast (0x55fa30).
    #[test]
    fn an_event_gives_its_effect_its_axes() {
        let mut e = Cod4Effects::new(&[], Arc::new(HashMap::new()), "");
        e.names.insert(key("t"));
        e.impacts.nonflesh = vec![vec![Some("t".into())]; 12];
        let bullet = WeaponAv {
            impact_type: 1,
            ..WeaponAv::default()
        };
        e.weapons = Arc::new(HashMap::from([("w".to_string(), bullet)]));
        let mut axes = |event: Event| {
            let yaw = 110f32.to_bits();
            let f = Fired {
                event,
                entity: Some(70),
                server_time: 0,
                parm: 5,
                origin: Vec3::ZERO,
                state: Some(ent(0, 70, &[("lerp.apos.trBase[1]", yaw)])),
                weapon: 1,
                perks: 0,
                aim: None,
                ps_eflags: 0,
            };
            let p = e.plays(&f, &["w".into()], &|_| "t".into(), &HashMap::new(), None);
            let SpawnAt::Oriented { axis, .. } = p[0].at else {
                panic!("{event:?}: {:?}", p[0].at);
            };
            axis
        };
        let [_, left, up] = axes(Event::PlayFx);
        assert!(left.abs_diff_eq(Vec3::new(-0.9397, -0.342, 0.0), 1e-3) && up == Vec3::Z);
        for event in [Event::GrenadeBounce, Event::GrenadeExplode] {
            for _ in 0..2 {
                // the frame a retail client had for a frag on the ground
                assert_eq!(axes(event), [Vec3::Z, -Vec3::Y, Vec3::X], "{event:?}");
            }
        }
        let hits = [0; 8].map(|_| axes(Event::BulletHit));
        for [f, l, u] in hits {
            assert!(
                f == hits[0][0] && f.cross(l).abs_diff_eq(u, 1e-5),
                "{f} {l} {u}"
            );
        }
        assert!(hits.iter().any(|h| h[1].dot(hits[0][1]) < 0.0), "{hits:?}");
    }

    /// No zones, one effect `t` with the given looping schedules.
    fn looping(specs: &[LoopSpec]) -> (Cod4Effects, FxSystem) {
        let mut e = Cod4Effects::new(&[], Arc::new(HashMap::new()), "");
        let k = key("t");
        e.names.insert(k.clone());
        e.loops.insert(k, specs.to_vec());
        (e, FxSystem::new())
    }

    fn play_t() -> Play {
        Play {
            key: key("t"),
            at: SpawnAt::Point { pos: Vec3::ZERO },
            bolt: None,
            struck: None,
        }
    }

    /// A map restart ends every looping element, one no entity owns too,
    /// and the createfx effects start again, once.
    #[test]
    fn a_restart_ends_the_loops_and_starts_the_ambience_again() {
        let fs = vcod_common::pk3::Pk3Fs::empty();
        let (mut e, mut fx) = looping(&[LoopSpec {
            interval_ms: 100,
            count: i32::MAX,
            reach_ms: 500,
            at_play: false,
        }]);
        e.ambience = vec![(play_t(), 0.0)];
        for _ in 0..2 {
            e.start_ambience(&mut fx, &fs, (0, 0.0));
            assert_eq!(e.loopers(), 1);
        }
        e.start(&mut fx, &fs, &play_t(), 1.0, None);
        assert_eq!(e.loopers(), 2);
        e.restart();
        assert_eq!(e.loopers(), 0);
        e.start_ambience(&mut fx, &fs, (0, 0.0));
        assert_eq!(e.loopers(), 1);
    }

    /// A range whose ends pass `i32::MAX` keeps to it.
    #[test]
    fn a_range_past_the_int_keeps_to_it() {
        assert_eq!(range_ms((100, 50)), (100.0, 150.0));
        assert_eq!(range_ms((i32::MAX, 5)), (i32::MAX as f32, i32::MAX as f32));
    }

    /// A start long past spawns only the intervals whose elements still show (cod4-effects.md 5).
    #[test]
    fn a_looping_element_spawns_once_an_interval() {
        let fs = vcod_common::pk3::Pk3Fs::empty();
        let forever = LoopSpec {
            interval_ms: 100,
            count: i32::MAX,
            reach_ms: 500,
            at_play: false,
        };
        let three = LoopSpec {
            interval_ms: 50,
            count: 3,
            reach_ms: 100,
            at_play: false,
        };
        let (mut e, mut fx) = looping(&[forever, three]);
        e.start(&mut fx, &fs, &play_t(), 10.0, None);
        assert_eq!(e.loopers(), 2);
        e.run_loops(&mut fx, &fs, 10.0);
        assert_eq!(e.loop_spawns, 2);
        e.run_loops(&mut fx, &fs, 10.25);
        // 10.1 and 10.2, then 10.05 and 10.1, the last of three.
        assert_eq!(e.loop_spawns, 6);
        assert_eq!(e.loopers(), 1);
        e.run_loops(&mut fx, &fs, 10.95);
        assert_eq!(e.loop_spawns, 6 + 7);
        // A fire's light, one every ms: each has begun in the ms it is due.
        let (mut e, mut fx) = looping(&[LoopSpec {
            interval_ms: 1,
            count: 400,
            reach_ms: 1,
            at_play: false,
        }]);
        let clock = |ms: i32| f64::from(12_345 + ms) / 1000.0;
        e.start(&mut fx, &fs, &play_t(), clock(0), None);
        for ms in 0..400 {
            e.run_loops(&mut fx, &fs, clock(ms));
            assert_eq!(e.loop_spawns as i32, ms + 1, "{ms} ms in");
        }
        // Settled 15 s ago: the spawns of the last 628 ms only.
        let (mut e, mut fx) = looping(&[forever]);
        e.start(&mut fx, &fs, &play_t(), 85.0, None);
        e.run_loops(&mut fx, &fs, 100.0);
        assert_eq!(e.loop_spawns, 8);
        // Settled by whole intervals, wherever the load left the clock: 14.0 to 14.6.
        for at in crate::fx::sim::clocks() {
            let (mut e, mut fx) = looping(&[forever]);
            e.start(&mut fx, &fs, &play_t(), at(0), None);
            e.run_loops(&mut fx, &fs, at(14_628));
            assert_eq!(e.loop_spawns, 7, "from {}", at(0));
        }
    }

    /// A 1 ms interval under a life of 24 days, started 24 days ago.
    #[test]
    fn a_hostile_looping_schedule_ends_at_the_frames_bound() {
        let fs = vcod_common::pk3::Pk3Fs::empty();
        let spec = LoopSpec {
            interval_ms: 1,
            count: i32::MAX,
            reach_ms: i32::MAX,
            at_play: false,
        };
        let (mut e, mut fx) = looping(&[spec, spec]);
        e.start(&mut fx, &fs, &play_t(), -2_000_000.0, None);
        e.run_loops(&mut fx, &fs, 100.0);
        assert_eq!(e.loop_spawns, MAX_LOOP_SPAWNS);
        e.run_loops(&mut fx, &fs, 100.01);
        let new = e.loop_spawns - MAX_LOOP_SPAWNS;
        assert!((18..=22).contains(&new), "{new}");
    }

    /// `CG_LoopFx` and `CG_Fx` (cod4-effects.md 11).
    #[test]
    fn effect_entities_start_and_retrigger() {
        let fs = vcod_common::pk3::Pk3Fs::empty();
        let spec = LoopSpec {
            interval_ms: 125,
            count: i32::MAX,
            reach_ms: 10_000,
            at_play: false,
        };
        let cs = |n: u16| {
            if n == CS_EFFECT_NAMES + 3 {
                "t".to_string()
            } else {
                String::new()
            }
        };
        let (mut e, mut fx) = looping(&[spec]);
        let near = ent(
            ET_LOOP_FX,
            40,
            &[
                ("un1", 3),
                ("lerp.u.loopFx.cullDist", 500f32.to_bits()),
                ("lerp.u.loopFx.period", 2000),
                ("lerp.pos.trBase[0]", 100f32.to_bits()),
            ],
        );
        let far = ent(
            ET_LOOP_FX,
            41,
            &[
                ("un1", 3),
                ("lerp.u.loopFx.cullDist", 500f32.to_bits()),
                ("lerp.u.loopFx.period", 2000),
                ("lerp.pos.trBase[0]", 900f32.to_bits()),
            ],
        );
        let spot = ent(ET_FX, 42, &[("un1", 3), ("time2", 1500)]);
        let mut frame = |e: &mut Cod4Effects, ents: &[_], ms: i32| {
            let now = f64::from(ms) / 1000.0;
            e.entity_fx(&mut fx, &fs, ents, &cs, (ms, now), Vec3::ZERO);
            e.run_loops(&mut fx, &fs, now);
        };
        frame(&mut e, &[near, far, spot], 1000);
        // The near loop and the spot effect, the far one culled.
        assert_eq!(e.loopers(), 2);
        assert_eq!(e.loop_spawns, 1);
        frame(&mut e, &[near, far, spot], 2900);
        // 1.125 s to 2.875 s, and the spot one's 1.5 s to 2.875 s.
        assert_eq!(e.loop_spawns, 1 + 15 + 12);
        // The near one restarts at 3 s: its spawn 0 again.
        frame(&mut e, &[near, far, spot], 3000);
        assert_eq!(e.loop_spawns, 28 + 1 + 1);
        assert_eq!(e.loopers(), 2);
        let moved = ent(ET_FX, 42, &[("un1", 3), ("time2", 3050)]);
        frame(&mut e, &[near, moved], 3100);
        // The spot one restarted at 3.05 s.
        assert_eq!(e.loop_spawns, 31);
        assert_eq!(e.loopers(), 2);
        frame(&mut e, &[], 3200);
        assert_eq!(e.loopers(), 0);
        assert_eq!(e.loop_spawns, 31);
    }

    /// The times wrap as retail's ints do.
    #[test]
    fn extreme_effect_entity_times_do_not_overflow() {
        let fs = vcod_common::pk3::Pk3Fs::empty();
        let spec = LoopSpec {
            interval_ms: 125,
            count: i32::MAX,
            reach_ms: 10_000,
            at_play: false,
        };
        let cs = |n: u16| {
            if n == CS_EFFECT_NAMES + 3 {
                "t".to_string()
            } else {
                String::new()
            }
        };
        let (mut e, mut fx) = looping(&[spec]);
        let looped = ent(
            ET_LOOP_FX,
            40,
            &[("un1", 3), ("lerp.u.loopFx.period", 0x7fff_ffff)],
        );
        let spot = ent(ET_FX, 42, &[("un1", 3), ("time2", 0x8000_0000)]);
        for ms in [1000, 2000, i32::MAX - 10] {
            let now = f64::from(ms) / 1000.0;
            e.entity_fx(&mut fx, &fs, &[looped, spot], &cs, (ms, now), Vec3::ZERO);
        }
        assert!(e.loopers() <= 2);
    }

    /// cod4-effects.md 11: 36 effects start settled.
    #[test]
    fn mp_crash_ambience_runs_for_ever() {
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let ((_, mut e), _) = crate::cod4_fly::load_av(install.home(), "mp_crash").unwrap();
        let fs = vcod_common::pk3::Pk3Fs::empty();
        let mut fx = FxSystem::new();
        for (k, v) in e.take_effects().unwrap() {
            fx.insert(&k, v);
        }
        let placed: Vec<Vec3> = e
            .ambience
            .iter()
            .map(|(p, _)| match p.at {
                SpawnAt::Oriented { pos, .. } => pos,
                _ => unreachable!(),
            })
            .collect();
        assert_eq!(placed.len(), 36);
        let render_ms = 60_000;
        let mut now = 100.0f64;
        e.start_ambience(&mut fx, &fs, (render_ms, now));
        assert!(e.missing.is_empty(), "{:?}", e.missing);
        let loopers = e.loopers();
        let mut samples = Vec::new();
        for i in 0..600 {
            e.run_loops(&mut fx, &fs, now);
            fx.step(1.0 / 60.0, now, None);
            if i % 120 == 0 {
                let (parts, _, lights) = fx.counts();
                samples.push((e.loop_spawns, parts, lights));
            }
            now += 1.0 / 60.0;
        }
        println!("{loopers} loopers, (spawns, particles, lights) {samples:?}");
        // Every looping element loops for ever: none ends.
        assert_eq!(e.loopers(), loopers);
        assert!(loopers > 50, "{loopers}");
        // Already settled on the first frame, and as many a second after.
        let parts: Vec<usize> = samples.iter().map(|s| s.1).collect();
        assert!(parts[0] > 300, "{parts:?}");
        assert!(
            parts
                .iter()
                .all(|&p| p * 2 > parts[0] && p < crate::fx::sim::MAX_PARTICLES),
            "{parts:?}"
        );
        let rate: Vec<usize> = samples.windows(2).map(|w| w[1].0 - w[0].0).collect();
        assert!(
            rate.iter()
                .all(|&r| r == rate[0] || r.abs_diff(rate[0]) * 50 < rate[0]),
            "{rate:?}"
        );
        // The drawn sprites stay near the placed effects.
        let quads = fx.build_quads(Vec3::ZERO, Vec3::Y, Vec3::Z, now);
        let near = quads
            .iter()
            .filter(|q| {
                let c = q.verts.iter().map(|v| Vec3::from(*v)).sum::<Vec3>() / 4.0;
                placed.iter().any(|o| (c - *o).length() < 400.0)
            })
            .count();
        println!("{near} of {} sprites within 400 units", quads.len());
        assert!(near * 10 > quads.len() * 9, "{near} of {}", quads.len());
    }

    /// mp_crash's ambience near the red sedan (cod4-effects.md 18), run for 10 s with the drawn
    /// view set each frame and turned `turn` degrees of yaw.
    fn crash_sedan_view(turn: f32) -> Option<(Vec3, Vec<crate::fx::sim::FxQuad>, Vec<Vec3>)> {
        let install = vcod_cod4::testing::cod4_install()?;
        let ((_, mut e), _) = crate::cod4_fly::load_av(install.home(), "mp_crash").unwrap();
        let fs = vcod_common::pk3::Pk3Fs::empty();
        let mut fx = FxSystem::new();
        for (k, v) in e.take_effects().unwrap() {
            fx.insert(&k, v);
        }
        // firelp_small_pm's three placements (maps/createfx/mp_crash_fx.gsc)
        let fires: Vec<Vec3> = e
            .ambience
            .iter()
            .filter(|(p, _)| p.key.contains("firelp_small_pm."))
            .map(|(p, _)| match p.at {
                SpawnAt::Oriented { pos, .. } => pos,
                _ => unreachable!(),
            })
            .collect();
        let eye = Vec3::new(-279.0, 1396.0, 233.0 + 60.0);
        let (yaw, pitch) = ((-15.0f32 + turn).to_radians(), (-28.0f32).to_radians());
        let (fwd, right, up) = crate::camera::basis(yaw, pitch);
        let aspect = 16.0 / 9.0;
        let tan_x = (crate::camera::view_fov_x(65.0, aspect, true).to_radians() / 2.0).tan();
        let view = |fx: &mut FxSystem| {
            fx.set_view(eye);
            fx.set_frustum(crate::fx::sim::Frustum::new(
                eye,
                (fwd, -right, up),
                tan_x,
                tan_x / aspect,
            ));
        };
        let mut now = 100.0f64;
        view(&mut fx);
        e.start_ambience(&mut fx, &fs, (60_000, now));
        for _ in 0..600 {
            view(&mut fx);
            e.run_loops(&mut fx, &fs, now);
            fx.step(1.0 / 60.0, now, None);
            now += 1.0 / 60.0;
        }
        Some((eye, fx.build_quads(eye, right, up, now), fires))
    }

    /// `fire/firelp_small_pm` element 2: under a tenth of its alpha from 1182 units (iw3mp.exe
    /// 0x498010), none out of view (flag 0x4; cod4-effects.md 18).
    #[test]
    fn crash_fire_smoke_fades_with_distance_and_spawns_in_view() {
        let smoke = |eye: Vec3, quads: &[crate::fx::sim::FxQuad], fires: &[Vec3]| {
            quads
                .iter()
                .filter(|q| q.shader.ends_with("gfx_smk_white_atlas"))
                .filter_map(|q| {
                    let c = q.verts.iter().map(|v| Vec3::from(*v)).sum::<Vec3>() / 4.0;
                    let near = fires.iter().any(|f| (c - *f).truncate().length() < 250.0);
                    near.then(|| ((c - eye).length(), q.rgba[0][3]))
                })
                .collect::<Vec<_>>()
        };
        let Some((eye, quads, fires)) = crash_sedan_view(0.0) else {
            return;
        };
        assert_eq!(fires.len(), 3, "{fires:?}");
        let seen = smoke(eye, &quads, &fires);
        assert!(!seen.is_empty(), "no fire smoke drawn");
        for (dist, alpha) in &seen {
            // the fade's ramp at the sprite's own distance, a step over
            let fade = fguard::clamp(1.0 - (dist - 1000.0) / 200.0, 0.0, 1.0);
            assert!(*alpha <= fade + 1.0 / 255.0, "{dist} {alpha}");
        }
        let max = seen.iter().map(|s| s.1).fold(0.0, f32::max);
        println!("{} smoke sprites, alpha at most {max}", seen.len());
        assert!(max < 0.2, "{seen:?}");
        let (eye, quads, fires) = crash_sedan_view(180.0).unwrap();
        assert_eq!(smoke(eye, &quads, &fires), vec![]);
    }

    /// mp_backlot's `weather/hawk`: its spawn offset is in the world's axes, as its element flags
    /// lack 0x2 (`FX_GetSpawnOrigin`, cod4-effects.md 2).
    #[test]
    fn backlot_hawks_circle_over_the_town() {
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let ((_, mut e), _) = crate::cod4_fly::load_av(install.home(), "mp_backlot").unwrap();
        let fs = vcod_common::pk3::Pk3Fs::empty();
        let mut fx = FxSystem::new();
        for (k, v) in e.take_effects().unwrap() {
            fx.insert(&k, v);
        }
        let mut now = 100.0f64;
        e.start_ambience(&mut fx, &fs, (60_000, now));
        let mut heights = Vec::new();
        for i in 0..600 {
            e.run_loops(&mut fx, &fs, now);
            fx.step(1.0 / 60.0, now, None);
            if i % 60 == 0 {
                for q in fx.build_quads(Vec3::ZERO, Vec3::Y, Vec3::Z, now) {
                    if q.shader.contains("hawk") {
                        let c = q.verts.iter().map(|v| Vec3::from(*v)).sum::<Vec3>() / 4.0;
                        heights.push(c.z);
                    }
                }
            }
            now += 1.0 / 60.0;
        }
        println!("hawk heights {heights:?}");
        assert!(!heights.is_empty(), "no hawk drawn");
        assert!(
            heights.iter().all(|&z| (1100.0..1900.0).contains(&z)),
            "{heights:?}"
        );
    }
}
