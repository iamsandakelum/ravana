//! Memory made ahead of need, off the threads that need it, unless
//! `RAVANA_MEMORY_KEEPER=0`. Making memory resident and waiting for the
//! card's mappings of it took from 0.3 ms to over 20 ms a call on whichever
//! thread needed the memory first: in play the line's and the list
//! threads', where named buffers, those descriptors may name, were made
//! committed one by one, about fifty a second, and the heaps buffers for
//! lists are cut from and the blocks textures are cut from were made as
//! the last ran out. The keeper is one thread that does that work ahead:
//!
//! - it keeps the free room of every kept heap table in use at half a heap
//!   or more, a heap made resident and mapped on its own thread whenever a
//!   table falls under that (`super::heaps`), for buffers for lists and for
//!   named buffers alike;
//! - it keeps a block's worth of free room in the card's texture blocks, a
//!   block made ahead the same way while one more stays under the card's
//!   line (`crate::resource::pool`);
//! - named buffers are cut from heaps of their own, made zeroed, and the
//!   keeper clears each piece the card is done with before it is cut again:
//!   on the processor through a mapping for the upload heap and write-back
//!   memory, and with copies from a buffer of zeros on a copy queue of its
//!   own for read-back memory and the card's, waited for there. So a named
//!   buffer holds zeros when made, as a committed one does, and its maker
//!   calls the kernel for nothing but the placed buffer.
//!
//! It wakes when a taker leaves a table under its reserve or finds no room,
//! and every quarter of a second besides. A taker that finds no room for a
//! buffer for lists makes the heap itself, as before; one that finds no
//! cleared room for a named buffer commits it, as before; both counted on
//! the heaps' line, and a block a texture made for itself while the keeper
//! ran on the pool's. Nothing is made ahead for a memory whose empty heaps
//! or blocks the sweep lets go, so nothing the keeper makes is let go at
//! the next sweep. Its residency calls and mapping waits are told apart on
//! the residency line as made ahead. A second that made or cleared anything
//! is told on a line of its own.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_COPY, D3D12_COMMAND_QUEUE_DESC, D3D12_FENCE_FLAG_NONE, D3D12_RANGE,
    D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_STATE_COMMON,
    D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_GENERIC_READ, D3D12_RESOURCE_STATES,
    D3D12_TEXTURE_LAYOUT_ROW_MAJOR, ID3D12CommandAllocator, ID3D12CommandQueue, ID3D12Device,
    ID3D12Fence, ID3D12GraphicsCommandList, ID3D12Heap, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::core::Interface;

use super::heaps::{self, Cut, Place};
use crate::error::{GraphicsError, check};
use crate::host::Host;
use crate::residency::{self, Event};

/// Whether memory is made ahead and named buffers cut from heaps:
/// `RAVANA_MEMORY_KEEPER`, on unless 0.
static KEEPER: Flag = Flag::new("RAVANA_MEMORY_KEEPER", Rule::OnUnlessZero);

/// How long the keeper rests between passes when nothing wakes it.
const EVERY: Duration = Duration::from_millis(250);

/// The bytes of the buffer of zeros named pieces are cleared from on the
/// card: 4 MiB, copied again for larger pieces.
const ZEROS: u64 = 4 << 20;

/// The most bytes of named pieces cleared in one pass of one memory, so a
/// burst of them leaves time for the heaps and blocks.
const CLEAR_MOST: u64 = 256 << 20;

/// The longest the keeper waits for its clearing copies, in milliseconds.
const WAIT_LIMIT_MS: u64 = 10_000;

/// Whether the keeper is wanted: unless `RAVANA_MEMORY_KEEPER=0`.
pub fn on() -> bool {
    KEEPER.on()
}

/// Whether a taker asked the keeper to look since its last pass began.
static ASKED: Mutex<bool> = Mutex::new(false);

/// What a taker's ask wakes the keeper with.
static WOKEN: Condvar = Condvar::new();

