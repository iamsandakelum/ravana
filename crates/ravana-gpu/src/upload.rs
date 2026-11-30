//! Texture uploads. A texture the game fills from the CPU or from storage
//! has its console layout in title memory; Ravana detiles it on the CPU into
//! a staging buffer laid out as the PC copies textures, and copies that into
//! the PC texture on a copy queue of its own, on a thread of its own, so
//! the game's threads never wait for it.
//!
//! A texture the CPU writes is read and digested at most once a presented
//! frame; the frame's later jobs for it leave it as that check found or
//! made it, so a write after the check reaches the card a frame later. A
//! plane whose checks found it changed frames in a row, a playing video's,
//! is uploaded unchecked for a while and digested while its copy runs.
//!
//! A PC texture holds the console's levels from its first held level on,
//! so only the bytes of those levels are read. Uploads of textures a view
//! shows are waited for by the work submitted after them; first fills of
//! textures no view shows yet run in the background after them, waited for
//! by nothing, and the residency module is told of each fill.

use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};

use ravana_formats::{Plane, Texture, TextureDesc};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_COPY, D3D12_COMMAND_QUEUE_DESC, D3D12_FENCE_FLAG_NONE,
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_UPLOAD,
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_RANGE, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_DIMENSION_TEXTURE3D,
    D3D12_RESOURCE_STATE_GENERIC_READ, D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
    D3D12_TEXTURE_LAYOUT_ROW_MAJOR, ID3D12CommandAllocator, ID3D12CommandList, ID3D12CommandQueue,
    ID3D12Fence, ID3D12GraphicsCommandList, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC};
use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
use windows::core::{Interface, PCWSTR};

use crate::host::host;
use crate::texture::HostTexture;

/// Checks in a row that must find a plane changed before it is taken for a
/// playing video's.
const PLAYING: u32 = 4;

/// Frames a playing video's plane is then uploaded unchecked.
const TRUSTED_FRAMES: u64 = 30;

/// The staging buffer grows in whole steps of this many bytes.
const STAGING_STEP: u64 = 1 << 20;

/// Frames between sweeps of the tracks of textures no longer noted.
const SWEEP_FRAMES: u64 = 1800;

/// Textures uploaded since they were last counted.
static UPLOADED: AtomicU64 = AtomicU64::new(0);

/// Bytes of texture data uploaded since they were last counted.
static UPLOADED_BYTES: AtomicU64 = AtomicU64::new(0);

/// Uploads queued and not yet done.
static PENDING: AtomicU64 = AtomicU64::new(0);

/// Uploads queued in the background and not yet started, and their bytes.
static BACKGROUND: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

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

/// Jobs for textures the CPU writes left out because a check earlier in
/// their frame had found them unchanged or uploaded them, since they were
/// last counted.
static SKIPPED: AtomicU64 = AtomicU64::new(0);

/// Playing videos' planes uploaded unchecked, since they were last counted.
static TRUSTED: AtomicU64 = AtomicU64::new(0);

/// Microseconds the upload thread spent on uploads since they were last
/// counted.
static UPLOAD_MICROS: AtomicU64 = AtomicU64::new(0);

/// Bytes of the staging buffer kept for the copies.
static STAGING_BYTES: AtomicU64 = AtomicU64::new(0);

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
    /// Jobs left out as their frame's check had served them.
    pub(crate) skipped: u64,
    /// Video planes uploaded unchecked.
    pub(crate) trusted: u64,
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
    /// Frames presented when it was queued: the frame its work belongs to.
    frame: u64,
}

/// What a job for a texture the CPU writes does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Plan {
    /// Nothing: a check earlier in its frame found the texture unchanged or
    /// uploaded it.
    Skip,
    /// Reads the texture and uploads it unless its digest is the last
    /// upload's.
    Check,
    /// Reads and uploads it, digesting it while the copy runs.
    Trust,
}

