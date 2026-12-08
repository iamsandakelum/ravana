//! For the tests, what each list's structure work read and wrote, as the
//! range's slot among the stamps and the stamp it holds once built, in the
//! order recorded, on the recording thread once asked: the replay of the
//! lost runs judges every read against the lists sent before it (`replay`).

use std::cell::RefCell;

thread_local! {
    /// What the thread's lists read and wrote since it was asked, by list
    /// number, whether written, slot and stamp; none until asked.
    static NOTED: RefCell<Option<Vec<Access>>> = const { RefCell::new(None) };
}

/// One read or write of a structure's range by a list's work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Access {
    /// The number of the list the work was recorded on.
    pub(super) list: u64,
    /// Whether the work writes the range: a build, an update or a copy into
    /// it; else it reads it, as an update's or a copy's source.
    pub(super) write: bool,
    /// The range's slot among the stamps.
    pub(super) slot: u32,
    /// The stamp the slot holds once the work that built the range ran.
    pub(super) stamp: u32,
}

/// Starts noting this thread's accesses afresh.
pub(super) fn start() {
    NOTED.with(|noted| *noted.borrow_mut() = Some(Vec::new()));
}

/// Stops noting this thread's accesses.
pub(super) fn stop() {
    NOTED.with(|noted| *noted.borrow_mut() = None);
}

/// Notes on this thread, where asked, that the work recorded on the list
/// numbered `list` reads, or writes when `write`, the range at `slot` built
/// with `stamp`.
pub(super) fn note(list: u64, write: bool, (slot, stamp): (u32, u32)) {
    NOTED.with(|noted| {
        if let Some(noted) = noted.borrow_mut().as_mut() {
            noted.push(Access {
                list,
                write,
                slot,
                stamp,
            });
        }
    });
}

/// What this thread noted since it was last asked, taken.
pub(super) fn take() -> Vec<Access> {
    NOTED.with(|noted| {
        noted
            .borrow_mut()
            .as_mut()
            .map_or_else(Vec::new, std::mem::take)
    })
}
