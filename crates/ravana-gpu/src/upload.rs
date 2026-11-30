//! Texture uploads. A texture the game fills from the CPU or from storage
//! has its console layout in title memory; Ravana detiles it on the CPU into
//! a staging buffer laid out as the PC copies textures, and copies that into
//! the PC texture on a copy queue of its own, on a thread of its own, so
//! the game's threads never wait for it.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};

use ravana_formats::{Plane, Texture, TextureDesc};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_COPY, D3D12_COMMAND_QUEUE_DESC, D3D12_FENCE_FLAG_NONE,
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_UPLOAD,
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER,
    D3D12_RESOURCE_DIMENSION_TEXTURE3D, D3D12_RESOURCE_STATE_GENERIC_READ,
    D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
    D3D12_TEXTURE_LAYOUT_ROW_MAJOR, ID3D12CommandAllocator, ID3D12CommandList, ID3D12CommandQueue,
    ID3D12Fence, ID3D12GraphicsCommandList, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC};
use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
use windows::core::{Interface, PCWSTR};

use crate::host::host;
use crate::texture::HostTexture;

/// Textures uploaded since they were last counted.
static UPLOADED: AtomicU64 = AtomicU64::new(0);

/// Bytes of texture data uploaded since they were last counted.
static UPLOADED_BYTES: AtomicU64 = AtomicU64::new(0);

/// Uploads queued and not yet done.
static PENDING: AtomicU64 = AtomicU64::new(0);

/// Uploads queued so far.
static QUEUED: AtomicU64 = AtomicU64::new(0);

/// Uploads done so far, in the order they were queued: copied on the GPU
/// and waited for, or given up.
static DONE: AtomicU64 = AtomicU64::new(0);

/// Textures skipped because their title memory cannot be read, since they
/// were last counted.
static UNREADABLE: AtomicU64 = AtomicU64::new(0);

/// Textures the CPU writes left as they were because their bytes had not
/// changed since their last upload, since they were last counted.
static UNCHANGED: AtomicU64 = AtomicU64::new(0);

/// Microseconds the upload thread spent on uploads since they were last
/// counted.
static UPLOAD_MICROS: AtomicU64 = AtomicU64::new(0);

/// What uploads did since they were last counted.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Uploaded {
    /// Textures uploaded.
    pub(crate) textures: u64,
    /// Bytes uploaded.
    pub(crate) bytes: u64,
    /// Textures skipped because their title memory cannot be read.
    pub(crate) unreadable: u64,
    /// Textures the CPU writes left as they were, their bytes unchanged.
    pub(crate) unchanged: u64,
    /// Microseconds the upload thread spent.
    pub(crate) micros: u64,
}

/// A texture waiting for its upload.
#[derive(Debug)]
struct Job {
    /// The PC texture filled.
    texture: Arc<HostTexture>,
    /// The console texture's description.
    desc: TextureDesc,
    /// Its first byte in title memory.
    address: u64,
    /// The game's texture, held until its memory has been read; `None` for
    /// memory that is not a game's resource.
    held: Option<crate::resource::Held>,
}

/// The uploads waiting, and woken as they arrive.
#[derive(Debug, Default)]
struct Waiting {
    /// The jobs, oldest first.
    jobs: Mutex<VecDeque<Job>>,
    /// Woken when a job arrives.
    arrived: Condvar,
}

/// A lock, whether or not a panicking thread held it.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The waiting uploads, with the upload thread started the first time.
fn waiting() -> &'static Waiting {
    static WAITING: OnceLock<Waiting> = OnceLock::new();
    WAITING.get_or_init(|| {
        let spawned = std::thread::Builder::new()
            .name(String::from("ravana upload"))
            .spawn(serve);
        if let Err(error) = spawned {
            tracing::error!(target: "d3d12", %error, "no thread to upload textures");
        }
        Waiting::default()
    })
}

/// Copies the game's memory from `va` into `out`: through Ravana's views of
/// its sections, which reach memory the game keeps from the CPU, else at the
/// address itself where the CPU may read it there.
fn read_title(va: u64, out: &mut [u8]) -> bool {
    if crate::title::title().read(va, out) {
        return true;
    }
    let Ok(start) = usize::try_from(va) else {
        return false;
    };
    if !ravana_sys::vm::readable(start, out.len()) {
        return false;
    }
    unsafe { std::ptr::copy_nonoverlapping(start as *const u8, out.as_mut_ptr(), out.len()) };
    true
}

