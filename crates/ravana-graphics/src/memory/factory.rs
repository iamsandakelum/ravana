//! The PC buffers the memory model is made of, each a buffer of at least
//! one byte, row-major, one sample: upload buffers the processor fills;
//! write-back ones whose processor writes hit the cache; shared ones,
//! write-back too, that shaders also write; buffers in the card's own
//! memory that shaders write; read-back buffers. Each is committed, but a
//! buffer for lists alone is placed in a kept heap with
//! `RAVANA_PLACED_BUFFERS` unless 0, where it can be. Buffers the processor
//! reaches are mapped once, for good. New memory is made not resident,
//! then resident and mapped before anything names it, where the residency
//! rule asks. A buffer that cannot be made is warned of with its size, and
//! there is none. With the memory keeper on (`super::keeper`), a named
//! buffer of 32 MiB or less is cut from a named heap of its memory made
//! resident and mapped long before, its piece cleared since its last
//! buffer, so it holds zeros as a committed buffer does and its maker calls
//! the kernel for nothing but the placed buffer, the ledger counting its
//! piece at the line that asked for it as it counts a committed buffer;
//! with no cleared room it is committed as before. A placed buffer takes no
//! residency call or priority of its own: its heap took them. Upload
//! buffers for copies come from
//! a pool by size, spec 03 3.6: each of 64 KiB to 16 MiB in powers of two
//! goes back to the pool once its list is reset, while the pool holds
//! less than 256 MiB, the PC short of memory or not, as a buffer let go
//! saves at most what the pool holds and one made again costs the kernel
//! an allocation and a residency call; with `RAVANA_UPLOAD_TRIM=1` the
//! pool holds 16 MiB while the PC is short, the sweep trimming it to that
//! and no further, as before. Larger ones are made at their size and
//! never kept, and those let go are dropped on the releasing thread.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_CPU_PAGE_PROPERTY_WRITE_BACK, D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES,
    D3D12_HEAP_TYPE, D3D12_HEAP_TYPE_CUSTOM, D3D12_HEAP_TYPE_DEFAULT, D3D12_HEAP_TYPE_GPU_UPLOAD,
    D3D12_HEAP_TYPE_READBACK, D3D12_HEAP_TYPE_UPLOAD, D3D12_MEMORY_POOL_L0, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
    D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_FLAGS, D3D12_RESOURCE_STATE_COMMON,
    D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_GENERIC_READ, D3D12_RESOURCE_STATES,
    D3D12_TEXTURE_LAYOUT_ROW_MAJOR, ID3D12Device, ID3D12Heap, ID3D12Pageable, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::core::Interface;

use super::heaps;
use crate::host::Host;
use crate::residency;

/// What a buffer is for, and so where it lies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The upload heap, read by the card, filled by the processor.
    Upload,
    /// Write-back memory the processor fills through its cache.
    WriteBack,
    /// Write-back memory shaders also write.
    Shared,
    /// The card's own memory, which shaders write.
    Unordered,
    /// Memory the card writes and the processor reads.
    ReadBack,
    /// The card's own memory, which the processor maps and writes through
    /// its write-combining and shaders read and write at the card's speed:
    /// a GPU upload heap, where the card has them.
    CardMapped,
}

/// A PC buffer: a buffer of its own, or a piece of a shelf's buffer
/// (`super::shelf`), whose addresses and bytes are the piece's.
#[derive(Debug, Clone)]
pub struct Buffer {
    /// The buffer, or the shelf's buffer the piece lies in.
    pub resource: ID3D12Resource,
    /// Where its bytes start in `resource`: 0 but for a piece, whose start
    /// every copy into or out of `resource` and every view over it adds.
    pub at: u64,
    /// Its address on the card.
    pub gpu: u64,
    /// Where the processor reaches it; 0 when it cannot.
    pub cpu: usize,
    /// Its bytes.
    pub size: u64,
    /// A piece's hold on its place, given back once the last clone goes.
    pub lease: Option<Arc<super::shelf::Lease>>,
}

