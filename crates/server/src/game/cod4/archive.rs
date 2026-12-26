//! The playerstates `SV_ArchiveSnapshot` (0x816b6a8) keeps for followers and killcams
//! (cod4-combat.md 7).

use std::rc::Rc;

use vcod_cod4::net::delta::{
    HudElem, MAX_HUDELEMS, MAX_OBJECTIVES, Objective, PlayerState, archived_angles,
};

/// A playerstate without its current HUD half, which a follower builds for himself. Frames share
/// what holds still between them.
#[derive(Clone)]
pub struct ArchivedPs {
    pub words: Rc<[u32]>,
    blocks: Rc<Blocks>,
    hud: Rc<[HudElem; MAX_HUDELEMS]>,
}

/// What a playerstate sends outside its netfields and its HUD.
#[derive(PartialEq)]
struct Blocks {
    stats: [i32; 5],
    ammo: [i32; 128],
    ammoclip: [i32; 128],
    objectives: [Objective; MAX_OBJECTIVES],
    weapon_models: [u8; 128],
    origin_sent: bool,
}

impl ArchivedPs {
    /// `last` is the client's state of the frame before.
    pub fn new(ps: &PlayerState, last: Option<&ArchivedPs>) -> ArchivedPs {
        let blocks = Blocks {
            stats: ps.stats,
            ammo: ps.ammo,
            ammoclip: ps.ammoclip,
            objectives: ps.objectives,
            weapon_models: ps.weapon_models,
            origin_sent: ps.origin_sent,
        };
        ArchivedPs {
            words: ps.words.as_slice().into(),
            blocks: match last {
                Some(l) if *l.blocks == blocks => l.blocks.clone(),
                _ => Rc::new(blocks),
            },
            hud: match last {
                Some(l) if *l.hud == ps.hud_archival => l.hud.clone(),
                _ => Rc::new(ps.hud_archival),
            },
        }
    }

    /// The state as an archived delta frame against `key` reads back.
    pub fn against(&self, key: &[u32]) -> ArchivedPs {
        let mut read = self.clone();
        archived_angles(Rc::make_mut(&mut read.words), key);
        read
    }

    pub fn to_wire(&self) -> PlayerState {
        PlayerState {
            words: self.words.to_vec(),
            stats: self.blocks.stats,
            ammo: self.blocks.ammo,
            ammoclip: self.blocks.ammoclip,
            objectives: self.blocks.objectives,
            hud_archival: *self.hud,
            hud_current: [HudElem::default(); MAX_HUDELEMS],
            weapon_models: self.blocks.weapon_models,
            origin_sent: self.blocks.origin_sent,
        }
    }
}
