//! The allocator of the crate's tests: mimalloc, as the game's runs give
//! Ravana's own blocks to it, so benches pay what play pays for them; each
//! thread counts the blocks it takes, for benches to tell.

use std::alloc::{GlobalAlloc, Layout};
use std::cell::Cell;

use mimalloc::MiMalloc;

/// The tests' allocator.
#[global_allocator]
static ALLOCATOR: Counted = Counted;

thread_local! {
    /// The blocks this thread took so far.
    static TAKEN: Cell<u64> = const { Cell::new(0) };
}

/// The blocks the calling thread took so far.
pub(crate) fn taken() -> u64 {
    TAKEN.with(Cell::get)
}

/// mimalloc, each thread counting the blocks it takes.
#[derive(Debug, Clone, Copy)]
struct Counted;

/// Counts a block taken on this thread.
fn count() {
    TAKEN.with(|taken| taken.set(taken.get() + 1));
}

unsafe impl GlobalAlloc for Counted {
    /// A block from mimalloc, counted.
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count();
        unsafe { MiMalloc.alloc(layout) }
    }

    /// A zeroed block from mimalloc, counted.
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count();
        unsafe { MiMalloc.alloc_zeroed(layout) }
    }

    /// Gives a block back to mimalloc.
    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        unsafe { MiMalloc.dealloc(block, layout) };
    }

    /// A block resized by mimalloc, counted as one taken.
    unsafe fn realloc(&self, block: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        count();
        unsafe { MiMalloc.realloc(block, layout, size) }
    }
}
