//! The page directory translated programs find the game's memory through:
//! entry `p`, at byte `8p`, holds the resource-heap index of a window and
//! the byte offset of 64 KiB page `p` in it, over 2^21 pages (128 GiB).
//! An unmapped page is `{0, 0}`, the view of nothing.
//!
//! The GPU's copy lives in video memory the CPU writes through Resizable
//! BAR, which the CPU cannot read at speed, so the CPU keeps a twin in
//! ordinary memory and writes both: the twin first, then the copy. The copy
//! is attached once the PC's device exists; entries written before then
//! reach it when it is attached.

use std::sync::atomic::{AtomicPtr, AtomicU64, Ordering};

/// The bits of a page's byte offset.
pub(crate) const PAGE_BITS: u32 = 16;

/// Bytes per page.
pub(crate) const PAGE: u64 = 1 << PAGE_BITS;

/// How many pages the directory covers: 128 GiB.
pub(crate) const PAGES: usize = 1 << 21;

/// Bytes of the directory.
pub(crate) const BYTES: u64 = PAGES as u64 * 8;

/// The entry naming byte `offset` of the view at heap index `view`.
pub(crate) fn entry(view: u32, offset: u32) -> u64 {
    u64::from(view) | u64::from(offset) << 32
}

/// The view an entry names.
pub(crate) fn view_of(entry: u64) -> u32 {
    u32::try_from(entry & 0xFFFF_FFFF).unwrap_or(0)
}

/// The byte offset in its view an entry names.
pub(crate) fn offset_of(entry: u64) -> u32 {
    u32::try_from(entry >> 32).unwrap_or(0)
}

/// Makes every entry written so far reach the GPU's copy: the copy is
/// write-combined, so stores may wait in the CPU until a store fence,
/// which every 64-bit PC has. Queues call this before each submission.
pub(crate) fn publish() {
    unsafe { std::arch::x86_64::_mm_sfence() };
}

/// The page directory: the CPU's twin, and the GPU's copy once attached.
#[derive(Debug)]
pub(crate) struct Directory {
    /// The CPU's twin, read by Ravana.
    twin: Box<[AtomicU64]>,
    /// The CPU's mapping of the GPU's copy, once attached.
    copy: AtomicPtr<u64>,
    /// Entries that name a view.
    mapped: AtomicU64,
    /// Entries written since the start.
    writes: AtomicU64,
}

impl Directory {
    /// A directory with every page unmapped and no GPU copy yet.
    pub(crate) fn new() -> Self {
        Self {
            twin: std::iter::repeat_with(|| AtomicU64::new(0))
                .take(PAGES)
                .collect(),
            copy: AtomicPtr::new(std::ptr::null_mut()),
            mapped: AtomicU64::new(0),
            writes: AtomicU64::new(0),
        }
    }

    /// The entry of page `page`; unmapped past the directory's reach.
    pub(crate) fn entry(&self, page: usize) -> u64 {
        self.twin
            .get(page)
            .map_or(0, |entry| entry.load(Ordering::Acquire))
    }

    /// Writes the entry of page `page` in the twin and then in the GPU's
    /// copy. Pages past the directory's reach are ignored.
    pub(crate) fn set(&self, page: usize, entry: u64) {
        self.set_twin(page, entry);
        self.set_copy(page, entry);
    }

    /// Writes the entry of page `page` in the twin alone, for writes the
    /// GPU's copy takes later in queue order.
    pub(crate) fn set_twin(&self, page: usize, entry: u64) {
        let Some(slot) = self.twin.get(page) else {
            return;
        };
        let old = slot.swap(entry, Ordering::AcqRel);
        match (old == 0, entry == 0) {
            (true, false) => {
                self.mapped.fetch_add(1, Ordering::Relaxed);
            }
            (false, true) => {
                self.mapped.fetch_sub(1, Ordering::Relaxed);
            }
            _ => {}
        }
        self.writes.fetch_add(1, Ordering::Relaxed);
    }

    /// Writes the entry of page `page` in the GPU's copy alone, if it is
    /// attached: one 8-byte store, which the GPU sees whole, fenced so it
    /// leaves this core's write-combining buffer before the caller goes on.
    pub(crate) fn set_copy(&self, page: usize, entry: u64) {
        let copy = self.copy.load(Ordering::Acquire);
        if copy.is_null() || page >= PAGES {
            return;
        }
        let slot = copy.wrapping_add(page);
        unsafe { slot.write_volatile(entry) };
        unsafe { std::arch::x86_64::_mm_sfence() };
    }

