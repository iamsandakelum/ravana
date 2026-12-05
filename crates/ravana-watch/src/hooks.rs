//! What the platform and the card's side plug in at start, so no crate
//! depends on one above it: the platform's hooks for views it keeps in its
//! books only, or maps lazily, and one listener the card's side registers
//! to be told of memory that changed under it.

use std::sync::OnceLock;

/// The platform's hooks for views kept in its books only: addresses where
/// Windows has a placeholder and no view until the game's processor
/// touches them.
#[derive(Debug, Clone, Copy)]
pub struct BookHooks {
    /// Makes the book views in `[at, at + len)` real; true when any was.
    pub make_real: fn(usize, usize) -> bool,
    /// Makes real the book view a fault touched, given the address and the
    /// faulting instruction; true when the access may run again.
    pub make_real_for_fault: fn(usize, usize) -> bool,
    /// Reads the bytes of a book view at `at` into `out` from its pages;
    /// the bytes it covered.
    pub read: fn(usize, &mut [u8]) -> usize,
    /// Appends the book-view runs `[start, end)` of `[at, at + len)`.
    pub runs: fn(usize, usize, &mut Vec<(usize, usize)>),
}

/// What changed, for the card's side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Told {
    /// Bytes of the range changed: memory our writes, the kernel's or the
    /// game's beside a guard reached, or memory remapped.
    Changed,
    /// The range shows other memory now.
    Remapped,
    /// The range is about to be unmapped.
    Unmapping,
    /// What the range shows is changing: copies placed over it in place let
    /// go.
    Moved,
    /// The game freed the range: what was noted of its allocation goes.
    Freed,
    /// Pages were written through the runtime's own views of them:
    /// textures placed there and picked by index are due again, or the
    /// range is kept for decoration bakes, as `RAVANA_PAGE_WRITES` says.
    PagesWritten,
}

/// The book-view hooks, once installed.
static BOOKS: OnceLock<BookHooks> = OnceLock::new();

/// The lazy-view hook, once installed: makes lazily mapped views in a
/// range real.
static LAZY: OnceLock<fn(usize, usize) -> bool> = OnceLock::new();

/// The listener, once registered.
static LISTENER: OnceLock<fn(Told, usize, usize)> = OnceLock::new();

/// Installs the book-view hooks, once; false when some were in place.
pub fn install_books(hooks: BookHooks) -> bool {
    BOOKS.set(hooks).is_ok()
}

/// Installs the lazy-view hook, once; false when one was in place.
pub fn install_lazy(make_real: fn(usize, usize) -> bool) -> bool {
    LAZY.set(make_real).is_ok()
}

/// Registers the listener, once; false when one was registered.
pub fn listen(listener: fn(Told, usize, usize)) -> bool {
    LISTENER.set(listener).is_ok()
}

/// Makes views in `[at, at + len)` real: book views through their hook,
/// else lazily mapped ones; true when anything was made real.
pub(crate) fn make_real(at: usize, len: usize) -> bool {
    let len = len.max(1);
    if let Some(books) = BOOKS.get() {
        return (books.make_real)(at, len);
    }
    LAZY.get().is_some_and(|lazy| lazy(at, len))
}

/// Makes lazily mapped views in `[at, at + len)` real when no book views
/// are installed, as queries and guard batches do first.
pub(crate) fn make_lazy_real(at: usize, len: usize) {
    if BOOKS.get().is_none()
        && let Some(lazy) = LAZY.get()
    {
        lazy(at, len.max(1));
    }
}

/// Lets the book-view hook, or the lazy one, take a fault at `address` of
/// the instruction at `instruction`; true when the access may run again.
pub(crate) fn take_fault(address: usize, instruction: usize) -> bool {
    if let Some(books) = BOOKS.get() {
        return (books.make_real_for_fault)(address, instruction);
    }
    LAZY.get().is_some_and(|lazy| lazy(address, 1))
}

/// Reads into `out` the bytes at `at` of the book view showing them, from
/// its pages, as far as that view goes, making no view real: the bytes
/// read, none where no book view shows `at`, no hooks are installed, or
/// the view's pages cannot be read.
pub fn read_books(at: usize, out: &mut [u8]) -> usize {
    BOOKS.get().map_or(0, |books| (books.read)(at, out))
}

/// Appends the parts of `[at, at + len)` that book views show, in address
/// order, as `(start, end)`; none without hooks.
pub fn book_runs(at: usize, len: usize, out: &mut Vec<(usize, usize)>) {
    if let Some(books) = BOOKS.get() {
        (books.runs)(at, len, out);
    }
}

/// Whether `[at, at + len)` holds memory the game mapped: book views
/// show any of it, though Windows has only a placeholder there, or, with
/// lazily mapped views made real first, Windows has all of it readable.
pub fn mapped(at: usize, len: usize) -> bool {
    if book_view_in(at, len) {
        return true;
    }
    make_lazy_real(at, len);
    ravana_sys::vm::readable(at, len.max(1))
}

/// Whether a book view shows any of `[at, at + len)`.
pub(crate) fn book_view_in(at: usize, len: usize) -> bool {
    BOOKS.get().is_some_and(|books| {
        let mut runs = Vec::new();
        (books.runs)(at, len, &mut runs);
        !runs.is_empty()
    })
}

/// Whether book views show all of `[at, at + len)` in one run.
pub(crate) fn book_view_covers(at: usize, len: usize) -> bool {
    BOOKS.get().is_some_and(|books| {
        let mut runs = Vec::new();
        (books.runs)(at, len, &mut runs);
        runs.iter()
            .any(|&(start, end)| start <= at && at.saturating_add(len) <= end)
    })
}

/// Tells the listener, when one is registered.
pub(crate) fn tell(what: Told, at: usize, len: usize) {
    if let Some(listener) = LISTENER.get() {
        listener(what, at, len);
    }
}
