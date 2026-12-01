//! Frames kept for checks. With `RAVANA_CAPTURE=30,60,…` set, the frames
//! the game presents at those counts are copied back from the card; their
//! pixels are hashed and checked for being all one colour, both logged so
//! runs compare frame by frame, and written as PNG files to the logs
//! folder; a frame whose interface is a plane of its own is kept as the
//! window shows it, the planes blended and bordered. The textures each of
//! those frames drew, cleared or copied into are kept the same way, copied
//! in the game's queue right after the frame's work, and so is each render
//! target at the end of every run of draws one pipeline makes into it,
//! copied from within the game's lists.
//! With `RAVANA_CAPTURE_EVERY=n` every n-th frame presented is kept as well,
//! frame alone, and the first one that is not all one colour is logged.
//! A frame kept alone has the swap chain's buffer it was drawn into kept
//! too, as the screen showed it, Ravana's own drawing over the frame
//! included.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, E_FAIL};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_FENCE_FLAG_NONE, D3D12_HEAP_FLAG_NONE,
    D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_READBACK, D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_STATE_COPY_DEST,
    D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
    D3D12_TEXTURE_LAYOUT_ROW_MAJOR, ID3D12CommandAllocator, ID3D12CommandList, ID3D12CommandQueue,
    ID3D12Device, ID3D12Fence, ID3D12GraphicsCommandList, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::Interface;

use crate::record::Snapshot;
use crate::submit::{HostQueue, Step};
use crate::sync::Signalled;
use crate::texture::HostTexture;
use crate::trace::Touched;

/// How long a capture waits for its copy, in milliseconds.
const WAIT_MS: u32 = 5000;

/// How long the copies of a frame's textures wait for the frame's work,
/// in milliseconds.
const TOUCHED_WAIT_MS: u32 = 20_000;

/// How long the copies made within a frame's lists wait for the frames
/// after it to be done.
const CHECKPOINT_WAIT: Duration = Duration::from_secs(20);

/// Frames after a traced one that must be done before the copies made
/// within its lists are read: the game records a frame's lists before it
/// presents the one before.
const CHECKPOINT_FRAMES: u64 = 2;

/// Frames shown so far, as the presenter counts them.
static SHOWN: AtomicU64 = AtomicU64::new(0);

/// Whether a captured frame has shown more than one colour yet.
static SHOWN_SOMETHING: AtomicBool = AtomicBool::new(false);

/// The format of the swap chain's buffers.
const SCREEN_FORMAT: u32 = 28;

/// Frames between captures of the presented frame alone, from
/// `RAVANA_CAPTURE_EVERY`; zero for none.
fn every() -> u64 {
    static EVERY: OnceLock<u64> = OnceLock::new();
    *EVERY.get_or_init(|| {
        std::env::var("RAVANA_CAPTURE_EVERY")
            .ok()
            .and_then(|every| every.trim().parse().ok())
            .unwrap_or(0)
    })
}

/// Draws and dispatches a frame records at least to be a frame of the
/// world.
const WORLD_DRAWS: u64 = 1000;

/// Frames of the world captured at most with `RAVANA_CAPTURE_WORLD`.
const MOST_WORLD: usize = 24;

/// Frames of the world presented so far.
static WORLD_FRAMES: AtomicU64 = AtomicU64::new(0);

/// Frames to capture found while playing, with `RAVANA_CAPTURE_WORLD`.
static FOUND: Mutex<Vec<u64>> = Mutex::new(Vec::new());

/// Frames of the world between captures, from `RAVANA_CAPTURE_WORLD`;
/// zero for none.
fn world_every() -> u64 {
    static EVERY: OnceLock<u64> = OnceLock::new();
    *EVERY.get_or_init(|| {
        std::env::var("RAVANA_CAPTURE_WORLD")
            .ok()
            .and_then(|every| every.trim().parse().ok())
            .unwrap_or(0)
    })
}

/// Whether any frame is to be captured, by count or as a frame of the
/// world.
pub(crate) fn capturing() -> bool {
    !wanted().is_empty() || world_every() > 0
}

/// Whether the game's frame `number` is one to capture.
pub(crate) fn is_wanted(number: u64) -> bool {
    wanted().contains(&number)
        || FOUND
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&number)
}

/// Notes that the game presented frame `number` having recorded `draws`
/// draws and dispatches: with `RAVANA_CAPTURE_WORLD=n`, the frame after
/// every n-th frame of at least [`WORLD_DRAWS`] is captured, up to
/// [`MOST_WORLD`] of them, whatever count the world starts at.
pub(crate) fn presented(number: u64, draws: u64) {
    let every = world_every();
    if every == 0 || draws < WORLD_DRAWS {
        return;
    }
    let seen = WORLD_FRAMES.fetch_add(1, Ordering::Relaxed) + 1;
    if !seen.is_multiple_of(every) {
        return;
    }
    let mut found = FOUND.lock().unwrap_or_else(PoisonError::into_inner);
    if found.len() < MOST_WORLD {
        found.push(number + 1);
        tracing::info!(target: "d3d12", frame = number + 1, draws, "a frame of the world is to be captured");
    }
}

