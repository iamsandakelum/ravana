//! Upload memory for what lists and queues hand the GPU besides the game's
//! own memory: values to write, page-directory entries, and the contexts of
//! draws. It comes in 64 KiB pages of buffers in video memory that the CPU
//! writes through Resizable BAR, and a page goes back to be handed out again
//! only once every queue has passed the work that read it. Larger pieces get
//! a buffer of their own, kept the same way.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_GPU_UPLOAD, D3D12_RANGE,
    D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COMMON, ID3D12Device, ID3D12Resource,
};

use crate::host::host;
use crate::timeline::Stamp;

/// Bytes of a page.
pub(crate) const PAGE: u64 = 64 << 10;

/// Bytes of a block that pages are cut from.
const BLOCK: u64 = 4 << 20;

/// Blocks made when the device is, so the first lists never wait for the
/// driver.
const WARM_BLOCKS: usize = 2;

/// Pages made so far, for the heartbeat.
static PAGES_MADE: AtomicU64 = AtomicU64::new(0);

/// Bytes of larger pieces made so far, for the heartbeat.
static LARGE_BYTES: AtomicU64 = AtomicU64::new(0);

/// A piece of upload memory: the buffer, the piece's offset in it, and its
/// GPU and CPU addresses.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Slice {
    /// The buffer.
    pub(crate) buffer: &'static ID3D12Resource,
    /// The piece's first byte in the buffer.
    pub(crate) offset: u64,
    /// The piece's GPU address.
    pub(crate) gpu: u64,
    /// The piece's CPU address, write-combined.
    pub(crate) cpu: *mut u8,
}

unsafe impl Send for Slice {}

unsafe impl Sync for Slice {}

/// A page lent out.
#[derive(Debug)]
pub(crate) struct Page(Slice);

/// Pages and larger pieces given back, waiting for the GPU, oldest first.
#[derive(Debug, Default)]
struct Pool {
    /// Pages and the stamp each waits for.
    pages: VecDeque<(Page, Stamp)>,
    /// Pages never lent, cut from the last block.
    fresh: Vec<Page>,
    /// Larger pieces and the stamp each waits for; dropped once passed.
    large: VecDeque<(ID3D12Resource, Stamp)>,
}

/// The pool.
static POOL: Mutex<Pool> = Mutex::new(Pool {
    pages: VecDeque::new(),
    fresh: Vec::new(),
    large: VecDeque::new(),
});

/// The pool, locked.
fn pool() -> MutexGuard<'static, Pool> {
    POOL.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A mapped buffer of `bytes` in video memory the CPU writes, and its CPU
/// address.
fn mapped(device: &ID3D12Device, bytes: u64) -> Option<(ID3D12Resource, *mut u8)> {
    let properties = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_GPU_UPLOAD,
        ..Default::default()
    };
    let desc = crate::arena::buffer_desc(bytes, D3D12_RESOURCE_FLAG_NONE);
    let mut resource: Option<ID3D12Resource> = None;
    let made = unsafe {
        device.CreateCommittedResource(
            &raw const properties,
            D3D12_HEAP_FLAG_NONE,
            &raw const desc,
            D3D12_RESOURCE_STATE_COMMON,
            None,
            &raw mut resource,
        )
    };
    if let Err(error) = made {
        tracing::error!(target: "d3d12", %error, bytes, "no upload memory for lists");
        return None;
    }
    let resource = resource?;
    crate::budget::keep(&resource, crate::budget::Keep::Always);
    let mut cpu: *mut std::ffi::c_void = std::ptr::null_mut();
    let read = D3D12_RANGE { Begin: 0, End: 0 };
    unsafe { resource.Map(0, Some(&raw const read), Some(&raw mut cpu)) }.ok()?;
    (!cpu.is_null()).then_some((resource, cpu.cast()))
}

/// Cuts a new block into fresh pages.
fn grow(pool: &mut Pool, device: &ID3D12Device) -> bool {
    let Some((buffer, cpu)) = mapped(device, BLOCK) else {
        return false;
    };
    let buffer: &'static ID3D12Resource = Box::leak(Box::new(buffer));
    let gpu = unsafe { buffer.GetGPUVirtualAddress() };
    for index in (0..BLOCK / PAGE).rev() {
        let offset = index * PAGE;
        pool.fresh.push(Page(Slice {
            buffer,
            offset,
            gpu: gpu + offset,
            cpu: cpu.wrapping_add(usize::try_from(offset).unwrap_or(0)),
        }));
    }
    PAGES_MADE.fetch_add(BLOCK / PAGE, Ordering::Relaxed);
    true
}

/// Makes the first blocks on `device`, before anything else asks the driver
/// for memory.
pub(crate) fn warm(device: &ID3D12Device) {
    let mut pool = pool();
    for _ in 0..WARM_BLOCKS {
        if !grow(&mut pool, device) {
            break;
        }
    }
}

