//! Shared by the vcod client and server. No windowing, GPU or audio types in here.

// Held for the features its manifest pins, not for code.
use vcod_workspace_hack as _;

pub mod animclock;
pub mod animscript;
pub mod animtree;
pub mod asset_source;
pub mod assets;
pub mod bonetrace;
pub mod bounds;
pub mod bsp;
pub mod clipmap;
pub mod collision;
pub mod contain;
pub mod deform;
pub mod dobjanim;
pub mod fguard;
pub mod files;
pub mod game;
pub mod game_dir;
#[cfg(test)]
mod hostile_files;
pub mod iwi;
pub mod laps;
pub mod leafwalk;
pub mod libm;
pub mod localize;
pub mod manifest;
pub mod mantle;
pub mod mapworld;
pub mod material;
pub mod menu;
mod menu_precomp;
pub mod mesh;
pub mod model;
pub mod movetrace;
pub mod net;
pub mod os;
pub mod pak_checksum;
pub mod patch;
pub mod pk3;
pub mod playerpose;
pub mod pmladder;
pub mod pmove;
pub mod pmshared;
pub mod props;
pub mod rng;
pub mod shader;
pub mod skeleton;
pub mod static_light;
pub mod sun;
pub mod terrain;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
pub mod text;
pub mod tracetape;
pub mod treecheck;
pub mod turretpose;
pub mod ui_menu;
pub mod vehiclepose;
pub mod vis;
pub mod voicechat;
pub mod weapon;
pub mod weapon_table;
pub mod x87;
pub mod xanim;
pub mod xmodel;
