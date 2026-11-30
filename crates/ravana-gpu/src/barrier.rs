//! Barriers Ravana records around its own writes in the game's lists and
//! queues: every write it makes to title memory waits for the work before
//! it and is seen by the work after it, as the console's bottom-of-pipe
//! writes are.

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BARRIER_ACCESS, D3D12_BARRIER_ACCESS_COMMON, D3D12_BARRIER_ACCESS_COPY_DEST,
    D3D12_BARRIER_ACCESS_UNORDERED_ACCESS, D3D12_BARRIER_GROUP, D3D12_BARRIER_GROUP_0,
    D3D12_BARRIER_SYNC, D3D12_BARRIER_SYNC_ALL, D3D12_BARRIER_SYNC_COPY, D3D12_BARRIER_TYPE_GLOBAL,
    D3D12_GLOBAL_BARRIER, ID3D12GraphicsCommandList7,
};

use crate::pool::Kind;

/// The writes of buffers a list of `kind` can make, which a global barrier
/// may name: unordered access where shaders run, copies everywhere. The
/// PC refuses render-target and depth access in global barriers, and any
/// shader access on copy queues.
const fn writes(kind: Kind) -> D3D12_BARRIER_ACCESS {
    match kind {
        Kind::Direct | Kind::Compute => D3D12_BARRIER_ACCESS(
            D3D12_BARRIER_ACCESS_UNORDERED_ACCESS.0 | D3D12_BARRIER_ACCESS_COPY_DEST.0,
        ),
        Kind::Copy => D3D12_BARRIER_ACCESS_COPY_DEST,
    }
}

/// Records one global barrier into `list`.
pub(crate) fn global(
    list: &ID3D12GraphicsCommandList7,
    sync: (D3D12_BARRIER_SYNC, D3D12_BARRIER_SYNC),
    access: (D3D12_BARRIER_ACCESS, D3D12_BARRIER_ACCESS),
) {
    let barrier = D3D12_GLOBAL_BARRIER {
        SyncBefore: sync.0,
        SyncAfter: sync.1,
        AccessBefore: access.0,
        AccessAfter: access.1,
    };
    let group = D3D12_BARRIER_GROUP {
        Type: D3D12_BARRIER_TYPE_GLOBAL,
        NumBarriers: 1,
        Anonymous: D3D12_BARRIER_GROUP_0 {
            pGlobalBarriers: &raw const barrier,
        },
    };
    unsafe { list.Barrier(&[group]) };
}

/// Before a copy into memory in a list of `kind`: everything before it
/// finishes and its writes are flushed.
pub(crate) fn before_write(list: &ID3D12GraphicsCommandList7, kind: Kind) {
    global(
        list,
        (D3D12_BARRIER_SYNC_ALL, D3D12_BARRIER_SYNC_COPY),
        (writes(kind), D3D12_BARRIER_ACCESS_COPY_DEST),
    );
}

/// After a copy into memory: everything after it sees what it wrote.
pub(crate) fn after_write(list: &ID3D12GraphicsCommandList7) {
    global(
        list,
        (D3D12_BARRIER_SYNC_COPY, D3D12_BARRIER_SYNC_ALL),
        (D3D12_BARRIER_ACCESS_COPY_DEST, D3D12_BARRIER_ACCESS_COMMON),
    );
}