/// Queues the upload of `texture` from the console layout `desc` at
/// `address`, keeping the game's texture `held` until it is read.
pub(crate) fn enqueue(
    texture: Arc<HostTexture>,
    desc: TextureDesc,
    address: u64,
    held: Option<crate::resource::Held>,
) {
    let waiting = waiting();
    PENDING.fetch_add(1, Ordering::AcqRel);
    let mut jobs = lock(&waiting.jobs);
    jobs.push_back(Job {
        texture,
        desc,
        address,
        held,
    });
    QUEUED.fetch_add(1, Ordering::AcqRel);
    drop(jobs);
    waiting.arrived.notify_one();
}

/// Uploads queued and not yet done.
pub(crate) fn pending() -> u64 {
    PENDING.load(Ordering::Relaxed)
}

/// How many uploads have been queued: work submitted now reads what the
/// first that many upload.
pub(crate) fn generation() -> u64 {
    QUEUED.load(Ordering::Acquire)
}

/// Whether the first `generation` uploads queued are done.
pub(crate) fn done_through(generation: u64) -> bool {
    DONE.load(Ordering::Acquire) >= generation
}

/// What uploads did since this was last asked.
pub(crate) fn uploaded() -> Uploaded {
    Uploaded {
        textures: UPLOADED.swap(0, Ordering::Relaxed),
        bytes: UPLOADED_BYTES.swap(0, Ordering::Relaxed),
        unreadable: UNREADABLE.swap(0, Ordering::Relaxed),
        unchanged: UNCHANGED.swap(0, Ordering::Relaxed),
        micros: UPLOAD_MICROS.swap(0, Ordering::Relaxed),
    }
}

/// The upload thread's copy queue and what it records with.
#[derive(Debug)]
struct Copier {
    /// The copy queue.
    queue: ID3D12CommandQueue,
    /// The allocator, reset after each wait.
    allocator: ID3D12CommandAllocator,
    /// The list, reused.
    list: ID3D12GraphicsCommandList,
    /// Signalled after each batch.
    fence: ID3D12Fence,
    /// The last value signalled.
    value: u64,
}

