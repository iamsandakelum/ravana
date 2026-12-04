//! The allocator Ravana's own Rust code uses, spec 02 3.10: mimalloc, with
//! its heaps per thread and frees from other threads without a lock, or
//! the process heap with `RAVANA_ALLOCATOR=system`. The choice is made at
//! the first allocation, before any runtime thread starts, and never
//! changes, so every block goes back to the allocator that made it. The
//! title's code, its C runtime, the graphics runtime and the driver keep
//! the process heap, so the title's blocks and Ravana's never share one.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicU8, Ordering};

use mimalloc::MiMalloc;
use windows::Win32::System::Environment::GetEnvironmentVariableA;
use windows::core::s;

/// Not chosen yet.
const UNCHOSEN: u8 = 0;

/// mimalloc.
const MIMALLOC: u8 = 1;

/// The process heap.
const PROCESS_HEAP: u8 = 2;

/// The allocator chosen at the first allocation.
static CHOSEN: AtomicU8 = AtomicU8::new(UNCHOSEN);

/// Ravana's allocator: mimalloc unless `RAVANA_ALLOCATOR=system`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Chosen;

/// The allocator in use, chosen now if this is the first allocation.
fn chosen() -> u8 {
    let now = CHOSEN.load(Ordering::Acquire);
    if now != UNCHOSEN {
        return now;
    }
    let picked = if process_heap_asked() {
        PROCESS_HEAP
    } else {
        MIMALLOC
    };
    match CHOSEN.compare_exchange(UNCHOSEN, picked, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => picked,
        Err(first) => first,
    }
}

/// Whether `RAVANA_ALLOCATOR` names the process heap: `system` in any
/// case, read into 16 bytes on the stack so that reading it allocates
/// nothing.
fn process_heap_asked() -> bool {
    let mut text = [0_u8; 16];
    let length = unsafe { GetEnvironmentVariableA(s!("RAVANA_ALLOCATOR"), Some(&mut text)) };
    names_process_heap(&text, length)
}

/// Whether the first `length` bytes of `text` say `system` in any case.
pub(crate) fn names_process_heap(text: &[u8; 16], length: u32) -> bool {
    length == 6 && text[..6].eq_ignore_ascii_case(b"system")
}

unsafe impl GlobalAlloc for Chosen {
    /// A block from the chosen allocator.
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        match chosen() {
            PROCESS_HEAP => unsafe { System.alloc(layout) },
            _ => unsafe { MiMalloc.alloc(layout) },
        }
    }

    /// A zeroed block from the chosen allocator.
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        match chosen() {
            PROCESS_HEAP => unsafe { System.alloc_zeroed(layout) },
            _ => unsafe { MiMalloc.alloc_zeroed(layout) },
        }
    }

    /// Gives a block back to the allocator that made it.
    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        match chosen() {
            PROCESS_HEAP => unsafe { System.dealloc(block, layout) },
            _ => unsafe { MiMalloc.dealloc(block, layout) },
        }
    }

    /// A block resized by the allocator that made it.
    unsafe fn realloc(&self, block: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        match chosen() {
            PROCESS_HEAP => unsafe { System.realloc(block, layout, size) },
            _ => unsafe { MiMalloc.realloc(block, layout, size) },
        }
    }
}