impl Buffer {
    /// The bytes the card may read from its address `gpu` on without
    /// leaving the memory that holds it: to its end, or for a piece of a
    /// shelf's buffer to that buffer's end, whose last 64 KiB no piece
    /// takes (`super::shelf`). None before its start or past its end.
    pub fn room_from(&self, gpu: u64) -> Option<u64> {
        if gpu < self.gpu {
            return None;
        }
        let end = if self.lease.is_some() {
            self.gpu - self.at + super::shelf::BLOCK
        } else {
            self.gpu + self.size
        };
        end.checked_sub(gpu)
    }
}

impl Kind {
    /// The heap, resource flags and first state of a buffer of this kind.
    fn shape(
        self,
    ) -> (
        D3D12_HEAP_PROPERTIES,
        D3D12_RESOURCE_FLAGS,
        D3D12_RESOURCE_STATES,
    ) {
        let plain = |kind: D3D12_HEAP_TYPE| D3D12_HEAP_PROPERTIES {
            Type: kind,
            ..Default::default()
        };
        let write_back = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_CUSTOM,
            CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
            MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
            ..Default::default()
        };
        match self {
            Self::Upload => (
                plain(D3D12_HEAP_TYPE_UPLOAD),
                D3D12_RESOURCE_FLAG_NONE,
                D3D12_RESOURCE_STATE_GENERIC_READ,
            ),
            Self::WriteBack => (
                write_back,
                D3D12_RESOURCE_FLAG_NONE,
                D3D12_RESOURCE_STATE_COMMON,
            ),
            Self::Shared => (
                write_back,
                D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                D3D12_RESOURCE_STATE_COMMON,
            ),
            Self::Unordered => (
                plain(D3D12_HEAP_TYPE_DEFAULT),
                D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                D3D12_RESOURCE_STATE_COMMON,
            ),
            Self::ReadBack => (
                plain(D3D12_HEAP_TYPE_READBACK),
                D3D12_RESOURCE_FLAG_NONE,
                D3D12_RESOURCE_STATE_COPY_DEST,
            ),
            Self::CardMapped => (
                plain(D3D12_HEAP_TYPE_GPU_UPLOAD),
                D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                D3D12_RESOURCE_STATE_COMMON,
            ),
        }
    }

    /// Whether buffers of this kind lie in the card's own memory.
    const fn on_card(self) -> bool {
        matches!(self, Self::Unordered | Self::CardMapped)
    }

    /// Whether the processor reaches buffers of this kind.
    const fn mapped(self) -> bool {
        !matches!(self, Self::Unordered)
    }

    /// The memory of the kept heaps a buffer of this kind is cut from;
    /// none for the card's mapped memory, never cut from them.
    const fn place(self) -> Option<heaps::Place> {
        match self {
            Self::Upload => Some(heaps::Place::Upload),
            Self::ReadBack => Some(heaps::Place::ReadBack),
            Self::WriteBack | Self::Shared => Some(heaps::Place::WriteBack),
            Self::Unordered => Some(heaps::Place::Card),
            Self::CardMapped => None,
        }
    }
}

/// Names the PC memory of `heap`, a kept heap of `place`, for the line on
/// the process's private memory: the allocation a buffer of 64 KiB placed
/// at its start is mapped in, the buffer let go at once. Nothing for the
/// card's memory, which the processor does not reach.
pub(super) fn name_heap(device: &ID3D12Device, heap: &ID3D12Heap, place: heaps::Place) {
    let (kind, name) = match place {
        heaps::Place::Upload => (Kind::Upload, "upload_heap"),
        heaps::Place::ReadBack => (Kind::ReadBack, "read_back_heap"),
        heaps::Place::WriteBack => (Kind::WriteBack, "write_back_heap"),
        heaps::Place::Card => return,
    };
    let (_, flags, state) = kind.shape();
    let description = description(64 << 10, flags);
    let mut made: Option<ID3D12Resource> = None;
    let created = unsafe {
        device.CreatePlacedResource(heap, 0, &raw const description, state, None, &raw mut made)
    };
    let Some(buffer) = made.filter(|_| created.is_ok()) else {
        return;
    };
    let mut mapped: *mut c_void = std::ptr::null_mut();
    if unsafe { buffer.Map(0, None, Some(&raw mut mapped)) }.is_ok() {
        if !mapped.is_null() {
            ravana_sys::named::name_holder(mapped.addr(), name);
        }
        unsafe { buffer.Unmap(0, None) };
    }
}

