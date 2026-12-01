//! The console's Direct3D 12 for the game: the device and every object it
//! makes, laid out as the game's inlined code expects. For now the objects
//! answer as a working device whose GPU work is done as soon as it is
//! submitted, so the game keeps booting while the translation onto the
//! PC's Direct3D 12 is built behind the same objects.

mod ambient;
mod arena;
mod barrier;
mod beat;
mod budget;
mod cadence;
mod calls;
mod capture;
mod copies;
mod descriptor;
mod device;
mod digest;
mod directory;
mod display;
mod dxgi;
mod features;
mod fence;
#[cfg(test)]
mod fixed_tests;
mod frame;
mod gate;
mod group;
mod host;
mod ledger;
mod list;
mod memory;
mod mirror;
mod names;
mod object;
mod own;
mod pages;
mod partial;
mod pipeline;
mod placed;
mod pool;
mod present;
mod pressure;
mod probe;
mod queue;
mod record;
mod refresh;
mod remap;
mod removal;
mod residency;
mod resource;
mod ring;
mod sampler;
mod signature;
mod slab;
mod splash;
mod staging;
mod stats;
mod submit;
#[cfg(test)]
mod submit_tests;
mod sync;
mod target;
mod texture;
mod timeline;
mod title;
#[cfg(test)]
mod title_tests;
mod trace;
mod transfer;
mod upload;
mod view;
mod views;
mod vram;
mod waits;
mod watch;
mod xg;

use std::sync::OnceLock;

use ravana_core::Console;
use ravana_formats::Pipes;

pub use memory::{AllocRoutine, FreeRoutine, use_allocator};
pub use title::memory_event;
pub use waits::release as release_waits;

/// Shows the game's frames in `window`, the game's own window, as an
/// address.
pub fn use_window(window: usize) {
    present::start(window);
}

/// Takes `figures` as the memory held on the game's side in bytes, for the
/// memory line: what the game committed, its physical pages, its general
/// allocator's blocks and the storage workers' buffers.
pub fn use_game_memory(figures: fn() -> [usize; 4]) {
    pressure::use_game_memory(figures);
}

/// Has `listener` told where the game's frames are shown: the graphics card
/// and the display, again each time the display or its mode changes. Only
/// the first listener counts.
pub fn on_screen(listener: fn(&ravana_core::Screen)) {
    present::on_screen(listener);
}

/// The console the game is told it runs on, once configured.
static CONSOLE: OnceLock<Console> = OnceLock::new();

/// Sets the console whose GPU the device describes, and starts making the
/// PC's graphics device. Only the first call counts; without one it is a
/// Series X.
pub fn configure(console: Console) {
    if CONSOLE.set(console).is_ok() {
        host::prepare();
        pipeline::prepare();
    }
}

/// Builds pipelines of the game's pack ahead of play instead of running
/// the game, as `RAVANA_WARM` asks: `<first>+<count>` of the records of the
/// pack in the file `RAVANA_WARM_PACK` names, each told of on standard
/// output. The process's exit code.
pub fn warm(spec: &str) -> u32 {
    pipeline::warm(spec)
}

/// Tells the logo on the start screen that the game took a press of A,
/// which leaves that screen.
pub fn start_screen_left() {
    splash::pressed();
}

/// The console whose GPU the device describes.
fn console() -> Console {
    CONSOLE.get().copied().unwrap_or_default()
}

/// The pipe configuration of the console's GPU, which texture layouts
/// depend on.
fn pipes() -> Pipes {
    match console() {
        Console::SeriesX => Pipes::SeriesX,
        Console::SeriesS => Pipes::SeriesS,
    }
}

/// The address of Ravana's implementation of `name` imported from `dll`
/// (lowercase, with or without `.dll`), if Ravana has one.
pub fn find(dll: &str, name: &str) -> Option<usize> {
    let module = dll.strip_suffix(".dll").unwrap_or(dll);
    let function = match (module, name) {
        ("d3d12_xs", "D3D12XboxCreateDevice") => device::create as *const (),
        ("d3d12_xs", "D3D12SerializeVersionedRootSignature") => signature::serialize as *const (),
        ("xg_xs", "XGCreateTextureComputer") => xg::create_texture_computer as *const (),
        ("xg_xs", "XGSuggestSwizzleMode") => xg::suggest_swizzle_mode as *const (),
        _ => return None,
    };
    Some(function.addr())
}

#[cfg(test)]
mod tests {
    use super::find;

    /// Device creation resolves; other names do not.
    #[test]
    fn resolves() {
        assert!(find("d3d12_xs.dll", "D3D12XboxCreateDevice").is_some());
        assert!(find("d3d12_xs", "D3D12XboxCreateDevice").is_some());
        assert!(find("d3d12_xs.dll", "D3D12ConfigureVirtualMemoryX").is_none());
    }
}
