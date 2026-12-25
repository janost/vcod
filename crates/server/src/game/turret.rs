//! The per-turret record `G_SpawnTurret` builds at map load
//! (`docs/research/cod11-turrets.md` sections 2 and 3): a weapon file parsed
//! once into a [`TurretDef`], combined with the entity's own spawn keys into
//! the [`TurretRecord`] the host keeps per turret entity, and the use key's
//! half of a mount (section 4). Aim, fire and release mutate the record in
//! place.

use crate::game::host::GameHost;
use crate::game::script::ScriptRuntime;
use crate::game::slot::ClientSlot;
use crate::spectate::ClientSim;
use glam::Vec3;
use vcod_common::fguard;
use vcod_common::text::{atof, atoi};
// The stance events: `cod11-events-and-fx.md`. ENTITYNUM_NONE is
// `viewlocked_entNum` after a release (turrets doc 12.7).
use vcod_common::net::event_ids::{
    EV_STANCE_FORCE_CROUCH, EV_STANCE_FORCE_PRONE, EV_STANCE_FORCE_STAND,
};
use vcod_common::net::protocol::ENTITYNUM_NONE;
use vcod_common::net::protocol::{Cod1Wire, CsLayout, PROTOCOL_V1};
use vcod_common::pmove::Stance;
use vcod_common::pmove::aim::{angle_normalize_180, angle_subtract};
use vcod_gsc::EntId;

/// A gun as the bots read it ([`ScriptRuntime::gun_list`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GunInfo {
    pub id: EntId,
    pub origin: Vec3,
    pub yaw: f32,
    /// [min, max] off the gun's angles: pitch [-top, bottom], yaw [-right,
    /// left] (`TurretRecord`).
    pub yaw_range: [f32; 2],
    pub pitch_range: [f32; 2],
    pub owner: Option<usize>,
}

impl ScriptRuntime {
    /// Every gun with its pose (its entity's, [`Self::link_anchor`]), arcs
    /// and gunner.
    pub fn gun_list(&mut self) -> Vec<GunInfo> {
        let ids: Vec<EntId> = self.host.turrets.keys().copied().collect();
        ids.into_iter()
            .filter_map(|id| {
                let (origin, angles) = self.link_anchor(id)?;
                let rec = self.host.turrets.get(&id)?;
                Some(GunInfo {
                    id,
                    origin: Vec3::from(origin),
                    yaw: angles[1],
                    yaw_range: rec.yaw_range,
                    pitch_range: rec.pitch_range,
                    owner: rec.owner,
                })
            })
            .collect()
    }
}

impl GameHost {
    /// The gun `slot` mans, if any.
    pub fn manned_gun(&self, slot: usize) -> Option<EntId> {
        self.turrets
            .iter()
            .find(|(_, r)| r.owner == Some(slot))
            .map(|(id, _)| *id)
    }
}

/// The turret keys of a weapon file (`weapons/mp/<name>`), weapon-def
/// offsets in docs/research/cod11-turrets.md section 2.
#[derive(Clone, Debug, PartialEq)]
pub struct TurretDef {
    pub left_arc: f32,
    pub right_arc: f32,
    pub top_arc: f32,
    pub bottom_arc: f32,
    pub damage: i32,
    pub fire_time_ms: i32,
    pub stance: TurretStance,
    pub anim_hor_rotate_inc: f32,
    pub rifle_bullet: bool,
    pub loop_sound: Option<String>,
    pub stop_sound: Option<String>,
    pub use_hint_string: Option<String>,
    /// United Offensive's `fireHeat` and `cooldownRate`: heat a round adds
    /// and a frame takes off (coduo-diff.md 21). 0 on 1.1's files.
    pub fire_heat: f32,
    pub cooldown_rate: f32,
    /// `minDamagePercent`, `damageInnerRadius`, `damageOuterRadius`, which
    /// UO's `Bullet_Fire_Extended` applies to a turret's round as to any
    /// other (coduo-diff.md 21). 0 on 1.1's files.
    pub falloff: crate::game::combat::Falloff,
}

/// `rec+0x20`, from the weapon's `stance` key; order per
/// `docs/research/cod11-turrets.md`'s turret record table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurretStance {
    Stand,
    Duck,
    Prone,
}

/// `rec+0x0c..0x1c`: a turret's live state, one per spawned `misc_mg42`/
/// `misc_turret`. Mount, aim, fire and release all mutate a
/// record already in `GameHost::turrets`.
#[derive(Clone, Debug, PartialEq)]
pub struct TurretRecord {
    pub weapon: String,
    pub def: TurretDef,
    /// [min, max] per axis after the key overrides: pitch [-top, bottom], yaw [-right, left].
    pub pitch_range: [f32; 2],
    pub yaw_range: [f32; 2],
    pub dmg: i32,
    pub rest_pitch: f32,
    /// `s.angles2`: barrel pitch, yaw, and the slew's leftover step.
    pub angles2: [f32; 3],
    pub owner: Option<usize>,
    /// Retail's busy byte: 1 manned, 2 release asked for by a use press.
    pub busy: u8,
    pub cooldown_ms: i32,
    pub loop_left_ms: i32,
    pub mount_origin: [f32; 3],
    pub mount_stance: Option<vcod_common::pmove::Stance>,
    /// `rec->flags & 0x800`: the first aim after a mount flips the teleport bit.
    pub fresh_mount: bool,
    pub teleport_bit: bool,
    pub firing: bool,
    /// The model's tags, `None` when the model or a tag failed to load: the
    /// gun then fires no bullet, retail's missing-tag arm (turrets doc 6.3).
    pub tags: Option<TurretTags>,
    /// The gun's DObj skeleton, which 1.5b's and UO's muzzle reads
    /// (turrets doc 13.8); `None` where `tags` is.
    pub gun: Option<GunRig>,
    /// The gun's model, lowercased, no `xmodel/`: CoD4 poses its zone
    /// skeleton by name.
    pub model: String,
    /// The `level.time` of `turret_think_init`, while it is still to run:
    /// a map gun spawns with its barrel at 0 and starts its walk home only
    /// on the frames after that think (protocol doc, "A turret's
    /// `angles2[0]` is where its barrel came to rest").
    pub init_at: Option<i32>,
    /// `G_SetAngle` has run on the gun since its spawn (an unlink does,
    /// movers doc 16), which leaves `apos.trType` 0 for good in place of the
    /// spawn's 3.
    pub angle_set: bool,
    /// UO's barrel heat (`rec+0x40`) and its overheat latch (`rec+0x44`),
    /// which holds the trigger off until the heat is down to half.
    pub heat: f32,
    pub overheated: bool,
    /// UO's `es.animMovetype` 1, which the first overheat sets for good.
    pub overheat_mark: bool,
    /// A gunner has aimed it: from then on a 1.5 or UO gun sends its arcs
    /// (1.5's 0x620d3 writes them each manned frame, nothing clears them).
    pub aimed: bool,
}

/// Bind-pose model-space positions of the tags the mounted frame reads
/// (turrets doc 6.3 and 7), loaded once per turret at spawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TurretTags {
    pub aim: Vec3,
    pub player: Vec3,
    pub flash: Vec3,
    pub aim_animated: Vec3,
    pub weapon: Vec3,
}

/// A [`GunSkel`] shared by the record's clones: equal when it is the same
/// load.
///
/// [`GunSkel`]: vcod_common::turretpose::GunSkel
#[derive(Clone, Debug)]
pub struct GunRig(pub std::rc::Rc<vcod_common::turretpose::GunSkel>);

impl PartialEq for GunRig {
    fn eq(&self, other: &GunRig) -> bool {
        std::rc::Rc::ptr_eq(&self.0, &other.0)
    }
}

impl GunRig {
    pub fn from_bones(bones: &[vcod_common::model::Bone]) -> Option<GunRig> {
        vcod_common::turretpose::GunSkel::new("turret", bones).map(|g| GunRig(std::rc::Rc::new(g)))
    }
}