impl Copier {
    /// The copy queue and its list.
    fn new() -> Option<Self> {
        let device = host()?.device();
        let desc = D3D12_COMMAND_QUEUE_DESC {
            Type: D3D12_COMMAND_LIST_TYPE_COPY,
            ..Default::default()
        };
        let queue: ID3D12CommandQueue =
            unsafe { device.CreateCommandQueue(&raw const desc) }.ok()?;
        let allocator: ID3D12CommandAllocator =
            unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_COPY) }.ok()?;
        let list: ID3D12GraphicsCommandList =
            unsafe { device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_COPY, &allocator, None) }
                .ok()?;
        unsafe { list.Close() }.ok()?;
        let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.ok()?;
        Some(Self {
            queue,
            allocator,
            list,
            fence,
            value: 0,
        })
    }

    /// Records `job`'s copies from a staging buffer it detiles `tiled`,
    /// the bytes of `plane`, into; runs them and waits. The bytes uploaded,
    /// or `None` when the job cannot be done.
    fn upload(&mut self, job: &Job, plane: &Plane, tiled: &[u8]) -> Option<u64> {
        let device = host()?.device();
        let texture = job.texture.resource();
        let desc = unsafe { texture.GetDesc() };
        if desc.SampleDesc.Count > 1 {
            return None;
        }
        let volume = desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D;
        let mips = u32::from(desc.MipLevels).max(1);
        let layers = if volume {
            1
        } else {
            u32::from(desc.DepthOrArraySize).max(1)
        };
        let subresources = mips * layers;
        let count = usize::try_from(subresources).ok()?;
        let mut footprints = vec![D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(); count];
        let mut rows = vec![0_u32; count];
        let mut total = 0_u64;
        unsafe {
            device.GetCopyableFootprints(
                &raw const desc,
                0,
                subresources,
                0,
                Some(footprints.as_mut_ptr()),
                Some(rows.as_mut_ptr()),
                None,
                Some(&raw mut total),
            );
        }
        let staging = staging(total)?;
        let mut mapped = std::ptr::null_mut();
        unsafe { staging.Map(0, None, Some(&raw mut mapped)) }.ok()?;
        let linear = unsafe {
            std::slice::from_raw_parts_mut(mapped.cast::<u8>(), usize::try_from(total).ok()?)
        };
        for (index, (footprint, &height)) in (0_u32..).zip(footprints.iter().zip(&rows)) {
            let (mip, slice) = (index % mips, if volume { 0 } else { index / mips });
            let offset = usize::try_from(footprint.Offset).ok()?;
            let row_pitch = usize::try_from(footprint.Footprint.RowPitch).ok()?;
            let depth_pitch = row_pitch * usize::try_from(height).ok()?;
            let end = linear.len();
            let target = linear.get_mut(offset..end)?;
            if let Err(error) =
                plane
                    .layout
                    .detile(tiled, mip, slice, target, row_pitch, depth_pitch)
            {
                tracing::debug!(target: "d3d12", ?error, mip, slice, "a texture level Ravana cannot detile");
            }
        }
        unsafe { staging.Unmap(0, None) };
        unsafe { self.allocator.Reset() }.ok()?;
        unsafe { self.list.Reset(&self.allocator, None) }.ok()?;
        for (index, footprint) in (0_u32..).zip(&footprints) {
            let destination = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::ManuallyDrop::new(Some(texture.clone())),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    SubresourceIndex: index,
                },
            };
            let source = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::ManuallyDrop::new(Some(staging.clone())),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: *footprint,
                },
            };
            unsafe {
                self.list.CopyTextureRegion(
                    &raw const destination,
                    0,
                    0,
                    0,
                    &raw const source,
                    None,
                );
            }
            drop(std::mem::ManuallyDrop::into_inner(destination.pResource));
            drop(std::mem::ManuallyDrop::into_inner(source.pResource));
        }
        unsafe { self.list.Close() }.ok()?;
        let list: ID3D12CommandList = self.list.cast().ok()?;
        unsafe { self.queue.ExecuteCommandLists(&[Some(list)]) };
        self.value += 1;
        unsafe { self.queue.Signal(&self.fence, self.value) }.ok()?;
        self.wait();
        Some(total)
    }

    /// Waits until the queue has run everything signalled.
    fn wait(&self) {
        if unsafe { self.fence.GetCompletedValue() } >= self.value {
            return;
        }
        let Ok(event) = (unsafe { CreateEventW(None, false, false, PCWSTR::null()) }) else {
            return;
        };
        if unsafe { self.fence.SetEventOnCompletion(self.value, event) }.is_ok() {
            let _ = unsafe { WaitForSingleObject(event, INFINITE) };
        }
        let _ = unsafe { windows::Win32::Foundation::CloseHandle(event) };
    }
}

/// The description of a buffer of one byte, to widen.
fn staging_desc() -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: 1,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_UNKNOWN,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    }
}

/// A staging buffer of `bytes` bytes in upload memory.
fn staging(bytes: u64) -> Option<ID3D12Resource> {
    let device = host()?.device();
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_UPLOAD,
        ..Default::default()
    };
    let desc = D3D12_RESOURCE_DESC {
        Width: bytes.max(1),
        ..staging_desc()
    };
    let mut buffer: Option<ID3D12Resource> = None;
    unsafe {
        device.CreateCommittedResource(
            &raw const heap,
            D3D12_HEAP_FLAG_NONE,
            &raw const desc,
            D3D12_RESOURCE_STATE_GENERIC_READ,
            None,
            &raw mut buffer,
        )
    }
    .ok()?;
    buffer
}

/// The console layout of `job`'s texture and the bytes of its first plane,
/// read from title memory; `None` when it has no layout or cannot be read,
/// the latter counted.
fn read_job(job: &Job) -> Option<(Texture, Vec<u8>)> {
    let console = Texture::new(&job.desc, crate::pipes()).ok()?;
    let plane = console.planes.first()?;
    let mut tiled = vec![0_u8; usize::try_from(plane.layout.size).ok()?];
    if !read_title(job.address + plane.offset, &mut tiled) {
        UNREADABLE.fetch_add(1, Ordering::Relaxed);
        return None;
    }
    Some((console, tiled))
}

