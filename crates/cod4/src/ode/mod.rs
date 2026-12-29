//! Contains routines ported from the Open Dynamics Engine 0.5, Copyright (C) 2001-2004
//! Russell L. Smith, under its BSD license (LICENSE-ODE-BSD.txt beside this file). See NOTICE.
//!
//! The rigid body core iw3mp.exe 1.7 runs its ragdolls on: ODE 0.5 as IW modified it, read off the
//! binary (cod4-player-anims.md 10.4). `collide` holds each geom class's colliders and the near
//! callback (10.6, cod4-gsc.md 3.6.4..3.6.7), `phys` the frame glue each world steps through
//! (10.7.1), `geom` and `obj` worlds 0 and 1's geoms and bodies (cod4-gsc.md 3.6.3).
//! World 0 is the dynamic entities (`dynent`), 1 the launched parts and effects' physics models
//! (`play::cod4_physics`), 2 the corpses (`ragdoll::pool`, 10.7).

pub mod body;
pub mod collide;
pub mod geom;
pub mod joint;
pub mod mass;
pub mod math;
pub mod obj;
pub mod phys;
pub mod quickstep;
pub mod rotation;
pub mod world;

#[cfg(test)]
mod tests;

pub use body::{AutoDisable, Body};
pub use joint::{Joint, Kind};
pub use mass::Mass;
pub use world::{BodyId, JointId, Params, World};