/// A page whose last reader has finished, or a fresh one; `None` when the
/// device has no memory left.
pub(crate) fn take() -> Option<Page> {
    let mut pool = pool();
    if let Some(at) = pool
        .pages
        .iter()
        .take(crate::pool::LOOK_AHEAD)
        .position(|(_, stamp)| stamp.passed())
    {
        return pool.pages.remove(at).map(|(page, _)| page);
    }
    if let Some(page) = pool.fresh.pop() {
        return Some(page);
    }
    let device = host()?.device();
    if !grow(&mut pool, device) {
        return None;
    }
    pool.fresh.pop()
}

/// A piece too large for a page: a buffer of its own and its CPU address.
#[derive(Debug)]
pub(crate) struct Large {
    /// The buffer.
    pub(crate) buffer: ID3D12Resource,
    /// Its CPU address, write-combined.
    pub(crate) cpu: *mut u8,
}

/// A piece of `bytes` too large for a page, kept until [`keep_large`] lets
/// it go; larger pieces the GPU has passed are dropped first.
pub(crate) fn large(bytes: u64) -> Option<Large> {
    let device = host()?.device();
    let mut pool = pool();
    while pool.large.front().is_some_and(|(_, stamp)| stamp.passed()) {
        pool.large.pop_front();
    }
    drop(pool);
    let (buffer, cpu) = mapped(device, bytes.next_multiple_of(PAGE))?;
    LARGE_BYTES.fetch_add(bytes, Ordering::Relaxed);
    Some(Large { buffer, cpu })
}

/// Keeps a larger piece's buffer until the GPU has passed `stamp`.
pub(crate) fn keep_large(buffer: ID3D12Resource, stamp: &Stamp) {
    pool().large.push_back((buffer, *stamp));
}

/// Pages made so far and bytes of larger pieces.
pub(crate) fn made() -> (u64, u64) {
    (
        PAGES_MADE.load(Ordering::Relaxed),
        LARGE_BYTES.load(Ordering::Relaxed),
    )
}

/// Pages a recorder writes into, one after another.
#[derive(Debug, Default)]
pub(crate) struct Cursor {
    /// Pages taken, the last one being filled.
    pages: Vec<Page>,
    /// Bytes used of the last page.
    used: u64,
}

impl Cursor {
    /// `bytes` (at most a page) aligned to `alignment` (a power of two at
    /// most a page); `None` when no page can be had.
    pub(crate) fn take(&mut self, bytes: u64, alignment: u64) -> Option<Slice> {
        let start = self.used.next_multiple_of(alignment.max(1));
        let fits = !self.pages.is_empty() && start + bytes <= PAGE;
        let start = if fits {
            start
        } else {
            if bytes > PAGE {
                return None;
            }
            self.pages.push(take()?);
            0
        };
        self.used = start + bytes;
        let page = &self.pages.last()?.0;
        Some(Slice {
            buffer: page.buffer,
            offset: page.offset + start,
            gpu: page.gpu + start,
            cpu: page.cpu.wrapping_add(usize::try_from(start).ok()?),
        })
    }

    /// Gives every page back, to be handed out once the GPU has passed
    /// `stamp`.
    pub(crate) fn give_back(&mut self, stamp: &Stamp) {
        let mut pool = pool();
        for page in self.pages.drain(..) {
            pool.pages.push_back((page, *stamp));
        }
        self.used = 0;
    }

    /// Pages held.
    #[cfg(test)]
    pub(crate) fn pages(&self) -> usize {
        self.pages.len()
    }
}

#[cfg(test)]
mod tests {
    use super::{Cursor, PAGE};
    use crate::timeline::Stamp;

    /// A cursor hands out aligned pieces inside its pages, moves to a new
    /// page when one is full, and refuses pieces larger than a page.
    #[test]
    fn cursor() {
        let Some(_card) = crate::host::card() else {
            return;
        };
        let mut cursor = Cursor::default();
        let first = cursor.take(8, 8).unwrap();
        let second = cursor.take(256, 256).unwrap();
        assert_eq!(second.offset - first.offset, 256);
        assert_eq!(second.gpu % 256, 0);
        let rest = cursor.take(PAGE - 512, 8).unwrap();
        assert_eq!(rest.offset, second.offset + 256);
        let next = cursor.take(16, 8).unwrap();
        assert_eq!(cursor.pages(), 2);
        assert_eq!(next.offset % PAGE, 0);
        assert!(cursor.take(PAGE + 1, 8).is_none());
        unsafe { next.cpu.cast::<u64>().write_unaligned(5) };
        cursor.give_back(&Stamp::default());
        assert_eq!(cursor.pages(), 0);
    }
}