/// The frame counts to capture, from `RAVANA_CAPTURE`.
pub(crate) fn wanted() -> &'static [u64] {
    static WANTED: OnceLock<Vec<u64>> = OnceLock::new();
    WANTED.get_or_init(|| {
        std::env::var("RAVANA_CAPTURE").map_or_else(
            |_| Vec::new(),
            |list| {
                list.split(',')
                    .filter_map(|item| item.trim().parse().ok())
                    .collect()
            },
        )
    })
}

/// Copies `texture`, whose view format is `format`, back from `queue` when
/// the frame shown is one to capture: the game's frame `order` when it
/// numbers its frames, else the presenter's own count; `screen`, the swap
/// chain's buffer the frame was drawn into when `texture` is not it, is
/// copied too. A failure is logged; the game goes on.
pub(crate) fn shown(
    device: &ID3D12Device,
    queue: &ID3D12CommandQueue,
    texture: &ID3D12Resource,
    format: u32,
    screen: Option<&ID3D12Resource>,
    order: Option<u64>,
) {
    let number = order.unwrap_or_else(|| SHOWN.fetch_add(1, Ordering::Relaxed) + 1);
    let periodic = every() > 0 && number.is_multiple_of(every());
    if !is_wanted(number) && !periodic {
        return;
    }
    let frame = copy_back(device, queue, texture, format, number);
    let shown = screen.map(|screen| {
        copy_back(device, queue, screen, SCREEN_FORMAT, number).map(|frame| Frame {
            screen: true,
            ..frame
        })
    });
    for copied in std::iter::once(frame).chain(shown) {
        match copied {
            Ok(frame) => {
                let spawned = std::thread::Builder::new()
                    .name(String::from("ravana capture"))
                    .spawn(move || save(&frame));
                if let Err(error) = spawned {
                    tracing::warn!(target: "d3d12", %error, "no thread to save a captured frame");
                }
            }
            Err(error) => {
                tracing::warn!(target: "d3d12", frame = number, %error, "the frame could not be captured");
            }
        }
    }
}

/// A frame or texture copied back: its rows packed tight.
#[derive(Debug)]
struct Frame {
    /// Its count among the frames shown.
    number: u64,
    /// What it is when it is a texture the frame wrote, not the frame:
    /// the console resource and what the copy shows.
    label: Option<(u64, String)>,
    /// Whether it is the swap chain's buffer the frame was drawn into.
    screen: bool,
    /// Width in pixels.
    width: u32,
    /// Height in pixels.
    height: u32,
    /// The DXGI format its pixels are read in.
    format: u32,
    /// Bytes of one row.
    row_bytes: usize,
    /// The rows.
    pixels: Vec<u8>,
}

/// A readback buffer of `bytes`.
pub(crate) fn readback(device: &ID3D12Device, bytes: u64) -> windows::core::Result<ID3D12Resource> {
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_READBACK,
        ..Default::default()
    };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: bytes,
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
    };
    let mut buffer: Option<ID3D12Resource> = None;
    unsafe {
        device.CreateCommittedResource(
            &raw const heap,
            D3D12_HEAP_FLAG_NONE,
            &raw const desc,
            D3D12_RESOURCE_STATE_COPY_DEST,
            None,
            &raw mut buffer,
        )
    }?;
    buffer.ok_or_else(|| windows::core::Error::from(E_FAIL))
}

