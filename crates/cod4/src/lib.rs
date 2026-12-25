//! Call of Duty 4 1.7: asset formats, each module grounded in its
//! `docs/research/cod4-*.md`. Nothing CoD1 or CoD2 reads from this crate.

#![forbid(unsafe_code)]

pub mod anim;
pub mod assets;
pub mod bullet;
pub mod collision;
pub mod drawsurf;
pub mod dynent;
pub mod fx;
pub mod fx_phys;
pub mod gunner_place;
pub mod hud;
pub mod image;
pub mod install;
pub mod light_entity;
pub mod lightgrid;
pub mod look;
pub mod map;
pub mod mapworld;
pub mod materials;
pub mod menuexp;
pub mod net;
pub mod ode;
pub mod pmove;
pub mod primarylight;
pub mod ragdoll;
pub mod rootmotion;
pub mod scriptmenu;
pub mod shock;
pub mod skel;
pub mod sound;
pub mod source;
pub mod state;
pub mod sunshadow;
pub mod techset;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
pub mod walk;
pub mod weapon_file;
pub mod xanimcalc;
pub mod xanimtree;
pub mod zone;
pub mod zone_cache;

#[cfg(test)]
mod hostile_files;
