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
//! the card's and is left as it is. Video planes, which the decoder writes
//! through pointers it keeps with no lock, are filled again at the player's
//! write-back of each decoded set, every texture object the title fills at
//! a plane's address.

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError};

use super::copies::{self, Ask, DEPTH_STENCIL, RENDER_TARGET, UNORDERED};
use super::events::placing;
use super::formats::{BUFFER, ResourceDescription};

/// A lock's mode that only reads.
const READ: u8 = 1;

/// The frames after which a Map still open is one its owner keeps.
const KEPT_OPEN: u64 = 2;

thread_local! {
    /// The mode of the lock the title's unlock on this thread is closing;
    /// none outside an unlock.
    static UNLOCKING: Cell<Option<u8>> = const { Cell::new(None) };
}

/// The Maps open on a texture object, by the frame each was made in, and
/// whether a lock among those closed since the last event may have written.
type Open = (Vec<u64>, bool);

/// The Maps open on each texture object.
static OPEN: LazyLock<Mutex<HashMap<usize, Open>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// The texture objects the title fills, by their memory's address.
static AT: LazyLock<Mutex<HashMap<u64, Vec<usize>>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// Video write-backs that took a copy as never uploaded, since the start.
static VIDEO: AtomicU64 = AtomicU64::new(0);

/// Lock events that took a copy as never uploaded, since the start.
static FILLED: AtomicU64 = AtomicU64::new(0);

/// The lock events that took a copy as never uploaded, since the start.
pub fn filled() -> u64 {
    FILLED.load(Ordering::Relaxed)
}

/// The video write-backs that took a copy as never uploaded, since the
/// start.
pub fn video() -> u64 {
    VIDEO.load(Ordering::Relaxed)
}

/// Notes the texture object `resource` of `description` at `address` among
/// those the title fills, as the title makes it: neither a buffer nor one
/// the card renders to, holds depth in or writes.
pub fn note_filled(resource: usize, address: u64, description: &ResourceDescription) {
    if description.dimension == BUFFER
        || description.flags & (RENDER_TARGET | DEPTH_STENCIL | UNORDERED) != 0
    {
        return;
    }
    AT.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .entry(address)
        .or_default()
        .push(resource);
}

/// Lets the texture object `resource` at `address` go as the title frees
/// it, its open Maps with it.
pub fn forget_filled(resource: usize, address: u64) {
    let mut at = AT.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(objects) = at.get_mut(&address) {
        objects.retain(|&object| object != resource);
        if objects.is_empty() {
            at.remove(&address);
        }
    }
    drop(at);
    OPEN.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&resource);
}

/// The video player wrote back a plane whose memory starts at `address`:
/// every texture object the title fills there has its copy taken as never
/// uploaded, as at a lock's event, while the registry serves slots.
pub fn video_written(address: u64) {
    if !placing::serving() {
        return;
    }
    let objects = AT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&address)
        .cloned()
        .unwrap_or_default();
    for object in objects {
        if unsafe { refill(object) } {
            VIDEO.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// Takes the copy of the texture object `resource` as never uploaded unless
/// the card writes it or wrote it; whether it did.
///
/// # Safety
///
/// `resource` is a live title object.
unsafe fn refill(resource: usize) -> bool {
    let Some((copy, _)) = (unsafe { copies::copy_of(resource, Ask::Peek) }) else {
        return false;
    };
    if copy.is_written() || copy.flags() & (RENDER_TARGET | UNORDERED) != 0 {
        return false;
    }
    copy.refill();
    true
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
    if event && unsafe { refill(resource) } {
        FILLED.fetch_add(1, Ordering::Relaxed);
    }
}