/// Whether the keeper's thread was started, once asked.
static STARTED: OnceLock<bool> = OnceLock::new();

/// Whether a test lets the keeper's thread start; else the tests of a run
/// drive its passes themselves, so no heap or block is made behind the
/// back of a test counting them.
#[cfg(test)]
pub(crate) static THREADED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Whether the keeper's thread is to be started: in a test run only where
/// a test lets it.
fn threaded() -> bool {
    #[cfg(test)]
    {
        THREADED.load(Ordering::Relaxed)
    }
    #[cfg(not(test))]
    {
        true
    }
}

/// Heaps made ahead, blocks made ahead, named pieces cleared, their bytes,
/// clearings the device refused, and passes, since the start.
static COUNTS: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

/// The same as the last line a second told them.
static TOLD: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

/// Wakes the keeper, its thread started the first time while it is
/// wanted; nothing otherwise.
pub fn wake() {
    if !start() {
        return;
    }
    *ASKED.lock().unwrap_or_else(PoisonError::into_inner) = true;
    WOKEN.notify_one();
}

/// Starts the keeper's thread once, while it is wanted: whether it runs.
fn start() -> bool {
    *STARTED.get_or_init(|| {
        if !on() {
            return false;
        }
        if !threaded() {
            return true;
        }
        let started = std::thread::Builder::new()
            .name(String::from("ravana-keeper"))
            .spawn(run)
            .is_ok();
        if started {
            crate::output::meter::add_speaker(speak);
        }
        tracing::info!(target: "d3d12", started, every_ms = EVERY.as_millis(), reserve_mib = heaps::RESERVE >> 20, "the memory keeper makes heaps and texture blocks ahead and clears named buffers' pieces");
        started
    })
}

/// The keeper's loop: a pass whenever a taker asks and every quarter of a
/// second, while the run's host is there, ending once its device is lost.
fn run() {
    residency::keeper_thread();
    let mut clearer: Option<Clearer> = None;
    loop {
        rest();
        let Some(host) = crate::host::made() else {
            continue;
        };
        if host.removed().is_some() {
            return;
        }
        pass(host, &mut clearer);
    }
}

/// Waits until a taker asks or [`EVERY`] passes, the ask taken.
fn rest() {
    let mut asked = ASKED.lock().unwrap_or_else(PoisonError::into_inner);
    if !*asked {
        asked = WOKEN
            .wait_timeout(asked, EVERY)
            .map_or_else(|error| error.into_inner().0, |(guard, _)| guard);
    }
    *asked = false;
}

/// What one pass did: heaps and blocks made ahead, named pieces cleared
/// and their bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Pass {
    /// Heaps made ahead.
    pub heaps: u64,
    /// Texture blocks made ahead.
    pub blocks: u64,
    /// Named pieces cleared.
    pub cleared: u64,
    /// Their bytes.
    pub cleared_bytes: u64,
}

/// One pass of the keeper on `host`, `clearer` made at its first clearing
/// on the card: the named pieces the card is done with cleared and given
/// back, then a heap made for each table short of room and a block for
/// each texture pool short of it, counted.
pub fn pass(host: &Host, clearer: &mut Option<Clearer>) -> Pass {
    let mut done = Pass::default();
    for place in heaps::ALL {
        let (count, bytes) = clear_waiting(host, place, clearer);
        done.cleared += count;
        done.cleared_bytes += bytes;
    }
    for place in heaps::ALL {
        for group in heaps::GROUPS_ALL {
            if heaps::keep_room(host, place, group) {
                done.heaps += 1;
            }
        }
    }
    done.blocks = crate::resource::pool::keep_room(host);
    for (at, value) in [
        done.heaps,
        done.blocks,
        done.cleared,
        done.cleared_bytes,
        0,
        1,
    ]
    .into_iter()
    .enumerate()
    {
        COUNTS[at].fetch_add(value, Ordering::Relaxed);
    }
    done
}

