//! What every server shares: `Engine<G>` with its tick and packet order over a
//! [`game::GameModule`] (docs/dev/server-tick.md), a client's link, the frame
//! archive's ring, `map_rotate`'s walk, the challenge table and the bans. Where
//! retail's engines differ the caller passes the game's rule, whose doc names
//! the addresses.

pub mod archive;
pub mod bans;
pub mod bots;
pub mod challenge;
#[cfg(test)]
mod clock_tests;
pub mod commands;
pub mod conn;
pub mod console;
pub mod contain;
#[cfg(test)]
mod contract_tests;
pub mod core;
pub mod download;
pub mod game;
pub mod gamelog;
pub mod gametype;
mod info;
pub mod link;
pub mod ratelimit;
pub mod rotation;
pub mod slot;

pub use core::{EngineCore, NetNow};
pub use game::{
    Arrival, Engine, GameModule, HeadOrder, StatusQuery, ThinkTiming, answer_status, packet, tick,
};
pub use link::Lan;
