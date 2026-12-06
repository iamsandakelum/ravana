//! Texture objects the title fills, taken at its lock events as the
//! reference takes them while the registry serves slots: the last Unmap of
//! the Maps open on a texture, after a lock whose mode may write, says its
//! memory holds its contents now, so its copy is taken as never uploaded
//! and its next upload reads the memory whole, with no look at the write
//! log or the memory for it. Neither Map nor Unmap names what was written,
//! so the whole texture goes. The lock's mode comes from the title's unlock,
//! which leaves it for the Unmap it makes; an Unmap with no mode counts as
//! a write. A Map open more than two frames is one its owner keeps and does
//! not hold the event back. A texture the card renders, writes or wrote is
//! the card's and is left as it is.

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError};

use super::copies::{self, Ask, RENDER_TARGET, UNORDERED};
use super::events::placing;

/// A lock's mode that only reads.
const READ: u8 = 1;

/// The frames after which a Map still open is one its owner keeps.
const KEPT_OPEN: u64 = 2;

thread_local! {
    /// The mode of the lock the title's unlock on this thread is closing;
    /// none outside an unlock.
    static UNLOCKING: Cell<Option<u8>> = const { Cell::new(None) };
}

/// The Maps open on each texture object, by the frame each was made in,
/// and whether a lock among those closed since the last event may have
/// written.
static OPEN: LazyLock<Mutex<HashMap<usize, (Vec<u64>, bool)>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Lock events that took a copy as never uploaded, since the start.
static FILLED: AtomicU64 = AtomicU64::new(0);

/// The lock events that took a copy as never uploaded, since the start.
pub fn filled() -> u64 {
    FILLED.load(Ordering::Relaxed)
}

/// The title's unlock on this thread closes a lock of `mode`, or has
/// returned when none: left for the Unmap it makes.
pub fn unlocking(mode: Option<u8>) {
    UNLOCKING.set(mode);
}

/// A Map of the texture object `resource` gave the title its memory, while
/// the registry serves slots.
pub fn mapped(resource: usize) {
    if !placing::serving() {
        return;
    }
    OPEN.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .entry(resource)
        .or_default()
        .0
        .push(crate::frames_begun());
}

/// The title unmapped the texture object `resource`: at the last Unmap of
/// the Maps open on it, or one whose Maps left open are older than two
/// frames, after a lock that may have written, its copy is taken as never
/// uploaded, as [`super::copies::PcTexture::refill`] says; while the
/// registry serves slots.
///
/// # Safety
///
/// `resource` is a live title object.
pub unsafe fn unmapped(resource: usize) {
    if !placing::serving() {
        return;
    }
    let written = UNLOCKING.get() != Some(READ);
    let frame = crate::frames_begun();
    let event = {
        let mut open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
        match open.get_mut(&resource) {
            None => written,
            Some((maps, wrote)) => {
                maps.pop();
                *wrote |= written;
                let kept = maps.iter().all(|&made| made + KEPT_OPEN < frame);
                let event = *wrote && (maps.is_empty() || kept);
                if maps.is_empty() {
                    open.remove(&resource);
                } else if event {
                    *wrote = false;
                }
                event
            }
        }
    };
    if !event {
        return;
    }
    let Some((copy, _)) = (unsafe { copies::copy_of(resource, Ask::Peek) }) else {
        return;
    };
    if copy.is_written() || copy.flags() & (RENDER_TARGET | UNORDERED) != 0 {
        return;
    }
    copy.refill();
    FILLED.fetch_add(1, Ordering::Relaxed);
}