/// Clears the named pieces of `place` on `host` the card is done with, at
/// most [`CLEAR_MOST`] bytes a pass, the rest put back for the next, and
/// gives them back free: on the processor for memory it writes, else on
/// the card with `clearer`, made the first time. The pieces cleared and
/// their bytes; pieces whose clearing the device refused stay out of the
/// table, counted and warned of at powers of two, as they hold what their
/// last buffer left.
fn clear_waiting(host: &Host, place: Place, clearer: &mut Option<Clearer>) -> (u64, u64) {
    let mut waiting = heaps::uncleared(host, place);
    if waiting.is_empty() {
        return (0, 0);
    }
    let mut taken = 0;
    let split = waiting
        .iter()
        .position(|(cut, _)| {
            taken += cut.bytes();
            taken > CLEAR_MOST
        })
        .map_or(waiting.len(), |at| at.max(1));
    let later = waiting.split_off(split);
    if !later.is_empty() {
        heaps::put_uncleared(place, later.iter().map(|(cut, _)| *cut).collect());
    }
    let device = host.device();
    let outcome = if place.written_by_processor() {
        clear_by_processor(device, place, &waiting)
    } else {
        let made = match clearer {
            Some(made) => Ok(made),
            empty => Clearer::make(device).map(|made| empty.insert(made)),
        };
        made.and_then(|clearer| clearer.clear(device, place, &waiting))
    };
    let cuts: Vec<Cut> = waiting.iter().map(|(cut, _)| *cut).collect();
    let bytes: u64 = cuts.iter().map(Cut::bytes).sum();
    match outcome {
        Ok(()) => {
            heaps::cleared(place, &cuts);
            (u64::try_from(cuts.len()).unwrap_or(u64::MAX), bytes)
        }
        Err(error) => {
            crate::failure::if_lost(|| {
                format!("clearing named buffers' pieces of {} memory", place.name())
            });
            let refused = COUNTS[4].fetch_add(1, Ordering::Relaxed) + 1;
            if refused.is_power_of_two() {
                tracing::warn!(target: "d3d12", place = place.name(), pieces = cuts.len(), bytes, %error, refused, "named buffers' pieces could not be cleared: they stay out of the heap");
            }
            (0, 0)
        }
    }
}

/// The description of a buffer of `bytes` bytes with no flags.
fn plain_buffer(bytes: u64) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: bytes,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    }
}

/// A buffer over `cut` in `heap` on `device`, in `state`, to clear it
/// through.
///
/// # Errors
///
/// [`GraphicsError::Call`] when the device refuses it.
fn over(
    device: &ID3D12Device,
    (cut, heap): &(Cut, ID3D12Heap),
    state: D3D12_RESOURCE_STATES,
) -> Result<ID3D12Resource, GraphicsError> {
    let description = plain_buffer(cut.bytes());
    let mut made: Option<ID3D12Resource> = None;
    check("CreatePlacedResource", unsafe {
        device.CreatePlacedResource(
            heap,
            cut.start(),
            &raw const description,
            state,
            None,
            &raw mut made,
        )
    })?;
    made.ok_or(GraphicsError::Call {
        call: "CreatePlacedResource",
        source: windows::core::Error::empty(),
    })
}

/// The state a buffer over a piece of `place` is made in: what its memory
/// takes first.
const fn first_state(place: Place) -> D3D12_RESOURCE_STATES {
    match place {
        Place::Upload => D3D12_RESOURCE_STATE_GENERIC_READ,
        Place::ReadBack => D3D12_RESOURCE_STATE_COPY_DEST,
        Place::WriteBack | Place::Card => D3D12_RESOURCE_STATE_COMMON,
    }
}

