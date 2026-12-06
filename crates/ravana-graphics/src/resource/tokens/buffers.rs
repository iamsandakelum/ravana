//! The transient buffers a token's storage reads land in: zeroed memory of
//! the layer's own, one buffer per read, registered at its address until
//! every byte of it has landed. Its memory is freed with the last thing
//! that holds it: the buffer, and each storage request naming memory in it
//! from the request's enqueue to its end, so a request still to start or
//! still writing never writes memory that is gone, and while one holds it
//! no other buffer is made at its address.

use std::collections::BTreeMap;
use std::sync::Arc;

/// A transient buffer's bytes, freed with the last reference to them.
#[derive(Debug)]
pub(super) struct Memory {
    /// Where the bytes start.
    at: usize,
    /// How many there are.
    size: usize,
}

impl Memory {
    /// `size` zeroed bytes, at least one.
    pub(super) fn zeroed(size: usize) -> Arc<Self> {
        let bytes = vec![0_u8; size.max(1)].into_boxed_slice();
        let size = bytes.len();
        let at = Box::into_raw(bytes).cast::<u8>().expose_provenance();
        Arc::new(Self { at, size })
    }

    /// Where the bytes start.
    pub(super) fn at(&self) -> usize {
        self.at
    }

    /// How many bytes there are.
    pub(super) fn size(&self) -> usize {
        self.size
    }

    /// The bytes, to read.
    ///
    /// # Safety
    ///
    /// Every byte has landed: no storage request writes them any more.
    pub(super) unsafe fn bytes(&self) -> &[u8] {
        let start = std::ptr::with_exposed_provenance::<u8>(self.at);
        unsafe { std::slice::from_raw_parts(start, self.size) }
    }
}

impl Drop for Memory {
    /// Frees the bytes [`Memory::zeroed`] made.
    fn drop(&mut self) {
        let start = std::ptr::with_exposed_provenance_mut::<u8>(self.at);
        let bytes = std::ptr::slice_from_raw_parts_mut(start, self.size);
        drop(unsafe { Box::from_raw(bytes) });
    }
}

/// What a storage request writing into a transient buffer holds from its
/// enqueue to its end: the buffer's memory, and the bytes of it the
/// request writes.
#[derive(Debug)]
pub struct Hold {
    /// The buffer's memory.
    memory: Arc<Memory>,
    /// Where the request's bytes start, from the buffer's start.
    from: usize,
    /// How many bytes it writes.
    len: usize,
}

impl Hold {
    /// A hold of `len` bytes of `memory` from `from`.
    pub(super) fn new(memory: Arc<Memory>, from: usize, len: usize) -> Self {
        Self { memory, from, len }
    }

    /// The buffer's memory.
    pub(super) fn memory(&self) -> &Arc<Memory> {
        &self.memory
    }

    /// Where the request's bytes start, from the buffer's start, and how
    /// many it writes.
    pub(super) fn bytes(&self) -> (usize, usize) {
        (self.from, self.len)
    }

    /// Where the request writes its first byte.
    pub fn address(&self) -> usize {
        self.memory.at() + self.from
    }
}

/// Where a storage request's destination lies, asked at its enqueue.
#[derive(Debug)]
pub enum Destination {
    /// Title memory, none of the layer's.
    Title,
    /// Inside a transient buffer, whose memory the hold keeps until the
    /// request has ended.
    Buffer(Hold),
    /// At a token, or partly inside a buffer: no memory to write.
    Refused,
}

/// A transient buffer: the destination of one read of a token.
#[derive(Debug)]
pub(super) struct Buffer {
    /// The token read.
    pub(super) token: u64,
    /// The change it was read for; none when its bytes are dropped once
    /// they have landed.
    pub(super) change: Option<u64>,
    /// Where its bytes lie in the range's image, from the memory field's
    /// value.
    pub(super) offset: u64,
    /// Its bytes.
    pub(super) memory: Arc<Memory>,
    /// The pieces landed: disjoint, by start, with their ends.
    pub(super) landed: BTreeMap<usize, usize>,
    /// The bytes those pieces cover.
    pub(super) covered: usize,
    /// Whether a request into it failed.
    pub(super) failed: bool,
}

impl Buffer {
    /// A buffer for a read of `token` for `change`, of `memory`, at
    /// `offset` in the range's image, nothing landed yet.
    pub(super) fn new(token: u64, change: Option<u64>, offset: u64, memory: Arc<Memory>) -> Self {
        Self {
            token,
            change,
            offset,
            memory,
            landed: BTreeMap::new(),
            covered: 0,
            failed: false,
        }
    }
}

/// Joins `[from, to)` into `landed`, disjoint pieces by start with their
/// ends, merging the pieces it meets or touches into one: the bytes it adds
/// to those covered, and whether it met bytes that had landed before.
pub(super) fn cover(landed: &mut BTreeMap<usize, usize>, from: usize, to: usize) -> (usize, bool) {
    let touching: Vec<usize> = landed
        .range(..=to)
        .rev()
        .take_while(|(_, end)| **end >= from)
        .map(|(start, _)| *start)
        .collect();
    let mut joined = (from, to);
    let mut already = 0;
    let mut overlaps = false;
    for start in touching {
        if let Some(end) = landed.remove(&start) {
            overlaps |= start < to && end > from;
            already += end - start;
            joined = (joined.0.min(start), joined.1.max(end));
        }
    }
    landed.insert(joined.0, joined.1);
    (joined.1 - joined.0 - already, overlaps)
}
