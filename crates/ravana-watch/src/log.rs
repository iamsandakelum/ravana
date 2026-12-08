//! The write log: per 64 KiB page, the stamp of the query that last found
//! it written, and per 4 KiB part where the kernel said which. A query's
//! answer is not consumed by whoever asked: it goes into the log, and
//! every copy compares the log with its own taken stamps. Beside it: the
//! batch coverage (page ranges a batch query covered, under one stamp),
//! the standing submission query, and the frames in which write-back last
//! put the card's bytes into each 4 KiB page.

use std::collections::{BTreeMap, HashMap};
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{OnceLock, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

use crate::quiet;

/// Parts of a page: 4 KiB each.
pub(crate) const PARTS: usize = 16;

/// The mask of all parts of a page.
pub(crate) const WHOLE: u16 = 0xFFFF;

/// A hasher for page numbers: one multiply per key.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct PageHasher(u64);

impl Hasher for PageHasher {
    /// The hash so far.
    fn finish(&self) -> u64 {
        self.0
    }

    /// Hashes bytes one at a time; page numbers go through `write_u64`.
    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 = (self.0.rotate_left(8) ^ u64::from(byte)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        }
    }

    /// Hashes a page number.
    fn write_u64(&mut self, value: u64) {
        self.0 = (self.0 ^ value).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }
}

/// Maps keyed by page number.
pub(crate) type Pages<V> = HashMap<u64, V, BuildHasherDefault<PageHasher>>;

/// What the log holds, under its lock.
#[derive(Debug)]
pub(crate) struct State {
    /// Page → the stamp of the query that last found it written.
    pages: BTreeMap<u64, u64>,
    /// The same, for quick lookups of a few pages.
    mirror: Pages<u64>,
    /// Page → the stamp of each 4 KiB part, where the kernel said which
    /// parts; a page without an entry was written whole as far as anyone
    /// knows.
    parts: Pages<[u64; PARTS]>,
    /// Sorted, merged page ranges `[first, last)` a batch query covered.
    coverage: Vec<(u64, u64)>,
    /// The stamp of that batch query.
    coverage_stamp: u64,
    /// Whether the submission query stands for the whole submission.
    standing: bool,
}

impl State {
    /// An empty log.
    const fn new() -> Self {
        Self {
            pages: BTreeMap::new(),
            mirror: HashMap::with_hasher(BuildHasherDefault::new()),
            parts: HashMap::with_hasher(BuildHasherDefault::new()),
            coverage: Vec::new(),
            coverage_stamp: 0,
            standing: false,
        }
    }

    /// Notes page `page` written at `stamp`, in the parts of `parts`
    /// (bit `n` for part `n`), whole when parts are not kept; the page's
    /// previous stamp (0: none).
    pub(crate) fn note(&mut self, page: u64, parts: u16, stamp: u64) -> u64 {
        let previous = self.pages.insert(page, stamp).unwrap_or(0);
        self.mirror.insert(page, stamp);
        if parts == WHOLE || !crate::settings::get().page_parts() {
            self.parts.remove(&page);
        } else {
            let entry = self.parts.entry(page).or_insert([previous; PARTS]);
            for (part, slot) in entry.iter_mut().enumerate() {
                if parts & (1 << part) != 0 {
                    *slot = stamp;
                }
            }
        }
        previous
    }

    /// The parts of `page` written after `taken`: all of them without a
    /// part entry.
    pub(crate) fn parts_after(&self, page: u64, taken: u64) -> u16 {
        self.parts.get(&page).map_or(WHOLE, |stamps| {
            stamps
                .iter()
                .enumerate()
                .filter(|&(_, &stamp)| stamp > taken)
                .fold(0, |mask, (part, _)| mask | (1 << part))
        })
    }

    /// The stamp of `page`, 0 when it was never found written.
    pub(crate) fn stamp_of(&self, page: u64) -> u64 {
        self.mirror.get(&page).copied().unwrap_or(0)
    }

    /// Appends the entries of pages `[first, last)` to `out`, in page
    /// order.
    pub(crate) fn entries(&self, first: u64, last: u64, out: &mut Vec<(u64, u64)>) {
        if first < last {
            out.extend(
                self.pages
                    .range(first..last)
                    .map(|(&page, &stamp)| (page, stamp)),
            );
        }
    }