/// Copies the first level of `texture` back after the work `queue` has
/// been given, and waits for the copy. Objects the copy may still use
/// when the wait fails are kept, not freed.
fn copy_back(
    device: &ID3D12Device,
    queue: &ID3D12CommandQueue,
    texture: &ID3D12Resource,
    format: u32,
    number: u64,
) -> windows::core::Result<Frame> {
    let desc = unsafe { texture.GetDesc() };
    let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    let mut rows = 0_u32;
    let mut row_size = 0_u64;
    let mut total = 0_u64;
    unsafe {
        device.GetCopyableFootprints(
            &raw const desc,
            0,
            1,
            0,
            Some(&raw mut footprint),
            Some(&raw mut rows),
            Some(&raw mut row_size),
            Some(&raw mut total),
        );
    }
    let buffer = readback(device, total)?;
    let allocator: ID3D12CommandAllocator =
        unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT) }?;
    let list: ID3D12GraphicsCommandList =
        unsafe { device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None) }?;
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
    unsafe { list.Close() }?;
    let submitted: ID3D12CommandList = list.cast()?;
    let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }?;
    unsafe { queue.ExecuteCommandLists(&[Some(submitted.clone())]) };
    let signalled = unsafe { queue.Signal(&fence, 1) }.is_ok();
    let finished = signalled
        && unsafe { CreateEventW(None, false, false, None) }.is_ok_and(|event| {
            let armed = unsafe { fence.SetEventOnCompletion(1, event) }.is_ok();
            if armed {
                unsafe { WaitForSingleObject(event, WAIT_MS) };
            }
            let _ = unsafe { CloseHandle(event) };
            armed
        })
        && unsafe { fence.GetCompletedValue() } >= 1;
    if !finished {
        std::mem::forget((buffer, allocator, list, submitted, fence));
        return Err(windows::core::Error::from(E_FAIL));
    }
    let row_bytes = usize::try_from(row_size).map_err(|_| windows::core::Error::from(E_FAIL))?;
    let pitch = footprint.Footprint.RowPitch as usize;
    let first =
        usize::try_from(footprint.Offset).map_err(|_| windows::core::Error::from(E_FAIL))?;
    let count = rows as usize;
    let mut mapped = std::ptr::null_mut();
    unsafe { buffer.Map(0, None, Some(&raw mut mapped)) }?;
    let mut pixels = Vec::with_capacity(row_bytes * count);
    for row in 0..count {
        let start = mapped.cast::<u8>().wrapping_add(first + row * pitch);
        pixels.extend_from_slice(unsafe { std::slice::from_raw_parts(start, row_bytes) });
    }
    unsafe { buffer.Unmap(0, None) };
    Ok(Frame {
        number,
        label: None,
        screen: false,
        width: u32::try_from(desc.Width).unwrap_or(0),
        height: desc.Height,
        format,
        row_bytes,
        pixels,
    })
}

/// Hashes `frame`, checks whether it is one colour, writes its PNG when
/// its format is one Ravana reads, and logs all three.
fn save(frame: &Frame) {
    let hash = blake3::hash(&frame.pixels).to_hex();
    let size = frame.row_bytes / usize::try_from(frame.width.max(1)).unwrap_or(1);
    let uniform = size > 0
        && frame
            .pixels
            .chunks_exact(size)
            .all(|pixel| frame.pixels.get(..size) == Some(pixel));
    if frame.label.is_none()
        && !frame.screen
        && !uniform
        && !SHOWN_SOMETHING.swap(true, Ordering::Relaxed)
    {
        tracing::info!(target: "d3d12", frame = frame.number, "the screen shows more than one colour for the first time");
    }
    let name = match &frame.label {
        None if frame.screen => format!("frame-{}-{}-screen.png", std::process::id(), frame.number),
        None => format!("frame-{}-{}.png", std::process::id(), frame.number),
        Some((resource, how)) => format!(
            "frame-{}-{}-{resource:x}-{how}.png",
            std::process::id(),
            frame.number
        ),
    };
    let written = rgb(frame).and_then(|rgb| {
        let config = ravana_core::Config::load(&ravana_core::ConfigOverrides::default()).ok()?;
        let path = config.logs_dir().join(name);
        std::fs::write(&path, png(frame.width, frame.height, &rgb))
            .inspect_err(|error| tracing::warn!(target: "d3d12", %error, "a captured frame could not be written"))
            .ok()?;
        Some(path)
    });
    let Some((resource, how)) = &frame.label else {
        tracing::info!(
            target: "d3d12",
            frame = frame.number,
            width = frame.width,
            height = frame.height,
            format = frame.format,
            hash = &hash.as_str()[..16],
            uniform,
            png = ?written,
            "{}",
            if frame.screen { "screen captured" } else { "frame captured" }
        );
        return;
    };
    tracing::info!(
        target: "d3d12",
        frame = frame.number,
        resource = format_args!("{resource:#x}"),
        how,
        width = frame.width,
        height = frame.height,
        format = frame.format,
        hash = &hash.as_str()[..16],
        uniform,
        first = format_args!("{:02x?}", &frame.pixels[..size.min(16).min(frame.pixels.len())]),
        values = values(frame).as_deref().unwrap_or("-"),
        png = ?written,
        "texture of a captured frame"
    );
}

/// A texture being copied back: what it is, where its copy goes and what
/// the copy reads it as.
#[derive(Debug)]
pub(crate) struct Pending {
    /// The console resource, as an address.
    resource: u64,
    /// What the copy shows, for its name.
    how: String,
    /// The PC format its pixels are read in.
    format: u32,
    /// Its PC texture, held until the copy is read.
    texture: Arc<HostTexture>,
    /// The readback buffer.
    buffer: ID3D12Resource,
    /// Its first level's place in the buffer.
    footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    /// Its rows.
    rows: u32,
    /// Bytes of one row.
    row_bytes: u64,
}