/// Clears `pieces` of `place`, memory the processor writes, on `device`:
/// each mapped through a buffer over it and written with zeros.
///
/// # Errors
///
/// [`GraphicsError::Call`] when a buffer over a piece cannot be made or
/// mapped.
fn clear_by_processor(
    device: &ID3D12Device,
    place: Place,
    pieces: &[(Cut, ID3D12Heap)],
) -> Result<(), GraphicsError> {
    let nothing_read = D3D12_RANGE { Begin: 0, End: 0 };
    for piece in pieces {
        let buffer = over(device, piece, first_state(place))?;
        let mut pointer: *mut std::ffi::c_void = std::ptr::null_mut();
        check("Map", unsafe {
            buffer.Map(0, Some(&raw const nothing_read), Some(&raw mut pointer))
        })?;
        if pointer.is_null() {
            return Err(GraphicsError::Call {
                call: "Map",
                source: windows::core::Error::empty(),
            });
        }
        let bytes = usize::try_from(piece.0.bytes()).unwrap_or(0);
        unsafe { std::ptr::write_bytes(pointer.cast::<u8>(), 0, bytes) };
        unsafe { buffer.Unmap(0, None) };
    }
    Ok(())
}

/// What clears named pieces of memory the processor does not write: a copy
/// queue of the keeper's own, a list and its allocator, a fence and the
/// last value signalled, an event to wait for it, and a buffer of zeros in
/// the upload heap the copies read.
#[derive(Debug)]
pub struct Clearer {
    /// The queue.
    queue: ID3D12CommandQueue,
    /// The list's allocator.
    allocator: ID3D12CommandAllocator,
    /// The list, closed between clearings.
    list: ID3D12GraphicsCommandList,
    /// The fence signalled after each clearing.
    fence: ID3D12Fence,
    /// The last value signalled.
    last: u64,
    /// Set when the fence reaches a value waited for.
    event: Event,
    /// The buffer of zeros.
    zeros: ID3D12Resource,
}

