//! Queries: none runs on the card, and their results are plausible rather
//! than measured. An occlusion query finds a million samples, so nothing
//! is culled by one; a binary one finds something visible; a timestamp is
//! the GPU clock once the list has run, so a span comes out as the
//! submission's length; pipeline statistics are zeros, and other kinds
//! give sixteen bytes of zeros. Results are written into the buffer once
//! the list has run, at once without a PC list.

use std::ffi::c_void;

use super::host::Deferred;
use super::object::List;
use crate::object::Object;
use crate::queue::values::{self, Written};
use crate::resource::objects::Resource;

/// An occlusion query.
pub const OCCLUSION: u32 = 0;

/// A binary occlusion query.
pub const BINARY_OCCLUSION: u32 = 1;

/// A timestamp.
pub const TIMESTAMP: u32 = 2;

/// Pipeline statistics.
pub const PIPELINE_STATISTICS: u32 = 3;

/// The samples an occlusion query finds.
pub const SAMPLES: u64 = 1 << 20;

/// The bytes of one result of a query of `kind`, and what its first eight
/// hold; the rest are zero.
pub const fn result(kind: u32) -> (u64, Written) {
    match kind {
        OCCLUSION => (8, Written::Plain(SAMPLES)),
        BINARY_OCCLUSION => (8, Written::Plain(1)),
        TIMESTAMP => (8, Written::GpuClock),
        PIPELINE_STATISTICS => (88, Written::Plain(0)),
        _ => (16, Written::Plain(0)),
    }
}

/// The 8-byte writes that resolve `count` queries of `kind` into a buffer
/// whose memory starts at `address` and holds `size` bytes, from `offset`
/// on: none when they would not fit.
pub fn writes(address: u64, size: u64, kind: u32, count: u32, offset: u64) -> Vec<Deferred> {
    let (bytes, first) = result(kind);
    let fits = bytes
        .checked_mul(u64::from(count))
        .and_then(|total| offset.checked_add(total))
        .is_some_and(|end| end <= size);
    let Some(start) = address.checked_add(offset).filter(|_| fits) else {
        return Vec::new();
    };
    let pieces = bytes / 8;
    let mut writes = Vec::new();
    for index in 0..u64::from(count) {
        for piece in 0..pieces {
            let at = start + index * bytes + piece * 8;
            let Ok(at) = usize::try_from(at) else {
                return Vec::new();
            };
            writes.push(Deferred {
                address: at,
                bytes: 8,
                written: if piece == 0 { first } else { Written::Plain(0) },
            });
        }
    }
    writes
}

/// `ResolveQueryData(heap, kind, first, count, buffer, offset)`: the
/// results written into the buffer from `offset`, whatever `first` says,
/// once the list has run; at once without a PC list. A buffer that cannot
/// hold them all gets nothing. Written down with `RAVANA_THIN`.
///
/// # Safety
///
/// `this` is a live list; `buffer` is null or a live resource.
pub unsafe extern "system" fn resolve(
    this: *mut c_void,
    _heap: *mut c_void,
    kind: u32,
    _first: u32,
    count: u32,
    buffer: *mut c_void,
    offset: u64,
) {
    if buffer.is_null() {
        return;
    }
    let named = buffer.expose_provenance();
    let resolved = move |this: *mut c_void| {
        let buffer = std::ptr::with_exposed_provenance_mut::<c_void>(named);
        unsafe { resolve_now(this, buffer, (kind, count, offset)) };
    };
    unsafe { super::thin::write(this, resolved) };
}

/// [`resolve`] applied on the list at `this`: `count` results of `kind`
/// into the buffer at `buffer` from `offset`.
///
/// # Safety
///
/// `this` is a live list; `buffer` is a live resource.
unsafe fn resolve_now(
    this: *mut c_void,
    buffer: *mut c_void,
    (kind, count, offset): (u32, u32, u64),
) {
    let resource = unsafe { Object::<Resource>::state(buffer) };
    let Some((address, size)) = resource.buffer_memory() else {
        return;
    };
    let writes = writes(address, size, kind, count, offset);
    let list = unsafe { Object::<List>::state(this) };
    let mut fields = list.lock();
    if let Some(host) = fields.host.as_mut() {
        host.title_call();
        for write in writes {
            host.defer(write);
        }
        return;
    }
    drop(fields);
    for write in writes {
        unsafe { values::write(write.address, write.bytes, write.written) };
    }
}