impl Pending {
    /// A copy to come of the first level of `texture`, the PC texture of
    /// console resource `resource`, read in PC format `format` and named
    /// by `how`; `None` for a multisampled texture.
    ///
    /// # Errors
    ///
    /// Returns the device's error when it makes no readback buffer.
    pub(crate) fn new(
        device: &ID3D12Device,
        texture: Arc<HostTexture>,
        resource: u64,
        format: u32,
        how: String,
    ) -> windows::core::Result<Option<Self>> {
        let desc = unsafe { texture.resource().GetDesc() };
        if desc.SampleDesc.Count > 1 {
            return Ok(None);
        }
        let (footprint, rows, row_bytes, total) = first_level(device, &desc);
        let buffer = readback(device, total)?;
        Ok(Some(Self {
            resource,
            how,
            format,
            texture,
            buffer,
            footprint,
            rows,
            row_bytes,
        }))
    }

    /// The PC texture copied.
    pub(crate) fn texture(&self) -> &ID3D12Resource {
        self.texture.resource()
    }

    /// Records the copy into `list`.
    pub(crate) fn record(&self, list: &ID3D12GraphicsCommandList) {
        record_copy(list, self.texture.resource(), &self.buffer, self.footprint);
    }

    /// The texture as copied back, as a frame of the game's frame
    /// `number`: a volume's slices one below the other.
    fn read(&self, number: u64) -> windows::core::Result<Frame> {
        let fail = || windows::core::Error::from(E_FAIL);
        let row_bytes = usize::try_from(self.row_bytes).map_err(|_| fail())?;
        let pitch = self.footprint.Footprint.RowPitch as usize;
        let first = usize::try_from(self.footprint.Offset).map_err(|_| fail())?;
        let slices = self.footprint.Footprint.Depth.max(1);
        let rows = self.rows as usize * slices as usize;
        let mut mapped = std::ptr::null_mut();
        unsafe { self.buffer.Map(0, None, Some(&raw mut mapped)) }?;
        let mut pixels = Vec::with_capacity(row_bytes * rows);
        for row in 0..rows {
            let start = mapped.cast::<u8>().wrapping_add(first + row * pitch);
            pixels.extend_from_slice(unsafe { std::slice::from_raw_parts(start, row_bytes) });
        }
        unsafe { self.buffer.Unmap(0, None) };
        Ok(Frame {
            number,
            label: Some((self.resource, self.how.clone())),
            screen: false,
            width: self.footprint.Footprint.Width,
            height: self.footprint.Footprint.Height * slices,
            format: self.format,
            row_bytes,
            pixels,
        })
    }
}

/// Reads and saves `pending`, copies of the game's frame `number`.
fn save_all(number: u64, pending: &[Pending]) {
    for texture in pending {
        match texture.read(number) {
            Ok(frame) => save(&frame),
            Err(error) => {
                tracing::warn!(target: "d3d12", frame = number, %error, "a texture of a captured frame could not be read");
            }
        }
    }
}