/// The description of a buffer of `size` bytes with resource flags
/// `flags`.
fn description(size: u64, flags: D3D12_RESOURCE_FLAGS) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: flags,
        ..Default::default()
    }
}

/// `resource`, a buffer of `kind` of `size` bytes, mapped for good where
/// the processor reaches its kind, with its card address; none, warned
/// of, when it cannot be mapped.
fn finish(resource: ID3D12Resource, kind: Kind, size: u64) -> Option<Buffer> {
    let cpu = if kind.mapped() {
        let mut pointer: *mut c_void = std::ptr::null_mut();
        if unsafe { resource.Map(0, None, Some(&raw mut pointer)) }.is_err() || pointer.is_null() {
            tracing::warn!(target: "d3d12", ?kind, size, "a PC buffer could not be mapped");
            return None;
        }
        pointer.expose_provenance()
    } else {
        0
    };
    let gpu = unsafe { resource.GetGPUVirtualAddress() };
    Some(Buffer {
        resource,
        at: 0,
        gpu,
        cpu,
        size,
        lease: None,
    })
}

/// A buffer of `kind` of `size` bytes on `host`'s device, at least one
/// byte, resident and its mapping waited for, as anything may name it;
/// cut from a named heap with the memory keeper on, where one has cleared
/// room; none, with a warning and the device's error, when the device
/// refuses it, and the run ended when it refused for a lost device.
#[track_caller]
pub fn make(host: &Host, kind: Kind, size: u64) -> Option<Buffer> {
    made(host, kind, size, true)
}

/// A buffer of `size` bytes on `host` for a copy that shaders read and
/// write and the processor fills through the copy queue, placed as the
/// card's room allows (`crate::resource::room::may_place`): in the card's
/// own memory while its use stays under four fifths of its budget, else
/// in the PC's memory the card reads, counted there. The buffer and
/// whether it lies in the card's memory; none where neither can be made.
#[track_caller]
pub fn placeable(host: &Host, size: u64) -> Option<(Buffer, bool)> {
    if crate::resource::room::may_place(size) {
        return make(host, Kind::Unordered, size).map(|buffer| (buffer, true));
    }
    let buffer = make(host, Kind::Shared, size)?;
    crate::resource::room::count_pc(size);
    Some((buffer, false))
}

/// A buffer that shaders read and write, of `size` bytes placed at
/// `offset` in `heap`, the card's own memory on `host`, as the alias pool's
/// shared heaps hold them (`crate::resource::shared`): no residency call,
/// ledger entry or room of its own, its heap having taken them. None when
/// the device refuses it, and the run ended when it refused for a lost
/// device.
pub fn placed_in(host: &Host, heap: &ID3D12Heap, offset: u64, size: u64) -> Option<Buffer> {
    let kind = Kind::Unordered;
    let (_, flags, state) = kind.shape();
    let description = description(size, flags);
    let mut made: Option<ID3D12Resource> = None;
    let created = unsafe {
        host.device().CreatePlacedResource(
            heap,
            offset,
            &raw const description,
            state,
            None,
            &raw mut made,
        )
    };
    let Some(resource) = made.filter(|_| created.is_ok()) else {
        crate::failure::if_lost(|| {
            format!("placing a buffer of {size} bytes in the alias pool's heap")
        });
        return None;
    };
    finish(resource, kind, size)
}

/// A buffer as [`make`] makes it for lists sent after it alone, never
/// named in a descriptor heap: unless `RAVANA_PLACED_BUFFERS=0` cut from a
/// kept heap where it can be, as [`cut`] cuts it, else committed and
/// resident, its mapping not waited for, as the lists sent after a mapping
/// wait for it themselves. Its callers write its bytes before anything
/// reads them.
#[track_caller]
pub fn make_for_lists(host: &Host, kind: Kind, size: u64) -> Option<Buffer> {
    if heaps::on()
        && let Some(buffer) = cut(host, kind, size)
    {
        return Some(buffer);
    }
    made(host, kind, size, false)
}

/// A buffer of `kind` of `size` bytes for lists sent after it, placed in
/// a kept heap of its memory, which was made resident with its mappings
/// waited for once: no allocation in the kernel and no residency call of
/// its own. Its bytes are what the memory last held, so it is for buffers
/// written before they are read. None past 32 MiB, for a device other
/// than the run's host, in a memory whose placed buffer the device
/// refused, which stays refused, or when no heap has room and none is
/// made; its caller then makes it committed.
pub fn cut(host: &Host, kind: Kind, size: u64) -> Option<Buffer> {
    let size = size.max(1);
    let taken = heaps::take(host, kind.place()?, size)?;
    placed(host, kind, size, taken, None)
}