impl TurretTags {
    /// The five tags out of a model's bones, `None` if any is missing.
    pub fn from_bones(bones: &[vcod_common::model::Bone]) -> Option<TurretTags> {
        let tag = |n: &str| bones.iter().find(|b| b.name == n).map(|b| b.pos);
        Some(TurretTags {
            aim: tag("tag_aim")?,
            player: tag("tag_player")?,
            flash: tag("tag_flash")?,
            aim_animated: tag("tag_aim_animated")?,
            weapon: tag("tag_weapon")?,
        })
    }
}

impl TurretDef {
    /// Parses a `weapons/mp/*` text blob (`vcod_common::xmodel::parse_weapon`'s
    /// backslash-delimited key/value pairs). `None` when the file is not a
    /// turret's (`weaponClass` other than `turret`), which is every ordinary
    /// carried weapon.
    pub fn parse(text: &str) -> Option<TurretDef> {
        let kv = vcod_common::xmodel::parse_weapon(text);
        // `ParseConfigStringToStruct`'s readers (combat doc 0.1): floats
        // through `(float)atof`, ints through `atoi`, the name tables any case.
        let f = |k: &str| kv.get(k).map_or(0.0, |v| atof(v) as f32);
        let i = |k: &str| kv.get(k).map_or(0, |v| atoi(v));
        let s = |k: &str| kv.get(k).cloned();
        let is = |k: &str, name: &str| kv.get(k).is_some_and(|v| v.eq_ignore_ascii_case(name));
        if !is("weaponClass", "turret") {
            return None;
        }
        Some(TurretDef {
            left_arc: f("leftArc"),
            right_arc: f("rightArc"),
            top_arc: f("topArc"),
            bottom_arc: f("bottomArc"),
            damage: i("damage"),
            // The stock file holds seconds (0.05); the record wants ms as
            // the type-7 parse stores them.
            fire_time_ms: vcod_common::weapon::stored_ms(f("fireTime")),
            stance: if is("stance", "prone") {
                TurretStance::Prone
            } else if is("stance", "duck") || is("stance", "crouch") {
                TurretStance::Duck
            } else {
                TurretStance::Stand
            },
            anim_hor_rotate_inc: f("animHorRotateInc"),
            rifle_bullet: i("rifleBullet") != 0,
            loop_sound: s("loopFireSound"),
            stop_sound: s("stopFireSound"),
            use_hint_string: s("useHintString"),
            fire_heat: f("fireHeat"),
            cooldown_rate: f("cooldownRate"),
            falloff: crate::game::combat::Falloff {
                min_percent: i("minDamagePercent"),
                inner: i("damageInnerRadius"),
                outer: i("damageOuterRadius"),
            },
        })
    }
}

/// The `leftarc`/`rightarc`/`toparc`/`bottomarc`/`damage` spawn keys, `None` when unset.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TurretKeys {
    pub left: Option<f32>,
    pub right: Option<f32>,
    pub top: Option<f32>,
    pub bottom: Option<f32>,
    pub damage: Option<i32>,
}

impl TurretRecord {
    /// `G_SpawnTurret`'s arc arithmetic (0x52e0e..0x52edc): each key falls
    /// back to the weapon file's arc when the map did not set it, and each
    /// range is widened to include 0 rather than clamped to it, so a
    /// negative arc still leaves the rest position inside range.
    pub fn new(weapon: &str, def: TurretDef, keys: TurretKeys, rest_pitch: f32) -> TurretRecord {
        // `parse::<f32>` takes `inf` and `nan`, no arc a retail map holds.
        let arc = |key: Option<f32>, file: f32| fguard::finite(key.unwrap_or(file));
        let left = arc(keys.left, def.left_arc);
        let right = arc(keys.right, def.right_arc);
        let top = arc(keys.top, def.top_arc);
        let bottom = arc(keys.bottom, def.bottom_arc);
        TurretRecord {
            weapon: weapon.to_string(),
            pitch_range: [(-top).min(0.0), bottom.max(0.0)],
            yaw_range: [(-right).min(0.0), left.max(0.0)],
            dmg: keys.damage.unwrap_or(def.damage),
            rest_pitch,
            angles2: [rest_pitch, 0.0, 0.0],
            owner: None,
            busy: 0,
            cooldown_ms: 0,
            loop_left_ms: 0,
            mount_origin: [0.0; 3],
            mount_stance: None,
            fresh_mount: false,
            teleport_bit: false,
            firing: false,
            tags: None,
            gun: None,
            model: String::new(),
            init_at: None,
            angle_set: false,
            heat: 0.0,
            overheated: false,
            overheat_mark: false,
            aimed: false,
            def,
        }
    }
}

impl TurretRecord {
    /// What 1.5's and UO's aim (game.mp 1.5 0x620d3) puts in `leanf` and
    /// `origin2[0..3]`: the pitch and yaw highs, then the lows, which their
    /// cgame holds the gunner's view inside (turrets doc 14.3). `None` on
    /// 1.1, which sends none, and before the first aim.
    pub fn wire_arcs(&self, p: &Cod1Wire) -> Option<[f32; 4]> {
        (self.aimed && !p.is_v1()).then_some([
            self.pitch_range[1],
            self.yaw_range[1],
            self.pitch_range[0],
            self.yaw_range[0],
        ])
    }
}

/// `G_IsTurretUsable` (0x5314c) with 0x52880's arc test (turrets doc 4.2):
/// nobody on the gun, no frag in hand, on the ground, and the player inside
/// the cone about the yaw arc's centre as seen from the gun, horizontally.
/// Retail's `takedamage` gate always passes: nothing clears it on a turret.
pub fn usable(
    rec: &TurretRecord,
    turret_origin: [f32; 3],
    turret_yaw: f32,
    player_origin: [f32; 3],
    grenade_time_left: i32,
    on_ground: bool,
) -> bool {
    if rec.busy != 0 || grenade_time_left != 0 || !on_ground {
        return false;
    }
    let [ymin, ymax] = rec.yaw_range;
    let half = (ymax.abs() + ymin.abs()) * 0.5;
    let centre = angle_normalize_180(turret_yaw + ymin + half).to_radians();
    let (dx, dy) = (
        turret_origin[0] - player_origin[0],
        turret_origin[1] - player_origin[1],
    );
    let len = dx.hypot(dy);
    if len == 0.0 {
        return true;
    }
    let dot = (centre.cos() * dx + centre.sin() * dy) / len;
    // Retail's compare lets a NaN through; the clamp keeps `acos` off one.
    fguard::clamp(dot, -1.0, 1.0).acos().to_degrees() <= half
}

/// `turret_use` (0x52a9c)'s record half (turrets doc 4.4): the gun is
/// manned, the barrel goes where the player looks, clamped to the arcs, and
/// the returned view is the barrel's, which [`mount_sim`] snaps the player to.
pub fn mount(
    rec: &mut TurretRecord,
    slot: usize,
    player_origin: [f32; 3],
    stance: Stance,
    view: [f32; 3],
    turret_angles: [f32; 3],
) -> [f32; 3] {
    rec.owner = Some(slot);
    rec.busy = 1;
    rec.fresh_mount = true;
    rec.mount_origin = player_origin;
    rec.mount_stance = Some(stance);
    let ranges = [rec.pitch_range, rec.yaw_range];
    for i in 0..2 {
        rec.angles2[i] = fguard::clamp(
            angle_subtract(view[i], turret_angles[i]),
            ranges[i][0],
            ranges[i][1],
        );
    }
    [
        rec.angles2[0] + turret_angles[0],
        rec.angles2[1] + turret_angles[1],
        0.0,
    ]
}