/// Saves `pending`, copies made within the lists of the game's frame
/// `number`, and logs `snapshots`, what its draws read, on a thread of its
/// own once the frames after it are done.
pub(crate) fn checkpoints(number: u64, pending: Vec<Pending>, snapshots: Vec<Snapshot>) {
    if pending.is_empty() && snapshots.is_empty() {
        return;
    }
    let Some(order) = crate::present::order() else {
        return;
    };
    let finished = Arc::clone(order.finished());
    let spawned = std::thread::Builder::new()
        .name(String::from("ravana capture"))
        .spawn(move || {
            let started = Instant::now();
            while unsafe { finished.fence().GetCompletedValue() } < number + CHECKPOINT_FRAMES {
                if started.elapsed() >= CHECKPOINT_WAIT {
                    tracing::warn!(target: "d3d12", frame = number, "the frames after a captured frame did not finish");
                    std::mem::forget((pending, snapshots));
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            save_all(number, &pending);
            for snapshot in &snapshots {
                log_snapshot(number, snapshot);
            }
        });
    if let Err(error) = spawned {
        tracing::warn!(target: "d3d12", %error, "no thread to save a captured frame's checkpoints");
    }
}

/// Copies `textures`, which the game's frame `number` drew, cleared or
/// copied into, back in `host`'s queue after the frame's work, and saves
/// each on a thread of its own once the copies are done. Multisampled
/// textures are left out. A failure is logged; the game goes on.
pub(crate) fn touched(host: &HostQueue, number: u64, mut textures: Vec<Touched>) {
    if textures.is_empty() {
        return;
    }
    let most = touched_most();
    if textures.len() > most {
        tracing::info!(target: "d3d12", frame = number, touched = textures.len(), kept = most, "a captured frame drew into more textures than are copied; the largest are");
        textures.sort_by_cached_key(|touched| {
            let desc = unsafe { touched.texture.resource().GetDesc() };
            std::cmp::Reverse(desc.Width.saturating_mul(u64::from(desc.Height)))
        });
        textures.truncate(most);
    }
    if let Err(error) = copy_touched(host, number, textures) {
        tracing::warn!(target: "d3d12", frame = number, %error, "the frame's textures could not be captured");
    }
}

/// How many of a captured frame's textures are copied, those of the most
/// pixels first (`RAVANA_CAPTURE_MOST`, 24 by default): a frame of the world draws into
/// hundreds, and copying them all costs the card more than its two-second
/// limit for one submission and the PC gigabytes of memory.
fn touched_most() -> usize {
    static MOST: OnceLock<usize> = OnceLock::new();
    *MOST.get_or_init(|| {
        std::env::var("RAVANA_CAPTURE_MOST")
            .ok()
            .and_then(|value| value.trim().parse().ok())
            .unwrap_or(24)
    })
}

/// [`touched`]'s work, its errors returned.
fn copy_touched(
    host: &HostQueue,
    number: u64,
    textures: Vec<Touched>,
) -> windows::core::Result<()> {
    let missing = || windows::core::Error::from(E_FAIL);
    let device = crate::host::host().ok_or_else(missing)?.device().clone();
    let kind = host.kind().list_type();
    let allocator: ID3D12CommandAllocator = unsafe { device.CreateCommandAllocator(kind) }?;
    let list: ID3D12GraphicsCommandList =
        unsafe { device.CreateCommandList(0, kind, &allocator, None) }?;
    let mut pending = Vec::with_capacity(textures.len());
    for touched in textures {
        let resource = touched.resource;
        let made = Pending::new(
            &device,
            touched.texture,
            resource,
            touched.format,
            touched.how.to_owned(),
        )?;
        let Some(texture) = made else {
            tracing::info!(target: "d3d12", frame = number, resource = format_args!("{resource:#x}"), "a multisampled texture of a captured frame is not copied");
            continue;
        };
        texture.record(&list);
        pending.push(texture);
    }
    unsafe { list.Close() }?;
    let submitted: ID3D12CommandList = list.cast()?;
    let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }?;
    let signalled = Signalled::new(fence.clone(), 0);
    host.submit([
        Step::Execute(vec![Some(submitted.clone())]),
        Step::Signal(Arc::clone(&signalled), 1),
    ]);
    let spawned = std::thread::Builder::new()
        .name(String::from("ravana capture"))
        .spawn(move || {
            if !reached(&fence, TOUCHED_WAIT_MS) {
                tracing::warn!(target: "d3d12", frame = number, "the copies of a captured frame's textures did not finish");
                std::mem::forget((pending, allocator, list, submitted, fence, signalled));
                return;
            }
            save_all(number, &pending);
        });
    if let Err(error) = spawned {
        tracing::warn!(target: "d3d12", %error, "no thread to save a captured frame's textures");
    }
    Ok(())
}

/// Logs what one draw of the game's frame `number` read, piece by piece:
/// the words, and for vertices and views their values as floats too.
fn log_snapshot(number: u64, snapshot: &Snapshot) {
    let mut mapped = std::ptr::null_mut();
    if unsafe { snapshot.buffer.Map(0, None, Some(&raw mut mapped)) }.is_err() {
        return;
    }
    for (label, at, placed) in &snapshot.pieces {
        let Some((offset, bytes)) = *placed else {
            tracing::debug!(target: "d3d12", frame = number, draw = snapshot.draw, piece = label, at = format_args!("{at:#x}"), "traced draw data outside the arenas");
            continue;
        };
        let count = usize::try_from(bytes / 4).unwrap_or(0);
        let start = mapped
            .cast::<u8>()
            .wrapping_add(usize::try_from(offset).unwrap_or(0));
        let words: Vec<u32> = (0..count)
            .map(|index| {
                let at = start.wrapping_add(index * 4);
                u32::from_le_bytes(unsafe { at.cast::<[u8; 4]>().read() })
            })
            .collect();
        let floats: Vec<f32> = if label.starts_with("vertices") || label.ends_with("view") {
            words.iter().map(|&word| f32::from_bits(word)).collect()
        } else {
            Vec::new()
        };
        tracing::debug!(
            target: "d3d12",
            frame = number,
            draw = snapshot.draw,
            piece = label,
            at = format_args!("{at:#x}"),
            words = format_args!("{words:08x?}"),
            floats = ?floats,
            "traced draw data"
        );
    }
    unsafe { snapshot.buffer.Unmap(0, None) };
}

/// Where the first level of a texture of `desc` goes in a readback buffer:
/// its footprint, rows, bytes per row and the buffer's bytes.
fn first_level(
    device: &ID3D12Device,
    desc: &D3D12_RESOURCE_DESC,
) -> (D3D12_PLACED_SUBRESOURCE_FOOTPRINT, u32, u64, u64) {
    let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    let mut rows = 0_u32;
    let mut row_bytes = 0_u64;
    let mut total = 0_u64;
    unsafe {
        device.GetCopyableFootprints(
            desc,
            0,
            1,
            0,
            Some(&raw mut footprint),
            Some(&raw mut rows),
            Some(&raw mut row_bytes),
            Some(&raw mut total),
        );
    }
    (footprint, rows, row_bytes, total)
}

/// Records into `list` a copy of `texture`'s first level into `buffer` at
/// `footprint`.
fn record_copy(
    list: &ID3D12GraphicsCommandList,
    texture: &ID3D12Resource,
    buffer: &ID3D12Resource,
    footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
) {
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
}

/// Whether `fence` reaches 1 within `wait_ms` milliseconds.
fn reached(fence: &ID3D12Fence, wait_ms: u32) -> bool {
    unsafe { CreateEventW(None, false, false, None) }.is_ok_and(|event| {
        let armed = unsafe { fence.SetEventOnCompletion(1, event) }.is_ok();
        if armed {
            unsafe { WaitForSingleObject(event, wait_ms) };
        }
        let _ = unsafe { CloseHandle(event) };
        armed
    }) && unsafe { fence.GetCompletedValue() } >= 1
}

/// The pixels of `frame` as 8-bit red, green and blue, for the formats
/// Ravana reads; `None` for others.
fn rgb(frame: &Frame) -> Option<Vec<u8>> {
    let pixels = &frame.pixels;
    let out = match frame.format {
        27..=29 => pixels
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2]])
            .collect(),
        87 | 88 | 90 | 91 => pixels
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| [p[2], p[1], p[0]])
            .collect(),
        23..=25 => pixels
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| {
                let word = u32::from_le_bytes([p[0], p[1], p[2], p[3]]);
                [0, 10, 20].map(|shift| eight((word >> shift) & 0x3FF, 1023.0))
            })
            .collect(),
        9 | 10 => pixels
            .as_chunks::<8>()
            .0
            .iter()
            .flat_map(|p| {
                [0, 2, 4].map(|at| {
                    let bits = u32::from(u16::from_le_bytes([p[at], p[at + 1]]));
                    unit(
                        small_float(bits & 0x7FFF, 10)
                            * if bits & 0x8000 == 0 { 1.0 } else { -1.0 },
                    )
                })
            })
            .collect(),
        40 | 41 | 20 => pixels
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| [unit(f32::from_le_bytes(*p)); 3])
            .collect(),
        44..=46 => pixels
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| {
                let word = u32::from_le_bytes(*p) & 0x00FF_FFFF;
                [eight(word >> 14, 1023.0); 3]
            })
            .collect(),
        55 | 56 => pixels
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|p| [eight(u32::from(u16::from_le_bytes(*p)) >> 6, 1023.0); 3])
            .collect(),
        61 => pixels.iter().flat_map(|&p| [p; 3]).collect(),
        2 | 16 | 34 | 42 | 54 | 67 => {
            let size = frame.row_bytes / usize::try_from(frame.width.max(1)).ok()?;
            pixels
                .chunks_exact(size.max(1))
                .map(|bytes| texel(frame.format, bytes))
                .collect::<Option<Vec<_>>>()?
                .into_iter()
                .flat_map(|([red, green, blue, _], channels)| {
                    if channels == 1 {
                        [red; 3]
                    } else {
                        [red, green, blue]
                    }
                    .map(unit)
                })
                .collect()
        }
        26 => pixels
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| {
                let word = u32::from_le_bytes([p[0], p[1], p[2], p[3]]);
                [
                    unit(small_float(word & 0x7FF, 6)),
                    unit(small_float((word >> 11) & 0x7FF, 6)),
                    unit(small_float(word >> 22, 5)),
                ]
            })
            .collect(),
        _ => return None,
    };
    Some(out)
}