/// A named buffer of `kind` of `size` bytes cut from a named heap of its
/// memory, made resident with its mappings waited for long before and its
/// piece cleared since its last buffer (`super::keeper`): no allocation in
/// the kernel, no residency call and no wait for the card's mappings, and
/// zeros in it as in a committed buffer. Its piece is counted in the
/// ledger as `what` at the line that asked for it, as a committed buffer
/// is. None past 32 MiB, for the card's mapped memory, for a device other
/// than the run's host, in a refused memory or with no cleared room; its
/// caller then commits it.
#[track_caller]
fn cut_named(host: &Host, kind: Kind, size: u64, what: &'static str) -> Option<Buffer> {
    let size = size.max(1);
    let taken = heaps::take_named(host, kind.place()?, size)?;
    placed(host, kind, size, taken, Some(what))
}

/// A buffer of `kind` of `size` bytes placed at `cut` in `heap` on `host`,
/// giving its piece back once destroyed, mapped where the processor reaches
/// its kind; a named buffer, `named` naming what it is, counted in the
/// ledger with its piece's bytes at the line that asked for it. None when
/// the device refuses the placed buffer, its memory refused from then on,
/// or when the buffer takes no tag.
#[track_caller]
fn placed(
    host: &Host,
    kind: Kind,
    size: u64,
    (cut, heap): (heaps::Cut, ID3D12Heap),
    named: Option<&'static str>,
) -> Option<Buffer> {
    let (_, flags, state) = kind.shape();
    let description = description(size, flags);
    let mut made: Option<ID3D12Resource> = None;
    let created = unsafe {
        host.device().CreatePlacedResource(
            &heap,
            cut.start(),
            &raw const description,
            state,
            None,
            &raw mut made,
        )
    };
    let Some(resource) = made.filter(|_| created.is_ok()) else {
        crate::failure::if_lost(|| format!("placing a PC buffer of {size} bytes"));
        heaps::refuse(cut);
        return None;
    };
    if !heaps::hold(&resource, cut) {
        return None;
    }
    if let Some(what) = named {
        super::ledger::hold(&resource, what, kind.on_card(), cut.bytes());
    }
    crate::removal::name(&resource, || {
        let what = if named.is_some() { "named " } else { "" };
        format!("Ravana's {kind:?} {what}buffer of {size} bytes in a kept heap")
    });
    finish(resource, kind, size)
}

/// A buffer as [`make`] makes it, its mapping waited for when `named`;
/// made not resident and then resident at once where the residency rule
/// asks, which for a buffer for lists alone it does unless
/// `RAVANA_WAIT_RESIDENT=heaps`; a named one cut from a named heap first
/// with the memory keeper on.
#[track_caller]
fn made(host: &Host, kind: Kind, size: u64, named: bool) -> Option<Buffer> {
    if named
        && super::keeper::on()
        && let Some(buffer) = cut_named(host, kind, size, maker_name(residency::Maker::Named))
    {
        return Some(buffer);
    }
    committed(
        host,
        kind,
        size,
        (named, named || residency::lists_by_hand()),
    )
}

/// A buffer as [`make`] makes it, its residency counted under `maker` in
/// the line a second: for makers the line tells apart from other named
/// memory, windows on title memory among them; cut from a named heap
/// first with the memory keeper on.
#[track_caller]
pub fn make_for(host: &Host, kind: Kind, size: u64, maker: residency::Maker) -> Option<Buffer> {
    if super::keeper::on()
        && let Some(buffer) = cut_named(host, kind, size, maker_name(maker))
    {
        return Some(buffer);
    }
    committed_as(host, kind, size, (true, true), maker)
}

