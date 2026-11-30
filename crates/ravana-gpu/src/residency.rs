//! Where the game's textures live on the PC. A thread of its own wakes when
//! Windows changes the card's budget, and at least once a second, to ask
//! the card's figures, give empty blocks of texture memory back and sample
//! what holds memory. Until textures hold only the levels their views
//! show, it forecasts what that would save: each filled texture viewed
//! counts whole, and from the level its first view shows on.

pub(crate) mod fence;
mod levels;
mod room;

use std::ffi::c_void;
use std::sync::Once;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use ravana_formats::{Texture, TextureDesc};
use windows::Win32::System::Threading::WaitForSingleObject;

use crate::texture::HostTexture;

/// Milliseconds the thread waits for word of the budget between samples.
const SAMPLE_MS: u32 = 1000;

/// Groups of views of filled textures by the first level they show: 0 to
/// 4, then 5 and beyond.
static BY_LEVEL: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

/// Bytes of the filled textures viewed, made whole.
static WHOLE: AtomicU64 = AtomicU64::new(0);

/// Bytes of the same textures made from the levels their first views show.
static HELD: AtomicU64 = AtomicU64::new(0);

/// What holding only the levels views show would save.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Forecast {
    /// Groups of views of filled textures by the first level they show: 0
    /// to 4, then 5 and beyond.
    pub(crate) by_level: [u64; 6],
    /// Bytes of the filled textures viewed, made whole.
    pub(crate) whole: u64,
    /// Bytes of the same textures from the levels their first views show.
    pub(crate) held: u64,
}

/// The forecast so far.
pub(crate) fn forecast() -> Forecast {
    Forecast {
        by_level: BY_LEVEL
            .each_ref()
            .map(|count| count.load(Ordering::Relaxed)),
        whole: WHOLE.load(Ordering::Relaxed),
        held: HELD.load(Ordering::Relaxed),
    }
}

/// Counts a group of views of `texture`, the PC texture of `resource`, made
/// to show from level `first` on: in the forecast, at its first view, when
/// the game fills it.
///
/// # Safety
///
/// `resource` is a resource of Ravana's.
pub(crate) unsafe fn group_made(resource: *mut c_void, texture: &HostTexture, first: u32) {
    let Some(desc) = (unsafe { crate::resource::described(resource) }) else {
        return;
    };
    if crate::texture::written_on_gpu(desc.flags) {
        return;
    }
    let at = usize::try_from(first).map_or(5, |first| first.min(5));
    if let Some(count) = BY_LEVEL.get(at) {
        count.fetch_add(1, Ordering::Relaxed);
    }
    if !texture.first_view() {
        return;
    }
    let whole = texture.bytes();
    WHOLE.fetch_add(whole, Ordering::Relaxed);
    HELD.fetch_add(held(&desc, first, whole), Ordering::Relaxed);
}

/// Bytes of a texture of `desc` that takes `whole` bytes with every level,
/// made from the level views from `first` on would start at: the share of
/// its console bytes from that level.
fn held(desc: &TextureDesc, first: u32, whole: u64) -> u64 {
    if first == 0 || !levels::may_hold(desc) {
        return whole;
    }
    let Ok(texture) = Texture::new(desc, crate::pipes()) else {
        return whole;
    };
    let base = levels::base(desc, &texture, first);
    let Some(layout) = texture.planes.first().map(|plane| &plane.layout) else {
        return whole;
    };
    if base == 0 || layout.size == 0 {
        return whole;
    }
    let share = u128::from(whole) * u128::from(layout.bytes_from(base)) / u128::from(layout.size);
    u64::try_from(share).unwrap_or(whole)
}

/// Starts the residency thread, once.
pub(crate) fn start() {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        let spawned = std::thread::Builder::new()
            .name(String::from("ravana residency"))
            .spawn(run);
        if let Err(error) = spawned {
            tracing::warn!(target: "d3d12", %error, "no thread to follow the card's memory");
        }
    });
}

/// The residency thread: waits for word of the budget, or a second, then
/// asks the card's figures and samples what holds memory.
fn run() {
    let event = crate::budget::watch();
    loop {
        match event {
            Some(event) => {
                let _ = unsafe { WaitForSingleObject(event, SAMPLE_MS) };
            }
            None => std::thread::sleep(Duration::from_millis(u64::from(SAMPLE_MS))),
        }
        crate::budget::fresh();
        let released = crate::vram::tick();
        if released > 0 {
            tracing::debug!(target: "d3d12", mib = released >> 20, "empty blocks of texture memory given back");
        }
        crate::ledger::sample();
    }
}

/// Whether the card and the PC have room for another block of texture
/// memory made now.
pub(crate) fn room_for_block() -> bool {
    room::new_memory(crate::vram::BLOCK)
}
