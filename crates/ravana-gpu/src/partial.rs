//! Textures not all of whose memory is mapped: a streaming texture whose
//! small levels are in and large ones are not, or nothing of which is in
//! yet. What such a texture's memory holds ends where the next texture's
//! begins, past its own first 4 KiB, as a game that holds only a texture's
//! small levels puts the next texture where the large ones would be. Their
//! uploads copy the levels that are theirs and mapped, smallest first, and
//! such a texture is then short. A write there queues an upload of a short
//! texture only when it meets the texture's own bytes, it is not missing
//! its first bytes, and it has not been read eight times in a row without
//! anything new; memory mapped over its bytes, or GPU pages remapped there,
//! always does, and starts the count again. So the writes of a streaming
//! pool no longer queue its unmapped textures over and over. A remap
//! queues only short textures, as before for the rest.

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

/// Reads in a row that bring nothing new after which writes no longer
/// queue a short texture.
pub(crate) const SHORT_IN_A_ROW: u32 = 8;

/// The first bytes of a texture that are its own whatever starts after.
pub(crate) const HEAD: u64 = 4 << 10;

/// A short texture's memory and how its reads went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Short {
    /// Its first byte.
    start: u64,
    /// Past the last byte that is its own.
    end: u64,
    /// Whether its first bytes are mapped.
    head: bool,
    /// Reads in a row that brought nothing new.
    in_a_row: u32,
}

/// What a read of a texture found of its memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Read {
    /// All of it was there.
    Whole,
    /// Some was missing.
    Short {
        /// Whether its first bytes were there.
        head: bool,
        /// Whether the read brought a level it had not, or changed one.
        new: bool,
    },
}

/// The short textures, by the game resource's address.
static SHORT: LazyLock<Mutex<HashMap<usize, Short>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// How many textures are short.
static COUNT: AtomicUsize = AtomicUsize::new(0);

/// Where each uploaded texture's memory starts, with how many start
/// there.
static STARTS: Mutex<BTreeMap<u64, u32>> = Mutex::new(BTreeMap::new());

/// What made the memory changes a thread reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Change {
    /// A write.
    Written,
    /// Memory mapped there.
    Mapped,
    /// GPU pages remapped there.
    Remapped,
}

thread_local! {
    /// What made the changes this thread reports.
    static CHANGE: Cell<Change> = const { Cell::new(Change::Written) };
}

/// A lock, whether or not a panicking thread held it.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Runs `touch`, which reports changed memory, as a report of memory
/// mapped there.
pub(crate) fn mapping(touch: impl FnOnce()) {
    CHANGE.set(Change::Mapped);
    touch();
    CHANGE.set(Change::Written);
}

/// GPU pages at the `bytes` from `va` now show other memory: the short
/// textures there are queued for upload.
pub(crate) fn remapped(va: u64, bytes: u64) {
    if COUNT.load(Ordering::Acquire) == 0 {
        return;
    }
    CHANGE.set(Change::Remapped);
    crate::refresh::touched(va, bytes);
    CHANGE.set(Change::Written);
}

/// Whether a change to the `bytes` from `va` queues an upload of the
/// texture of game resource `key`.
pub(crate) fn admit(key: usize, va: u64, bytes: u64) -> bool {
    let change = CHANGE.get();
    if COUNT.load(Ordering::Acquire) == 0 {
        return change != Change::Remapped;
    }
    let mut short = lock(&SHORT);
    let Some(texture) = short.get_mut(&key) else {
        return change != Change::Remapped;
    };
    admits(texture, va, bytes, change != Change::Written)
}

/// Whether a change to the `bytes` from `va`, of memory mapped or GPU
/// pages remapped when `mapping`, queues an upload of short texture
/// `texture`.
fn admits(texture: &mut Short, va: u64, bytes: u64, mapping: bool) -> bool {
    if va >= texture.end || va.saturating_add(bytes) <= texture.start {
        return false;
    }
    if mapping {
        texture.in_a_row = 0;
        return true;
    }
    texture.head && texture.in_a_row < SHORT_IN_A_ROW
}

