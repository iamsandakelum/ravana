//! Title memory of Ravana's own: sections shown in graphics memory and
//! reported to the GPU's view of the title's memory like the game's, so
//! what Ravana puts there has a title address that programs reach through
//! the page directory and fixed-function work through the arenas. Copies
//! of programs' code are cut from them one after another and live as long
//! as the process; the memory lists hand the game for uploads comes in
//! chunks that go back once the GPU has passed the work that read them.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use ravana_core::memory::{Class, Event, Section as Shown};
use ravana_sys::section::{Section, View};

use crate::timeline::Stamp;

/// Bytes of a section, unless a piece needs more.
const REGION: usize = 4 << 20;

/// The first section id Ravana gives its own sections, far past those of
/// the console memory manager.
const FIRST_ID: u64 = 1 << 62;

/// The next section id of Ravana's own.
static NEXT_ID: AtomicU64 = AtomicU64::new(FIRST_ID);

/// Bytes of own memory made so far, for the heartbeat.
static MADE: AtomicU64 = AtomicU64::new(0);

/// A section id never given before, for a section of Ravana's own.
pub(crate) fn section_id() -> u64 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

/// Makes a section of `bytes`, shows it within graphics memory's range and
/// reports it, shader-writable, to the GPU's view of the title's memory;
/// the section, its view, the view's first byte and the section's id.
pub(crate) fn section(bytes: usize) -> Option<(Section, View, usize, u64)> {
    let section = Section::new(bytes)
        .inspect_err(
            |error| tracing::error!(target: "d3d12", %error, bytes, "no section of Ravana's own"),
        )
        .ok()?;
    let view = section
        .map_within(crate::memory::PLACEMENT)
        .inspect_err(|error| tracing::error!(target: "d3d12", %error, bytes, "no view of a section of Ravana's own"))
        .ok()?;
    let base = view.as_ptr().expose_provenance();
    let size = bytes as u64;
    let id = section_id();
    crate::title::memory_event(&Event::Mapped {
        va: base as u64,
        bytes: size,
        section: Shown {
            id,
            handle: section.raw_handle().0.addr(),
            bytes: size,
        },
        offset: 0,
        class: Some(Class::ShaderWritable {
            write_combined: false,
        }),
    });
    MADE.fetch_add(size, Ordering::Relaxed);
    Some((section, view, base, id))
}

/// The section pieces are being cut from.
#[derive(Debug)]
struct Region {
    /// The section, kept open.
    _section: Section,
    /// The view, kept mapped.
    _view: View,
    /// The next free byte.
    next: usize,
    /// The first byte past the view.
    end: usize,
}

/// The region in use; full ones stay alive, leaked.
static CURRENT: Mutex<Option<Region>> = Mutex::new(None);

/// A copy of `bytes` in title memory, aligned to `alignment` (a power of
/// two up to 64 KiB); its title address, or `None` when no section can be
/// made.
pub(crate) fn copy(bytes: &[u8], alignment: usize) -> Option<u64> {
    let mut current = CURRENT.lock().unwrap_or_else(PoisonError::into_inner);
    let fits = current.as_ref().is_some_and(|region| {
        region
            .next
            .checked_next_multiple_of(alignment)
            .is_some_and(|start| start + bytes.len() <= region.end)
    });
    if !fits {
        let size = bytes.len().next_multiple_of(64 << 10).max(REGION);
        let (section, view, base, _) = section(size)?;
        if let Some(full) = current.replace(Region {
            _section: section,
            _view: view,
            next: base,
            end: base + size,
        }) {
            std::mem::forget(full);
        }
    }
    let region = current.as_mut()?;
    let start = region.next.checked_next_multiple_of(alignment)?;
    let at = std::ptr::with_exposed_provenance_mut::<u8>(start);
    unsafe { at.copy_from_nonoverlapping(bytes.as_ptr(), bytes.len()) };
    region.next = start + bytes.len();
    u64::try_from(start).ok()
}

/// Bytes of own memory made so far.
pub(crate) fn made() -> u64 {
    MADE.load(Ordering::Relaxed)
}

/// Bytes of a chunk of upload memory.
pub(crate) const CHUNK: usize = 1 << 20;

/// Chunks in a section made for them.
const CHUNKS: usize = 32;