/// What a check or an unchecked upload found of a texture's bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Found {
    /// The last upload's.
    Unchanged,
    /// Others, now uploaded.
    Changed,
}

/// What the upload thread tracks of one texture the CPU writes.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Track {
    /// The frame whose later jobs are left out.
    served: Option<u64>,
    /// Checks in a row that found it changed.
    changes: u32,
    /// The frame its trust ends at: frames before it upload it unchecked.
    trusted_until: u64,
}

impl Track {
    /// What a job of frame `frame` does; `plane` for a texture of one level
    /// and slice, as a video's planes are, and `uploaded` once it has been.
    /// Every job checks before the first present.
    fn plan(&self, frame: u64, plane: bool, uploaded: bool) -> Plan {
        if !uploaded || frame == 0 {
            Plan::Check
        } else if self.served == Some(frame) {
            Plan::Skip
        } else if plane && frame < self.trusted_until {
            Plan::Trust
        } else {
            Plan::Check
        }
    }

    /// Notes what a job of frame `frame` found; `first` for the texture's
    /// first upload, after which its frame's later jobs check again, as the
    /// CPU fills a texture just made. A plane changed at [`PLAYING`] checks
    /// in a row is trusted for the next [`TRUSTED_FRAMES`] frames, unless an
    /// upload finds it unchanged.
    fn note(&mut self, frame: u64, plane: bool, found: Found, first: bool) {
        if frame == 0 {
            return;
        }
        if first {
            *self = Self::default();
        } else {
            self.served = Some(frame);
        }
        match found {
            Found::Unchanged => {
                self.changes = 0;
                self.trusted_until = 0;
            }
            Found::Changed if frame < self.trusted_until => {}
            Found::Changed => {
                self.changes = self.changes.saturating_add(1);
                if plane && self.changes >= PLAYING {
                    self.changes = 0;
                    self.trusted_until = frame + 1 + TRUSTED_FRAMES;
                }
            }
        }
    }
}

/// Whether `desc` has one level and one slice, as a video's planes do.
const fn single(desc: &TextureDesc) -> bool {
    desc.mips == 1 && desc.depth_or_array <= 1
}

/// What the upload thread keeps from job to job besides its copy queue.
#[derive(Debug, Default)]
struct Seen {
    /// Room for the bytes of the texture read, kept for the next.
    bytes: Vec<u8>,
    /// Whether the last job could not read its memory.
    unread: bool,
    /// What it tracks of each texture the CPU writes, by the game
    /// resource's address.
    tracks: HashMap<usize, Track>,
    /// The frame the tracks were last swept in.
    swept: u64,
}

impl Seen {
    /// What `job` does with the texture of game resource `resource`, which
    /// the CPU writes, and which was uploaded before when `uploaded`.
    fn plan(&self, resource: *mut c_void, job: &Job, uploaded: bool) -> Plan {
        self.tracks
            .get(&resource.addr())
            .copied()
            .unwrap_or_default()
            .plan(job.frame, single(&job.desc), uploaded)
    }

    /// Notes what `job` found of the texture of `resource`; `first` for its
    /// first upload. Every [`SWEEP_FRAMES`] the tracks of textures no longer
    /// noted go.
    fn note(&mut self, resource: *mut c_void, job: &Job, found: Found, first: bool) {
        if job.frame >= self.swept + SWEEP_FRAMES {
            self.swept = job.frame;
            self.tracks.retain(|&kept, _| {
                crate::refresh::cpu_written(std::ptr::without_provenance_mut(kept))
            });
        }
        self.tracks.entry(resource.addr()).or_default().note(
            job.frame,
            single(&job.desc),
            found,
            first,
        );
    }
}

/// The jobs waiting, oldest first: those work waits for, then the others.
#[derive(Debug, Default)]
struct Queues {
    /// Jobs submissions wait for.
    awaited: VecDeque<Job>,
    /// Jobs nothing waits for.
    background: VecDeque<Job>,
}

