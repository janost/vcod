//! The client's tools: runs over a live server and the real client frame
//! that write a report rather than judge it. `examples/client_tools.rs`
//! runs them by name; the gates they share a rig with stay in the crate.

pub mod cod2_census;
pub mod cod2_soak;
pub mod cod4_load;
pub mod cod4_sweep;

pub use crate::renderer::cod2_profile::cod2_load_profile;
pub use crate::renderer::material_keys::material_keys;