    /// Attaches the GPU's copy at `copy`, the CPU's mapping of [`BYTES`]
    /// bytes, and fills it from the twin a 64-byte line at a time. Each
    /// line is fenced out of the write-combining buffer before it is
    /// checked against the twin and written again until they agree, so a
    /// writer that raced the fill always lands last and no entry is lost.
    ///
    /// # Safety
    ///
    /// `copy` points to [`BYTES`] writable bytes that stay mapped as long
    /// as the directory lives.
    pub(crate) unsafe fn attach(&self, copy: *mut u64) {
        const LINE: usize = 8;
        self.copy.store(copy, Ordering::SeqCst);
        for (line, slots) in self.twin.chunks(LINE).enumerate() {
            let first = copy.wrapping_add(line * LINE);
            loop {
                let entries: [u64; LINE] = std::array::from_fn(|offset| {
                    slots
                        .get(offset)
                        .map_or(0, |slot| slot.load(Ordering::SeqCst))
                });
                for (offset, entry) in entries.iter().take(slots.len()).enumerate() {
                    unsafe { first.wrapping_add(offset).write_volatile(*entry) };
                }
                unsafe { std::arch::x86_64::_mm_sfence() };
                if slots
                    .iter()
                    .zip(entries)
                    .all(|(slot, entry)| slot.load(Ordering::SeqCst) == entry)
                {
                    break;
                }
            }
        }
    }

    /// Whether the GPU's copy is attached.
    pub(crate) fn attached(&self) -> bool {
        !self.copy.load(Ordering::Acquire).is_null()
    }

    /// How many entries name a view.
    pub(crate) fn mapped(&self) -> u64 {
        self.mapped.load(Ordering::Relaxed)
    }

    /// How many entries were written since the start.
    pub(crate) fn writes(&self) -> u64 {
        self.writes.load(Ordering::Relaxed)
    }

    /// Unmaps every page whose entry names a view in `views`; returns how
    /// many there were.
    pub(crate) fn forget_views(&self, views: std::ops::Range<u32>) -> usize {
        let mut forgotten = 0;
        for (page, slot) in self.twin.iter().enumerate() {
            let entry = slot.load(Ordering::Acquire);
            if entry != 0 && views.contains(&view_of(entry)) {
                self.set(page, 0);
                forgotten += 1;
            }
        }
        forgotten
    }

    /// Every page whose entry names a view, in order.
    pub(crate) fn mapped_pages(&self) -> Vec<usize> {
        self.twin
            .iter()
            .enumerate()
            .filter(|(_, slot)| slot.load(Ordering::Relaxed) != 0)
            .map(|(page, _)| page)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::{Directory, PAGES, entry, offset_of, view_of};

    /// Entries are the view in the low dword and the offset in the high
    /// one, as programs read them.
    #[test]
    fn entry_layout() {
        let value = entry(33, 0x1234_0000);
        assert_eq!(value.to_le_bytes()[..4], 33_u32.to_le_bytes());
        assert_eq!(value.to_le_bytes()[4..], 0x1234_0000_u32.to_le_bytes());
        assert_eq!((view_of(value), offset_of(value)), (33, 0x1234_0000));
    }

    /// The copy is filled from the twin when attached and follows every
    /// later write; pages past the reach are ignored.
    #[test]
    fn copy_follows_twin() {
        let directory = Directory::new();
        directory.set(5, entry(40, 0x10000));
        directory.set(PAGES + 3, entry(41, 0));
        let mut copy = vec![0xDEAD_u64; PAGES];
        unsafe { directory.attach(copy.as_mut_ptr()) };
        directory.set(6, entry(40, 0x20000));
        super::publish();
        directory.set_twin(7, entry(42, 0));
        assert_eq!(copy[5], entry(40, 0x10000));
        assert_eq!(copy[6], entry(40, 0x20000));
        assert_eq!(copy[7], 0);
        assert_eq!(copy[0], 0);
        assert_eq!(directory.entry(7), entry(42, 0));
        assert_eq!(directory.mapped(), 3);
        assert_eq!(directory.forget_views(40..41), 2);
        assert_eq!((copy[5], copy[6]), (0, 0));
        assert_eq!(directory.mapped_pages(), vec![7]);
    }
}
