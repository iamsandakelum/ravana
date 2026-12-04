//! Writes into the game's memory the guards cannot see: the kernel's file
//! reads and DirectStorage's page writes never fault into a handler (on a
//! read-only block they fail instead), and Ravana's own writes go through
//! the kernel or its own views. Each is told here before or after.

use std::sync::atomic::{AtomicU64, Ordering};

use crate::guards;
use crate::hooks::{self, Told};
use crate::quiet::READ_ONLY;
use crate::settings::{self, PAGE_WRITES_GUARDS, PAGE_WRITES_READS};

/// Writes told by [`memory_written`], acted on or not.
static WRITES_TOLD: AtomicU64 = AtomicU64::new(0);

/// Read-only blocks found under page writes.
static BLOCKS_UNDER_PAGE_WRITES: AtomicU64 = AtomicU64::new(0);

/// The runtime is about to write `[at, at + len)` through the kernel,
/// which does not fault into the handler: the range is opened when light
/// refresh is off or any of its blocks is read-only by us.
pub fn our_write_coming(at: usize, len: usize) {
    if len == 0 {
        return;
    }
    let end = at.saturating_add(len);
    let (first, last) = guards::blocks_of(at, end);
    if !settings::get().light() || READ_ONLY.any_set(first, last) {
        guards::open_locked(at, end);
    }
    hooks::tell(Told::Changed, at, len);
}

/// A window in which the kernel writes `[at, at + len)`: the range is open
/// and no refresh guards it until the window is dropped, because a
/// kernel's write into a read-only block fails instead of faulting, and
/// a file read cut short is taken by the game for what the file holds.
#[derive(Debug)]
pub struct KernelWrite {
    /// The window's id in the guard book; 0 for an empty range.
    window: u64,
}

/// Opens a kernel-write window over `[at, at + len)`: views kept in the
/// books are made real, the range opened, its absent blocks forgotten and
/// the range recorded as written by the kernel.
pub fn kernel_will_write(at: usize, len: usize) -> KernelWrite {
    if len > 0 {
        hooks::make_real(at, len);
    }
    let window = guards::kernel_window(at, len);
    if len > 0 {
        hooks::tell(Told::Changed, at, len);
    }
    KernelWrite { window }
}

impl Drop for KernelWrite {
    /// Ends the window.
    fn drop(&mut self) {
        guards::end_kernel_window(self.window);
    }
}

/// The bytes of a write the guards do not see are in `[at, at + len)`.
/// With `pages`, DirectStorage wrote physical pages through a view of the
/// runtime's own and this is an address where the game shows them;
/// without, a read into a plain address finished (announced before it
/// began). Acted on as `RAVANA_PAGE_WRITES` says: guarded blocks under it
/// opened, and the card's side told of the pages written, which makes the
/// placed textures under them due again or keeps the range for decoration
/// bakes as the same switch says.
pub fn memory_written(at: usize, len: usize, pages: bool) {
    WRITES_TOLD.fetch_add(1, Ordering::Relaxed);
    let bits = settings::get().page_writes.load(Ordering::Relaxed);
    if len == 0 || bits == 0 || (!pages && bits & PAGE_WRITES_READS == 0) {
        return;
    }
    let end = at.saturating_add(len);
    if bits & PAGE_WRITES_GUARDS != 0 {
        let (first, last) = guards::blocks_of(at, end);
        let mut book = guards::lock();
        let under = book.read_only.within(first, last).count();
        if pages {
            BLOCKS_UNDER_PAGE_WRITES.fetch_add(under as u64, Ordering::Relaxed);
        }
        if under > 0 {
            guards::open(&mut book, at, end);
        }
    }
    hooks::tell(Told::PagesWritten, at, len);
    hooks::tell(Told::Changed, at, len);
}

/// Writes told so far, and read-only blocks found under page writes.
pub fn writes_told() -> (u64, u64) {
    (
        WRITES_TOLD.load(Ordering::Relaxed),
        BLOCKS_UNDER_PAGE_WRITES.load(Ordering::Relaxed),
    )
}
