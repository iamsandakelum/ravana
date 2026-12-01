//! What shaders sample. Every translated program sets, in a bitmap of a
//! bit per resource heap index, the bit of each view group it reads (the
//! translator marks it through context dword 33, which names
//! [`crate::views::SAMPLED_VIEW`]). Once a presented frame the bitmap is
//! copied back and cleared on the queue, and the textures whose groups were
//! read count as used then ([`crate::residency::sampled`]): the residency
//! lets go of textures nothing samples before those shaders read every
//! frame, which the game's views alone cannot tell apart.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BARRIER_ACCESS, D3D12_BARRIER_ACCESS_COMMON, D3D12_BARRIER_ACCESS_COPY_DEST,
    D3D12_BARRIER_ACCESS_COPY_SOURCE, D3D12_BARRIER_ACCESS_UNORDERED_ACCESS,
    D3D12_BARRIER_SYNC_ALL, D3D12_BARRIER_SYNC_COPY, D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES,
    D3D12_HEAP_TYPE_DEFAULT, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
    D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_DEST,
    D3D12_RESOURCE_STATES, ID3D12Device, ID3D12GraphicsCommandList7, ID3D12Resource,
};

use crate::timeline::Stamp;
use crate::views::{SAMPLED_VIEW, Views};

/// Bytes of the bitmap: a bit for each of the heap's million views.
const BYTES: u64 = 128 << 10;

/// Read-back buffers the bitmap is copied into, used in turn.
const READBACKS: usize = 3;

/// Frames whose bitmap went back, for the heartbeat; and view groups found
/// sampled.
static COUNTS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// The bitmap and what it is copied back through.
#[derive(Debug)]
struct Sampled {
    /// The bitmap shaders set bits in.
    bitmap: ID3D12Resource,
    /// A buffer of zeros as large, which clears it.
    zeros: ID3D12Resource,
    /// The read-back buffers and their CPU addresses.
    readbacks: Vec<(ID3D12Resource, usize)>,
    /// What waits and what comes next.
    state: Mutex<State>,
}

unsafe impl Send for Sampled {}

unsafe impl Sync for Sampled {}

/// The read-back buffers in use.
#[derive(Debug, Default)]
struct State {
    /// The read-back buffer used next.
    next: usize,
    /// Read-back buffers holding a frame's bitmap once the GPU passes their
    /// stamp, oldest first.
    waiting: VecDeque<(usize, Stamp)>,
    /// The frame whose bitmap went back last.
    frame: u64,
}

/// The bitmap, made once the views are.
static SAMPLED: OnceLock<Option<Sampled>> = OnceLock::new();

/// Locks `mutex`, poisoned or not.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A buffer of [`BYTES`] on `device` in heap `kind`, starting in `state`,
/// writable by shaders when `unordered`.
fn buffer(
    device: &ID3D12Device,
    kind: D3D12_HEAP_PROPERTIES,
    state: D3D12_RESOURCE_STATES,
    unordered: bool,
) -> Option<ID3D12Resource> {
    let flags = if unordered {
        D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS
    } else {
        D3D12_RESOURCE_FLAG_NONE
    };
    let desc = crate::arena::buffer_desc(BYTES, flags);
    let mut resource: Option<ID3D12Resource> = None;
    unsafe {
        device.CreateCommittedResource(
            &raw const kind,
            D3D12_HEAP_FLAG_NONE,
            &raw const desc,
            state,
            None,
            &raw mut resource,
        )
    }
    .ok()?;
    resource
}

/// Makes the bitmap on `device` and writes its view into `views`, once.
pub(crate) fn attach(device: &ID3D12Device, views: &Views) {
    let made = SAMPLED.get_or_init(|| {
        let local = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        };
        let back = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_READBACK,
            ..Default::default()
        };
        let bitmap = buffer(device, local, D3D12_RESOURCE_STATE_COMMON, true)?;
        let zeros = buffer(device, local, D3D12_RESOURCE_STATE_COMMON, false)?;
        let mut readbacks = Vec::with_capacity(READBACKS);
        for _ in 0..READBACKS {
            let readback = buffer(device, back, D3D12_RESOURCE_STATE_COPY_DEST, false)?;
            let mut cpu: *mut std::ffi::c_void = std::ptr::null_mut();
            unsafe { readback.Map(0, None, Some(&raw mut cpu)) }.ok()?;
            readbacks.push((readback, cpu as usize));
        }
        crate::budget::keep(&bitmap, crate::budget::Keep::Always);
        Some(Sampled {
            bitmap,
            zeros,
            readbacks,
            state: Mutex::new(State::default()),
        })
    });
    if let Some(sampled) = made {
        views.raw(
            SAMPLED_VIEW,
            Some(&sampled.bitmap),
            0,
            u32::try_from(BYTES / 4).unwrap_or(0),
        );
    }
}

