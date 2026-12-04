//! The title's command allocators, lists and query heaps, their tables in
//! both layouts, and the upload memory lists hand out. Lists record
//! nothing yet: the PC's lists they will record into come next, and until
//! then every recording method stays unwritten, warning when called.

pub mod methods;
pub mod object;
pub mod upload;