/// `value` out of `most` as an 8-bit level.
#[expect(clippy::cast_precision_loss, reason = "levels are at most 10 bits")]
fn eight(value: u32, most: f32) -> u8 {
    unit(value as f32 / most)
}

/// `value`, clamped to [0, 1], as an 8-bit level.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the value is clamped to [0, 255.5] first"
)]
fn unit(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

/// The value of an unsigned float with a 5-bit exponent and a mantissa of
/// `mantissa` bits; infinities and NaNs read as 1.
#[expect(clippy::cast_precision_loss, reason = "mantissas are at most 10 bits")]
fn small_float(bits: u32, mantissa: u32) -> f32 {
    let exponent = bits >> mantissa;
    let fraction = (bits & ((1 << mantissa) - 1)) as f32 / (1_u32 << mantissa) as f32;
    match exponent {
        0 => fraction * 2.0_f32.powi(-14),
        31 => 1.0,
        _ => (1.0 + fraction) * 2.0_f32.powi(exponent.cast_signed() - 15),
    }
}

/// The value of an unsigned float with a 5-bit exponent and a mantissa of
/// `mantissa` bits, infinities and NaNs kept.
fn unsigned_float(bits: u32, mantissa: u32) -> f32 {
    if bits >> mantissa == 31 {
        return if bits & ((1 << mantissa) - 1) == 0 {
            f32::INFINITY
        } else {
            f32::NAN
        };
    }
    small_float(bits, mantissa)
}

/// The value of 16-bit float `bits`, infinities and NaNs kept.
fn half_float(bits: u16) -> f32 {
    let magnitude = unsigned_float(u32::from(bits & 0x7FFF), 10);
    if bits & 0x8000 == 0 {
        magnitude
    } else {
        -magnitude
    }
}

/// One texel `bytes` of PC format `format` as floats, with how many
/// channels it has: the float formats, 8-bit levels, and 32-bit unsigned
/// words read as shared-exponent colour, which is what the game packs into
/// the colour textures it writes that way for later passes to sample.
/// `None` for other formats.
fn texel(format: u32, bytes: &[u8]) -> Option<([f32; 4], usize)> {
    let word = |at: usize| {
        bytes
            .get(at..at + 4)
            .and_then(|part| <[u8; 4]>::try_from(part).ok())
            .map(u32::from_le_bytes)
    };
    let float = |at: usize| word(at).map(f32::from_bits);
    let half = |at: usize| {
        bytes
            .get(at..at + 2)
            .and_then(|part| <[u8; 2]>::try_from(part).ok())
            .map(|part| half_float(u16::from_le_bytes(part)))
    };
    Some(match format {
        2 => ([float(0)?, float(4)?, float(8)?, float(12)?], 4),
        10 => ([half(0)?, half(2)?, half(4)?, half(6)?], 4),
        16 => ([float(0)?, float(4)?, 0.0, 0.0], 2),
        34 => ([half(0)?, half(2)?, 0.0, 0.0], 2),
        41 => ([float(0)?, 0.0, 0.0, 0.0], 1),
        61 => ([f32::from(*bytes.first()?) / 255.0, 0.0, 0.0, 0.0], 1),
        60 | 62 => ([f32::from(*bytes.first()?), 0.0, 0.0, 0.0], 1),
        53 | 57 => {
            let step = <[u8; 2]>::try_from(bytes.get(..2)?).ok()?;
            ([f32::from(u16::from_le_bytes(step)), 0.0, 0.0, 0.0], 1)
        }
        24 => {
            let packed = word(0)?;
            let level = |shift: u32, bits: u32| {
                f32::from(u16::try_from((packed >> shift) & ((1 << bits) - 1)).unwrap_or_default())
                    / f32::from(u16::try_from((1 << bits) - 1).unwrap_or(1))
            };
            (
                [level(0, 10), level(10, 10), level(20, 10), level(30, 2)],
                4,
            )
        }
        28 | 29 => {
            let [red, green, blue, alpha] = <[u8; 4]>::try_from(bytes.get(..4)?).ok()?;
            (
                [red, green, blue, alpha].map(|level| f32::from(level) / 255.0),
                4,
            )
        }
        54 => ([half(0)?, 0.0, 0.0, 0.0], 1),
        26 => {
            let packed = word(0)?;
            (
                [
                    unsigned_float(packed & 0x7FF, 6),
                    unsigned_float((packed >> 11) & 0x7FF, 6),
                    unsigned_float(packed >> 22, 5),
                    0.0,
                ],
                3,
            )
        }
        42 | 67 => {
            let packed = word(0)?;
            let scale = 2.0_f32.powi((packed >> 27).cast_signed() - 24);
            let channel = |shift: u32| {
                f32::from(u16::try_from((packed >> shift) & 0x1FF).unwrap_or_default()) * scale
            };
            ([channel(0), channel(9), channel(18), 0.0], 3)
        }
        _ => return None,
    })
}

/// What one channel of a captured texture holds over its texels.
#[derive(Debug, Clone, Copy)]
struct Tally {
    /// The least finite value.
    least: f32,
    /// The greatest finite value.
    most: f32,
    /// The sum of the finite values.
    sum: f64,
    /// Texels whose value is finite.
    finite: u64,
    /// Texels whose value is a NaN or an infinity.
    other: u64,
}

impl Default for Tally {
    fn default() -> Self {
        Self {
            least: f32::INFINITY,
            most: f32::NEG_INFINITY,
            sum: 0.0,
            finite: 0,
            other: 0,
        }
    }
}

impl Tally {
    /// Counts `value`.
    fn add(&mut self, value: f32) {
        if value.is_finite() {
            self.least = self.least.min(value);
            self.most = self.most.max(value);
            self.sum += f64::from(value);
            self.finite += 1;
        } else {
            self.other += 1;
        }
    }

    /// The channel's range, mean and the texels not finite there.
    #[expect(
        clippy::cast_precision_loss,
        reason = "a texel count fits a double's mantissa"
    )]
    fn describe(&self) -> String {
        let mean = if self.finite == 0 {
            0.0
        } else {
            self.sum / self.finite as f64
        };
        format!(
            "[{:.3e}..{:.3e} mean {mean:.3e} not finite {}]",
            self.least, self.most, self.other
        )
    }
}

