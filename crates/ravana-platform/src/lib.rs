//! The console platform services the game calls: the table its imports
//! bind to, the process's own facts and pace, module handles, paths and
//! library loads, exits and filters, thread priorities and the argument
//! list, the console's drives and the game's file calls through them, and
//! persistent local storage, the console's memory manager, DirectStorage,
//! the game runtime's areas, the title's life cycle and window, the
//! network guard, the GUID calls, the media source resolver's guard, the
//! graphics entry points, the registry's console model, and the audio
//! modules main's audio crate serves.
//!
//! Part of the fresh runtime, which is being written.

pub mod audio;
pub mod com;
pub mod d3d12x;
pub mod diag;
pub mod dstorage;
#[macro_use]
mod ffi;
pub mod files;
pub mod host;
pub mod imports;
pub mod kernel;
pub mod lifecycle;
pub mod loader;
pub mod media;
pub mod net;
pub mod process;
pub mod registry;
pub mod rpc;
pub mod runtime;
pub mod window;
pub mod xg;
pub mod xmem;

#[cfg(test)]
mod testing;