    /// Whether one coverage range holds all of pages `[first, last)`.
    pub(crate) fn covered(&self, first: u64, last: u64) -> bool {
        let at = self.coverage.partition_point(|&(_, end)| end <= first);
        self.coverage
            .get(at)
            .is_some_and(|&(start, end)| start <= first && last <= end)
    }

    /// The coverage: sorted, merged page ranges.
    pub(crate) fn coverage(&self) -> &[(u64, u64)] {
        &self.coverage
    }

    /// The coverage stamp.
    pub(crate) fn coverage_stamp(&self) -> u64 {
        self.coverage_stamp
    }

    /// Moves the coverage stamp up to `stamp`, the coverage kept, so answers
    /// from it stay at least every stamp noted since.
    pub(crate) fn lift(&mut self, stamp: u64) {
        self.coverage_stamp = self.coverage_stamp.max(stamp);
    }

    /// Makes `spans` (sorted, merged) the coverage under `stamp`.
    pub(crate) fn cover(&mut self, spans: Vec<(u64, u64)>, stamp: u64) {
        self.coverage = spans;
        self.coverage_stamp = stamp;
    }

    /// Forgets the coverage.
    pub(crate) fn uncover(&mut self) {
        self.coverage.clear();
    }

    /// Whether the submission query stands.
    pub(crate) fn standing(&self) -> bool {
        self.standing
    }

    /// Sets whether the submission query stands, and its mirror.
    pub(crate) fn set_standing(&mut self, standing: bool) {
        self.standing = standing;
        LOG.standing.store(standing, Ordering::SeqCst);
    }

    /// Whether a copy whose notes for pages `[first, last)` are `notes`
    /// (taken stamps, from the range's first page), and whose latest
    /// whole-range note holding the range is `whole` (0: none), holds
    /// every byte written there: the range is quiet or covered, and no
    /// page was found written after the copy took it.
    pub(crate) fn nothing_new(&self, first: u64, last: u64, notes: &[u64], whole: u64) -> bool {
        if !quiet::quiet(first, last) && !self.covered(first, last) {
            return false;
        }
        let Some(span) = usize::try_from(last.saturating_sub(first)).ok() else {
            return false;
        };
        let Some(notes) = notes.get(..span) else {
            return false;
        };
        if whole == 0 && notes.contains(&0) {
            return false;
        }
        if span <= 4 {
            return (first..last)
                .zip(notes)
                .all(|(page, &note)| self.stamp_of(page) <= note.max(whole));
        }
        self.pages.range(first..last).all(|(&page, &stamp)| {
            usize::try_from(page - first)
                .ok()
                .and_then(|index| notes.get(index))
                .is_some_and(|&note| stamp <= note.max(whole))
        })
    }
}

/// The log, its stamp counter and the standing mirror.
#[derive(Debug)]
pub(crate) struct Log {
    /// The log itself.
    state: RwLock<State>,
    /// The last stamp handed out; 0 means "never".
    stamp: AtomicU64,
    /// Whether the submission query stands, readable without the lock.
    standing: AtomicBool,
    /// Times a reader or writer found the lock taken.
    waits: AtomicU64,
}

/// The one write log of the process.
pub(crate) static LOG: Log = Log {
    state: RwLock::new(State::new()),
    stamp: AtomicU64::new(0),
    standing: AtomicBool::new(false),
    waits: AtomicU64::new(0),
};