/// Notes what a read of the texture of game resource `key`, whose own
/// memory is `[start, end)`, found.
pub(crate) fn read(key: usize, start: u64, end: u64, read: Read) {
    let mut short = lock(&SHORT);
    match read {
        Read::Whole => {
            if short.remove(&key).is_some() {
                COUNT.fetch_sub(1, Ordering::AcqRel);
            }
        }
        Read::Short { head, new } => {
            let texture = short.entry(key).or_insert_with(|| {
                COUNT.fetch_add(1, Ordering::AcqRel);
                Short {
                    start,
                    end,
                    head,
                    in_a_row: 0,
                }
            });
            *texture = Short {
                start,
                end,
                head,
                in_a_row: if new {
                    0
                } else {
                    texture.in_a_row.saturating_add(1)
                },
            };
        }
    }
}

/// Forgets the texture of game resource `key`, whose memory started at
/// `start`, which is gone.
pub(crate) fn forget(key: usize, start: u64) {
    if lock(&SHORT).remove(&key).is_some() {
        COUNT.fetch_sub(1, Ordering::AcqRel);
    }
    let mut starts = lock(&STARTS);
    if let Some(count) = starts.get_mut(&start) {
        *count -= 1;
        if *count == 0 {
            starts.remove(&start);
        }
    }
}

/// Notes a texture whose memory starts at `start`.
pub(crate) fn begins(start: u64) {
    *lock(&STARTS).entry(start).or_insert(0) += 1;
}

/// Where the memory of a texture from `start` to `end` that is not all
/// mapped stops being its own: where the next texture starts past its
/// first [`HEAD`] bytes, or `end`.
pub(crate) fn end(start: u64, end: u64) -> u64 {
    let head = start.saturating_add(HEAD.min(end.saturating_sub(start)));
    lock(&STARTS)
        .range(head..end)
        .next()
        .map_or(end, |(&next, _)| next)
}

/// How many textures are short.
pub(crate) fn waiting() -> usize {
    COUNT.load(Ordering::Acquire)
}

#[cfg(test)]
mod tests {
    use super::{SHORT_IN_A_ROW, Short, admits, begins, end, forget};

    /// Writes stop queueing a short texture after eight reads in a row
    /// brought nothing; a mapping starts the count again; writes past its
    /// own bytes never queue it, nor any write while its first bytes are
    /// missing.
    #[test]
    fn written_requeues_stop_after_eight() {
        let mut texture = Short {
            start: 0x1_0000,
            end: 0x1_4000,
            head: true,
            in_a_row: 0,
        };
        assert!(admits(&mut texture, 0x1_1000, 16, false));
        assert!(!admits(&mut texture, 0x1_4000, 16, false));
        assert!(!admits(&mut texture, 0x0_8000, 0x8000, false));
        texture.in_a_row = SHORT_IN_A_ROW;
        assert!(!admits(&mut texture, 0x1_1000, 16, false));
        assert!(admits(&mut texture, 0x1_0000, 0x1_0000, true));
        assert_eq!(texture.in_a_row, 0);
        assert!(admits(&mut texture, 0x1_1000, 16, false));
        texture.head = false;
        assert!(!admits(&mut texture, 0x1_1000, 16, false));
        assert!(admits(&mut texture, 0x1_1000, 16, true));
    }

    /// A texture's own memory ends where the next one starts past its
    /// head; one starting within its head does not end it.
    #[test]
    fn spans_end_at_the_next_texture() {
        let base = 0x77_0000_0000_u64;
        begins(base);
        begins(base + 0x800);
        begins(base + 0x4000);
        begins(base + 0x8000);
        assert_eq!(end(base, base + 0xab000), base + 0x4000);
        assert_eq!(end(base + 0x4000, base + 0x5000), base + 0x5000);
        assert_eq!(end(base + 0x8000, base + 0xb3000), base + 0xb3000);
        forget(1, base + 0x4000);
        assert_eq!(end(base, base + 0xab000), base + 0x8000);
        assert_eq!(end(base, base + 0x900), base + 0x900);
        for start in [base, base + 0x800, base + 0x8000] {
            forget(1, start);
        }
    }
}
