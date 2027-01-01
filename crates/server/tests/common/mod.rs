//! vcod's own NetClient against the server, in process, over two queues.
//! `now` is advanced by hand. Shared by the tests that drive a client.

mod boot;
mod cmds;
mod combat;
mod join;
pub mod ladder;
mod lobby;
mod log;
mod netchan;
mod probe;
mod sd;
pub mod snapcull;
mod step;
pub mod tapes;
mod vehicle;

pub use boot::*;
pub use cmds::*;
pub use combat::*;
pub use join::*;
pub use lobby::{DirectInput, Lobby, Peer, exchange};
pub use log::{bones, holes, kv, phases, placed, vec3, vectors};
pub use netchan::*;
pub use probe::*;
pub use sd::*;
pub use step::*;
pub use vehicle::{Ride, ride};