impl Log {
    /// A new stamp, higher than every one handed out before.
    pub(crate) fn next_stamp(&self) -> u64 {
        self.stamp.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// A shared hold of the log, tried without waiting first.
    pub(crate) fn read(&self) -> RwLockReadGuard<'_, State> {
        if let Ok(hold) = self.state.try_read() {
            return hold;
        }
        self.waits.fetch_add(1, Ordering::Relaxed);
        self.state.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// The log to note answers in, tried without waiting first.
    pub(crate) fn write(&self) -> RwLockWriteGuard<'_, State> {
        if let Ok(hold) = self.state.try_write() {
            return hold;
        }
        self.waits.fetch_add(1, Ordering::Relaxed);
        self.state.write().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the submission query stands, without the lock.
    pub(crate) fn standing(&self) -> bool {
        self.standing.load(Ordering::SeqCst)
    }

    /// Times the lock was found taken.
    pub(crate) fn waits(&self) -> u64 {
        self.waits.load(Ordering::Relaxed)
    }
}

/// 4 KiB pages of one piece of landed frames (256 MiB of address space).
const LANDED_PIECE: usize = 1 << 16;

/// Pieces of landed frames over the user address space.
const LANDED_PIECES: usize = 1 << 19;

/// One piece of landed frames.
type FrameStamps = Box<[AtomicU32]>;

/// Per 4 KiB page, the frame (low 31 bits, plus 1; 0 never) in which
/// write-back last put the card's bytes there.
static LANDED: [OnceLock<FrameStamps>; LANDED_PIECES] = [const { OnceLock::new() }; LANDED_PIECES];

/// The 31-bit frame count with a half-range window for comparisons.
const FRAME_MASK: u64 = 0x7FFF_FFFF;

/// The slot of 4 KiB page `page`, made when `make` and missing.
fn landed_slot(page: u64, make: bool) -> Option<&'static AtomicU32> {
    let piece = LANDED.get(usize::try_from(page).ok()? / LANDED_PIECE)?;
    let index = usize::try_from(page).ok()? % LANDED_PIECE;
    let stamps = if make {
        piece.get_or_init(new_landed_piece)
    } else {
        piece.get()?
    };
    stamps.get(index)
}

/// A piece of landed frames, none noted.
fn new_landed_piece() -> FrameStamps {
    (0..LANDED_PIECE).map(|_| AtomicU32::new(0)).collect()
}

/// Notes 4 KiB page `page` landed in frame `frame`; pages past the address
/// space are never noted.
pub(crate) fn note_landed(page: u64, frame: u64) {
    if let Some(slot) = landed_slot(page, true) {
        let stamp = u32::try_from((frame & FRAME_MASK) + 1).unwrap_or(1);
        slot.store(stamp, Ordering::SeqCst);
    }
}

/// Whether 4 KiB page `page` landed at or after frame `since` and, when
/// given, at or before frame `up_to`, comparing the 31-bit frames with
/// wrap-around.
pub(crate) fn landed_between(page: u64, since: u64, up_to: Option<u64>) -> bool {
    let Some(stamp) = landed_slot(page, false).map(|slot| slot.load(Ordering::SeqCst)) else {
        return false;
    };
    if stamp == 0 {
        return false;
    }
    let noted = u64::from(stamp - 1);
    let half = 1 << 30;
    let after = (noted.wrapping_sub(since) & FRAME_MASK) < half;
    let before = up_to.is_none_or(|end| (end.wrapping_sub(noted) & FRAME_MASK) < half);
    after && before
}

#[cfg(test)]
mod tests {
    use super::{State, WHOLE, landed_between, note_landed};

    /// Case 8.8.43: part stamps of one page, noted whole and in parts, and
    /// what is written since each stamp.
    #[test]
    fn part_stamps() {
        let mut log = State::new();
        assert_eq!(log.note(7, WHOLE, 3), 0);
        assert_eq!(log.note(7, 0b10_0001, 4), 3);
        assert_eq!(log.note(7, 0b10_0000, 6), 4);
        assert_eq!(log.parts_after(7, 2), WHOLE);
        assert_eq!(log.parts_after(7, 3), 0b10_0001);
        assert_eq!(log.parts_after(7, 4), 0b10_0000);
        assert_eq!(log.parts_after(7, 5), 0b10_0000);
        assert_eq!(log.parts_after(7, 6), 0);
        assert_eq!(log.note(7, WHOLE, 8), 6);
        assert_eq!(log.parts_after(7, 7), WHOLE);
        assert_eq!(log.note(9, 0b100, 9), 0);
        assert_eq!(log.parts_after(9, 5), 0b100);
    }

    /// Case 8.9.70: landed frames compare with wrap-around, neighbours are
    /// not noted, and pages past the address space never are.
    #[test]
    fn landed_frames() {
        let page = 0x1234_5678;
        note_landed(page, 100);
        assert!(landed_between(page, 0, None));
        assert!(landed_between(page, 100, None));
        assert!(landed_between(page, 90, Some(110)));
        assert!(!landed_between(page, 101, None));
        assert!(!landed_between(page + 1, 0, None));
        assert!(!landed_between(page - 1, 0, None));
        note_landed(page + 7, (1 << 32) + 5);
        assert!(landed_between(page + 7, 1 << 32, None));
        assert!(!landed_between(page + 7, (1 << 32) + 6, None));
        let past = 1 << 36;
        note_landed(past, 3);
        assert!(!landed_between(past, 0, None));
    }
}
