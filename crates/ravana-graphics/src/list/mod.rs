//! The title's command allocators, lists and query heaps, their tables in
//! both layouts, the upload memory lists hand out, the PC lists they record
//! into, the waits they record and how they are handed to a queue. Of the
//! recording methods only the value writes and waits are written so far;
//! the others warn when called.

pub mod handoff;
pub mod host;
pub mod methods;
pub mod object;
pub mod upload;
pub mod wait;