/// Each channel of `frame` over all its texels, for the formats
/// [`texel`] reads: the least, greatest and mean finite value, and how
/// many texels hold a NaN or an infinity there.
fn values(frame: &Frame) -> Option<String> {
    let size = frame.row_bytes / usize::try_from(frame.width.max(1)).ok()?;
    let mut tallies = [Tally::default(); 4];
    let mut channels = 0;
    for bytes in frame.pixels.chunks_exact(size.max(1)) {
        let (texel, count) = texel(frame.format, bytes)?;
        channels = count;
        for (tally, value) in tallies.iter_mut().zip(texel).take(count) {
            tally.add(value);
        }
    }
    Some(
        tallies
            .iter()
            .take(channels)
            .map(Tally::describe)
            .collect::<Vec<_>>()
            .join(" "),
    )
}

/// A PNG file of `width` by `height` pixels of 8-bit red, green and blue.
fn png(width: u32, height: u32, rgb: &[u8]) -> Vec<u8> {
    let row = usize::try_from(width).unwrap_or(0) * 3;
    let mut raw = Vec::with_capacity((row + 1) * usize::try_from(height).unwrap_or(0));
    for line in rgb.chunks_exact(row.max(1)) {
        raw.push(0);
        raw.extend_from_slice(line);
    }
    let mut packed = vec![0; zlib_rs::compress_bound(raw.len())];
    let (stream, _) = zlib_rs::compress_slice(&mut packed, &raw, zlib_rs::DeflateConfig::new(6));
    let mut header = Vec::with_capacity(13);
    header.extend_from_slice(&width.to_be_bytes());
    header.extend_from_slice(&height.to_be_bytes());
    header.extend_from_slice(&[8, 2, 0, 0, 0]);
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    chunk(&mut out, *b"IHDR", &header);
    chunk(&mut out, *b"IDAT", stream);
    chunk(&mut out, *b"IEND", &[]);
    out
}