/// A committed buffer of `kind` of `size` bytes on `host`'s device, at
/// least one byte, made not resident and then resident at once when
/// `by_hand` and the residency rule holds, else resident as it is made,
/// its mapping waited for when `named`; none, with a warning and the
/// device's error, when the device refuses it.
#[track_caller]
pub fn committed(
    host: &Host,
    kind: Kind,
    size: u64,
    (named, by_hand): (bool, bool),
) -> Option<Buffer> {
    let maker = match (named, kind) {
        (true, _) => residency::Maker::Named,
        (false, Kind::Upload) => residency::Maker::Upload,
        (false, _) => residency::Maker::ForLists,
    };
    committed_as(host, kind, size, (named, by_hand), maker)
}

/// [`committed`], its residency counted under `maker`.
#[track_caller]
pub fn committed_as(
    host: &Host,
    kind: Kind,
    size: u64,
    (named, by_hand): (bool, bool),
    maker: residency::Maker,
) -> Option<Buffer> {
    let size = size.max(1);
    let (properties, flags, state) = kind.shape();
    let description = description(size, flags);
    let device = host.device();
    let heap_flags = if by_hand {
        residency::heap_flags(D3D12_HEAP_FLAG_NONE)
    } else {
        D3D12_HEAP_FLAG_NONE
    };
    let mut made: Option<ID3D12Resource> = None;
    let created = unsafe {
        device.CreateCommittedResource(
            &raw const properties,
            heap_flags,
            &raw const description,
            state,
            None,
            &raw mut made,
        )
    };
    let resource = match (created, made) {
        (Ok(()), Some(resource)) => resource,
        (created, _) => {
            crate::failure::if_lost(|| format!("making a PC buffer of {size} bytes"));
            let error = created.err().map_or(0, |error| error.code().0);
            if kind == Kind::Upload && error == windows::Win32::Foundation::E_OUTOFMEMORY.0 {
                crate::resource::room::upload_memory_refused();
            }
            tracing::warn!(target: "d3d12", ?kind, size, error = format_args!("{error:#010x}"), "a PC buffer could not be made");
            return None;
        }
    };
    crate::removal::name(&resource, || {
        format!("Ravana's {kind:?} buffer of {size} bytes")
    });
    super::ledger::hold(
        &resource,
        maker_name(maker),
        kind.on_card(),
        size.next_multiple_of(COMMITTED_STEP),
    );
    let refused = if by_hand {
        match resource.cast::<ID3D12Pageable>() {
            Ok(pageable) => residency::make_resident(device, &pageable, maker)
                .err()
                .map(|error| error.to_string()),
            Err(error) => Some(error.message()),
        }
    } else {
        None
    };
    let unwaited = refused.is_none() && named && host.mapped().wait(device).is_err();
    if refused.is_some() || unwaited {
        crate::failure::if_lost(|| format!("making a PC {kind:?} buffer of {size} bytes resident"));
        crate::failure::note(format!(
            "a PC {kind:?} buffer of {size} bytes could not be made resident"
        ));
        let error =
            refused.unwrap_or_else(|| String::from("the card's mapping was not waited for"));
        tracing::warn!(target: "d3d12", ?kind, size, %error, "a PC buffer could not be made resident");
        return None;
    }
    finish(resource, kind, size)
}

/// What a committed buffer takes its memory in: 64 KiB.
const COMMITTED_STEP: u64 = 64 << 10;

/// What a buffer made for `maker` is, as the ledger of allocations tells
/// it.
const fn maker_name(maker: residency::Maker) -> &'static str {
    match maker {
        residency::Maker::Upload => "upload buffer",
        residency::Maker::ForLists => "buffer for lists",
        residency::Maker::Named => "named buffer",
        residency::Maker::Texture => "texture buffer",
        residency::Maker::Block => "block buffer",
        residency::Maker::Heap => "heap buffer",
        residency::Maker::Structure => "structure buffer",
        residency::Maker::Window => "window",
    }
}

/// The smallest pooled upload buffer: 64 KiB.
const SMALLEST: u64 = 64 << 10;

/// The largest pooled upload buffer: 16 MiB.
const LARGEST: u64 = 16 << 20;

/// The most bytes the pool keeps: 256 MiB.
const POOL_MOST: u64 = 256 << 20;

/// The most bytes the pool keeps while the PC is short of memory with
/// `RAVANA_UPLOAD_TRIM=1`, and what the sweep trims it to then: 16 MiB.
pub const POOL_SHORT: u64 = 16 << 20;

/// Whether the pool is trimmed to [`POOL_SHORT`] while the PC is short of
/// memory: `RAVANA_UPLOAD_TRIM`, only when 1.
static TRIM: Flag = Flag::new("RAVANA_UPLOAD_TRIM", Rule::OnlyIfOne);