/// `turret_use` (1.1d 0x52a9c, 1.5b 0x62fcc) as a gun's `useBy` calls it:
/// no reach, arc or busy test, the record half now and the player half
/// queued for his sim, his `angles` (`SetClientViewAngle`'s
/// `r.currentAngles`) at the clamped view at once. `turret_use` writes
/// through `other->client`, so a user that is no player segfaults all
/// three retail servers; vcod notifies alone there (cod11-combat.md 5.9.3). Returns false for anything not a turret.
pub fn use_by(
    host: &mut crate::game::host::GameHost,
    cx: &mut vcod_gsc::Cx,
    id: vcod_gsc::EntId,
    user: vcod_gsc::EntId,
) -> bool {
    if !host.turrets.contains_key(&id) {
        return false;
    }
    let Some(slot) = ClientSlot::of_entity(&host.ents, user).map(ClientSlot::index) else {
        return true;
    };
    let origin = host.vec_field(cx, user, "origin").to_array();
    let stance = host.clients[slot].stance;
    let aim = host.clients[slot].aim.1;
    let angles = host.vec_field(cx, id, "angles").to_array();
    let Some(rec) = host.turrets.get_mut(&id) else {
        return true;
    };
    let view = mount(rec, slot, origin, stance, [aim[0], aim[1], 0.0], angles);
    let stance = rec.def.stance;
    let field = cx.intern_folded("angles");
    let _ = host.write_field(cx, user, field, vcod_gsc::Value::Vector(view));
    host.client_sim_ops.push((
        slot,
        crate::game::host::SimOp::Mount {
            turret: id.0,
            stance,
            view,
        },
    ));
    true
}

/// `turret_use`'s player half: the view lock, the mounted bits and the view
/// snapped onto the barrel. UO's (game.mp.uo 0x6c919) writes no
/// `viewlocked`, only its entity number.
pub fn mount_sim(
    sim: &mut ClientSim,
    rule: AimRule,
    turret: u32,
    stance: TurretStance,
    view: [f32; 3],
) {
    sim.mounted_on = Some((turret, stance));
    if rule.locks_view() {
        sim.viewlocked = 1;
    }
    sim.viewlocked_ent = turret;
    sim.ps.mounted = Some(match stance {
        TurretStance::Stand => Stance::Stand,
        TurretStance::Duck => Stance::Crouch,
        TurretStance::Prone => Stance::Prone,
    });
    sim.set_view_angle(view);
}

/// The most either barrel axis turns in one frame (turrets doc 6.2, double
/// 0x758f8).
const TURRET_MAX_STEP: f32 = 15.0;

/// The `r.mins`/`r.maxs` `G_SpawnTurret` links with (0x52f75; the same pair
/// `crate::game::wire::link_box` gives `ET_TURRET`).
pub const TURRET_BOX: ([f32; 3], [f32; 3]) = ([-32.0, -32.0, 0.0], [32.0, 32.0, 56.0]);
/// `G_SpawnTurret`'s `r.contents` (0x52f39..0x52f65), which shares no bit
/// with the shot mask `0x2802031` (combat doc 14.6).
pub const TURRET_CONTENTS: i32 = 0x0020_0004;
/// `G_SpawnTurret`'s `health` for a turret whose map key left it 0
/// (0x52ee7, 0x52ef0).
pub const TURRET_HEALTH: i32 = 100;
/// What the cooldown and the loop timer drop by per server frame, whatever
/// the frame's length (turrets doc 6.3 and 6.4): a retail immediate, not
/// `sv_fps`, so it stays apart from `server::FRAME_MS`.
const TIMER_STEP_MS: i32 = 50;

/// Which patch's manned aim and mount a server runs (turrets doc 6.2 and
/// 14.3, coduo-diff.md 21.3, "Bullets and turrets").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AimRule {
    /// 1.1's 0x5201c: arc clamp, 15-degree step, view forced onto the barrel.
    V1,
    /// 1.5's 0x620d3: arc clamp only, skipped in a match timeout.
    V15,
    /// UO's 0x6b950: arc clamp only, and no `viewlocked` anywhere.
    Uo,
}

impl AimRule {
    pub fn of(p: &Cod1Wire) -> Self {
        match p.transport.version {
            v if v == PROTOCOL_V1.transport.version => AimRule::V1,
            v if v == vcod_common::net::protocol::PROTOCOL_V22.transport.version => AimRule::Uo,
            _ => AimRule::V15,
        }
    }

    /// Whether the mount, the aim and the fire write `ps.viewlocked`.
    pub fn locks_view(self) -> bool {
        self != AimRule::Uo
    }

    /// The angles the fire's `AngleVectors` reads: 1.1's the gunner's view
    /// (0x51488), 1.5's and UO's the barrel's `angles2` plus the gun's
    /// angles, each sum a float, roll 0 (1.5b 0x51193, UO 0x5a99a; turrets
    /// doc 13.8).
    pub fn fire_angles(self, view: [f32; 3], angles2: [f32; 3], gun: [f32; 3]) -> [f32; 3] {
        match self {
            AimRule::V1 => view,
            AimRule::V15 | AimRule::Uo => [angles2[0] + gun[0], angles2[1] + gun[1], 0.0],
        }
    }
}

/// The manned aim (turrets doc 6.2, 14.3): each barrel axis follows the
/// view relative to the gun, clamped to its arc, then on 1.1 limited to 15
/// degrees from where it was. Returns the view 1.1 forces when a clamp or
/// the limit bit; 1.5 and UO never force one.
pub fn aim(
    rec: &mut TurretRecord,
    rule: AimRule,
    view: [f32; 3],
    turret_angles: [f32; 3],
) -> Option<[f32; 3]> {
    let ranges = [rec.pitch_range, rec.yaw_range];
    let mut bit = false;
    for i in 0..2 {
        let mut want = angle_subtract(view[i], turret_angles[i]);
        if want < ranges[i][0] {
            want = ranges[i][0];
            bit = true;
        }
        if want > ranges[i][1] {
            want = ranges[i][1];
            bit = true;
        }
        if rule != AimRule::V1 {
            rec.angles2[i] = want;
            continue;
        }
        let step = angle_subtract(want, rec.angles2[i]);
        if step > TURRET_MAX_STEP {
            want = rec.angles2[i] + TURRET_MAX_STEP;
            bit = true;
        }
        if step < -TURRET_MAX_STEP {
            want = rec.angles2[i] - TURRET_MAX_STEP;
            bit = true;
        }
        rec.angles2[i] = want;
    }
    rec.angles2[2] = 0.0;
    rec.aimed = true;
    if rec.fresh_mount {
        rec.fresh_mount = false;
        rec.teleport_bit = !rec.teleport_bit;
    }
    (bit && rule == AimRule::V1).then(|| {
        [
            rec.angles2[0] + turret_angles[0],
            rec.angles2[1] + turret_angles[1],
            0.0,
        ]
    })
}

/// 0x521d4's cooldown half (turrets doc 6.3): whether this frame fires. The
/// attack bit is the frame's last cmd's, held rather than an edge.
pub fn fire_tick(rec: &mut TurretRecord, attack_held: bool) -> bool {
    rec.firing = false;
    rec.cooldown_ms -= TIMER_STEP_MS;
    if rec.cooldown_ms > 0 {
        return false;
    }
    rec.cooldown_ms = 0;
    // UO's 0x5bb49 holds an overheated gun; 1.1's latch never sets.
    if !attack_held || rec.overheated {
        return false;
    }
    rec.cooldown_ms = rec.def.fire_time_ms;
    rec.loop_left_ms = 3 * rec.def.fire_time_ms;
    rec.firing = true;
    // 0x5aaa9: the round's heat.
    rec.heat += rec.def.fire_heat;
    true
}

/// United Offensive's `turret_think` heat block (game.mp.uo 0x5c1f2), every
/// frame on every gun, manned or not, ahead of its gunner's end frame:
/// at full heat the latch sets and `EV_OVERHEATING` goes out; the latch
/// clears once the heat is down to half; each frame takes `cooldownRate`
/// off. Returns whether the gun raised the event this frame.
pub fn heat_tick(rec: &mut TurretRecord) -> bool {
    let mut raised = false;
    if rec.heat >= 1.0 {
        rec.overheated = true;
        rec.overheat_mark = true;
        raised = true;
    } else if rec.overheated && rec.heat <= 0.5 {
        rec.overheated = false;
    }
    if rec.heat > 0.0 {
        rec.heat -= rec.def.cooldown_rate;
    } else {
        rec.heat = 0.0;
    }
    raised
}

