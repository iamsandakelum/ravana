//! The audio memory the game and the audio hardware share (`ApuCreateHeap`,
//! `ApuAlloc`), which the hardware reaches by 32-bit device addresses. One
//! reserved region holds all of it, committed as it fills, so a device
//! address is the region offset plus a fixed base, both ways, with no
//! lookup.

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use ravana_sys::vm::{self, Placement};

use crate::{E_INVALIDARG, E_OUTOFMEMORY, S_OK};

/// The heap was made already.
const ALREADY_CREATED: i32 = 0x8ACA_0001_u32.cast_signed();

/// Address space reserved for the heap.
const REGION: usize = 1 << 30;

/// The device address of the region's first byte; 0 means none to the game.
const DEVICE_BASE: u32 = 0x0001_0000;

/// Bytes committed at a time as the heap fills.
const COMMIT_STEP: usize = 2 << 20;

/// Where the region lies: past the game's address window, between 4 GiB
/// and 2^37, which it would take room from, and within 40 bits.
const PLACEMENT: Placement = Placement {
    lowest: 1 << 37,
    highest: (1 << 40) - 1,
    alignment: COMMIT_STEP,
    top_down: false,
};

/// The smallest piece the heap hands out or keeps free.
const GRAIN: usize = 16;

/// `MEM_COMMIT`.
const MEM_COMMIT: u32 = 0x1000;

/// `MEM_RESERVE`.
const MEM_RESERVE: u32 = 0x2000;

/// `PAGE_NOACCESS`.
const PAGE_NOACCESS: u32 = 0x01;

/// `PAGE_READWRITE`.
const PAGE_READWRITE: u32 = 0x04;

/// Where the region starts; 0 until it is reserved.
static BASE: AtomicUsize = AtomicUsize::new(0);

/// Bytes committed from the region's start.
static COMMITTED: AtomicUsize = AtomicUsize::new(0);

/// The heap's books.
#[derive(Debug)]
struct Heap {
    /// Free ranges by start offset: their end.
    free: BTreeMap<usize, usize>,
    /// Blocks handed out by start offset: the bytes they take.
    blocks: BTreeMap<usize, usize>,
    /// Whether the game made the heap.
    created: bool,
}

/// The one heap.
static HEAP: Mutex<Heap> = Mutex::new(Heap {
    free: BTreeMap::new(),
    blocks: BTreeMap::new(),
    created: false,
});

/// The heap's books, locked.
fn books() -> MutexGuard<'static, Heap> {
    HEAP.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The region's start, reserving it the first time.
fn region(heap: &mut Heap) -> Option<usize> {
    let base = BASE.load(Ordering::Acquire);
    if base != 0 {
        return Some(base);
    }
    match vm::allocate(None, REGION, MEM_RESERVE, PAGE_NOACCESS, PLACEMENT) {
        Ok(base) => {
            heap.free.insert(0, REGION);
            BASE.store(base, Ordering::Release);
            Some(base)
        }
        Err(error) => {
            tracing::warn!(target: "audio", %error, "no address space for audio memory");
            None
        }
    }
}

/// Commits the region up to `end` bytes.
fn commit(base: usize, end: usize) -> bool {
    let committed = COMMITTED.load(Ordering::Acquire);
    if end <= committed {
        return true;
    }
    let target = end.next_multiple_of(COMMIT_STEP).min(REGION);
    let grown = vm::allocate(
        Some(base + committed),
        target - committed,
        MEM_COMMIT,
        PAGE_READWRITE,
        Placement::ANYWHERE,
    );
    if let Err(error) = grown {
        tracing::warn!(target: "audio", %error, bytes = target, "audio memory could not grow");
        return false;
    }
    COMMITTED.store(target, Ordering::Release);
    true
}

/// A zeroed block of `size` bytes aligned to `alignment`: its host address
/// and device address.
pub(crate) fn take(size: usize, alignment: usize) -> Option<(*mut u8, u32)> {
    let mut heap = books();
    let base = region(&mut heap)?;
    heap.created = true;
    let length = size.max(1).next_multiple_of(GRAIN);
    let alignment = alignment.max(GRAIN);
    let (start, end, at) = heap.free.iter().find_map(|(&start, &end)| {
        let at = start.checked_next_multiple_of(alignment)?;
        (at.checked_add(length)? <= end).then_some((start, end, at))
    })?;
    if !commit(base, at + length) {
        return None;
    }
    heap.free.remove(&start);
    if start < at {
        heap.free.insert(start, at);
    }
    if at + length < end {
        heap.free.insert(at + length, end);
    }
    heap.blocks.insert(at, length);
    drop(heap);
    let host: *mut u8 = std::ptr::with_exposed_provenance_mut(base + at);
    unsafe { host.write_bytes(0, length) };
    Some((host, DEVICE_BASE + u32::try_from(at).ok()?))
}

/// Gives the block at host address `address` back.
pub(crate) fn give_back(address: usize) {
    let base = BASE.load(Ordering::Acquire);
    if base == 0 || address < base {
        return;
    }
    let mut heap = books();
    let offset = address - base;
    let Some(length) = heap.blocks.remove(&offset) else {
        return;
    };
    let mut start = offset;
    let mut end = offset + length;
    if let Some((&before, &before_end)) = heap.free.range(..start).next_back()
        && before_end == start
    {
        heap.free.remove(&before);
        start = before;
    }
    if let Some(after_end) = heap.free.remove(&end) {
        end = after_end;
    }
    heap.free.insert(start, end);
}

