//! The console's Direct3D 12 on the PC's: copies of the game's memory,
//! descriptors, lists and draws, resources, pipelines, submission and the
//! picture on the display. Part of the fresh runtime, which is being
//! written: so far the parts every graphics object is made of, the
//! console's device with its feature answers, and the DXGI objects the
//! title reaches from that device.

use std::sync::OnceLock;

use ravana_core::Console;

pub mod device;
pub mod dxgi;
pub mod features;
pub mod object;

#[cfg(test)]
mod tests;

/// The console the title believes it runs on, once set.
static CONSOLE: OnceLock<Console> = OnceLock::new();

/// Sets the console the title believes it runs on, once, before it
/// starts; false when one was set already.
pub fn set_console(console: Console) -> bool {
    CONSOLE.set(console).is_ok()
}

/// The console the title believes it runs on: a Series X until set.
pub fn console() -> Console {
    CONSOLE.get().copied().unwrap_or_default()
}
