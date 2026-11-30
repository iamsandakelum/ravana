//! Memory for console fences: 64-byte slots in sections of Ravana's own
//! that are arenas like the game's memory, so a fence's value has a title
//! address that the GPU writes in queue order and programs can read through
//! the page directory. A slot given back is handed out again only once
//! every queue has passed the work submitted before it was freed.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use ravana_core::memory::{Class, Event, Section as Shown};
use ravana_sys::section::{Section, View};

use crate::timeline::Stamp;

/// Bytes of a slot.
pub(crate) const SLOT: usize = 64;

/// Bytes of a section of slots.
const CHUNK: usize = 1 << 20;

/// Slots in a section.
pub(crate) const PER_CHUNK: usize = CHUNK / SLOT;

/// The most sections of slots.
pub(crate) const CHUNKS: usize = 16;

/// The first section id Ravana gives its own sections, far past those of
/// the console memory manager.
const FIRST_ID: u64 = 1 << 62;

/// One section of slots and the view that shows it.
#[derive(Debug)]
struct Chunk {
    /// The section, kept open.
    _section: Section,
    /// The view, kept mapped.
    _view: View,
    /// The view's first byte.
    base: usize,
}

/// The sections made so far.
static CHUNK_LIST: [OnceLock<Chunk>; CHUNKS] = [const { OnceLock::new() }; CHUNKS];

/// How many sections exist.
static MADE: AtomicUsize = AtomicUsize::new(0);

/// Slots free, cooling, and the next never used.
#[derive(Debug, Default)]
struct Free {
    /// Slots free to hand out.
    ready: Vec<usize>,
    /// Slots given back and the stamp each waits for, oldest first.
    cooling: VecDeque<(usize, Stamp)>,
    /// The first slot never handed out.
    next: usize,
}

/// The slots.
static FREE: Mutex<Free> = Mutex::new(Free {
    ready: Vec::new(),
    cooling: VecDeque::new(),
    next: 0,
});

/// The slots, locked.
fn free() -> MutexGuard<'static, Free> {
    FREE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Makes section `index` of slots, shown in graphics memory and reported
/// to the GPU's view of the title's memory.
fn make_chunk(index: usize) -> Option<&'static Chunk> {
    let slot = CHUNK_LIST.get(index)?;
    if let Some(chunk) = slot.get() {
        return Some(chunk);
    }
    let section = Section::new(CHUNK)
        .inspect_err(|error| tracing::error!(target: "d3d12", %error, "no section for fences"))
        .ok()?;
    let view = section
        .map_within(crate::memory::PLACEMENT)
        .inspect_err(
            |error| tracing::error!(target: "d3d12", %error, "no view of the fence section"),
        )
        .ok()?;
    let base = view.as_ptr().expose_provenance();
    let bytes = CHUNK as u64;
    crate::title::memory_event(&Event::Mapped {
        va: base as u64,
        bytes,
        section: Shown {
            id: FIRST_ID + index as u64,
            handle: section.raw_handle().0.addr(),
            bytes,
        },
        offset: 0,
        class: Some(Class::ShaderWritable {
            write_combined: false,
        }),
    });
    let _ = slot.set(Chunk {
        _section: section,
        _view: view,
        base,
    });
    MADE.fetch_max(index + 1, Ordering::AcqRel);
    slot.get()
}

/// The address of slot `index`, if its section exists.
pub(crate) fn address(index: usize) -> Option<usize> {
    let chunk = CHUNK_LIST.get(index / PER_CHUNK)?.get()?;
    Some(chunk.base + (index % PER_CHUNK) * SLOT)
}

/// The slot holding `address` and the byte of it there, if any.
pub(crate) fn find(address: usize) -> Option<(usize, usize)> {
    let made = MADE.load(Ordering::Acquire).min(CHUNKS);
    CHUNK_LIST
        .iter()
        .take(made)
        .enumerate()
        .find_map(|(index, chunk)| {
            let base = chunk.get()?.base;
            let at = address.checked_sub(base).filter(|&at| at < CHUNK)?;
            Some((index * PER_CHUNK + at / SLOT, at % SLOT))
        })
}

/// A zeroed slot: one whose last user the GPU has passed, or a new one;
/// its index and address. `None` when no section can be made.
pub(crate) fn take() -> Option<(usize, usize)> {
    let mut free = free();
    while free
        .cooling
        .front()
        .is_some_and(|(_, stamp)| stamp.passed())
    {
        if let Some((index, _)) = free.cooling.pop_front() {
            free.ready.push(index);
        }
    }
    let index = if let Some(index) = free.ready.pop() {
        index
    } else {
        let index = free.next;
        make_chunk(index / PER_CHUNK)?;
        free.next += 1;
        index
    };
    drop(free);
    let at = address(index)?;
    unsafe { std::ptr::write_bytes(std::ptr::with_exposed_provenance_mut::<u8>(at), 0, SLOT) };
    Some((index, at))
}

/// Gives slot `index` back, to be handed out once the GPU has passed
/// `stamp`.
pub(crate) fn give(index: usize, stamp: &Stamp) {
    free().cooling.push_back((index, *stamp));
}

#[cfg(test)]
mod tests {
    use super::{SLOT, address, find, give, take};
    use crate::timeline::Stamp;

    /// Slots are zeroed, 64 bytes apart in title memory, found by any
    /// address inside them, and handed out again after they come back.
    #[test]
    fn slots() {
        let (first, at) = take().unwrap();
        let (second, next) = take().unwrap();
        assert_eq!(address(first), Some(at));
        assert_eq!(at % SLOT, 0);
        assert!((1_usize << 32..1 << 37).contains(&at));
        assert_eq!(unsafe { (at as *const u64).read() }, 0);
        assert_eq!(find(next + 0x10), Some((second, 0x10)));
        assert_eq!(find(1), None);
        unsafe { (at as *mut u64).write(7) };
        give(first, &Stamp::default());
        let (again, at_again) = take().unwrap();
        assert_eq!(address(again), Some(at_again));
        assert_eq!(unsafe { (at_again as *const u64).read() }, 0);
    }
}
