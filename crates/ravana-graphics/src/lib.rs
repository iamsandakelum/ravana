//! The console's Direct3D 12 on the PC's: copies of the game's memory,
//! descriptors, lists and draws, resources, pipelines, submission and the
//! picture on the display: the parts every graphics object is made of, the
//! console's device with its feature answers, the DXGI objects the title
//! reaches from it, and the PC's device under them, with its card's view
//! limit, memory and failures.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use ravana_core::Console;

pub mod adapter;
pub mod aftermath;
pub mod antilag;
mod card_waits;
pub mod descriptor;
pub mod device;
pub mod draw;
pub mod dxgi;
pub mod effective;
pub mod error;
pub mod failure;
pub mod features;
pub mod fence;
mod helpers;
pub mod host;
mod layer;
pub mod list;
pub mod made;
pub mod memory;
pub mod object;
pub mod output;
pub mod pacing;
pub mod phase;
pub mod pipeline;
pub mod queue;
mod radeon;
pub mod rays;
pub mod reflex;
pub mod removal;
pub mod residency;
pub mod resource;
pub mod structures;
pub mod unbuilt;
pub mod upscale;
pub mod video;
pub mod views;
pub mod xg;

#[cfg(test)]
mod tests;

/// The console the title believes it runs on, once set.
static CONSOLE: OnceLock<Console> = OnceLock::new();

/// The frames the title has begun: its waits for a frame's start that
/// ended.
static FRAMES_BEGUN: AtomicU64 = AtomicU64::new(0);

/// Sets the console the title believes it runs on, once, before it
/// starts; false when one was set already.
pub fn set_console(console: Console) -> bool {
    CONSOLE.set(console).is_ok()
}

/// The console the title believes it runs on: a Series X until set.
pub fn console() -> Console {
    CONSOLE.get().copied().unwrap_or_default()
}

/// The game's build as Ravana knows it, once set.
static BUILD: OnceLock<&'static str> = OnceLock::new();

/// Sets the game's build as Ravana knows it, such as `1.0.2.1`, once;
/// false when one was set already.
pub fn set_build(version: &'static str) -> bool {
    BUILD.set(version).is_ok()
}

/// The game's build as Ravana knows it; none when it does not.
pub fn build() -> Option<&'static str> {
    BUILD.get().copied()
}

/// The frames the title has begun so far.
pub fn frames_begun() -> u64 {
    FRAMES_BEGUN.load(Ordering::Relaxed)
}

/// Counts a frame the title begins; the frames begun so far.
pub(crate) fn frame_begun() -> u64 {
    FRAMES_BEGUN.fetch_add(1, Ordering::Relaxed) + 1
}
