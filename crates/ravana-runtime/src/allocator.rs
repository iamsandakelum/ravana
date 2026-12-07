//! The allocator Ravana's own Rust code uses, spec 02 3.10: mimalloc, with
//! its heaps per thread and frees from other threads without a lock, or
//! the process heap with `RAVANA_ALLOCATOR=system`. The choice is made at
//! the first allocation, before any runtime thread starts, and never
//! changes, so every block goes back to the allocator that made it. The
//! title's code, its C runtime, the graphics runtime and the driver keep
//! the process heap, so the title's blocks and Ravana's never share one.
//! The bytes of Ravana's blocks alive are counted, in sixteen counters a
//! thread picks by its id, so the line on the process's private memory
//! names them.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicI64, AtomicU8, Ordering};

use mimalloc::MiMalloc;
use windows::Win32::System::Environment::GetEnvironmentVariableA;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::core::s;

/// Not chosen yet.
const UNCHOSEN: u8 = 0;

/// mimalloc.
const MIMALLOC: u8 = 1;

/// The process heap.
const PROCESS_HEAP: u8 = 2;

/// The allocator chosen at the first allocation.
static CHOSEN: AtomicU8 = AtomicU8::new(UNCHOSEN);

/// A counter alone on its cache line.
#[repr(align(64))]
struct Padded(AtomicI64);

/// The counters of bytes alive, a thread's picked by its id: what blocks
/// it made less what blocks it gave back, either thread's.
static ALIVE: [Padded; 16] = [const { Padded(AtomicI64::new(0)) }; 16];

/// Adds `bytes` to this thread's counter of bytes alive, less when
/// negative.
fn count(bytes: i64) {
    let thread = unsafe { GetCurrentThreadId() } as usize;
    ALIVE[thread % ALIVE.len()]
        .0
        .fetch_add(bytes, Ordering::Relaxed);
}

/// A size in bytes as a count.
fn signed(size: usize) -> i64 {
    i64::try_from(size).unwrap_or(i64::MAX)
}

/// The bytes of Ravana's own blocks alive now, every thread's.
pub(crate) fn alive() -> u64 {
    let sum: i64 = ALIVE
        .iter()
        .map(|counter| counter.0.load(Ordering::Relaxed))
        .sum();
    u64::try_from(sum).unwrap_or(0)
}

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
    /// A block from the chosen allocator, its bytes counted.
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let block = match chosen() {
            PROCESS_HEAP => unsafe { System.alloc(layout) },
            _ => unsafe { MiMalloc.alloc(layout) },
        };
        if !block.is_null() {
            count(signed(layout.size()));
        }
        block
    }

    /// A zeroed block from the chosen allocator, its bytes counted.
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let block = match chosen() {
            PROCESS_HEAP => unsafe { System.alloc_zeroed(layout) },
            _ => unsafe { MiMalloc.alloc_zeroed(layout) },
        };
        if !block.is_null() {
            count(signed(layout.size()));
        }
        block
    }

    /// Gives a block back to the allocator that made it, its bytes
    /// counted off.
    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        match chosen() {
            PROCESS_HEAP => unsafe { System.dealloc(block, layout) },
            _ => unsafe { MiMalloc.dealloc(block, layout) },
        }
        count(-signed(layout.size()));
    }

    /// A block resized by the allocator that made it, the change counted.
    unsafe fn realloc(&self, block: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        let moved = match chosen() {
            PROCESS_HEAP => unsafe { System.realloc(block, layout, size) },
            _ => unsafe { MiMalloc.realloc(block, layout, size) },
        };
        if !moved.is_null() {
            count(signed(size) - signed(layout.size()));
        }
        moved
    }
}

#[cfg(test)]
mod counted_tests {
    use super::alive;

    /// A block of 64 MiB counts as alive while it is held and no more once
    /// it goes, within what the other tests' threads allocate meanwhile.
    #[test]
    fn blocks_alive_are_counted() {
        let before = alive();
        let block = vec![7_u8; 64 << 20];
        let held = alive();
        drop(block);
        let after = alive();
        let slack = 16 << 20;
        assert!(held + slack >= before + (64 << 20), "{before} {held}");
        assert!(after + (64 << 20) <= held + slack, "{held} {after}");
    }
}
