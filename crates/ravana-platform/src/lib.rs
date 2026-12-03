//! The console platform services the game calls: the table its imports
//! bind to, the process's own facts and pace, module handles, paths and
//! library loads, exits and filters, thread priorities and the argument
//! list, the console's drives and the game's file calls through them, and
//! persistent local storage, and the console's memory manager.
//! DirectStorage and the other game runtime areas follow.
//!
//! Part of the fresh runtime, which is being written.

pub mod com;
pub mod diag;
pub mod dstorage;
#[macro_use]
mod ffi;
pub mod files;
pub mod host;
pub mod imports;
pub mod kernel;
pub mod loader;
pub mod process;
pub mod runtime;
pub mod xmem;

#[cfg(test)]
mod testing;
