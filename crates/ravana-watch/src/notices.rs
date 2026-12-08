//! What the platform tells of its mapping changes and of the game's
//! allocations, in the order it makes them: a view about to be split, a
//! range about to be unmapped, a range remapped and the view mapped there,
//! memory freed or allocated, and a view kept in the books made real.

use std::sync::MutexGuard;

use crate::guards::{self, Book};
use crate::hooks::{self, Told};
use crate::quiet::{QUIET, READ_ONLY, address_of};
use crate::{settings, views};

/// A view is about to be split: the platform will unmap it and map a part
/// of it again at once, and the game's threads may write through that
/// part before it is told of. The other views of its pages lose clean and
/// quiet; the range is opened; each other view's block is opened and kept
/// from guarding until the change is done.
pub fn view_splitting(at: usize, len: usize) {
    let end = at.saturating_add(len);
    let (first, last) = guards::blocks_of(at, end);
    let others: Vec<u64> = (first..last).flat_map(views::other_views).collect();
    let mut book = guards::lock();
    for &other in &others {
        book.clean.remove(other);
        QUIET.clear(other);
    }
    guards::open(&mut book, at, end);
    for other in others {
        guards::open(&mut book, address_of(other), address_of(other + 1));
        guards::note_changing(&mut book, other, other + 1);
    }
}

/// What every change of what a range shows forgets, before the guard
/// lock is handed back: the card's side is told, the view book forgets the
/// views touching the range, copies placed over it let go, and the guard
/// book forgets its beside bits, absent, foreign and shared blocks, and
/// hot resting entries.
fn memory_changed(at: usize, len: usize) -> MutexGuard<'static, Book> {
    hooks::tell(Told::Changed, at, len);
    views::forget(at, len);
    hooks::tell(Told::Moved, at, len);
    let (first, last) = guards::blocks_of(at, at.saturating_add(len));
    let mut book = guards::lock();
    guards::forget_changed(&mut book, first, last);
    book
}

/// `[at, at + len)` is about to be unmapped. Until the change is done no
/// refresh guards what is there, and its read-only blocks are forgotten
/// without a protection change: the protection goes with the view.
pub fn unmapping(at: usize, len: usize) {
    hooks::tell(Told::Unmapping, at, len);
    let mut book = memory_changed(at, len);
    let (first, last) = guards::blocks_of(at, at.saturating_add(len));
    guards::note_changing(&mut book, first, last);
    guards::forget_read_only(&mut book, first, last);
}

/// The platform mapped `[at, at + len)`, which shows new memory now. The
/// range is opened: a refresh on another thread may have guarded its
/// blocks between the mapping and this notice, and a block forgotten while
/// read-only would fault with nobody to take it.
pub fn remapped(at: usize, len: usize) {
    hooks::tell(Told::Remapped, at, len);
    let mut book = memory_changed(at, len);
    guards::open(&mut book, at, at.saturating_add(len));
}

/// The view mapped at `[at, at + len)` shows section `section` from byte
/// `offset`, told after [`remapped`]: it goes into the view book, and the
/// same bytes guarded at other views count as written again, since the new
/// view is writable.
pub fn view_mapped(at: usize, len: usize, section: u64, offset: u64) {
    views::note_view(at, len, section, offset);
    if !settings::get().view_guard() {
        return;
    }
    let runs = views::views_of(section, offset, len as u64);
    if !runs
        .iter()
        .any(|&(first, last)| READ_ONLY.any_set(first, last))
    {
        return;
    }
    let mut book = guards::lock();
    for (first, last) in runs {
        guards::open(&mut book, address_of(first), address_of(last));
    }
}

/// The game frees or decommits `[at, at + len)`, or with `len` 0 the whole
/// allocation at `at`, told before the free: what was noted there would
/// otherwise be taken for true of the next memory at the address.
pub fn freed(at: usize, len: usize) {
    crate::held::forget(at, len);
    crate::combined::forget(at, len);
    crate::reservations::forget(at, len);
    hooks::tell(Told::Freed, at, len);
    guards::freed(at, len);
}

/// The game asked for `[at, at + len)` write-combined: memory its
/// processor writes and the card reads.
pub fn write_combined(at: usize, len: usize) {
    crate::combined::add(at, len);
}

/// The game reserved `[at, at + len)` with the XMem flags and the
/// protection of `asked`, or split it off a placeholder of its own so:
/// noted for what they say the range is for.
pub fn reserved(at: usize, len: usize, asked: (u64, u32)) {
    crate::reservations::add(at, len, asked);
}

/// The game reserved `[at, at + len)` as one of its heaps the runtime
/// commits whole, read-write, with no view: the write-combined heap or a
/// coherent one, readable for the run until it is freed.
pub fn committed_heap(at: usize, len: usize) {
    crate::reservations::add_committed(at, len);
}

/// The platform allocated or committed `[at, at + len)` for the game: the
/// holes held there are forgotten.
pub fn allocated(at: usize, len: usize) {
    guards::allocated(at, len);
}

/// A view kept in the books became a real mapping at `[at, at + len)`,
/// read-write: the range and every other view of its pages count as
/// written at the next query.
pub fn made_real(at: usize, len: usize) {
    let end = at.saturating_add(len);
    let (first, last) = guards::blocks_of(at, end);
    let others: Vec<u64> = (first..last).flat_map(views::other_views).collect();
    let mut book = guards::lock();
    guards::open(&mut book, at, end);
    for other in others {
        guards::open(&mut book, address_of(other), address_of(other + 1));
        book.clean.remove(other);
        QUIET.clear(other);
    }
}