/// The uploads waiting, and woken as they arrive.
#[derive(Debug, Default)]
struct Waiting {
    /// The jobs.
    jobs: Mutex<Queues>,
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
/// `address`, keeping the game's texture `held` until it is read: waited
/// for by the work submitted after it when a view shows the texture, else
/// in the background.
pub(crate) fn enqueue(
    texture: Arc<HostTexture>,
    desc: TextureDesc,
    address: u64,
    held: Option<crate::resource::Held>,
) {
    let waiting = waiting();
    PENDING.fetch_add(1, Ordering::AcqRel);
    let awaited = texture.shown();
    let bytes = texture.bytes();
    let job = Job {
        texture,
        desc,
        address,
        held,
        frame: crate::vram::frames(),
    };
    let mut jobs = lock(&waiting.jobs);
    if awaited {
        jobs.awaited.push_back(job);
        QUEUED.fetch_add(1, Ordering::AcqRel);
    } else {
        jobs.background.push_back(job);
        BACKGROUND[0].fetch_add(1, Ordering::Relaxed);
        BACKGROUND[1].fetch_add(bytes, Ordering::Relaxed);
    }
    drop(jobs);
    waiting.arrived.notify_one();
}

/// Uploads queued in the background and not yet started, and their bytes.
pub(crate) fn background() -> (u64, u64) {
    (
        BACKGROUND[0].load(Ordering::Relaxed),
        BACKGROUND[1].load(Ordering::Relaxed),
    )
}

/// Uploads queued and not yet done.
pub(crate) fn pending() -> u64 {
    PENDING.load(Ordering::Relaxed)
}

/// Bytes of upload memory kept for the copies.
pub(crate) fn staging_bytes() -> u64 {
    STAGING_BYTES.load(Ordering::Relaxed)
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
        skipped: SKIPPED.swap(0, Ordering::Relaxed),
        trusted: TRUSTED.swap(0, Ordering::Relaxed),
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
    /// Set when the fence reaches a value waited for; with none, the wait
    /// blocks in the fence itself.
    event: HANDLE,
    /// Where textures are detiled for their copies; `None` before the
    /// first and once the device is lost.
    staging: Option<Staging>,
}

/// Upload memory kept mapped for the copies.
#[derive(Debug)]
struct Staging {
    /// The buffer.
    buffer: ID3D12Resource,
    /// Its bytes.
    bytes: u64,
    /// Its CPU address, write-combined.
    cpu: *mut u8,
}

impl Staging {
    /// A buffer of `bytes` bytes, mapped.
    fn new(bytes: u64) -> Option<Self> {
        let buffer = staging(bytes)?;
        let read = D3D12_RANGE { Begin: 0, End: 0 };
        let mut cpu = std::ptr::null_mut();
        unsafe { buffer.Map(0, Some(&raw const read), Some(&raw mut cpu)) }.ok()?;
        if cpu.is_null() {
            return None;
        }
        Some(Self {
            buffer,
            bytes,
            cpu: cpu.cast(),
        })
    }
}

/// The staging buffer in `slot`, replaced by one of whole
/// [`STAGING_STEP`]s when it holds fewer than `total` bytes; the old one
/// goes first.
fn grown(slot: &mut Option<Staging>, total: u64) -> Option<&Staging> {
    if slot.as_ref().is_none_or(|staging| staging.bytes < total) {
        drop(slot.take());
        *slot = Staging::new(total.max(1).next_multiple_of(STAGING_STEP));
        STAGING_BYTES.store(
            slot.as_ref().map_or(0, |staging| staging.bytes),
            Ordering::Relaxed,
        );
    }
    slot.as_ref()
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
        let event = unsafe { CreateEventW(None, false, false, PCWSTR::null()) }.unwrap_or_default();
        Some(Self {
            queue,
            allocator,
            list,
            fence,
            value: 0,
            event,
            staging: None,
        })
    }

