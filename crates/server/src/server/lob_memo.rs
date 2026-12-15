//! What a bot's lob probe flew (`Server::lob_probe`), kept while every
//! input of a flight holds bit for bit. A fight asks the same probe tick
//! after tick from where the thrower stands; a hit gives what a fresh
//! flight would, so the bots move as they did without it.

use crate::game::combat::PlacedModel;
use glam::Vec3;
use std::collections::{BTreeMap, HashMap};
use vcod_common::collision::CollisionWorld;

/// The per-bot memos and the world they were flown in. A level and a round
/// restart drop it whole (`Server::load_world`, `Server::map_restart`), a
/// dropped client his own (`Server::drop_client`).
#[derive(Default)]
pub(super) struct LobMemo {
    world: Option<WorldKey>,
    bots: BTreeMap<usize, BotLobs>,
}

/// What a flight meets besides the thrower: which submodels clip and where
/// the movers and vehicles hold them, and the models the probe flies
/// against (a `bas` base's). The entity number a submodel's brushes report
/// (`CollisionWorld::set_model_entity`, read for a grenade's ground) is
/// not in it: only the map spawn sets one, and a level or restart drops the
/// memo. A caller that sets one mid-round must drop it too.
struct WorldKey {
    linked: Vec<bool>,
    placements: Vec<u32>,
    models: Vec<PlacedModel>,
}

impl WorldKey {
    fn of(world: &CollisionWorld, models: &[PlacedModel]) -> WorldKey {
        WorldKey {
            linked: (0..world.model_count())
                .map(|m| world.model_linked(m))
                .collect(),
            placements: world.placements(),
            models: models.to_vec(),
        }
    }

    fn holds(&self, world: &CollisionWorld, models: &[PlacedModel]) -> bool {
        self.placements == world.placements()
            && self.linked.len() == world.model_count()
            && self
                .linked
                .iter()
                .enumerate()
                .all(|(m, l)| *l == world.model_linked(m))
            && self.models.len() == models.len()
            && self
                .models
                .iter()
                .zip(models)
                .all(|(a, b)| same_model(a, b))
    }
}

/// Bit for bit the same model; a rebuilt surface list counts as moved.
fn same_model(a: &PlacedModel, b: &PlacedModel) -> bool {
    let bits = |v: Vec3| v.to_array().map(f32::to_bits);
    let bounds = |m: &PlacedModel| m.bounds.map(|(lo, hi)| (bits(lo), bits(hi)));
    a.id == b.id
        && bits(a.origin) == bits(b.origin)
        && a.axis.to_cols_array().map(f32::to_bits) == b.axis.to_cols_array().map(f32::to_bits)
        && std::sync::Arc::ptr_eq(&a.tris, &b.tris)
        && std::sync::Arc::ptr_eq(&a.surfs, &b.surfs)
        && a.owner == b.owner
        && a.takes_damage == b.takes_damage
        && a.body == b.body
        && bounds(a) == bounds(b)
}

/// What a throw from the thrower reads of him and his grenade: the muzzle,
/// the origin, the box, the velocity a frag carries, and the weapon (whose
/// file sets the speed, the fuse and the radius).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct ThrowerKey {
    bits: [u32; 15],
    weapon: u8,
}

impl ThrowerKey {
    pub(super) fn new(
        muzzle: Vec3,
        origin: Vec3,
        (mins, maxs): (Vec3, Vec3),
        velocity: Vec3,
        weapon: u8,
    ) -> ThrowerKey {
        let mut bits = [0; 15];
        for (i, v) in [muzzle, origin, mins, maxs, velocity].iter().enumerate() {
            bits[i * 3..i * 3 + 3].copy_from_slice(&v.to_array().map(f32::to_bits));
        }
        ThrowerKey { bits, weapon }
    }
}

/// One bot's throws flown from where it stood, by the aim's bits: those
/// of its last ask (`aims`), and of the ask before what that one did not
/// take up (`last`). A still thrower whose target moves asks new yaws
/// every tick, and only these two asks' are kept.
struct BotLobs {
    key: ThrowerKey,
    aims: HashMap<[u32; 2], Throw>,
    last: HashMap<[u32; 2], Throw>,
}

