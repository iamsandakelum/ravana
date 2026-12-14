//! The title's command allocators, lists and query heaps, their tables in
//! both layouts, the upload memory lists hand out, the PC lists they record
//! into, the state they set, their barriers, queries, value writes and
//! waits, their copies and clears, how they are handed to a queue, and a
//! check of the constants they read while they fly. The recording methods
//! not written yet warn when called.

pub mod ahead;
pub mod barrier;
pub mod beside;
pub mod card_steps;
pub mod copy;
pub mod fills_after;
pub mod flights;
pub mod found;
pub mod handoff;
pub mod host;
pub mod methods;
pub mod object;
pub mod pacing;
pub mod pending;
pub mod placed;
pub mod query;
pub mod raced;
pub mod record;
pub mod send;
pub mod staging;
pub mod state;
pub mod thin;
pub mod twins;
pub mod upload;
pub mod view_clears;
pub mod wait;
