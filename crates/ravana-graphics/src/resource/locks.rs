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
//! through pointers it keeps with no lock, in a window of the pager's other
//! than the one the textures lie in, so the write log never sees them, are
//! filled again at the player's write-back of each decoded set, every
//! texture object the title fills at a plane's address, with
//! `RAVANA_VIDEO_WRITEBACK` (on unless 0) or while the registry serves
//! slots: otherwise only the every-eighth-frame look at a texture the log
//! saw no write to found a new frame, and the screens in the world played
//! their videos at a few frames a second.
//!
//! The title's own texture objects at addresses, those it makes there
//! through its device, own the placed views of their memory: the registry
//! leaves those views, as it leaves views of a texture the card writes, so
//! they show the textures standing for placed views there, and the event
//! of such an object fills those textures again with its own, every
//! texture the title fills at its address.

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError};

use ravana_core::switches::{Flag, Rule};

use super::copies::{self, Ask, DEPTH_STENCIL, RENDER_TARGET, UNORDERED};
use super::events::placing;
use super::formats::{BUFFER, ResourceDescription};
use super::objects::Resource;
use crate::object::Object;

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

/// The texture objects the title made at addresses of its own, through its
/// device, by address.
static ADDRESSED: LazyLock<Mutex<HashMap<u64, Vec<usize>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Video write-backs that took a copy as never uploaded, since the start.
static VIDEO: AtomicU64 = AtomicU64::new(0);

/// Whether video planes are filled again at the player's write-back with
/// the registry not serving slots: `RAVANA_VIDEO_WRITEBACK`, on unless 0.
static VIDEO_WRITEBACK: Flag = Flag::new("RAVANA_VIDEO_WRITEBACK", Rule::OnUnlessZero);

/// Whether the video player's write-backs fill its planes again:
/// `RAVANA_VIDEO_WRITEBACK` on or the registry serving slots.
pub fn video_writebacks() -> bool {
    VIDEO_WRITEBACK.on() || placing::serving()
}

/// Copies taken as never uploaded at lock events, since the start.
static FILLED: AtomicU64 = AtomicU64::new(0);

/// What texture lies at an address whose placed views the registry leaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjectAt {
    /// A texture the card renders to, holds depth in or writes.
    Written,
    /// A texture object the title made there through its device.
    Made,
}

/// The copies taken as never uploaded at lock events, since the start.
pub fn filled() -> u64 {
    FILLED.load(Ordering::Relaxed)
}

/// The video write-backs that took a copy as never uploaded, since the
/// start.
pub fn video() -> u64 {
    VIDEO.load(Ordering::Relaxed)
}

/// Notes the texture object `resource` of `description` at `address`
/// among those the title fills, as the title makes it: neither a buffer
/// nor one the card renders to, holds depth in or writes.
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

/// Notes the texture object `resource` the title made at `address` through
/// its device, its own object there rather than one standing for placed
/// views of that memory.
pub fn note_addressed(resource: usize, address: u64) {
    ADDRESSED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .entry(address)
        .or_default()
        .push(resource);
}

/// Lets the texture object `resource` at `address` go as the title frees
/// it: its place among the textures the title fills and its own objects at
/// addresses, and its open Maps.
pub fn forget_filled(resource: usize, address: u64) {
    for table in [&AT, &ADDRESSED] {
        let mut at = table.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(objects) = at.get_mut(&address) {
            objects.retain(|&object| object != resource);
            if objects.is_empty() {
                at.remove(&address);
            }
        }
    }
    OPEN.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&resource);
}

/// What lies at `address` that owns the placed views of its memory, as the
/// reference leaves those views to it: a texture the card writes made at
/// that address, else a texture object the title made there through its
/// device; none where neither does.
pub fn object_at(address: u64) -> Option<ObjectAt> {
    if super::alias::has_writer(address) {
        return Some(ObjectAt::Written);
    }
    ADDRESSED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .contains_key(&address)
        .then_some(ObjectAt::Made)
}

/// The video player wrote back a plane whose memory starts at `address`:
/// every texture object the title fills there has its copy taken as never
/// uploaded, as at a lock's event, while [`video_writebacks`] says so;
/// the copies so taken since the start told as their count passes each
/// power of two.
pub fn video_written(address: u64) {
    if !video_writebacks() {
        return;
    }
    let taken = refill_at(address);
    let before = VIDEO.fetch_add(taken, Ordering::Relaxed);
    let total = before.saturating_add(taken);
    if taken > 0 && before.leading_zeros() != total.leading_zeros() {
        tracing::info!(target: "d3d12", total, "video planes filled again at the player's write-backs since the start (RAVANA_VIDEO_WRITEBACK)");
    }
}

/// Takes as never uploaded the copy of every texture object the title
/// fills at `address` that the card neither writes nor wrote, each held in
/// the table while it is taken, as the title frees none there before it
/// leaves the table; how many were.
fn refill_at(address: u64) -> u64 {
    let at = AT.lock().unwrap_or_else(PoisonError::into_inner);
    let objects = at.get(&address).map_or(&[][..], Vec::as_slice);
    let taken = objects
        .iter()
        .filter(|&&object| unsafe { refill(object) })
        .count();
    u64::try_from(taken).unwrap_or(u64::MAX)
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
/// uploaded, as [`super::copies::PcTexture::refill`] says, and for its own
/// object at an address that of every texture the title fills there, the
/// textures standing for placed views of its memory among them; while the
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
    let object = std::ptr::with_exposed_provenance::<std::ffi::c_void>(resource);
    let address = unsafe { Object::<Resource>::state(object) }.address();
    let taken = if addressed(resource, address) {
        refill_at(address)
    } else {
        u64::from(unsafe { refill(resource) })
    };
    FILLED.fetch_add(taken, Ordering::Relaxed);
}

/// Whether `resource` is a texture object the title made at `address`
/// through its device.
fn addressed(resource: usize, address: u64) -> bool {
    ADDRESSED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&address)
        .is_some_and(|objects| objects.contains(&resource))
}
