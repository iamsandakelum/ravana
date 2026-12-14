//! The process's heaps of Windows' heap manager, which the game's C
//! runtime and the drivers allocate from: their sizes. Under the
//! compatibility layer they are read only where the layer has the calls.

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Memory::{GetProcessHeaps, HEAP_SUMMARY, HeapSummary};

/// The heaps first asked for.
const FIRST_ASK: usize = 64;

/// The process's heaps, summed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Heaps {
    /// How many were read.
    pub count: usize,
    /// The bytes handed out of them.
    pub allocated: u64,
    /// The bytes they hold committed.
    pub committed: u64,
}

/// The sizes of the process's heaps, each read under its lock; none where
/// they cannot be asked, under the layer where it leaves
/// `GetProcessHeaps` or `HeapSummary` unimplemented.
pub fn sizes() -> Option<Heaps> {
    if !crate::layer::callable("GetProcessHeaps") || !crate::layer::callable("HeapSummary") {
        return None;
    }
    let mut heaps = Heaps::default();
    for (allocated, committed) in handles().into_iter().filter_map(summary) {
        heaps.count += 1;
        heaps.allocated += allocated;
        heaps.committed += committed;
    }
    Some(heaps)
}

/// The process's heaps.
fn handles() -> Vec<HANDLE> {
    let mut heaps = vec![HANDLE::default(); FIRST_ASK];
    loop {
        let count = usize::try_from(unsafe { GetProcessHeaps(&mut heaps) }).unwrap_or(0);
        if count <= heaps.len() {
            heaps.truncate(count);
            return heaps;
        }
        heaps.resize(count, HANDLE::default());
    }
}

/// The bytes handed out of `heap` and those it holds committed; none where
/// Windows refuses.
fn summary(heap: HANDLE) -> Option<(u64, u64)> {
    let mut summary = HEAP_SUMMARY {
        cb: u32::try_from(size_of::<HEAP_SUMMARY>()).unwrap_or(0),
        ..HEAP_SUMMARY::default()
    };
    let read = unsafe { HeapSummary(heap, 0, &raw mut summary) };
    read.as_bool().then(|| {
        (
            u64::try_from(summary.cbAllocated).unwrap_or(0),
            u64::try_from(summary.cbCommitted).unwrap_or(0),
        )
    })
}

#[cfg(test)]
mod tests {
    use std::ffi::c_void;

    use windows::Win32::System::Memory::{
        HEAP_FLAGS, HeapAlloc, HeapCreate, HeapDestroy, HeapFree,
    };

    use super::{handles, sizes, summary};

    /// The process's heaps are read, the process's own among them, and
    /// they hold committed at least what they handed out; under the layer
    /// where the reads are stubs, they are not known.
    #[test]
    fn the_heaps_are_read() {
        let Some(heaps) = sizes() else {
            assert!(crate::layer::layered());
            return;
        };
        assert!(heaps.count >= 1);
        assert!(heaps.committed >= heaps.allocated);
    }

    /// A heap of the test's own is among the process's heaps, and its
    /// summary counts the 8 MiB of blocks handed out of it, committed at
    /// least as much; under the layer where the reads are stubs, nothing
    /// is read.
    #[test]
    fn a_heaps_blocks_are_counted() {
        if !crate::layer::callable("GetProcessHeaps") || !crate::layer::callable("HeapSummary") {
            assert!(crate::layer::layered());
            return;
        }
        let heap = unsafe { HeapCreate(HEAP_FLAGS(0), 0, 0) }.unwrap();
        let blocks: Vec<*mut c_void> = (0..64)
            .map(|_| unsafe { HeapAlloc(heap, HEAP_FLAGS(0), 128 << 10) })
            .collect();
        let listed = handles().contains(&heap);
        let counted = summary(heap);
        for block in &blocks {
            unsafe { HeapFree(heap, HEAP_FLAGS(0), Some(block.cast_const())) }.unwrap();
        }
        unsafe { HeapDestroy(heap) }.unwrap();
        assert!(blocks.iter().all(|block| !block.is_null()));
        assert!(listed);
        let (allocated, committed) = counted.unwrap();
        assert!(allocated >= 8 << 20, "{allocated}");
        assert!(committed >= allocated, "{committed} for {allocated}");
    }
}