/// Whether a frame was presented since the bitmap last went back, and a
/// read-back buffer is free for it.
pub(crate) fn due() -> bool {
    let Some(Some(sampled)) = SAMPLED.get() else {
        return false;
    };
    let state = lock(&sampled.state);
    state.frame != crate::vram::frames() && state.waiting.len() < READBACKS
}

/// Records into `list` of queue `index`, whose work this submission ends
/// at `value`, the copy of the bitmap back and its clearing, once a
/// presented frame; whether it recorded anything.
pub(crate) fn record(list: &ID3D12GraphicsCommandList7, index: usize, value: u64) -> bool {
    let Some(Some(sampled)) = SAMPLED.get() else {
        return false;
    };
    let frame = crate::vram::frames();
    let mut state = lock(&sampled.state);
    if frame == state.frame || state.waiting.len() >= READBACKS {
        return false;
    }
    state.frame = frame;
    let slot = state.next;
    state.next = (slot + 1) % READBACKS;
    let Some((readback, _)) = sampled.readbacks.get(slot) else {
        return false;
    };
    crate::barrier::global(
        list,
        (D3D12_BARRIER_SYNC_ALL, D3D12_BARRIER_SYNC_COPY),
        (
            D3D12_BARRIER_ACCESS(
                D3D12_BARRIER_ACCESS_UNORDERED_ACCESS.0 | D3D12_BARRIER_ACCESS_COPY_DEST.0,
            ),
            D3D12_BARRIER_ACCESS(
                D3D12_BARRIER_ACCESS_COPY_SOURCE.0 | D3D12_BARRIER_ACCESS_COPY_DEST.0,
            ),
        ),
    );
    unsafe {
        list.CopyBufferRegion(readback, 0, &sampled.bitmap, 0, BYTES);
    }
    crate::barrier::global(
        list,
        (D3D12_BARRIER_SYNC_COPY, D3D12_BARRIER_SYNC_COPY),
        (
            D3D12_BARRIER_ACCESS_COPY_SOURCE,
            D3D12_BARRIER_ACCESS_COPY_DEST,
        ),
    );
    unsafe {
        list.CopyBufferRegion(&sampled.bitmap, 0, &sampled.zeros, 0, BYTES);
    }
    crate::barrier::global(
        list,
        (D3D12_BARRIER_SYNC_COPY, D3D12_BARRIER_SYNC_ALL),
        (D3D12_BARRIER_ACCESS_COPY_DEST, D3D12_BARRIER_ACCESS_COMMON),
    );
    let mut stamp = Stamp::default();
    stamp.mark(index, value);
    state.waiting.push_back((slot, stamp));
    true
}

/// The view groups found sampled in every bitmap the GPU has copied back
/// since the last look, by their first heap index.
fn harvest() -> Vec<u32> {
    let Some(Some(sampled)) = SAMPLED.get() else {
        return Vec::new();
    };
    let mut found = Vec::new();
    let mut state = lock(&sampled.state);
    while let Some(&(slot, stamp)) = state.waiting.front() {
        if !stamp.passed() {
            break;
        }
        state.waiting.pop_front();
        let Some(&(_, cpu)) = sampled.readbacks.get(slot) else {
            continue;
        };
        let words = usize::try_from(BYTES / 4).unwrap_or(0);
        let bits = unsafe { std::slice::from_raw_parts(cpu as *const u32, words) };
        for (word, &value) in (0_u32..).zip(bits) {
            let mut value = value;
            while value != 0 {
                found.push(word * 32 + value.trailing_zeros());
                value &= value - 1;
            }
        }
        COUNTS[0].fetch_add(1, Ordering::Relaxed);
    }
    found.sort_unstable();
    found.dedup();
    COUNTS[1].fetch_add(u64::try_from(found.len()).unwrap_or(0), Ordering::Relaxed);
    found
}

/// Tells the residency which textures shaders sampled in the frames the GPU
/// has finished since the last call.
pub(crate) fn note() {
    let found = harvest();
    if !found.is_empty() {
        crate::residency::sampled(&found);
    }
}

/// Frames whose bitmap went back and view groups found sampled, since the
/// start.
pub(crate) fn counts() -> [u64; 2] {
    COUNTS.each_ref().map(|count| count.load(Ordering::Relaxed))
}
