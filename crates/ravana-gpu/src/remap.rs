//! GPU page remaps: `CopyPageMappingsBatchX` makes ranges of GPU addresses
//! show pages of a pool the game registered, one page repeated, or
//! nothing. Ravana works out what each directory entry becomes from the
//! CPU's twin when the game calls, writes the twin then, and the GPU's copy
//! takes the same entries in the queue's order, as copies from upload
//! memory recorded on that queue.

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};

use windows::Win32::Graphics::Direct3D12::{ID3D12GraphicsCommandList, ID3D12Resource};

use crate::directory::{Directory, PAGE, PAGE_BITS, PAGES};

/// Range kind: pages of the pool from `start`, one after another.
const RUN: u32 = 0;

/// Range kind: pool page `start` at every page.
const REPEAT: u32 = 1;

/// Range kind: nothing at every page.
const UNMAP: u32 = 2;

/// Range kind: every page as it is.
const KEEP: u32 = 3;

/// The most batches or ranges one call is taken to hold; more is garbage.
const MOST: u32 = 1 << 21;

/// The page pools the game registered: address to pages.
static POOLS: Mutex<BTreeMap<u64, u32>> = Mutex::new(BTreeMap::new());

/// One batch as the game passes it: where it maps, and its ranges.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub(crate) struct Batch {
    /// The GPU address of the first page it maps.
    pub(crate) destination: u64,
    /// How many ranges it holds.
    pub(crate) count: u32,
    /// Its ranges.
    pub(crate) ranges: *const PageRange,
}

/// One range of a batch, in 64 KiB pages.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PageRange {
    /// What the pages become: [`RUN`], [`REPEAT`], [`UNMAP`] or [`KEEP`].
    pub(crate) kind: u32,
    /// The first pool page it takes.
    pub(crate) start: u32,
    /// How many pages it covers.
    pub(crate) count: u32,
}

/// Notes the page pool of `pages` pages at `address`.
pub(crate) fn register_pool(address: u64, pages: u32) {
    POOLS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(address, pages);
}

/// Forgets the page pool at `address`.
pub(crate) fn unregister_pool(address: u64) {
    POOLS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&address);
}

/// Whether a page pool is registered at `address`.
pub(crate) fn is_pool(address: u64) -> bool {
    POOLS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .contains_key(&address)
}

/// The directory writes of one remap: runs of consecutive pages and the
/// entries they take, in the order they were made.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Remap {
    /// Runs: first page, and where its entries start in `entries`.
    runs: Vec<(usize, usize)>,
    /// The entries of every run, one after another.
    entries: Vec<u64>,
    /// Ranges refused: an unknown kind, or pages outside the pool or the
    /// directory.
    refused: u32,
}

impl Remap {
    /// Works out the writes of `batches` (each a destination address and
    /// its ranges) over the pool at `pool` of `pool_pages` pages, reading
    /// the pool's entries from `directory`'s twin and writing the twin as
    /// it goes, so a later range sees an earlier one.
    pub(crate) fn plan(
        directory: &Directory,
        batches: &[(u64, &[PageRange])],
        pool: u64,
        pool_pages: u32,
    ) -> Self {
        let mut remap = Self::default();
        let pool_page = usize::try_from(pool >> PAGE_BITS).unwrap_or(usize::MAX);
        for &(destination, ranges) in batches {
            if !destination.is_multiple_of(PAGE) {
                remap.refused += u32::try_from(ranges.len()).unwrap_or(u32::MAX);
                continue;
            }
            let mut page = usize::try_from(destination >> PAGE_BITS).unwrap_or(usize::MAX);
            for range in ranges {
                let count = usize::try_from(range.count).unwrap_or(0);
                let start = usize::try_from(range.start).unwrap_or(usize::MAX);
                let inside = |pages: u32| {
                    range
                        .start
                        .checked_add(pages)
                        .is_some_and(|end| end <= pool_pages)
                };
                let source = |index: usize| {
                    pool_page
                        .checked_add(start + index)
                        .map_or(0, |at| directory.entry(at))
                };
                let entries: Option<Vec<u64>> = match range.kind {
                    RUN if inside(range.count) => Some((0..count).map(source).collect()),
                    REPEAT if inside(1) => Some(vec![source(0); count]),
                    UNMAP => Some(vec![0; count]),
                    KEEP => None,
                    _ => {
                        remap.refused += 1;
                        None
                    }
                };
                if let Some(entries) = entries {
                    remap.write(directory, page, &entries);
                }
                page = page.saturating_add(count);
            }
        }
        remap
    }