/// One ask's throws ([`LobMemo::throws`]).
pub(super) struct Kept<'a>(&'a mut BotLobs);

impl Kept<'_> {
    /// The throw along `aim`, taken up from the last ask when it flew one.
    pub(super) fn throw(&mut self, aim: [f32; 2]) -> &mut Throw {
        let bits = aim.map(f32::to_bits);
        let BotLobs { aims, last, .. } = &mut *self.0;
        aims.entry(bits)
            .or_insert_with(|| last.remove(&bits).unwrap_or_default())
    }
}

/// One aim's flight, each part flown when the probe first wants it.
#[derive(Default)]
pub(super) struct Throw {
    /// The arc's first 1.5 s in 50 ms legs against the world: each leg and
    /// its trace's fraction, up to the first leg the world stops.
    pub(super) arc: Option<Vec<(Vec3, Vec3, f32)>>,
    /// `Missiles::predict_flight`'s points.
    pub(super) flight: Option<Vec<Vec3>>,
    /// Whether the flight stays out of the thrower's reach from the
    /// earliest burst on, for the plain probe (0) and a room's (1).
    pub(super) clear: [Option<bool>; 2],
}

impl LobMemo {
    /// A new ask of the bot in `slot` standing as `key`: the throws the
    /// last ask took up, emptied first when the world or the bot has moved
    /// since they were flown.
    pub(super) fn throws(
        &mut self,
        world: &CollisionWorld,
        models: &[PlacedModel],
        slot: usize,
        key: ThrowerKey,
    ) -> Kept<'_> {
        if !self.world.as_ref().is_some_and(|w| w.holds(world, models)) {
            self.world = Some(WorldKey::of(world, models));
            self.bots.clear();
        }
        let bot = self.bots.entry(slot).or_insert_with(|| BotLobs {
            key,
            aims: HashMap::new(),
            last: HashMap::new(),
        });
        if bot.key != key {
            bot.key = key;
            bot.aims.clear();
        }
        bot.last.clear();
        std::mem::swap(&mut bot.aims, &mut bot.last);
        Kept(bot)
    }

    /// Drops the flights of the client that left `slot`.
    pub(super) fn forget(&mut self, slot: usize) {
        self.bots.remove(&slot);
    }

    /// How many bots hold flights; the tests' read.
    #[cfg(test)]
    pub(super) fn bots_held(&self) -> usize {
        self.bots
            .values()
            .filter(|b| !b.aims.is_empty() || !b.last.is_empty())
            .count()
    }

    /// How many throws the bot in `slot` holds; the tests' read.
    #[cfg(test)]
    pub(super) fn throws_held(&self, slot: usize) -> usize {
        self.bots
            .get(&slot)
            .map_or(0, |b| b.aims.len() + b.last.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn world() -> CollisionWorld {
        let lump = "{\n\"classname\" \"worldspawn\"\n}\n\
                    {\n\"classname\" \"script_brushmodel\"\n\"model\" \"*1\"\n\"origin\" \"200 0 0\"\n}\n";
        vcod_common::collision::submodel_test_world(lump, &[([-8.0, -8.0, 0.0], [8.0, 8.0, 64.0])])
    }

    fn standing(weapon: u8) -> ThrowerKey {
        let box_ = (Vec3::new(-15.0, -15.0, 0.0), Vec3::new(15.0, 15.0, 70.0));
        ThrowerKey::new(
            Vec3::new(0.0, 0.0, 60.0),
            Vec3::ZERO,
            box_,
            Vec3::ZERO,
            weapon,
        )
    }

    /// Flies one throw into the bot's memo and reports whether it was
    /// still there.
    fn kept(memo: &mut LobMemo, world: &CollisionWorld, key: ThrowerKey) -> bool {
        kept_with(memo, world, &[], key)
    }

    fn kept_with(
        memo: &mut LobMemo,
        world: &CollisionWorld,
        models: &[PlacedModel],
        key: ThrowerKey,
    ) -> bool {
        let mut throws = memo.throws(world, models, 0, key);
        let t = throws.throw([0.0, 0.0]);
        let had = t.flight.is_some();
        t.flight = Some(vec![Vec3::ONE]);
        had
    }

    #[test]
    fn a_thrower_who_holds_keeps_his_flights() {
        let (w, mut memo) = (world(), LobMemo::default());
        assert!(!kept(&mut memo, &w, standing(1)));
        assert!(kept(&mut memo, &w, standing(1)));
        assert_eq!(memo.bots_held(), 1);
    }

    /// A still thrower whose target moves asks new yaws every tick: only
    /// the last two asks' throws stay, and the pitches every ask flies stay
    /// kept.
    #[test]
    fn a_still_thrower_at_a_moving_target_keeps_two_asks_at_most() {
        let (w, mut memo) = (world(), LobMemo::default());
        for tick in 0..50 {
            let yaw = tick as f32 * 0.7;
            let mut throws = memo.throws(&w, &[], 0, standing(1));
            for pitch in 0..20 {
                throws.throw([pitch as f32 * -5.0, yaw]).flight = Some(Vec::new());
            }
            // A straight-up throw every ask: the same aim each tick.
            let up = throws.throw([-87.5, 0.0]);
            assert_eq!(up.flight.is_some(), tick > 0);
            up.flight = Some(Vec::new());
            assert!(memo.throws_held(0) <= 2 * 21);
        }
    }

    #[test]
    fn a_departed_bot_s_flights_go() {
        let (w, mut memo) = (world(), LobMemo::default());
        kept(&mut memo, &w, standing(1));
        memo.forget(0);
        assert_eq!(memo.bots_held(), 0);
        assert!(!kept(&mut memo, &w, standing(1)));
    }

    #[test]
    fn a_mover_that_moves_or_goes_drops_every_flight() {
        let (w, mut memo) = (world(), LobMemo::default());
        kept(&mut memo, &w, standing(1));
        w.set_model_pose(1, Vec3::new(201.0, 0.0, 0.0), Vec3::ZERO);
        assert!(!kept(&mut memo, &w, standing(1)));
        assert!(kept(&mut memo, &w, standing(1)));
        w.set_model_linked(1, false);
        assert!(!kept(&mut memo, &w, standing(1)));
    }

    #[test]
    fn a_new_weapon_stance_or_pace_drops_the_bots_flights() {
        let (w, mut memo) = (world(), LobMemo::default());
        kept(&mut memo, &w, standing(1));
        assert!(!kept(&mut memo, &w, standing(2)));
        let crouched = ThrowerKey::new(
            Vec3::new(0.0, 0.0, 40.0),
            Vec3::ZERO,
            (Vec3::new(-15.0, -15.0, 0.0), Vec3::new(15.0, 15.0, 50.0)),
            Vec3::ZERO,
            2,
        );
        assert!(!kept(&mut memo, &w, crouched));
        let drifting = ThrowerKey::new(
            Vec3::new(0.0, 0.0, 40.0),
            Vec3::ZERO,
            (Vec3::new(-15.0, -15.0, 0.0), Vec3::new(15.0, 15.0, 50.0)),
            Vec3::new(0.0, 0.0, -1.0),
            2,
        );
        assert!(!kept(&mut memo, &w, drifting));
    }

    #[test]
    fn a_base_model_that_moves_drops_every_flight() {
        let (w, mut memo) = (world(), LobMemo::default());
        let base = |x: f32| PlacedModel {
            id: vcod_gsc::EntId(70, 0),
            origin: Vec3::new(x, 0.0, 0.0),
            axis: glam::Mat3::IDENTITY,
            tris: std::sync::Arc::from(Vec::new()),
            surfs: std::sync::Arc::from(Vec::new()),
            owner: None,
            takes_damage: true,
            body: false,
            bounds: None,
        };
        let models = [base(100.0)];
        kept_with(&mut memo, &w, &models, standing(1));
        assert!(kept_with(&mut memo, &w, &models, standing(1)));
        assert!(!kept_with(&mut memo, &w, &[base(101.0)], standing(1)));
    }
}