/// Whether the pool of upload buffers is trimmed to 16 MiB while the PC is
/// short of memory.
pub fn trims_when_short() -> bool {
    TRIM.on()
}

/// The most bytes the pool keeps with the PC `short` of memory or not and
/// the pool trimmed while short or not: 16 MiB while short and trimmed,
/// else 256 MiB.
pub const fn pool_limit(short: bool, trims: bool) -> u64 {
    if short && trims {
        POOL_SHORT
    } else {
        POOL_MOST
    }
}

/// Upload buffers given back, one row per size from 64 KiB up.
static POOL: Mutex<[Vec<Buffer>; 9]> = Mutex::new([const { Vec::new() }; 9]);

/// The bytes the pool keeps.
static POOLED: AtomicU64 = AtomicU64::new(0);

/// The size of the pooled upload buffer for `size` bytes: at least 64 KiB,
/// the next power of two up to 16 MiB; none above, where a buffer is made
/// at its own size and never kept.
pub fn bucket(size: u64) -> Option<u64> {
    let bucket = size.max(SMALLEST).checked_next_power_of_two()?;
    (bucket <= LARGEST).then_some(bucket)
}

/// The pool's row of buffers of `bucket` bytes.
fn row(bucket: u64) -> usize {
    usize::try_from(
        bucket
            .trailing_zeros()
            .saturating_sub(SMALLEST.trailing_zeros()),
    )
    .unwrap_or(0)
}

/// An upload buffer of at least `size` bytes for a copy, spec 03 3.6: a
/// pooled one of its bucket when one was given back, else made at the
/// bucket's size; above 16 MiB made at its own size. Made for the lists
/// that copy from it, which are sent after it, so its mapping is not
/// waited for.
#[track_caller]
pub fn upload(host: &Host, size: u64) -> Option<Buffer> {
    let Some(bucket) = bucket(size) else {
        return make_for_lists(host, Kind::Upload, size);
    };
    let kept = POOL
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get_mut(row(bucket))
        .and_then(Vec::pop);
    if let Some(buffer) = kept {
        POOLED.fetch_sub(buffer.size, Ordering::Relaxed);
        return Some(buffer);
    }
    make_for_lists(host, Kind::Upload, bucket)
}

/// Lets go of upload buffers the pool keeps until it holds `floor` bytes
/// or less, the largest first, as the sweep trims it to 16 MiB while the
/// PC is short of memory with `RAVANA_UPLOAD_TRIM=1`, dropped on the
/// releasing thread: the bytes let go.
pub fn trim_uploads(floor: u64) -> u64 {
    let mut gone = Vec::new();
    {
        let mut pool = POOL.lock().unwrap_or_else(PoisonError::into_inner);
        let mut kept: u64 = pool.iter().flatten().map(|buffer| buffer.size).sum();
        for row in pool.iter_mut().rev() {
            while kept > floor {
                let Some(buffer) = row.pop() else {
                    break;
                };
                kept -= buffer.size;
                gone.push(buffer);
            }
        }
    }
    let freed: u64 = gone.iter().map(|buffer| buffer.size).sum();
    POOLED.fetch_sub(freed, Ordering::Relaxed);
    if !gone.is_empty() {
        crate::resource::release::elsewhere(gone);
    }
    freed
}

/// Gives the upload buffer `buffer`, its list done with it, back to the
/// pool when it is a buffer of its own of a bucket's size and the pool
/// stays within 256 MiB, or 16 MiB while the PC is short of memory with
/// `RAVANA_UPLOAD_TRIM=1`; else it goes, dropped on the releasing thread.
pub fn give_back(buffer: Buffer) {
    let most = pool_limit(crate::resource::room::short(), trims_when_short());
    if buffer.lease.is_some()
        || bucket(buffer.size) != Some(buffer.size)
        || POOLED.load(Ordering::Relaxed) + buffer.size > most
    {
        crate::resource::release::elsewhere(buffer);
        return;
    }
    POOLED.fetch_add(buffer.size, Ordering::Relaxed);
    let row = row(buffer.size);
    if let Some(kept) = POOL
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get_mut(row)
    {
        kept.push(buffer);
    }
}