    /// Writes `entries` from page `first` into the twin and the plan,
    /// leaving out pages past the directory's reach.
    fn write(&mut self, directory: &Directory, first: usize, entries: &[u64]) {
        let room = PAGES.saturating_sub(first).min(entries.len());
        if room < entries.len() {
            self.refused += 1;
        }
        if room == 0 {
            return;
        }
        for (page, &entry) in (first..).zip(&entries[..room]) {
            directory.set_twin(page, entry);
        }
        let joins = self
            .runs
            .last()
            .is_some_and(|&(start, at)| start + (self.entries.len() - at) == first);
        if !joins {
            self.runs.push((first, self.entries.len()));
        }
        self.entries.extend_from_slice(&entries[..room]);
    }

    /// Each run: its first page and its entries.
    pub(crate) fn runs(&self) -> impl Iterator<Item = (usize, &[u64])> {
        self.runs.iter().enumerate().map(|(index, &(first, at))| {
            let end = self
                .runs
                .get(index + 1)
                .map_or(self.entries.len(), |&(_, next)| next);
            (first, &self.entries[at..end])
        })
    }

    /// How many entries it writes.
    pub(crate) fn pages(&self) -> usize {
        self.entries.len()
    }

    /// How many ranges it refused.
    pub(crate) fn refused(&self) -> u32 {
        self.refused
    }

    /// Writes its entries into the GPU's copy of `directory` now, on the
    /// CPU's timeline: right only while no queued GPU work reads the
    /// directory.
    pub(crate) fn apply_now(&self, directory: &Directory) {
        for (first, entries) in self.runs() {
            for (page, &entry) in (first..).zip(entries) {
                directory.set_copy(page, entry);
            }
        }
    }

    /// Records its writes into `list` in queue order: its entries go into
    /// `upload` (the CPU's mapping `memory` of `upload_buffer` from byte
    /// `upload_offset`, at least [`Self::upload_bytes`] long), and a copy
    /// of each run follows into the directory's GPU copy `directory`.
    /// The list must order these copies before later reads of the
    /// directory (a barrier from copy to shader reads).
    ///
    /// # Safety
    ///
    /// `memory` points to [`Self::upload_bytes`] writable bytes of
    /// `upload_buffer` from `upload_offset`, which stay unchanged until
    /// the list has run.
    #[cfg_attr(
        not(test),
        allow(dead_code, reason = "the queues record remaps in their order")
    )]
    pub(crate) unsafe fn record(
        &self,
        list: &ID3D12GraphicsCommandList,
        directory: &ID3D12Resource,
        upload_buffer: &ID3D12Resource,
        upload_offset: u64,
        memory: *mut u8,
    ) {
        let bytes: Vec<u8> = self
            .entries
            .iter()
            .flat_map(|entry| entry.to_le_bytes())
            .collect();
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), memory, bytes.len()) };
        for (index, &(first, at)) in self.runs.iter().enumerate() {
            let end = self
                .runs
                .get(index + 1)
                .map_or(self.entries.len(), |&(_, next)| next);
            unsafe {
                list.CopyBufferRegion(
                    directory,
                    first as u64 * 8,
                    upload_buffer,
                    upload_offset + at as u64 * 8,
                    (end - at) as u64 * 8,
                );
            }
        }
    }

    /// The upload bytes [`Self::record`] needs.
    #[cfg_attr(
        not(test),
        allow(dead_code, reason = "the queues record remaps in their order")
    )]
    pub(crate) fn upload_bytes(&self) -> u64 {
        self.entries.len() as u64 * 8
    }
}

/// Reads the game's batches of one call: each destination and its ranges.
/// `None` when the arrays are null or absurd.
///
/// # Safety
///
/// `batches` points to `count` batches whose ranges are readable, or is
/// null.
pub(crate) unsafe fn read_batches(
    count: u32,
    batches: *const Batch,
) -> Option<Vec<(u64, Vec<PageRange>)>> {
    if count > MOST || (batches.is_null() && count > 0) {
        return None;
    }
    let mut read = Vec::with_capacity(usize::try_from(count).ok()?);
    for index in 0..usize::try_from(count).ok()? {
        let at_batch = batches.wrapping_add(index);
        let batch = unsafe { at_batch.read_unaligned() };
        if batch.count > MOST || (batch.ranges.is_null() && batch.count > 0) {
            return None;
        }
        let mut ranges = Vec::with_capacity(usize::try_from(batch.count).ok()?);
        for at in 0..usize::try_from(batch.count).ok()? {
            let range = batch.ranges.wrapping_add(at);
            ranges.push(unsafe { range.read_unaligned() });
        }
        read.push((batch.destination, ranges));
    }
    Some(read)
}

