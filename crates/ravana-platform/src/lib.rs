//! The console platform services the game calls: the table its imports
//! bind to, the process's own facts and pace, module handles, paths and
//! library loads, exits and filters, thread priorities and the argument
//! list. Memory, files, storage, DirectStorage and the game runtime areas
//! follow.
//!
//! Part of the fresh runtime, which is being written.

pub mod diag;
mod ffi;
pub mod host;
pub mod imports;
pub mod kernel;
pub mod loader;
pub mod process;