/// `turret_think_client`'s loop-sound block (turrets doc 6.4), after
/// [`fire_tick`] on the same frame: the `loopSound` to write and whether the
/// stop alias plays now. With no stop alias the loop stays on through the
/// frame the timer runs out, as retail's `je` past the clear leaves it.
/// `frozen` is 1.5's match timeout (0x523fd), which stops the loop with the
/// stop alias on every frame the timer still runs.
pub fn loop_tick(rec: &mut TurretRecord, loop_index: i32, frozen: bool) -> (i32, bool) {
    if rec.loop_left_ms <= 0 {
        return (0, false);
    }
    rec.loop_left_ms -= TIMER_STEP_MS;
    if frozen {
        return (0, rec.def.stop_sound.is_some());
    }
    if rec.loop_left_ms > 0 || rec.def.stop_sound.is_none() {
        return (loop_index, false);
    }
    (0, true)
}

/// 0x51488's muzzle (turrets doc 6.3): `tag_player` in the world, moved
/// along `forward` by `tag_flash`'s distance from it. `turret_controller`
/// turns `tag_aim` and `tag_aim_animated` by the barrel, so `tag_player`
/// swings about the first and `tag_flash` about the second, and the reach
/// moves with the aim (turrets doc 13.8).
pub fn muzzle(
    tags: &TurretTags,
    turret_origin: [f32; 3],
    turret_angles: [f32; 3],
    angles2: [f32; 3],
    forward: [f32; 3],
) -> [f32; 3] {
    use crate::game::spawn::transform;
    use vcod_common::x87::angles_to_axis;
    let barrel = angles_to_axis(Vec3::new(angles2[0], angles2[1], 0.0));
    let gun = angles_to_axis(turret_angles.into());
    let world = |pivot: Vec3, tag: Vec3| {
        Vec3::from(turret_origin) + transform(pivot + transform(tag - pivot, &barrel), &gun)
    };
    let player = world(tags.aim, tags.player);
    let flash = world(tags.aim_animated, tags.flash);
    let reach = (flash - player).length();
    (player + Vec3::from(forward) * reach).into()
}

/// 1.5b's and UO's muzzle (1.5b `game.mp` 0x510d5.., UO 0x5a8b0..):
/// `tag_flash` and `tag_player` off the gun's own skeleton
/// ([`GunSkel::flash_and_player`]), the reach `VectorNormalize`'s length,
/// the squared sum and its root each stored as a float (1.5b 0x32fb3,
/// UO 0x3a203), and each component of `player + forward * reach` rounded
/// once (turrets doc 13.8).
///
/// [`GunSkel::flash_and_player`]: vcod_common::turretpose::GunSkel::flash_and_player
pub fn muzzle_stored(
    gun: &GunRig,
    turret_origin: [f32; 3],
    turret_angles: [f32; 3],
    angles2: [f32; 3],
    forward: [f32; 3],
) -> [f32; 3] {
    let (flash, player) =
        gun.0
            .flash_and_player(turret_origin.into(), turret_angles.into(), angles2);
    let (flash, player) = (flash.origin, player.origin);
    let d = [0, 1, 2].map(|c| flash[c] - player[c]);
    let d = Vec3::from(d);
    let reach = (vcod_common::x87::dot(d, d) as f32 as f64).sqrt() as f32;
    let f = Vec3::from(forward).as_dvec3();
    (player.as_dvec3() + f * f64::from(reach)).as_vec3().into()
}

/// `G_DObjGetLocalTagMatrix(turret, "tag_weapon")` for 0x515a8 (turrets
/// doc 7): the tag in the gun's model space, turned with the barrel about
/// `tag_aim` the way the controller turns it.
pub fn tag_weapon_local(tags: &TurretTags, angles2: [f32; 3]) -> (Vec3, glam::Quat) {
    vcod_common::turretpose::tag_weapon_local(tags.aim, tags.weapon, angles2)
}

/// 0x515a8's trace (turrets doc 7.1): from the gun's height down to the
/// placed spot, whose z moves onto whatever the trace meets. World geometry
/// only, no entities.
pub fn lift_onto_floor(
    collision: &vcod_common::collision::CollisionWorld,
    mut at: Vec3,
    gun_z: f32,
) -> Vec3 {
    let start = Vec3::new(at.x, at.y, gun_z);
    let tr = collision.point_trace(start, at, vcod_common::collision::MASK_PLAYERSOLID, false);
    if tr.fraction < 1.0 {
        at.z = tr.endpos.z;
    }
    at
}

/// The record half of `G_ClientStopUsingTurret` (0x53054, turrets doc 8):
/// the gun is free and its loop timer spent. Returns the gunner's slot and
/// the spot and stance it mounted from, `None` for a gun nobody mans. The
/// caller writes the gun's `loopSound` 0.
pub fn release(rec: &mut TurretRecord) -> Option<(usize, [f32; 3], Option<Stance>)> {
    let slot = rec.owner.take()?;
    rec.busy = 0;
    rec.loop_left_ms = 0;
    rec.firing = false;
    rec.fresh_mount = false;
    Some((slot, rec.mount_origin, rec.mount_stance.take()))
}

/// The player half: the stance event for the saved stance, `TeleportPlayer`
/// back to the mount spot facing the current view, and the lock let go.
/// Returns `TeleportPlayer`'s temp entities for the caller to queue. The
/// stance itself is the client's to restore off the event (12.7).
pub fn release_sim(
    sim: &mut ClientSim,
    slot: usize,
    origin: [f32; 3],
    stance: Option<Stance>,
) -> Vec<crate::game::temp_entity::TempEntity> {
    if let Some(stance) = stance {
        sim.add_event(
            match stance {
                Stance::Prone => EV_STANCE_FORCE_PRONE,
                Stance::Crouch => EV_STANCE_FORCE_CROUCH,
                Stance::Stand => EV_STANCE_FORCE_STAND,
            },
            0,
        );
    }
    let temps = sim.teleport_player(slot, origin, sim.view_angles());
    sim.mounted_on = None;
    sim.set_gunner_blend(None, 0);
    sim.ps.mounted = None;
    sim.viewlocked = 0;
    sim.viewlocked_ent = ENTITYNUM_NONE;
    sim.gunfx = 0;
    sim.firing = false;
    temps
}

/// An unmanned barrel's turn per frame, 200 degrees a second (turrets doc 9).
const SLEW_STEP: f32 = 10.0;

/// `turret_think`'s 0x524cc (turrets doc 9): an unmanned barrel steps toward
/// (rest pitch, 0), each axis capped at 10 degrees on its own; the pitch is
/// then capped again against where it started, the refused part carried in
/// `angles2[2]`. The stock gun never sets the record flags that retarget the
/// second cap, so they are left out.
pub fn slew_home(rec: &mut TurretRecord) {
    let entry = rec.angles2[0];
    rec.angles2[0] += rec.angles2[2];
    let target = [rec.rest_pitch, 0.0];
    for (i, t) in target.into_iter().enumerate() {
        rec.angles2[i] += fguard::clamp(angle_subtract(t, rec.angles2[i]), -SLEW_STEP, SLEW_STEP);
    }
    let stepped = rec.angles2[0];
    rec.angles2[0] = entry + fguard::clamp(angle_subtract(stepped, entry), -SLEW_STEP, SLEW_STEP);
    rec.angles2[2] = stepped - rec.angles2[0];
}

/// One round a manned gun fired this frame, for the server's trace.
#[derive(Clone, Debug, PartialEq)]
pub struct TurretShot {
    pub slot: usize,
    /// The gun's entity number: `Bullet_Fire`'s inflictor, which a world
    /// impact names in `otherEntityNum` (cod11-turrets.md 6.3).
    pub gun: u32,
    pub muzzle: Vec3,
    pub dir: Vec3,
    pub damage: i32,
    pub rifle_bullet: bool,
}

impl TurretShot {
    /// The round's trace pass entity: `Bullet_Fire` hands the gun to
    /// `Bullet_Fire_Extended` as its first argument (1.1d 0x691b3, 1.5b
    /// 0x6dfeb, UO 0x7a90f), owned by the gunner while manned (`turret_use`
    /// 0x52ac4). The gunner's own body is not passed (cod11-turrets.md 6.3).
    pub fn pass(&self) -> crate::game::combat::Pass {
        crate::game::combat::Pass {
            ent: self.gun,
            owner: Some(self.slot as u32),
        }
    }
}