    /// Runs `job`'s copies as [`Copier::send`] does and waits for them.
    fn upload(&mut self, job: &Job, plane: &Plane, tiled: &[u8]) -> Option<u64> {
        let bytes = self.send(job, plane, tiled)?;
        self.wait();
        Some(bytes)
    }

    /// Records `job`'s copies from the staging buffer it detiles `tiled`,
    /// the bytes of `plane`, into, and runs them; [`Copier::wait`] waits
    /// for them. The bytes uploaded, or `None` when the job cannot be done.
    fn send(&mut self, job: &Job, plane: &Plane, tiled: &[u8]) -> Option<u64> {
        self.wait();
        let device = host()?.device();
        let texture = job.texture.resource();
        let base = job.texture.base();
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
        let staging = grown(&mut self.staging, total)?;
        let linear =
            unsafe { std::slice::from_raw_parts_mut(staging.cpu, usize::try_from(total).ok()?) };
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
                    .detile(tiled, mip + base, slice, target, row_pitch, depth_pitch)
            {
                tracing::debug!(target: "d3d12", ?error, mip, slice, "a texture level Ravana cannot detile");
                let depth = usize::try_from(footprint.Footprint.Depth).ok()?;
                if let Some(level) = target.get_mut(..depth_pitch * depth) {
                    level.fill(0);
                }
            }
        }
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
                pResource: std::mem::ManuallyDrop::new(Some(staging.buffer.clone())),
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
        Some(total)
    }

    /// Waits until the queue has run everything signalled. Once the device
    /// is lost, which completes the fence to `u64::MAX`, the staging buffer
    /// goes, as memory waiting on a lost device's fences does.
    fn wait(&mut self) {
        while self.completed() < self.value {
            if unsafe { self.fence.SetEventOnCompletion(self.value, self.event) }.is_err() {
                break;
            }
            let _ = unsafe { WaitForSingleObject(self.event, INFINITE) };
        }
        if self.completed() == u64::MAX {
            self.staging = None;
        }
    }

    /// The value the queue has reached.
    fn completed(&self) -> u64 {
        unsafe { self.fence.GetCompletedValue() }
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

/// The console layout of `job`'s texture and the bytes of its first plane
/// its PC texture holds, from its first held level on, read from title
/// memory into `room`, which keeps its size for the next job; `None` when
/// it has no layout or cannot be read, the latter counted.
fn read_job<'a>(job: &Job, room: &'a mut Vec<u8>) -> Option<(Texture, &'a [u8])> {
    let console = Texture::new(&job.desc, crate::pipes()).ok()?;
    let plane = console.planes.first()?;
    let size = usize::try_from(plane.layout.bytes_from(job.texture.base())).ok()?;
    if room.len() < size {
        room.resize(size, 0);
    }
    let tiled = room.get_mut(..size)?;
    if !read_title(job.address + plane.offset, tiled) {
        UNREADABLE.fetch_add(1, Ordering::Relaxed);
        return None;
    }
    Some((console, &*tiled))
}

/// Reads `job`'s texture and uploads it with `copier`, unless the CPU
/// writes it and its bytes are those last uploaded to it, or a check
/// earlier in the job's frame served it ([`Track`]); the bytes uploaded.
fn carry_out(copier: &mut Copier, seen: &mut Seen, job: &Job) -> Option<u64> {
    let watched = job
        .held
        .as_ref()
        .map(crate::resource::Held::resource)
        .filter(|&resource| crate::refresh::cpu_written(resource));
    let last = watched.and_then(crate::refresh::uploaded);
    let plan = watched.map_or(Plan::Check, |resource| {
        seen.plan(resource, job, last.is_some())
    });
    if plan == Plan::Skip {
        SKIPPED.fetch_add(1, Ordering::Relaxed);
        return None;
    }
    let Some((console, tiled)) = read_job(job, &mut seen.bytes) else {
        seen.unread = true;
        return None;
    };
    let plane = console.planes.first()?;
    if let (Plan::Trust, Some(resource)) = (plan, watched) {
        let (bytes, found) = upload_unchecked(copier, job, plane, tiled, resource, last)?;
        seen.note(resource, job, found, false);
        return Some(bytes);
    }
    let digest = watched.map(|_| digest(tiled));
    if let Some(resource) = watched
        && last == digest
    {
        UNCHANGED.fetch_add(1, Ordering::Relaxed);
        seen.note(resource, job, Found::Unchanged, false);
        return None;
    }
    let bytes = copier.upload(job, plane, tiled)?;
    if let (Some(resource), Some(digest)) = (watched, digest) {
        crate::refresh::set_uploaded(resource, digest);
        seen.note(resource, job, Found::Changed, last.is_none());
    }
    Some(bytes)
}

