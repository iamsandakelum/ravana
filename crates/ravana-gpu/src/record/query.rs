//! Queries: the PC's query heaps behind the game's, begun and ended in the
//! list, and their results resolved into the title memory the game reads
//! them from, which the arenas hold. Value writes that ask for the GPU's
//! timestamp take one the same way, from a heap of Ravana's.

use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_QUERY_HEAP_DESC, D3D12_QUERY_HEAP_TYPE_TIMESTAMP, D3D12_QUERY_TYPE, ID3D12QueryHeap,
};

use super::Recorder;

/// How long a resolve waits for an arena being opened that it writes.
const OPEN_WAIT: Duration = Duration::from_millis(500);

/// Timestamps in the heap value writes take theirs from, used in turn.
const STAMPS: u32 = 4096;

/// The next timestamp of the heap value writes use.
static NEXT_STAMP: AtomicU64 = AtomicU64::new(0);

/// The heap of timestamps value writes take theirs from, and one of its
/// timestamps not used for the last [`STAMPS`] writes; `None` without a
/// device.
pub(crate) fn stamp() -> Option<(ID3D12QueryHeap, u32)> {
    static HEAP: OnceLock<Option<ID3D12QueryHeap>> = OnceLock::new();
    let heap = HEAP
        .get_or_init(|| {
            let device = crate::host::host()?.device();
            let desc = D3D12_QUERY_HEAP_DESC {
                Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
                Count: STAMPS,
                NodeMask: 0,
            };
            let mut heap: Option<ID3D12QueryHeap> = None;
            unsafe { device.CreateQueryHeap(&raw const desc, &raw mut heap) }.ok()?;
            heap
        })
        .clone()?;
    let index = NEXT_STAMP.fetch_add(1, Ordering::Relaxed) % u64::from(STAMPS);
    Some((heap, u32::try_from(index).ok()?))
}

/// Query calls recorded, and those dropped, since the last count.
static QUERIES: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Query calls recorded and dropped since the last count.
pub(crate) fn counts() -> [u64; 2] {
    QUERIES
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed))
}

/// Counts a query call recorded when `recorded`, else one dropped.
fn count(recorded: bool) {
    QUERIES[usize::from(!recorded)].fetch_add(1, Ordering::Relaxed);
}

/// Bytes of one result of query type `kind`: pipeline statistics of either
/// form, stream-output statistics, or one 64-bit value.
pub(crate) const fn result_bytes(kind: u32) -> u64 {
    match kind {
        3 => 88,
        10 => 112,
        4..=7 => 16,
        _ => 8,
    }
}

impl Recorder {
    /// `BeginQuery(heap, type, index)`, or `EndQuery` when `end`.
    ///
    /// # Safety
    ///
    /// `heap` is null or a query heap of Ravana's.
    pub(crate) unsafe fn query(&mut self, heap: *const c_void, kind: u32, index: u32, end: bool) {
        let Some(pc) = (unsafe { crate::pipeline::query_heap_of(heap) }) else {
            count(false);
            return;
        };
        let recorded = self.list().is_some_and(|list| {
            let kind = D3D12_QUERY_TYPE(kind.cast_signed());
            if end {
                unsafe { list.EndQuery(&pc, kind, index) };
            } else {
                unsafe { list.BeginQuery(&pc, kind, index) };
            }
            true
        });
        count(recorded);
    }

    /// `ResolveQueryData(heap, type, first, count, buffer, offset)`: the
    /// results land in the arena holding the buffer's bytes.
    ///
    /// # Safety
    ///
    /// `heap` is null or a query heap of Ravana's; `buffer` is null or a
    /// resource of Ravana's.
    pub(crate) unsafe fn resolve_queries(
        &mut self,
        heap: *const c_void,
        kind: u32,
        first: u32,
        queries: u32,
        buffer: *mut c_void,
        offset: u64,
    ) {
        let pc = unsafe { crate::pipeline::query_heap_of(heap) };
        let start = unsafe { crate::resource::buffer_address(buffer) }.map(|start| start + offset);
        let bytes = result_bytes(kind) * u64::from(queries);
        let target = start
            .filter(|&start| start % 8 == 0 && bytes > 0)
            .and_then(|start| crate::title::title().resolve_opened(start, bytes, OPEN_WAIT));
        let (Some(pc), Some(target)) = (pc, target) else {
            count(false);
            return;
        };
        let recorded = self.list().is_some_and(|list| {
            unsafe {
                list.ResolveQueryData(
                    &pc,
                    D3D12_QUERY_TYPE(kind.cast_signed()),
                    first,
                    queries,
                    target.buffer,
                    target.offset,
                );
            }
            true
        });
        count(recorded);
    }
}

#[cfg(test)]
mod tests {
    use super::result_bytes;

    /// Results have the PC's sizes per query type.
    #[test]
    fn result_sizes() {
        assert_eq!(result_bytes(0), 8);
        assert_eq!(result_bytes(2), 8);
        assert_eq!(result_bytes(3), 88);
        assert_eq!(result_bytes(5), 16);
        assert_eq!(result_bytes(10), 112);
    }
}