/// Reads `job`'s texture and uploads it with `copier`, unless the CPU
/// writes it and its bytes are those last uploaded to it; the bytes
/// uploaded.
fn carry_out(copier: &mut Copier, job: &Job) -> Option<u64> {
    let (console, tiled) = read_job(job)?;
    let plane = console.planes.first()?;
    let watched = job
        .held
        .as_ref()
        .map(crate::resource::Held::resource)
        .filter(|&resource| crate::refresh::cpu_written(resource));
    let digest = watched.map(|_| digest(&tiled));
    if let Some(resource) = watched
        && crate::refresh::uploaded(resource) == digest
    {
        UNCHANGED.fetch_add(1, Ordering::Relaxed);
        return None;
    }
    let bytes = copier.upload(job, plane, &tiled)?;
    if let (Some(resource), Some(digest)) = (watched, digest) {
        crate::refresh::set_uploaded(resource, digest);
    }
    Some(bytes)
}

/// A digest of `bytes` that tells whether they changed: four lanes of
/// 64-bit words, each step a bijection of its lane, so a change to any one
/// word always shows.
fn digest(bytes: &[u8]) -> u64 {
    const MIX: u64 = 0x9E37_79B9_7F4A_7C15;
    let (blocks, rest) = bytes.as_chunks::<32>();
    let mut tail = [0_u8; 32];
    if let Some(start) = tail.get_mut(..rest.len()) {
        start.copy_from_slice(rest);
    }
    let mut lanes = [
        MIX,
        MIX.rotate_left(16),
        MIX.rotate_left(32),
        MIX.rotate_left(48),
    ];
    for block in blocks.iter().chain(std::iter::once(&tail)) {
        let (words, _) = block.as_chunks::<8>();
        for (lane, word) in lanes.iter_mut().zip(words) {
            *lane = (*lane ^ u64::from_le_bytes(*word))
                .wrapping_mul(MIX)
                .rotate_left(31);
        }
    }
    lanes.iter().fold(bytes.len() as u64, |hash, lane| {
        (hash ^ lane).wrapping_mul(MIX).rotate_left(29)
    })
}