/// Chunks of upload memory: those given back with the stamp each waits
/// for, oldest first, and those never lent.
#[derive(Debug, Default)]
struct Chunks {
    /// Chunks given back and their stamps.
    given: VecDeque<(usize, Stamp)>,
    /// Chunks never lent.
    fresh: Vec<usize>,
    /// Larger pieces of their own given back, with their stamps.
    large: VecDeque<(Own, Stamp)>,
}

/// The chunks.
static CHUNK_POOL: Mutex<Chunks> = Mutex::new(Chunks {
    given: VecDeque::new(),
    fresh: Vec::new(),
    large: VecDeque::new(),
});

/// The chunks, locked.
fn chunks() -> MutexGuard<'static, Chunks> {
    CHUNK_POOL.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Makes a section of chunks; whether it could.
fn grow(pool: &mut Chunks) -> bool {
    let Some((section, view, base, _)) = section(CHUNK * CHUNKS) else {
        return false;
    };
    std::mem::forget(section);
    std::mem::forget(view);
    pool.fresh
        .extend((0..CHUNKS).rev().map(|index| base + index * CHUNK));
    true
}

/// Makes the first section of chunks, before anything else asks for
/// memory, so it opens on the GPU with the game's first arenas.
pub(crate) fn warm() {
    grow(&mut chunks());
}

/// A chunk of upload memory whose last reader the GPU has passed, or a
/// fresh one; its address, or `None` when no section can be made.
pub(crate) fn chunk() -> Option<usize> {
    let mut pool = chunks();
    if let Some(at) = pool
        .given
        .iter()
        .take(crate::pool::LOOK_AHEAD)
        .position(|(_, stamp)| stamp.passed())
    {
        return pool.given.remove(at).map(|(chunk, _)| chunk);
    }
    if pool.fresh.is_empty() && !grow(&mut pool) {
        return None;
    }
    pool.fresh.pop()
}

/// Gives chunk `chunk` back, to be lent again once the GPU has passed
/// `stamp`.
pub(crate) fn give_chunk(chunk: usize, stamp: &Stamp) {
    chunks().given.push_back((chunk, *stamp));
}

/// A section of Ravana's own lent whole: what keeps it, and where it
/// shows.
#[derive(Debug)]
pub(crate) struct Own {
    /// The section.
    _section: Section,
    /// Its view.
    _view: View,
    /// The view's first byte.
    base: usize,
    /// Its bytes.
    bytes: usize,
    /// The section's id.
    id: u64,
}

impl Own {
    /// The view's first byte.
    pub(crate) fn base(&self) -> usize {
        self.base
    }
}

impl Drop for Own {
    /// Takes it off the GPU's view of the title's memory before it goes.
    fn drop(&mut self) {
        crate::title::memory_event(&Event::Unmapped {
            va: self.base as u64,
            bytes: self.bytes as u64,
        });
        crate::title::memory_event(&Event::Released { section: self.id });
    }
}

/// A piece of `bytes` too large for a chunk, in a section of its own;
/// pieces given back whose last reader the GPU has passed go first.
pub(crate) fn large(bytes: usize) -> Option<Own> {
    let mut pool = chunks();
    while pool.large.front().is_some_and(|(_, stamp)| stamp.passed()) {
        pool.large.pop_front();
    }
    drop(pool);
    let bytes = bytes.next_multiple_of(64 << 10);
    let (section, view, base, id) = section(bytes)?;
    Some(Own {
        _section: section,
        _view: view,
        base,
        bytes,
        id,
    })
}

/// Gives a larger piece back, to go once the GPU has passed `stamp`.
pub(crate) fn give_large(piece: Own, stamp: &Stamp) {
    chunks().large.push_back((piece, *stamp));
}

#[cfg(test)]
mod tests {
    use super::{copy, section_id};

    /// Copies land aligned in graphics memory's range with the bytes given,
    /// and section ids never repeat.
    #[test]
    fn copies() {
        let first = copy(&[1, 2, 3], 256).unwrap();
        let second = copy(&[4, 5], 256).unwrap();
        assert_eq!(first % 256, 0);
        assert_eq!(second % 256, 0);
        assert!((1_u64 << 32..1 << 37).contains(&first));
        let read = unsafe {
            std::ptr::with_exposed_provenance::<[u8; 3]>(usize::try_from(first).unwrap()).read()
        };
        assert_eq!(read, [1, 2, 3]);
        assert_ne!(section_id(), section_id());
    }
}