/// Uploads `tiled`, the bytes of a playing video's `plane`, unchecked, and
/// digests them while the copy runs, noting the digest as the upload to
/// `resource`'s. The bytes uploaded, and whether they differ from those of
/// the upload before, whose digest was `last`.
fn upload_unchecked(
    copier: &mut Copier,
    job: &Job,
    plane: &Plane,
    tiled: &[u8],
    resource: *mut c_void,
    last: Option<u64>,
) -> Option<(u64, Found)> {
    let bytes = copier.send(job, plane, tiled)?;
    let now = digest(tiled);
    copier.wait();
    crate::refresh::set_uploaded(resource, now);
    TRUSTED.fetch_add(1, Ordering::Relaxed);
    let found = if last == Some(now) {
        Found::Unchanged
    } else {
        Found::Changed
    };
    Some((bytes, found))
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
    let mut seen = Seen::default();
    let waiting = waiting();
    loop {
        let (job, awaited) = {
            let mut jobs = lock(&waiting.jobs);
            loop {
                if let Some(job) = jobs.awaited.pop_front() {
                    break (job, true);
                }
                if let Some(job) = jobs.background.pop_front() {
                    BACKGROUND[0].fetch_sub(1, Ordering::Relaxed);
                    BACKGROUND[1].fetch_sub(job.texture.bytes(), Ordering::Relaxed);
                    break (job, false);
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
        seen.unread = false;
        if let Some(bytes) = carry_out(&mut copier, &mut seen, &job) {
            UPLOADED.fetch_add(1, Ordering::Relaxed);
            UPLOADED_BYTES.fetch_add(bytes, Ordering::Relaxed);
        }
        if let Some(held) = &job.held {
            unsafe { crate::residency::uploaded(held.resource(), &job.texture, !seen.unread) };
        }
        let spent = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
        UPLOAD_MICROS.fetch_add(spent, Ordering::Relaxed);
        PENDING.fetch_sub(1, Ordering::AcqRel);
        if awaited {
            DONE.fetch_add(1, Ordering::AcqRel);
            crate::gate::wake();
        }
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

    use super::{Found, Plan, Track, drain, enqueue};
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

    /// Two different 4K planes of a byte a texel, uploaded one after the
    /// other through the one staging buffer, each reach their own texture.
    #[test]
    fn uploads_planes_back_to_back() {
        let Some(_card) = crate::host::card() else {
            return;
        };
        let desc = TextureDesc {
            dimension: Dimension::D2,
            width: 3840,
            height: 2160,
            depth_or_array: 1,
            mips: 1,
            format: 61,
            samples: 1,
            layout: ravana_formats::texture::LAYOUT_ROW_MAJOR,
            flags: 0,
        };
        let console = Texture::new(&desc, crate::pipes()).unwrap();
        let plane = console.planes.first().unwrap();
        let planes: Vec<(Vec<u8>, Vec<u8>)> = [3_u32, 5]
            .iter()
            .map(|&step| {
                let rows: Vec<u8> = (0..3840 * 2160_u32)
                    .map(|at| u8::try_from((at * step + at / 3840) % 251).unwrap())
                    .collect();
                let mut tiled = vec![0_u8; usize::try_from(console.size).unwrap()];
                plane
                    .layout
                    .tile(&mut tiled, 0, 0, &rows, 3840, 3840 * 2160)
                    .unwrap();
                (rows, tiled)
            })
            .collect();
        let made: Vec<_> = planes
            .iter()
            .map(|_| crate::texture::make(&desc, 0).unwrap())
            .collect();
        for (texture, (_, tiled)) in made.iter().zip(&planes) {
            enqueue(
                std::sync::Arc::clone(texture),
                desc,
                tiled.as_ptr() as u64,
                None,
            );
        }
        drain();
        for (texture, (rows, _)) in made.iter().zip(&planes) {
            let read = read_back(texture.resource(), 3840, 2160).unwrap();
            assert!(read == *rows, "a plane read back other bytes");
        }
    }

    /// A check serves the rest of its frame: once it found the texture
    /// unchanged or uploaded it, the frame's later jobs are left out, and
    /// the next frame checks again.
    #[test]
    fn checks_once_a_frame() {
        let mut check = Track::default();
        assert_eq!(check.plan(7, false, true), Plan::Check);
        check.note(7, false, Found::Unchanged, false);
        assert_eq!(check.plan(7, false, true), Plan::Skip);
        assert_eq!(check.plan(8, false, true), Plan::Check);
        check.note(8, false, Found::Changed, false);
        assert_eq!(check.plan(8, false, true), Plan::Skip);
        assert_eq!(check.plan(9, false, true), Plan::Check);
    }

    /// Jobs before the first present and for a texture never uploaded
    /// always check, and so does the job after a texture's first upload,
    /// as the CPU may still be filling it.
    #[test]
    fn checks_new_textures_again() {
        let mut check = Track::default();
        check.note(0, true, Found::Unchanged, false);
        assert_eq!(check.plan(0, true, true), Plan::Check);
        check.note(3, true, Found::Changed, false);
        assert_eq!(check.plan(3, true, false), Plan::Check);
        check.note(3, true, Found::Changed, true);
        assert_eq!(check.plan(3, true, true), Plan::Check);
        check.note(3, true, Found::Changed, false);
        assert_eq!(check.plan(3, true, true), Plan::Skip);
    }

    /// A plane changed at four checks in a row is uploaded unchecked once a
    /// frame for the next thirty frames, then checked again.
    #[test]
    fn trusts_a_playing_video() {
        let mut check = Track::default();
        for frame in 1..=4 {
            assert_eq!(check.plan(frame, true, true), Plan::Check);
            check.note(frame, true, Found::Changed, false);
        }
        for frame in 5..=34 {
            assert_eq!(check.plan(frame, true, true), Plan::Trust);
            check.note(frame, true, Found::Changed, false);
            assert_eq!(check.plan(frame, true, true), Plan::Skip);
        }
        assert_eq!(check.plan(35, true, true), Plan::Check);
    }

    /// An unchecked upload that finds the plane unchanged ends the trust;
    /// a texture of more levels or slices is never trusted, nor is one
    /// plane of a ring of three, which changes at every third check.
    #[test]
    fn trusts_only_planes_changing_every_frame() {
        let mut check = Track::default();
        for frame in 1..=5 {
            check.note(frame, true, Found::Changed, false);
        }
        assert_eq!(check.plan(6, true, true), Plan::Trust);
        check.note(6, true, Found::Unchanged, false);
        assert_eq!(check.plan(7, true, true), Plan::Check);
        let mut levels = Track::default();
        for frame in 1..=8 {
            levels.note(frame, false, Found::Changed, false);
        }
        assert_eq!(levels.plan(9, false, true), Plan::Check);
        let mut ring = Track::default();
        for frame in 1..=30 {
            assert_eq!(ring.plan(frame, true, true), Plan::Check);
            let found = if frame % 3 == 0 {
                Found::Changed
            } else {
                Found::Unchanged
            };
            ring.note(frame, true, found, false);
        }
    }
}
