//! The mapping-change lock. The platform holds it exclusively around every
//! change of what the game's memory shows (unmap, map, commit), and
//! readers of the game's memory in place hold it shared, so memory found
//! mapped stays mapped while they read. A counter, odd while a change is
//! under way, lets a failed operation tell whether a change came between
//! and is worth trying again.

use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::{Duration, Instant};

/// The lock: no data, only the hold.
static LOCK: RwLock<()> = RwLock::new(());

/// Changes begun and ended: odd while one is under way.
static CHANGES: AtomicU64 = AtomicU64::new(0);

/// Accesses of the game's that waited for a change to end.
static WAITED: AtomicU64 = AtomicU64::new(0);

/// The count of waits last logged.
static WAITED_LOGGED: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// Whether this thread holds the lock exclusively.
    static CHANGING: Cell<bool> = const { Cell::new(false) };
    /// Whether this thread recorded blocks as changing in its change.
    static RECORDED: Cell<bool> = const { Cell::new(false) };
}

/// A change of mapping under way; dropping it ends the change.
#[derive(Debug)]
pub struct Change {
    /// The exclusive hold.
    _hold: RwLockWriteGuard<'static, ()>,
}

/// Begins a change of what the game's memory shows: waits for readers in
/// place to finish, then holds them off until the change is dropped.
pub fn change_begins() -> Change {
    crate::fault::install();
    let waited = WAITED.load(Ordering::Relaxed);
    let logged = WAITED_LOGGED.load(Ordering::Relaxed);
    if waited >= logged.max(1) * 2
        && WAITED_LOGGED
            .compare_exchange(logged, waited, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
    {
        tracing::debug!(waited, "game accesses waited for mapping changes");
    }
    let hold = LOCK.write().unwrap_or_else(PoisonError::into_inner);
    CHANGES.fetch_add(1, Ordering::SeqCst);
    CHANGING.set(true);
    Change { _hold: hold }
}

impl Drop for Change {
    /// Clears the blocks this change recorded as changing, then ends it.
    fn drop(&mut self) {
        if RECORDED.replace(false) {
            crate::guards::clear_changing();
        }
        CHANGING.set(false);
        CHANGES.fetch_add(1, Ordering::SeqCst);
    }
}

/// Whether this thread is making a change.
pub(crate) fn this_thread_changing() -> bool {
    CHANGING.get()
}

/// Notes that this thread recorded blocks as changing.
pub(crate) fn note_recorded() {
    RECORDED.set(true);
}

/// A shared hold for reading the game's memory in place: no change begins
/// until it is dropped. One per thread at most, never held across anything
/// that maps the game's memory.
#[derive(Debug)]
pub struct InPlace {
    /// The shared hold.
    _hold: RwLockReadGuard<'static, ()>,
}

/// Waits until no change is under way and holds changes off.
pub fn read_in_place() -> InPlace {
    InPlace {
        _hold: LOCK.read().unwrap_or_else(PoisonError::into_inner),
    }
}

/// Holds changes off when none is under way or waiting; `None` otherwise,
/// for callers with another way to read.
pub fn try_read_in_place() -> Option<InPlace> {
    if !CHANGES.load(Ordering::SeqCst).is_multiple_of(2) {
        return None;
    }
    LOCK.try_read().ok().map(|hold| InPlace { _hold: hold })
}

/// The change counter, read before an operation that may fail.
pub fn changes() -> u64 {
    CHANGES.load(Ordering::SeqCst)
}

/// The counter once no change is under way: polls spin 100 times, then
/// yield, then sleep a millisecond each after 200; after a second of that
/// the odd value is taken.
fn settled() -> u64 {
    let mut polls = 0_u32;
    let mut began: Option<Instant> = None;
    loop {
        let value = CHANGES.load(Ordering::SeqCst);
        if value.is_multiple_of(2) {
            return value;
        }
        polls += 1;
        if polls < 100 {
            std::hint::spin_loop();
            continue;
        }
        let since = *began.get_or_insert_with(Instant::now);
        if since.elapsed() >= Duration::from_secs(1) {
            return value;
        }
        if polls > 200 {
            std::thread::sleep(Duration::from_millis(1));
        } else {
            std::thread::yield_now();
        }
    }
}

/// Tries `operation` again after mapping changes, given the counter read
/// before it failed: up to four times, waits until no change is under
/// way; when the counter has not moved, no change came between and it
/// fails at once; otherwise tries again, succeeding as soon as one try
/// works.
pub fn retry_after_change(mut since: u64, mut operation: impl FnMut() -> bool) -> bool {
    for _ in 0..4 {
        let now = settled();
        if now == since {
            return false;
        }
        since = now;
        WAITED.fetch_add(1, Ordering::Relaxed);
        if operation() {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    use super::{change_begins, changes, read_in_place, retry_after_change, try_read_in_place};

    /// Case 8.9.82: reads in place and remappings wait for each other,
    /// both ways.
    #[test]
    fn reads_and_changes_wait_for_each_other() {
        let _serial = crate::tests::serial();
        let reading = read_in_place();
        let done = std::sync::Arc::new(AtomicBool::new(false));
        let changer = {
            let done = std::sync::Arc::clone(&done);
            std::thread::spawn(move || {
                let change = change_begins();
                done.store(true, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(100));
                drop(change);
            })
        };
        std::thread::sleep(Duration::from_millis(100));
        assert!(!done.load(Ordering::SeqCst));
        drop(reading);
        while !done.load(Ordering::SeqCst) {
            std::thread::yield_now();
        }
        assert!(try_read_in_place().is_none());
        let began = Instant::now();
        let again = read_in_place();
        assert!(began.elapsed() >= Duration::from_millis(50));
        drop(again);
        changer.join().unwrap();
    }

    /// An operation is tried again only when a change came between.
    #[test]
    fn tries_again_only_after_a_change() {
        let _serial = crate::tests::serial();
        let since = changes();
        let mut tries = 0;
        assert!(!retry_after_change(since, || {
            tries += 1;
            true
        }));
        assert_eq!(tries, 0);
        drop(change_begins());
        assert!(retry_after_change(since, || {
            tries += 1;
            true
        }));
        assert_eq!(tries, 1);
    }
}