impl Clearer {
    /// The clearer, made on `device`, its buffer of zeros written so.
    ///
    /// # Errors
    ///
    /// [`GraphicsError::Call`] when the device refuses a part.
    fn make(device: &ID3D12Device) -> Result<Self, GraphicsError> {
        let description = D3D12_COMMAND_QUEUE_DESC {
            Type: D3D12_COMMAND_LIST_TYPE_COPY,
            ..Default::default()
        };
        let queue: ID3D12CommandQueue = check("CreateCommandQueue", unsafe {
            device.CreateCommandQueue(&raw const description)
        })?;
        crate::removal::name(&queue, || String::from("the memory keeper's copy queue"));
        let allocator: ID3D12CommandAllocator = check("CreateCommandAllocator", unsafe {
            device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_COPY)
        })?;
        let list: ID3D12GraphicsCommandList = check("CreateCommandList", unsafe {
            device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_COPY, &allocator, None)
        })?;
        crate::removal::name(&list, || String::from("the memory keeper's clearing list"));
        check("Close", unsafe { list.Close() })?;
        let fence: ID3D12Fence = check("CreateFence", unsafe {
            device.CreateFence(0, D3D12_FENCE_FLAG_NONE)
        })?;
        let zeros = residency::buffer(
            device,
            windows::Win32::Graphics::Direct3D12::D3D12_HEAP_TYPE_UPLOAD,
            ZEROS,
            D3D12_RESOURCE_STATE_GENERIC_READ,
        )?;
        let mut pointer: *mut std::ffi::c_void = std::ptr::null_mut();
        check("Map", unsafe { zeros.Map(0, None, Some(&raw mut pointer)) })?;
        if !pointer.is_null() {
            let bytes = usize::try_from(ZEROS).unwrap_or(0);
            unsafe { std::ptr::write_bytes(pointer.cast::<u8>(), 0, bytes) };
        }
        unsafe { zeros.Unmap(0, None) };
        crate::removal::name(&zeros, || String::from("the memory keeper's zeros"));
        Ok(Self {
            queue,
            allocator,
            list,
            fence,
            last: 0,
            event: Event::new()?,
            zeros,
        })
    }

    /// Clears `pieces` of `place` on `device`: a buffer over each, copied
    /// over from the zeros as often as its bytes take, on the keeper's
    /// queue, waited for, the buffers let go after.
    ///
    /// # Errors
    ///
    /// [`GraphicsError::Call`] when a part is refused, and
    /// [`GraphicsError::Timeout`] when the copies take over ten seconds.
    fn clear(
        &mut self,
        device: &ID3D12Device,
        place: Place,
        pieces: &[(Cut, ID3D12Heap)],
    ) -> Result<(), GraphicsError> {
        check("Reset", unsafe { self.allocator.Reset() })?;
        check("Reset", unsafe { self.list.Reset(&self.allocator, None) })?;
        let mut targets = Vec::with_capacity(pieces.len());
        for piece in pieces {
            let target = over(device, piece, first_state(place))?;
            let bytes = piece.0.bytes();
            let mut done = 0;
            while done < bytes {
                let chunk = (bytes - done).min(ZEROS);
                unsafe {
                    self.list
                        .CopyBufferRegion(&target, done, &self.zeros, 0, chunk);
                }
                done += chunk;
            }
            targets.push(target);
        }
        check("Close", unsafe { self.list.Close() })?;
        let list = check("a list's base interface", self.list.cast())?;
        unsafe { self.queue.ExecuteCommandLists(&[Some(list)]) };
        self.last += 1;
        check("Signal", unsafe {
            self.queue.Signal(&self.fence, self.last)
        })?;
        self.wait()?;
        drop(targets);
        Ok(())
    }

    /// Waits for the last value signalled, at most ten seconds.
    ///
    /// # Errors
    ///
    /// [`GraphicsError::Call`] when the fence refuses its event, and
    /// [`GraphicsError::Timeout`] past ten seconds.
    fn wait(&self) -> Result<(), GraphicsError> {
        if unsafe { self.fence.GetCompletedValue() } >= self.last {
            return Ok(());
        }
        check("SetEventOnCompletion", unsafe {
            self.fence.SetEventOnCompletion(self.last, self.event.0)
        })?;
        let deadline = Instant::now() + Duration::from_millis(WAIT_LIMIT_MS);
        while unsafe { self.fence.GetCompletedValue() } < self.last {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(GraphicsError::Timeout {
                    what: "the memory keeper's clearing copies",
                    seconds: WAIT_LIMIT_MS / 1000,
                });
            }
            let millis = u32::try_from(left.as_millis()).unwrap_or(u32::MAX).max(1);
            let _ = unsafe { WaitForSingleObject(self.event.0, millis) };
        }
        Ok(())
    }
}

/// Heaps and blocks made ahead, named pieces cleared and their bytes,
/// clearings refused and passes, since the start.
pub fn counts() -> [u64; 6] {
    COUNTS.each_ref().map(|count| count.load(Ordering::Relaxed))
}

/// Says for the second just measured what the keeper made ahead and
/// cleared, with the heaps made by takers, the named buffers cut and those
/// committed for want of cleared room so far: nothing when it made and
/// cleared nothing.
fn speak(_frames: u64, _long: bool) {
    let now = counts();
    let then: [u64; 6] = std::array::from_fn(|at| TOLD[at].swap(now[at], Ordering::Relaxed));
    let [heaps, blocks, cleared, cleared_bytes, refused, _] =
        std::array::from_fn::<u64, 6, _>(|at| now[at].saturating_sub(then[at]));
    if heaps == 0 && blocks == 0 && cleared == 0 && refused == 0 {
        return;
    }
    let [_, by_takers, named_cut, named_committed] = heaps::ahead_counts();
    let blocks_by_textures = crate::resource::pool::made_by_textures_while_kept();
    tracing::info!(target: "d3d12", heaps, blocks, cleared, cleared_mib = cleared_bytes >> 20, refused, by_takers, blocks_by_textures, named_cut, named_committed, "memory made ahead and named pieces cleared this second");
}

#[cfg(test)]
mod tests;