#[cfg(test)]
mod tests {
    use super::{Batch, KEEP, PageRange, REPEAT, RUN, Remap, UNMAP, read_batches};
    use crate::directory::{Directory, PAGES, entry};

    /// A range of each kind: runs and repeats take the pool's entries,
    /// unmaps write nothing, keeps skip, and the twin follows at once.
    #[test]
    fn plans_each_kind() {
        let directory = Directory::new();
        let pool = 0x100_u64 << 16;
        for page in 0..8 {
            directory.set(0x100 + page, entry(40, u32::try_from(page).unwrap() << 16));
        }
        directory.set(0x205, entry(9, 0));
        let ranges = [
            PageRange {
                kind: RUN,
                start: 2,
                count: 3,
            },
            PageRange {
                kind: KEEP,
                start: 0,
                count: 2,
            },
            PageRange {
                kind: REPEAT,
                start: 7,
                count: 2,
            },
            PageRange {
                kind: UNMAP,
                start: 0,
                count: 1,
            },
            PageRange {
                kind: RUN,
                start: 6,
                count: 4,
            },
            PageRange {
                kind: 9,
                start: 0,
                count: 1,
            },
        ];
        let remap = Remap::plan(&directory, &[(0x200 << 16, &ranges)], pool, 8);
        let runs: Vec<(usize, Vec<u64>)> = remap
            .runs()
            .map(|(first, entries)| (first, entries.to_vec()))
            .collect();
        assert_eq!(
            runs,
            vec![
                (
                    0x200,
                    vec![entry(40, 2 << 16), entry(40, 3 << 16), entry(40, 4 << 16)]
                ),
                (0x205, vec![entry(40, 7 << 16), entry(40, 7 << 16), 0]),
            ]
        );
        assert_eq!(remap.refused(), 2);
        assert_eq!(directory.entry(0x201), entry(40, 3 << 16));
        assert_eq!(directory.entry(0x203), 0);
        assert_eq!(directory.entry(0x207), 0);
        assert_eq!(remap.pages(), 6);
    }

    /// A later range sees what an earlier one of the same call wrote, and
    /// pages past the directory's reach are left out.
    #[test]
    fn later_ranges_see_earlier_ones() {
        let directory = Directory::new();
        directory.set(0x10, entry(50, 0));
        let pool = 0x10 << 16;
        let first = [PageRange {
            kind: RUN,
            start: 0,
            count: 1,
        }];
        let second = [PageRange {
            kind: RUN,
            start: 1,
            count: 1,
        }];
        let remap = Remap::plan(
            &directory,
            &[(0x11 << 16, &first), (0x12 << 16, &second)],
            pool,
            4,
        );
        assert_eq!(directory.entry(0x12), entry(50, 0));
        assert_eq!(remap.runs().count(), 1);
        let edge = [PageRange {
            kind: UNMAP,
            start: 0,
            count: 4,
        }];
        let last = (PAGES as u64 - 2) << 16;
        let remap = Remap::plan(&directory, &[(last, &edge)], pool, 4);
        assert_eq!((remap.pages(), remap.refused()), (2, 1));
    }

    /// The game's arrays are read as laid out: 24-byte batches of 12-byte
    /// ranges.
    #[test]
    fn reads_the_games_arrays() {
        assert_eq!(size_of::<Batch>(), 24);
        assert_eq!(size_of::<PageRange>(), 12);
        let ranges = [PageRange {
            kind: RUN,
            start: 1,
            count: 2,
        }];
        let batches = [Batch {
            destination: 0x5_0000,
            count: 1,
            ranges: ranges.as_ptr(),
        }];
        let read = unsafe { read_batches(1, batches.as_ptr()) }.unwrap();
        assert_eq!(read, vec![(0x5_0000, ranges.to_vec())]);
        assert!(unsafe { read_batches(1, std::ptr::null()) }.is_none());
    }
}