/// Appends to `out` the PNG chunk `kind` holding `data`.
fn chunk(out: &mut Vec<u8>, kind: [u8; 4], data: &[u8]) {
    out.extend_from_slice(&u32::try_from(data.len()).unwrap_or(0).to_be_bytes());
    out.extend_from_slice(&kind);
    out.extend_from_slice(data);
    let crc = zlib_rs::crc32::crc32(zlib_rs::crc32::crc32(0, &kind), data);
    out.extend_from_slice(&crc.to_be_bytes());
}

#[cfg(test)]
mod tests {
    use super::{Frame, half_float, png, rgb, small_float, texel, values};

    /// The float formats decode as their bits say, and a PNG starts and ends
    /// as the format requires.
    #[test]
    fn reads_formats_and_writes_png() {
        assert!((small_float(0x3C00 & 0x7FFF, 10) - 1.0).abs() < 1e-6);
        assert!((small_float(0x3800, 10) - 0.5).abs() < 1e-6);
        let frame = Frame {
            number: 1,
            label: None,
            screen: false,
            width: 2,
            height: 1,
            format: 24,
            row_bytes: 8,
            pixels: vec![0xFF, 0x03, 0x00, 0x00, 0x00, 0x00, 0xF0, 0x3F],
        };
        assert_eq!(rgb(&frame).unwrap(), vec![255, 0, 0, 0, 0, 255]);
        let file = png(2, 1, &[1, 2, 3, 4, 5, 6]);
        assert_eq!(&file[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&file[12..16], b"IHDR");
        assert_eq!(&file[file.len() - 8..file.len() - 4], b"IEND");
    }

    /// Shared-exponent words, 16-bit floats with their infinities and
    /// NaNs, and a texture's channels over its texels read as their bits
    /// say.
    #[test]
    fn tallies_channels() {
        let one = 15 << 27 | 256 << 18 | 1 << 9 | 256;
        let (values_of_one, channels) = texel(67, &u32::to_le_bytes(one)).unwrap();
        assert_eq!(channels, 3);
        assert!((values_of_one[0] - 0.5).abs() < 1e-6);
        assert!((values_of_one[1] - 1.0 / 512.0).abs() < 1e-9);
        assert!((values_of_one[2] - 0.5).abs() < 1e-6);
        assert!(half_float(0x7C00).is_infinite());
        assert!(half_float(0x7E00).is_nan());
        assert!((half_float(0xBC00) + 1.0).abs() < 1e-6);
        let mut pixels = Vec::new();
        for bits in [0x3C00_u16, 0x7E00, 0x4000, 0x0000] {
            pixels.extend_from_slice(&bits.to_le_bytes());
            pixels.extend_from_slice(&[0; 6]);
        }
        let frame = Frame {
            number: 1,
            label: None,
            screen: false,
            width: 2,
            height: 2,
            format: 10,
            row_bytes: 16,
            pixels,
        };
        let described = values(&frame).unwrap();
        assert!(
            described.starts_with("[0.000e0..2.000e0 mean 1.000e0 not finite 1]"),
            "{described}"
        );
    }
}
