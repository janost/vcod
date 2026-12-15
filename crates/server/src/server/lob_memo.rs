//! What a bot's lob probe flew (`Server::lob_probe`), kept while every
//! input of a flight holds bit for bit. A fight asks the same probe tick
//! after tick from where the thrower stands; a hit gives what a fresh
//! flight would, so the bots move as they did without it.

use crate::game::combat::PlacedModel;
use glam::Vec3;
use std::collections::{BTreeMap, HashMap};
use vcod_common::collision::CollisionWorld;

/// The per-bot memos and the world they were flown in. A level and a round
/// restart drop it whole (`Server::load_world`, `Server::map_restart`).
#[derive(Default)]
pub(super) struct LobMemo {
    world: Option<WorldKey>,
    bots: BTreeMap<usize, BotLobs>,
}

/// What a flight meets besides the thrower: which submodels clip and where
/// the movers and vehicles hold them, and the models the probe flies
/// against (a `bas` base's).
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

/// One bot's throws flown from where it stood, by the aim's bits.
struct BotLobs {
    key: ThrowerKey,
    aims: HashMap<[u32; 2], Throw>,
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
    /// The throws of the bot in `slot` standing as `key`, emptied first when
    /// the world or the bot has moved since they were flown.
    pub(super) fn throws(
        &mut self,
        world: &CollisionWorld,
        models: &[PlacedModel],
        slot: usize,
        key: ThrowerKey,
    ) -> &mut HashMap<[u32; 2], Throw> {
        if !self.world.as_ref().is_some_and(|w| w.holds(world, models)) {
            self.world = Some(WorldKey::of(world, models));
            self.bots.clear();
        }
        let bot = self.bots.entry(slot).or_insert_with(|| BotLobs {
            key,
            aims: HashMap::new(),
        });
        if bot.key != key {
            bot.key = key;
            bot.aims.clear();
        }
        &mut bot.aims
    }

    /// How many bots hold flights; the tests' read.
    #[cfg(test)]
    pub(super) fn bots_held(&self) -> usize {
        self.bots.values().filter(|b| !b.aims.is_empty()).count()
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
        let throws = memo.throws(world, &[], 0, key);
        let had = !throws.is_empty();
        throws.entry([0, 0]).or_default().flight = Some(vec![Vec3::ONE]);
        had
    }

    #[test]
    fn a_thrower_who_holds_keeps_his_flights() {
        let (w, mut memo) = (world(), LobMemo::default());
        assert!(!kept(&mut memo, &w, standing(1)));
        assert!(kept(&mut memo, &w, standing(1)));
        assert_eq!(memo.bots_held(), 1);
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
    fn a_new_weapon_or_stance_drops_the_bots_flights() {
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
        memo.throws(&w, &models, 0, standing(1))
            .entry([0, 0])
            .or_default();
        assert!(!memo.throws(&w, &models, 0, standing(1)).is_empty());
        assert!(memo.throws(&w, &[base(101.0)], 0, standing(1)).is_empty());
    }
}