/// The host address of `length` bytes at `device`, when audio memory holds
/// them all.
pub(crate) fn host(device: u32, length: usize) -> Option<*mut u8> {
    let base = BASE.load(Ordering::Acquire);
    let offset = usize::try_from(device.checked_sub(DEVICE_BASE)?).ok()?;
    (base != 0 && offset.checked_add(length)? <= COMMITTED.load(Ordering::Acquire))
        .then(|| std::ptr::with_exposed_provenance_mut(base + offset))
}

/// The host address of `length` bytes at `device`, when one block the game
/// was handed holds them all.
pub(crate) fn host_in_block(device: u32, length: usize) -> Option<*mut u8> {
    let offset = usize::try_from(device.checked_sub(DEVICE_BASE)?).ok()?;
    let end = offset.checked_add(length)?;
    let held = books()
        .blocks
        .range(..=offset)
        .next_back()
        .is_some_and(|(&start, &size)| end <= start + size);
    if held { host(device, length) } else { None }
}

/// The device address of host address `address`, when audio memory holds
/// it.
pub(crate) fn device(address: usize) -> Option<u32> {
    let base = BASE.load(Ordering::Acquire);
    let offset = address.checked_sub(base)?;
    (base != 0 && offset < COMMITTED.load(Ordering::Acquire))
        .then(|| u32::try_from(offset).ok())
        .flatten()
        .map(|offset| DEVICE_BASE + offset)
}

/// `ApuCreateHeap(cached bytes, non-cached bytes)`: makes the heap, with
/// both parts committed up front as the console reserves them.
pub(crate) extern "system" fn create(cached: u32, non_cached: u32) -> i32 {
    if cached == 0 {
        return E_INVALIDARG;
    }
    let mut heap = books();
    if heap.created {
        return ALREADY_CREATED;
    }
    let Some(base) = region(&mut heap) else {
        return E_OUTOFMEMORY;
    };
    let bytes = usize::try_from(u64::from(cached) + u64::from(non_cached)).unwrap_or(REGION);
    if !commit(base, bytes.min(REGION)) {
        return E_OUTOFMEMORY;
    }
    heap.created = true;
    tracing::debug!(target: "audio", cached, non_cached, "audio memory made");
    S_OK
}

/// `ApuAlloc(host address out, device address out, bytes, alignment,
/// flags)`.
///
/// # Safety
///
/// `out` is room for a pointer; `device` is null or room for a value.
pub(crate) unsafe extern "system" fn alloc(
    out: *mut *mut c_void,
    device: *mut u32,
    size: u32,
    alignment: u32,
    _flags: u32,
) -> i32 {
    if out.is_null() || size == 0 || alignment < 4 || !alignment.is_power_of_two() {
        return E_INVALIDARG;
    }
    let Some((host, address)) = take(size as usize, alignment as usize) else {
        return E_OUTOFMEMORY;
    };
    unsafe { out.write(host.cast()) };
    if !device.is_null() {
        unsafe { device.write(address) };
    }
    S_OK
}

/// `ApuFree(host address)`.
pub(crate) extern "system" fn free(address: *mut c_void) {
    give_back(address.expose_provenance());
}

/// `ApuMapVirtualAddress(host address)`: its device address, 0 outside
/// audio memory.
pub(crate) extern "system" fn device_address(address: *const c_void) -> u32 {
    device(address.expose_provenance()).unwrap_or(0)
}

/// `ApuMapApuAddress(device address)`: its host address, null outside
/// audio memory.
pub(crate) extern "system" fn host_address(device: u32) -> *mut c_void {
    host(device, 1).map_or(std::ptr::null_mut(), <*mut u8>::cast)
}

/// `ApuIsVirtualAddressValid(host address, alignment)`: whether the
/// hardware reaches it, at that alignment.
pub(crate) extern "system" fn is_valid(address: *const c_void, alignment: u32) -> i32 {
    let reached = device(address.expose_provenance());
    i32::from(reached.is_some_and(|device| alignment == 0 || device.is_multiple_of(alignment)))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use super::{BASE, DEVICE_BASE, device, give_back, host, host_in_block, take};

    /// Blocks are zeroed, aligned and reachable both ways, and hold only
    /// their own bytes; a freed block's space is handed out again.
    #[test]
    fn blocks() {
        let (first, address) = take(1000, 256).unwrap();
        assert!(address >= DEVICE_BASE && address.is_multiple_of(256));
        assert_eq!(host(address, 1000), Some(first));
        assert_eq!(device(first.addr()), Some(address));
        assert_eq!(unsafe { first.read() }, 0);
        assert_eq!(
            host_in_block(address + 8, 1000),
            Some(first.wrapping_add(8))
        );
        assert_eq!(host_in_block(address + 8, 1001), None);
        assert_eq!(host_in_block(0, 1), None);
        unsafe { first.write_bytes(0xAB, 1000) };
        give_back(first.addr());
        let (again, _) = take(1000, 256).unwrap();
        assert_eq!(unsafe { again.read() }, 0);
        give_back(again.addr());
        assert_eq!(host(0, 1), None);
        assert!((1 << 37..1 << 40).contains(&BASE.load(Ordering::Acquire)));
    }
}