/// The upload thread: each texture in turn.
fn serve() {
    let Some(mut copier) = Copier::new() else {
        tracing::error!(target: "d3d12", "no copy queue for texture uploads");
        return;
    };
    let waiting = waiting();
    loop {
        let job = {
            let mut jobs = lock(&waiting.jobs);
            loop {
                if let Some(job) = jobs.pop_front() {
                    break job;
                }
                jobs = waiting
                    .arrived
                    .wait(jobs)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        };
        let started = std::time::Instant::now();
        if let Some(held) = &job.held {
            crate::refresh::started(held.resource());
        }
        if let Some(bytes) = carry_out(&mut copier, &job) {
            UPLOADED.fetch_add(1, Ordering::Relaxed);
            UPLOADED_BYTES.fetch_add(bytes, Ordering::Relaxed);
        }
        let spent = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
        UPLOAD_MICROS.fetch_add(spent, Ordering::Relaxed);
        PENDING.fetch_sub(1, Ordering::AcqRel);
        DONE.fetch_add(1, Ordering::AcqRel);
        crate::gate::wake();
    }
}

/// Waits until every queued upload is done.
#[cfg(test)]
fn drain() {
    while PENDING.load(Ordering::Acquire) > 0 {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

#[cfg(test)]
mod tests {
    use ravana_formats::{Dimension, Texture, TextureDesc};
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_COMMAND_QUEUE_DESC, D3D12_FENCE_FLAG_NONE,
        D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_READBACK,
        D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_RESOURCE_STATE_COPY_DEST,
        D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
        D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        ID3D12CommandAllocator, ID3D12CommandList, ID3D12CommandQueue, ID3D12Fence,
        ID3D12GraphicsCommandList, ID3D12Resource,
    };
    use windows::core::Interface;

    use super::{drain, enqueue};
    use crate::host::host;

    /// Level 0 of the PC texture `texture`, row by row, `row_bytes` a row.
    fn read_back(texture: &ID3D12Resource, row_bytes: usize, rows: usize) -> Option<Vec<u8>> {
        let device = host()?.device();
        let desc = unsafe { texture.GetDesc() };
        let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
        let mut total = 0_u64;
        unsafe {
            device.GetCopyableFootprints(
                &raw const desc,
                0,
                1,
                0,
                Some(&raw mut footprint),
                None,
                None,
                Some(&raw mut total),
            );
        }
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_READBACK,
            ..Default::default()
        };
        let buffer_desc = windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_DESC {
            Width: total,
            ..super::staging_desc()
        };
        let mut buffer: Option<ID3D12Resource> = None;
        unsafe {
            device.CreateCommittedResource(
                &raw const heap,
                D3D12_HEAP_FLAG_NONE,
                &raw const buffer_desc,
                D3D12_RESOURCE_STATE_COPY_DEST,
                None,
                &raw mut buffer,
            )
        }
        .ok()?;
        let buffer = buffer?;
        let queue_desc = D3D12_COMMAND_QUEUE_DESC {
            Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
            ..Default::default()
        };
        let queue: ID3D12CommandQueue =
            unsafe { device.CreateCommandQueue(&raw const queue_desc) }.ok()?;
        let allocator: ID3D12CommandAllocator =
            unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT) }.ok()?;
        let list: ID3D12GraphicsCommandList = unsafe {
            device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)
        }
        .ok()?;
        let destination = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::ManuallyDrop::new(Some(buffer.clone())),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: footprint,
            },
        };
        let source = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::ManuallyDrop::new(Some(texture.clone())),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: 0,
            },
        };
        unsafe { list.CopyTextureRegion(&raw const destination, 0, 0, 0, &raw const source, None) };
        drop(std::mem::ManuallyDrop::into_inner(destination.pResource));
        drop(std::mem::ManuallyDrop::into_inner(source.pResource));
        unsafe { list.Close() }.ok()?;
        let list: ID3D12CommandList = list.cast().ok()?;
        unsafe { queue.ExecuteCommandLists(&[Some(list)]) };
        let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.ok()?;
        unsafe { queue.Signal(&fence, 1) }.ok()?;
        while unsafe { fence.GetCompletedValue() } < 1 {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let mut mapped = std::ptr::null_mut();
        unsafe { buffer.Map(0, None, Some(&raw mut mapped)) }.ok()?;
        let pitch = usize::try_from(footprint.Footprint.RowPitch).ok()?;
        let mut rows_out = Vec::with_capacity(row_bytes * rows);
        for row in 0..rows {
            let start = mapped.cast::<u8>().wrapping_add(row * pitch);
            let bytes = unsafe { std::slice::from_raw_parts(start, row_bytes) };
            rows_out.extend_from_slice(bytes);
        }
        unsafe { buffer.Unmap(0, None) };
        Some(rows_out)
    }

    /// A texture tiled as the console lays it out reaches the PC texture as
    /// the rows it was made from.
    #[test]
    fn uploads_console_layouts() {
        let Some(_card) = crate::host::card() else {
            return;
        };
        let desc = TextureDesc {
            dimension: Dimension::D2,
            width: 64,
            height: 32,
            depth_or_array: 1,
            mips: 1,
            format: 28,
            samples: 1,
            layout: 0,
            flags: 0,
        };
        let console = Texture::new(&desc, crate::pipes()).unwrap();
        let plane = console.planes.first().unwrap();
        let rows: Vec<u8> = (0..64 * 32 * 4_u32)
            .map(|at| u8::try_from((at * 7 + at / 251) % 251).unwrap())
            .collect();
        let mut tiled = vec![0_u8; usize::try_from(console.size).unwrap()];
        let start = usize::try_from(plane.offset).unwrap();
        plane
            .layout
            .tile(&mut tiled[start..], 0, 0, &rows, 64 * 4, 64 * 4 * 32)
            .unwrap();
        let made = crate::texture::make(&desc, 0).unwrap();
        enqueue(
            std::sync::Arc::clone(&made),
            desc,
            tiled.as_ptr() as u64,
            None,
        );
        drain();
        let read = read_back(made.resource(), 64 * 4, 32).unwrap();
        assert_eq!(read, rows);
    }
}