/// A turret change the host made that the sim has to follow, since the host
/// holds the record and the server the sim. A mount is queued by
/// `ScriptRuntime::item_pass` and applied right after it; a release by
/// `GameHost::free_entity` on a manned gun, applied in `ClientEndFrame`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TurretOp {
    Mount {
        slot: usize,
        turret: EntId,
    },
    Release {
        slot: usize,
        origin: [f32; 3],
        stance: Option<Stance>,
    },
}

/// The gun's loop and stop aliases as `CS_SOUNDS` indices, 0 for one the
/// table does not hold.
pub fn sound_indices(rec: &TurretRecord, cs: &[String], layout: &CsLayout) -> (i32, i32) {
    let alias = |name: &Option<String>| {
        name.as_deref()
            .and_then(|n| crate::configstrings::sound_alias_index(cs, layout, n))
            .unwrap_or(0)
    };
    (alias(&rec.def.loop_sound), alias(&rec.def.stop_sound))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_round_passes_the_gun_and_the_gunners_missiles_not_the_gunner() {
        let shot = TurretShot {
            slot: 3,
            gun: 298,
            muzzle: Vec3::ZERO,
            dir: Vec3::X,
            damage: 60,
            rifle_bullet: true,
        };
        let pass = shot.pass();
        assert!(pass.skips(298, Some(3)), "the gun");
        assert!(pass.skips(140, Some(3)), "a grenade the gunner threw");
        assert!(!pass.skips(3, None), "the gunner");
    }

    const STAND: &str = "WEAPONFILE\\weaponClass\\turret\\weaponType\\bullet\\damage\\60\\fireTime\\0.05\\rifleBullet\\1\\leftArc\\45\\rightArc\\45\\topArc\\40\\bottomArc\\40\\stance\\stand\\animHorRotateInc\\15\\loopFireSound\\weap_mg42_loop\\stopFireSound\\weap_mg42_cooldown\\useHintString\\CGAME_USEMG42";

    #[test]
    fn the_stand_file_parses_to_the_stock_turret() {
        let d = TurretDef::parse(STAND).unwrap();
        assert_eq!(
            (d.left_arc, d.right_arc, d.top_arc, d.bottom_arc),
            (45.0, 45.0, 40.0, 40.0)
        );
        assert_eq!(
            (d.damage, d.fire_time_ms, d.stance),
            (60, 50, TurretStance::Stand)
        );
        assert_eq!(d.loop_sound.as_deref(), Some("weap_mg42_loop"));
        assert_eq!(d.use_hint_string.as_deref(), Some("CGAME_USEMG42"));
        assert!(d.rifle_bullet);
    }

    /// The turret file reads as the C loader does (combat doc 0.1): name
    /// tables and keys in any case, the first value under a key, `atoi`
    /// for an int field and `atof` for a float one.
    #[test]
    fn a_turret_file_reads_as_the_c_loader_reads_it() {
        let d = TurretDef::parse(concat!(
            "WEAPONFILE\\WEAPONCLASS\\Turret\\damage\\60.9\\damage\\10",
            "\\leftarc\\45deg\\stance\\PRONE\\rifleBullet\\2",
        ))
        .unwrap();
        assert_eq!(d.damage, 60);
        assert_eq!(d.left_arc, 45.0);
        assert_eq!(d.stance, TurretStance::Prone);
        assert!(d.rifle_bullet);
    }

    #[test]
    fn spawn_keys_override_the_file_and_ranges_straddle_zero() {
        let d = TurretDef::parse(STAND).unwrap();
        let keys = TurretKeys {
            left: Some(30.0),
            top: Some(-5.0),
            damage: Some(80),
            ..Default::default()
        };
        let r = TurretRecord::new("mg42_bipod_stand_mp", d, keys, -63.0);
        assert_eq!(r.yaw_range, [-45.0, 30.0]);
        // A negative top arc still leaves 0 inside the range: [min(-top,0), max(bottom,0)].
        assert_eq!(r.pitch_range, [0.0, 40.0]);
        assert_eq!(r.dmg, 80);
        assert_eq!(r.angles2, [-63.0, 0.0, 0.0]);
    }

    /// A map's arc of 1e30, an infinity or a NaN, and a gun or view angle
    /// as large, build a record a player uses and mounts at once (SEC-080).
    #[test]
    fn hostile_arcs_and_angles_mount() {
        for bad in [1e30f32, -1e30, f32::INFINITY, f32::NAN] {
            let keys = TurretKeys {
                left: Some(bad),
                right: Some(bad),
                top: Some(bad),
                bottom: Some(bad),
                ..Default::default()
            };
            let mut r = TurretRecord::new("mg", TurretDef::parse(STAND).unwrap(), keys, 0.0);
            assert!(
                r.yaw_range
                    .iter()
                    .chain(&r.pitch_range)
                    .all(|a| a.is_finite())
            );
            usable(&r, [0.0; 3], bad, [-40.0, 0.0, 0.0], 0, true);
            mount(
                &mut r,
                0,
                [0.0; 3],
                Stance::Stand,
                [bad, bad, 0.0],
                [bad, bad, 0.0],
            );
            for [lo, hi] in [r.pitch_range, r.yaw_range] {
                assert!(angle_subtract(hi + bad, lo).abs() <= 180.0);
            }
        }
    }

    fn rec() -> TurretRecord {
        TurretRecord::new(
            "mg42_bipod_stand_mp",
            TurretDef::parse(STAND).unwrap(),
            TurretKeys::default(),
            -63.0,
        )
    }

    /// 1.5 and UO send the arcs from the first aim on, 1.1 never
    /// (`*-15-turret.bin`: 0 until the first gunner, then 40, 45, -40, -45).
    #[test]
    fn a_1_5_gun_sends_its_arcs_from_its_first_aim() {
        use vcod_common::net::protocol::{PROTOCOL_V6, PROTOCOL_V22};
        let mut r = rec();
        assert_eq!(r.wire_arcs(&PROTOCOL_V6), None);
        aim(&mut r, AimRule::V1, [0.0; 3], [0.0; 3]);
        assert_eq!(r.wire_arcs(&PROTOCOL_V1), None);
        let want = Some([40.0, 45.0, -40.0, -45.0]);
        assert_eq!(
            (r.wire_arcs(&PROTOCOL_V6), r.wire_arcs(&PROTOCOL_V22)),
            (want, want)
        );
    }

    #[test]
    fn a_player_behind_the_gun_can_use_it() {
        // Gun at the origin facing +x; player 40 units behind.
        assert!(usable(&rec(), [0.0; 3], 0.0, [-40.0, 0.0, 0.0], 0, true));
    }

    #[test]
    fn the_arc_edge_is_inclusive_and_past_it_is_refused() {
        let at = |deg: f32| {
            let r = deg.to_radians();
            [-40.0 * r.cos(), -40.0 * r.sin(), 0.0]
        };
        assert!(usable(&rec(), [0.0; 3], 0.0, at(44.9), 0, true));
        assert!(!usable(&rec(), [0.0; 3], 0.0, at(46.0), 0, true));
        assert!(
            !usable(&rec(), [0.0; 3], 0.0, [40.0, 0.0, 0.0], 0, true),
            "in front of the gun"
        );
    }

    #[test]
    fn a_busy_turret_is_not_usable() {
        let mut r = rec();
        r.busy = 1;
        assert!(!usable(&r, [0.0; 3], 0.0, [-40.0, 0.0, 0.0], 0, true));
    }

    #[test]
    fn a_held_frag_or_the_air_refuses_the_mount() {
        assert!(!usable(
            &rec(),
            [0.0; 3],
            0.0,
            [-40.0, 0.0, 0.0],
            4000,
            true
        ));
        assert!(!usable(&rec(), [0.0; 3], 0.0, [-40.0, 0.0, 0.0], 0, false));
    }

    #[test]
    fn mounting_clamps_the_view_into_the_arcs() {
        let mut r = rec();
        let view = mount(
            &mut r,
            3,
            [-40.0, 0.0, 0.0],
            Stance::Crouch,
            [0.0, 80.0, 0.0],
            [0.0, 0.0, 0.0],
        );
        assert_eq!(r.owner, Some(3));
        assert_eq!(r.busy, 1);
        assert_eq!(r.angles2[1], 45.0);
        assert_eq!(view[1], 45.0);
        assert_eq!(r.mount_stance, Some(Stance::Crouch));
        assert!(r.fresh_mount);
    }

    #[test]
    fn aim_follows_the_view_inside_the_arcs() {
        let mut r = rec();
        r.angles2 = [0.0, 0.0, 0.0];
        assert_eq!(aim(&mut r, AimRule::V1, [5.0, 10.0, 0.0], [0.0; 3]), None);
        assert_eq!((r.angles2[0], r.angles2[1]), (5.0, 10.0));
    }

    #[test]
    fn a_view_past_the_edge_clamps_to_the_near_edge() {
        let mut r = rec();
        r.angles2 = [0.0, 40.0, 0.0];
        let forced = aim(&mut r, AimRule::V1, [0.0, 170.0, 0.0], [0.0; 3]).unwrap();
        assert_eq!(r.angles2[1], 45.0);
        assert_eq!(forced[1], 45.0);
        // Past 180 the subtract wraps; the far side must still clamp to the near edge.
        r.angles2 = [0.0, -40.0, 0.0];
        aim(&mut r, AimRule::V1, [0.0, 200.0, 0.0], [0.0; 3]);
        assert_eq!(r.angles2[1], -45.0);
    }

    #[test]
    fn the_barrel_turns_at_most_fifteen_degrees_a_frame() {
        let mut r = rec();
        r.angles2 = [0.0, 0.0, 0.0];
        let forced = aim(&mut r, AimRule::V1, [0.0, 40.0, 0.0], [0.0; 3]).unwrap();
        assert_eq!(r.angles2[1], 15.0);
        assert_eq!(forced[1], 15.0);
    }

    #[test]
    fn the_forced_view_is_the_barrel_plus_the_guns_own_angles() {
        let mut r = rec();
        r.angles2 = [0.0, 0.0, 0.0];
        let forced = aim(
            &mut r,
            AimRule::V1,
            [0.0, 229.0 + 90.0, 0.0],
            [0.0, 229.0, 0.0],
        )
        .unwrap();
        assert_eq!(r.angles2[1], 15.0);
        assert_eq!(forced, [0.0, 244.0, 0.0]);
    }

    /// 1.5's 0x620d3 and UO's 0x6b950 clamp to the arcs and stop there:
    /// the barrel jumps the whole way and the view is never forced.
    #[test]
    fn a_1_5_or_uo_barrel_jumps_to_the_clamped_view() {
        for rule in [AimRule::V15, AimRule::Uo] {
            let mut r = rec();
            r.angles2 = [40.0, 0.0, 0.0];
            assert_eq!(
                aim(&mut r, rule, [0.0, 289.0, 0.0], [0.0, 229.0, 0.0]),
                None
            );
            assert_eq!((r.angles2[0], r.angles2[1]), (0.0, 45.0));
            assert_eq!(
                aim(&mut r, rule, [-60.0, 229.0, 0.0], [0.0, 229.0, 0.0]),
                None
            );
            assert_eq!((r.angles2[0], r.angles2[1]), (-40.0, 0.0));
        }
    }

    /// UO's `turret_use` and aim write only `viewlocked_entNum`
    /// (`snapshots-uo-turret.bin` rides the gun with `viewlocked` 0).
    #[test]
    fn a_uo_mount_leaves_viewlocked_alone() {
        use vcod_common::net::protocol::{PROTOCOL_V6, PROTOCOL_V22};
        assert_eq!(AimRule::of(&PROTOCOL_V1), AimRule::V1);
        assert_eq!(AimRule::of(&PROTOCOL_V6), AimRule::V15);
        assert_eq!(AimRule::of(&PROTOCOL_V22), AimRule::Uo);
        for (rule, locked) in [(AimRule::V1, 1), (AimRule::V15, 1), (AimRule::Uo, 0)] {
            let mut sim = ClientSim::spectator([0.0; 3], 0.0, [0; 3]);
            sim.become_player([0.0; 3], 0.0, [0; 3]);
            mount_sim(&mut sim, rule, 298, TurretStance::Stand, [0.0, 90.0, 0.0]);
            assert_eq!((sim.viewlocked, sim.viewlocked_ent), (locked, 298));
        }
    }

    #[test]
    fn the_first_aim_after_a_mount_flips_the_teleport_bit_once() {
        let mut r = rec();
        r.fresh_mount = true;
        aim(&mut r, AimRule::V1, [0.0; 3], [0.0; 3]);
        assert!(r.teleport_bit);
        aim(&mut r, AimRule::V1, [0.0; 3], [0.0; 3]);
        assert!(r.teleport_bit);
    }

    #[test]
    fn a_held_trigger_fires_every_frame_and_a_released_one_does_not() {
        let mut r = rec();
        assert!(fire_tick(&mut r, true));
        assert!(r.firing);
        assert!(
            fire_tick(&mut r, true),
            "fireTime 50 against a 50 ms decrement"
        );
        assert!(!fire_tick(&mut r, false));
        assert!(!r.firing);
        assert_eq!(
            r.loop_left_ms, 150,
            "3 x fireTime from the last shot; loop_tick spends it"
        );
    }

    #[test]
    fn the_loop_runs_three_fire_times_then_plays_the_stop_alias_once() {
        let mut r = rec();
        fire_tick(&mut r, true);
        let mut out = vec![];
        for _ in 0..5 {
            out.push(loop_tick(&mut r, 9, false));
        }
        assert_eq!(
            out,
            vec![(9, false), (9, false), (0, true), (0, false), (0, false)]
        );
    }

    #[test]
    fn with_no_stop_alias_the_last_loop_frame_keeps_the_loop() {
        let mut r = rec();
        r.def.stop_sound = None;
        fire_tick(&mut r, true);
        let out: Vec<_> = (0..4).map(|_| loop_tick(&mut r, 9, false)).collect();
        assert_eq!(out, vec![(9, false), (9, false), (9, false), (0, false)]);
    }

    /// UO's fire aims along the barrel, not the gunner's view: `angles2`
    /// plus the gun's angles, read under gdb on retail UO 1.51b with the
    /// forward `AngleVectors` gave (turrets doc 13.8).
    #[test]
    fn a_uo_round_leaves_along_the_barrel() {
        let a2 = [f32::from_bits(0x3f967800), f32::from_bits(0xbeecc000), 0.0];
        let fire = AimRule::Uo.fire_angles([1.0, 2.0, 3.0], a2, [0.0, 229.0, 0.0]);
        assert_eq!(
            crate::game::spawn::angle_forward(fire).map(f32::to_bits),
            [0xbf29781e, 0xbf3fcdb6, 0xbca8103c]
        );
    }

    #[test]
    fn the_muzzle_sits_the_flash_distance_along_the_view_from_tag_player() {
        let tags = TurretTags {
            aim: Vec3::new(-3.0, 0.06, 12.9),
            player: Vec3::new(-45.1, 0.0, 20.9),
            flash: Vec3::new(8.4, 0.15, 15.2),
            aim_animated: Vec3::new(-3.0, 0.06, 12.9),
            weapon: Vec3::new(-33.6, 0.0, 12.1),
        };
        let m = muzzle(&tags, [0.0; 3], [0.0; 3], [0.0; 3], [1.0, 0.0, 0.0]);
        let reach = (tags.flash - tags.player).length();
        assert!((m[0] - (-45.1 + reach)).abs() < 0.01, "{m:?}");
        assert!((m[2] - 20.9).abs() < 0.01);
        // The barrel's 90 swings tag_player about tag_aim and the gun's own 90
        // turns the model: 180 in all, so tag_player lands on +x.
        let m = muzzle(
            &tags,
            [100.0, 0.0, 0.0],
            [0.0, 90.0, 0.0],
            [0.0, 90.0, 0.0],
            [0.0, 0.0, 1.0],
        );
        let back = -3.0 - (-45.1);
        assert!((m[0] - (100.0 + back - 0.06)).abs() < 0.01, "{m:?}");
        assert!((m[2] - (20.9 + reach)).abs() < 0.01, "{m:?}");
    }

    /// `|tag_flash - tag_player|` on retail UO's gun at one gdb aim
    /// (turrets doc 13.8): 53.80326, where the bind pose reads 53.80957.
    #[test]
    fn the_muzzle_reach_moves_with_the_barrel() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let bones = vcod_common::model::load_bones(&fs, "mg42_bipod").unwrap();
        let tags = TurretTags::from_bones(&bones).unwrap();
        let reach = |a2: [f32; 3]| {
            let m = muzzle(&tags, [0.0; 3], [0.0, 229.0, 0.0], a2, [1.0, 0.0, 0.0]);
            let p = muzzle(&tags, [0.0; 3], [0.0, 229.0, 0.0], a2, [0.0; 3]);
            (Vec3::from(m) - Vec3::from(p)).x
        };
        assert!((reach([0.0; 3]) - 53.80957).abs() < 2e-5);
        assert!((reach([9.997559, 30.002686, 0.0]) - 53.80326).abs() < 2e-5);
    }

    /// Retail's muzzle on every aim of the gun dumps
    /// (`vcod-common`'s `fixtures/skel11/mp_carentan-turret-gun-*-gdb.txt`,
    /// identical on 1.5b and UO): the gun's angles2, then the forward and
    /// muzzle the fire stored, the gun at (1712, 1830, 8) facing 229.
    #[test]
    fn the_muzzle_lands_on_retail_s_bits_off_the_gun_skeleton() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let bones = vcod_common::model::load_bones(&fs, "mg42_bipod").unwrap();
        let gun = GunRig::from_bones(&bones).unwrap();
        let v = |w: [u32; 3]| w.map(f32::from_bits);
        for (a2, forward, theirs) in [
            (
                [0x411ff600, 0x41f00580, 0],
                [0xbe406005, 0xbf777ba0, 0xbe31c5d4],
                [0x44d5f135, 0x44e370fe, 0x41d62a03],
            ),
            (
                [0x3f97e000, 0x4049bc00, 0],
                [0xbf1d0a24, 0xbf4a1ae7, 0xbca9a245],
                [0x44d55716, 0x44e3dae2, 0x41e56ef0],
            ),
            (
                [0x3f967800, 0xbeecc000, 0],
                [0xbf29781e, 0xbf3fcdb6, 0xbca8103c],
                [0x44d544ae, 0x44e3ea34, 0x41e57399],
            ),
            (
                [0x3f967800, 0xbf576800, 0],
                [0xbf2abbfc, 0xbf3eada5, 0xbca8103c],
                [0x44d542ce, 0x44e3ebe0, 0x41e57399],
            ),
            (
                [0x3f951000, 0xbf66e000, 0],
                [0xbf2aef9e, 0xbf3e7fb5, 0xbca67e32],
                [0x44d54289, 0x44e3ec2d, 0x41e57841],
            ),
        ] {
            let m = muzzle_stored(
                &gun,
                [1712.0, 1830.0, 8.0],
                [0.0, 229.0, 0.0],
                v(a2),
                v(forward),
            );
            assert_eq!(m.map(f32::to_bits), theirs, "at {:?}", v(a2));
        }
    }

    #[test]
    fn release_hands_back_the_mount_spot_and_frees_the_gun() {
        let mut r = rec();
        mount(
            &mut r,
            2,
            [-40.0, 0.0, 0.0],
            Stance::Crouch,
            [0.0; 3],
            [0.0; 3],
        );
        r.loop_left_ms = 100;
        r.firing = true;
        let (slot, origin, stance) = release(&mut r).unwrap();
        assert_eq!(
            (slot, origin, stance),
            (2, [-40.0, 0.0, 0.0], Some(Stance::Crouch))
        );
        assert_eq!((r.owner, r.busy, r.loop_left_ms), (None, 0, 0));
        assert!(!r.firing && !r.fresh_mount);
        assert!(release(&mut r).is_none(), "releasing twice is a no-op");
    }

    /// The sim half (turrets doc 8 and 12.7): the stance event on the ring,
    /// back to the mount spot a unit up, 200 and 199, the lock let go.
    #[test]
    fn release_sim_puts_the_gunner_back_and_unlocks_the_view() {
        let mut sim = ClientSim::spectator([0.0; 3], 0.0, [0; 3]);
        sim.become_player([0.0; 3], 0.0, [0; 3]);
        mount_sim(
            &mut sim,
            AimRule::V1,
            298,
            TurretStance::Stand,
            [0.0, 90.0, 0.0],
        );
        sim.firing = true;
        sim.gunfx = 1;
        let seq = sim.ring.seq;
        let temps = release_sim(&mut sim, 3, [10.0, 20.0, 30.0], Some(Stance::Crouch));
        assert_eq!(sim.ring.seq, seq + 1);
        assert_eq!(sim.ring.events[(seq & 3) as usize], 141);
        assert_eq!(sim.origin(), [10.0, 20.0, 31.0]);
        let events: Vec<i32> = temps.iter().map(|t| t.event).collect();
        assert_eq!(events, vec![200, 199]);
        assert_eq!(
            (sim.viewlocked, sim.viewlocked_ent, sim.gunfx),
            (0, 1023, 0)
        );
        assert_eq!(
            (sim.mounted_on, sim.ps.mounted, sim.firing),
            (None, None, false)
        );
        assert_eq!(sim.view_angles()[1], 90.0, "the view it had on the gun");
    }

    #[test]
    fn the_saved_stance_picks_the_force_event_and_none_sends_none() {
        for (stance, event) in [
            (Some(Stance::Stand), Some(140)),
            (Some(Stance::Crouch), Some(141)),
            (Some(Stance::Prone), Some(142)),
            (None, None),
        ] {
            let mut sim = ClientSim::spectator([0.0; 3], 0.0, [0; 3]);
            sim.become_player([0.0; 3], 0.0, [0; 3]);
            release_sim(&mut sim, 0, [0.0; 3], stance);
            let got = (sim.ring.seq > 0).then(|| sim.ring.events[0]);
            assert_eq!(got, event, "{stance:?}");
        }
    }

    #[test]
    fn an_unowned_barrel_walks_home_ten_degrees_a_frame() {
        let mut r = rec(); // rest -63
        r.angles2 = [0.0, 25.0, 0.0];
        slew_home(&mut r);
        assert_eq!((r.angles2[0], r.angles2[1]), (-10.0, 15.0));
        for _ in 0..10 {
            slew_home(&mut r);
        }
        assert_eq!(r.angles2, [-63.0, 0.0, 0.0]);
    }

    /// The crouch remount's slew in the capture (turrets doc 12.8): each
    /// axis capped on its own, yaw done on a 1.6 step while pitch takes 10.
    #[test]
    fn the_captured_slew_replays() {
        let mut r = rec();
        r.rest_pitch = -72.0;
        r.angles2 = [-13.6, -41.6, 0.0];
        let want = [
            (-23.6, -31.6),
            (-33.6, -21.6),
            (-43.6, -11.6),
            (-53.6, -1.6),
            (-63.6, 0.0),
            (-72.0, 0.0),
        ];
        for (pitch, yaw) in want {
            slew_home(&mut r);
            assert!(
                (r.angles2[0] - pitch).abs() < 1e-3 && (r.angles2[1] - yaw).abs() < 1e-3,
                "{:?} against ({pitch}, {yaw})",
                r.angles2
            );
            assert_eq!(r.angles2[2], 0.0);
        }
    }

    /// Every mounted snapshot of the retail capture (turrets doc 12.2): its
    /// gun's `angles2` through [`tag_weapon_local`], `place_gunner` and the
    /// trace down onto mp_carentan's own collision, against the origin
    /// retail sent. `(line, legsAnim, angles2, origin)` per snapshot.
    #[test]
    fn every_captured_gunner_origin_replays() {
        let Some(fs) = vcod_common::testing::game_fs_11() else {
            return;
        };
        let anims = vcod_common::animtree::PlayerAnims::load(&fs).unwrap();
        let bones = vcod_common::model::load_bones(&fs, "mg42_bipod").unwrap();
        let tags = TurretTags::from_bones(&bones).unwrap();
        let bsp = vcod_common::bsp::parse(&fs.read("maps/mp/mp_carentan.bsp").unwrap()).unwrap();
        let world = crate::world::World::from_bsp(&bsp, None);
        let gun = Vec3::new(1712.0, 1830.0, 8.0);
        let turret = (gun, vcod_common::turretpose::angles_quat([0.0, 229.0, 0.0]));
        let text = std::fs::read_to_string(vcod_common::manifest_path!(
            "/tests/fixtures/turret/mp_carentan-dm-turret.txt"
        ))
        .unwrap();
        let field = |l: &str, k: &str| -> Vec<f32> {
            let v = l.split(' ').find_map(|w| w.strip_prefix(k)).unwrap();
            v.split(',').map(|x| x.parse().unwrap()).collect()
        };
        let lines: Vec<&str> = text.lines().collect();
        let mut angles2 = [0.0; 3];
        let mut frames = Vec::new();
        for (i, l) in lines.iter().enumerate() {
            if l.starts_with("!turret ") {
                angles2.copy_from_slice(&field(l, "angles2="));
            }
            if !l.starts_with("!trace ") {
                continue;
            }
            // The gun's line for this snapshot follows it when the gun changed.
            let ms = l.split(' ').find(|w| w.starts_with("ms=")).unwrap();
            if let Some(t) = lines[i + 1..]
                .iter()
                .take_while(|n| !n.starts_with("!trace "))
                .find(|n| n.starts_with("!turret ") && n.split(' ').any(|w| w == ms))
            {
                angles2.copy_from_slice(&field(t, "angles2="));
            }
            let legs = field(l, "legsAnim=")[0] as i32;
            if field(l, "viewlocked=")[0] == 0.0 || ![32, 33].contains(&(legs & 511)) {
                continue;
            }
            frames.push((i + 1, legs, angles2, Vec3::from_slice(&field(l, "origin="))));
        }
        assert_eq!(frames.len(), 260, "mounted snapshots on a turret anim");
        let (mut max, mut sum) = (0.0f32, 0.0);
        for (line, legs, a2, want) in frames {
            let place = |from: Vec3| {
                let at = vcod_common::turretpose::place_gunner(
                    &anims,
                    |n| {
                        vcod_common::xanim::load(&fs, n)
                            .ok()
                            .map(std::sync::Arc::new)
                    },
                    legs,
                    tag_weapon_local(&tags, a2),
                    turret,
                    from,
                    15.0,
                )
                .unwrap_or_else(|| panic!("line {line}: no placement"))
                .origin;
                lift_onto_floor(&world.collision, at, gun.z)
            };
            let at = place(want);
            let err = (at - want).truncate().length();
            assert!(err < 0.25, "line {line}: {at:?} vs {want:?}, off {err}");
            max = max.max(err);
            sum += err;
            // The placement keeps the height it is handed; only the trace
            // moves it, so the floor has to come from the trace.
            let sunk = place(want - Vec3::Z * 16.0);
            assert!((sunk.z - want.z).abs() < 0.05, "line {line}: z {}", sunk.z);
        }
        eprintln!(
            "placement residual over 260 snapshots: max {max:.3} mean {:.3}",
            sum / 260.0
        );
    }

    /// The same replay on UO's capture (`mp_carentan-dm-turret-uo.txt`):
    /// every snapshot the gunner sat the gun on a turret anim, his origin
    /// off ours' `place_gunner` and trace down against retail's, printed to
    /// a tenth.
    #[test]
    fn every_captured_uo_gunner_origin_replays() {
        let Some(fs) = vcod_common::testing::uo_fs() else {
            return;
        };
        let anims = vcod_common::animtree::PlayerAnims::load(&fs).unwrap();
        let bones = vcod_common::model::load_bones(&fs, "mg42_bipod").unwrap();
        let tags = TurretTags::from_bones(&bones).unwrap();
        let def = String::from_utf8(fs.read("weapons/mp/mg42_bipod_stand_mp").unwrap()).unwrap();
        let inc = TurretDef::parse(&def).unwrap().anim_hor_rotate_inc;
        let bsp = vcod_common::bsp::parse(&fs.read("maps/mp/mp_carentan.bsp").unwrap()).unwrap();
        let world = crate::world::World::from_bsp(&bsp, None);
        let gun = Vec3::new(1712.0, 1830.0, 8.0);
        let turret = (gun, vcod_common::turretpose::angles_quat([0.0, 229.0, 0.0]));
        let text = std::fs::read_to_string(vcod_common::manifest_path!(
            "/tests/fixtures/turret/mp_carentan-dm-turret-uo.txt"
        ))
        .unwrap();
        let field = |l: &str, k: &str| -> Vec<f32> {
            let v = l.split(' ').find_map(|w| w.strip_prefix(k)).unwrap();
            v.split(',').map(|x| x.parse().unwrap()).collect()
        };
        let lines: Vec<&str> = text.lines().collect();
        let mut angles2 = [0.0; 3];
        let (mut n, mut max) = (0, 0.0f32);
        for (i, l) in lines.iter().enumerate() {
            if l.starts_with("!turret ") {
                angles2.copy_from_slice(&field(l, "angles2="));
            }
            if !l.starts_with("!trace ") {
                continue;
            }
            let ms = l.split(' ').find(|w| w.starts_with("ms=")).unwrap();
            if let Some(t) = lines[i + 1..]
                .iter()
                .take_while(|n| !n.starts_with("!trace "))
                .find(|n| n.starts_with("!turret ") && n.split(' ').any(|w| w == ms))
            {
                angles2.copy_from_slice(&field(t, "angles2="));
            }
            let mounted = field(l, "eFlags=")[0] as i32 & vcod_common::net::flags::EF_MOUNTED;
            if mounted == 0 {
                continue;
            }
            let legs = field(l, "legsAnim=")[0] as i32;
            let want = Vec3::from_slice(&field(l, "origin="));
            let Some(placed) = vcod_common::turretpose::place_gunner(
                &anims,
                |n| {
                    vcod_common::xanim::load(&fs, n)
                        .ok()
                        .map(std::sync::Arc::new)
                },
                legs,
                tag_weapon_local(&tags, angles2),
                turret,
                want,
                inc,
            ) else {
                continue;
            };
            let at = lift_onto_floor(&world.collision, placed.origin, gun.z);
            let err = (at - want).length();
            assert!(err < 0.25, "line {}: {at:?} vs {want:?}, off {err}", i + 1);
            max = max.max(err);
            n += 1;
        }
        assert!(n > 100, "{n} mounted snapshots on a turret anim");
        eprintln!("UO placement residual over {n} snapshots: max {max:.3}");
    }

    #[test]
    fn the_real_stand_file_parses() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let text = String::from_utf8(fs.read("weapons/mp/mg42_bipod_stand_mp").unwrap()).unwrap();
        let d = TurretDef::parse(&text).unwrap();
        assert_eq!((d.left_arc, d.top_arc, d.fire_time_ms), (45.0, 40.0, 50));
    }

    /// UO's turret files carry the falloff keys its rounds take
    /// (coduo-diff.md 21): whole to 8000 units, 35% past 10000.
    #[test]
    fn a_uo_turret_round_falls_off_past_8000() {
        let Some(fs) = vcod_common::testing::uo_fs() else {
            return;
        };
        let text = String::from_utf8(fs.read("weapons/mp/mg42_bipod_stand_mp").unwrap()).unwrap();
        let f = TurretDef::parse(&text).unwrap().falloff;
        assert_eq!((f.min_percent, f.inner, f.outer), (35, 8000, 10000));
        assert_eq!(f.damage(8000.0, 60), 60);
        assert_eq!(f.damage(9000.0, 60), 40);
        assert_eq!(f.damage(10001.0, 60), 21);
    }
}
