//! The game's general allocator. `XMemAlloc` and `XMemFree` go through the
//! routines the game exports as `__XMemAllocationHooks__`, for its own
//! calls and its middleware's; the `Default` pair is the system allocator
//! behind them. Graphics memory types and 32-bit blocks are game graphics
//! memory, placed as `XMemVirtualAlloc` places it; the cacheable heap type
//! comes from the host heap.

use std::alloc::Layout;
use std::collections::BTreeMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use ravana_sys::vm;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::core::s;

use super::classes::Class;
use super::{budget, graphics, region};

/// Shift of the alignment field of allocation attributes, a log2.
const ALIGNMENT_SHIFT: u64 = 24;

/// Mask of the alignment field.
const ALIGNMENT_MASK: u64 = 0x1f;

/// The smallest alignment handed out, as a log2: 16 bytes, which leaves
/// room for the block header.
const MIN_ALIGNMENT_LOG2: u64 = 4;

/// Attribute bit: the block must lie below 4 GiB.
const ADDRESS_32BIT: u64 = 1 << 33;

/// Shift of the memory type field (4 bits); type 0 is the cacheable heap,
/// every other type graphics or physical memory.
const MEMORY_TYPE_SHIFT: u64 = 29;

/// The memory type of write-combined graphics memory.
const WRITE_COMBINED_TYPE: u64 = 1;

/// Shift of the page size field (2 bits).
const PAGE_SIZE_SHIFT: u64 = 14;

/// The page size field's value for 2 MiB pages.
const PAGE_SIZE_2M: u64 = 2;

/// XMem flag: below 4 GiB, for [`region::placement`].
const XMEM_32BIT: u64 = 0x4;

/// The bytes kept just below every block for its layout.
const HEADER: usize = 2 * size_of::<usize>();

/// `MEM_COMMIT | MEM_RESERVE`.
const COMMIT_RESERVE: u32 = 0x3000;

/// `MEM_RELEASE`.
const MEM_RELEASE: u32 = 0x8000;

/// `PAGE_READWRITE`.
const PAGE_READWRITE: u32 = 0x04;

/// The allocation granularity of the host.
const GRANULARITY: usize = 0x1_0000;

/// The hysteresis the game set per memory type and heap size.
static HYSTERESIS: Mutex<BTreeMap<(u32, bool), usize>> = Mutex::new(BTreeMap::new());

/// The game's allocation routine.
type AllocRoutine = unsafe extern "system" fn(usize, u64) -> *mut c_void;

/// The game's free routine.
type FreeRoutine = unsafe extern "system" fn(*mut c_void, u64);

/// Where the game's hooks are, or 0 when it exports none.
static HOOKS: OnceLock<usize> = OnceLock::new();

/// Bytes handed out by [`alloc_default`] and not yet freed.
static IN_USE: AtomicUsize = AtomicUsize::new(0);

/// `XMemAlloc`: the game's allocation hook when it has one, else
/// [`alloc_default`].
///
/// # Safety
///
/// Called by the game or its middleware.
pub(crate) unsafe extern "system" fn alloc(size: usize, attributes: u64) -> *mut c_void {
    match hook(0) {
        Some(address) => {
            let routine = unsafe { std::mem::transmute::<usize, AllocRoutine>(address) };
            unsafe { routine(size, attributes) }
        }
        None => unsafe { alloc_default(size, attributes) },
    }
}

/// `XMemFree`: the game's free hook when it has one, else [`free_default`].
///
/// # Safety
///
/// `address` came from [`alloc`] with the same attributes, or is null.
pub(crate) unsafe extern "system" fn free(address: *mut c_void, attributes: u64) {
    match hook(1) {
        Some(hook) => {
            let routine = unsafe { std::mem::transmute::<usize, FreeRoutine>(hook) };
            unsafe { routine(address, attributes) };
        }
        None => unsafe { free_default(address, attributes) },
    }
}

/// `XMemAllocDefault`: graphics memory for graphics memory types and
/// 32-bit blocks, else blocks of the host heap aligned as the attributes
/// ask. Returns null when there is no memory.
///
/// # Safety
///
/// Called by the game or its middleware.
pub(crate) unsafe extern "system" fn alloc_default(size: usize, attributes: u64) -> *mut c_void {
    let alignment = alignment(attributes);
    if graphics(attributes) {
        return graphics_block(size, attributes, alignment) as *mut c_void;
    }
    let Some(layout) = size
        .checked_add(alignment)
        .and_then(|total| Layout::from_size_align(total, alignment).ok())
    else {
        return std::ptr::null_mut();
    };
    let block = unsafe { std::alloc::alloc(layout) };
    if block.is_null() {
        tracing::warn!(target: "xmem", size, "the host heap is out of memory");
        return std::ptr::null_mut();
    }
    let user = block.wrapping_add(alignment);
    #[expect(
        clippy::cast_ptr_alignment,
        reason = "blocks are aligned to 16 bytes or more"
    )]
    let header = user.wrapping_sub(HEADER).cast::<[usize; 2]>();
    unsafe { header.write([layout.size(), alignment]) };
    IN_USE.fetch_add(layout.size(), Ordering::Relaxed);
    user.cast()
}

/// `XMemFreeDefault`: frees what [`alloc_default`] handed out.
///
/// # Safety
///
/// `address` came from [`alloc_default`] with the same attributes, or is
/// null.
pub(crate) unsafe extern "system" fn free_default(address: *mut c_void, attributes: u64) {
    if address.is_null() {
        return;
    }
    if graphics(attributes) {
        if graphics::free(address.addr(), 0, MEM_RELEASE).is_some() {
            return;
        }
        let bytes = region::committed_in_allocation(address.addr());
        if unsafe { vm::free(address.addr(), 0, MEM_RELEASE) }.is_ok() {
            budget::decommitted(bytes);
        }
        return;
    }
    let user = address.cast::<u8>();
    #[expect(
        clippy::cast_ptr_alignment,
        reason = "blocks are aligned to 16 bytes or more"
    )]
    let header = user.wrapping_sub(HEADER).cast::<[usize; 2]>();
    let [size, alignment] = unsafe { header.read() };
    let block = user.wrapping_sub(alignment);
    let layout = unsafe { Layout::from_size_align_unchecked(size, alignment) };
    IN_USE.fetch_sub(size, Ordering::Relaxed);
    unsafe { std::alloc::dealloc(block, layout) };
}

/// `XMemGetAllocationHysteresis`: what the game set for the memory type and
/// heap size, 0 until it sets something.
pub(crate) extern "system" fn hysteresis(kind: u32, large: i32) -> usize {
    HYSTERESIS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&(kind, large != 0))
        .copied()
        .unwrap_or(0)
}

/// `XMemSetAllocationHysteresis`: remembered for the game to read back.
pub(crate) extern "system" fn set_hysteresis(kind: u32, large: i32, size: usize) -> i32 {
    HYSTERESIS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert((kind, large != 0), size);
    crate::TRUE
}

/// Whether `attributes` ask for graphics memory: a graphics or physical
/// memory type, or a 32-bit address.
fn graphics(attributes: u64) -> bool {
    (attributes >> MEMORY_TYPE_SHIFT) & 0xF != 0 || attributes & ADDRESS_32BIT != 0
}

/// A committed block of game graphics memory placed as `XMemVirtualAlloc`
/// places it, in 2 MiB pages when asked, as a view of a section the GPU
/// opens; private pages when there is no section for it. Returns its
/// address, or 0.
fn graphics_block(size: usize, attributes: u64, alignment: usize) -> usize {
    let large_pages = (attributes >> PAGE_SIZE_SHIFT) & 0x3 == PAGE_SIZE_2M;
    let alignment = if large_pages {
        alignment.max(region::TWO_MIB)
    } else if alignment > GRANULARITY {
        alignment
    } else {
        0
    };
    let flags = region::GRAPHICS
        | if attributes & ADDRESS_32BIT != 0 {
            XMEM_32BIT
        } else {
            0
        };
    let placement = region::placement(flags, alignment);
    let class = Class::ShaderWritable {
        write_combined: (attributes >> MEMORY_TYPE_SHIFT) & 0xF == WRITE_COMBINED_TYPE,
    };
    if let Some(address) = graphics::block(size, placement, class) {
        return address;
    }
    match vm::allocate(None, size.max(1), COMMIT_RESERVE, PAGE_READWRITE, placement) {
        Ok(address) => {
            budget::committed(region::committed_in_allocation(address));
            address
        }
        Err(error) => {
            tracing::warn!(target: "xmem", size, %error, "no graphics memory for a block");
            0
        }
    }
}

/// Bytes the default allocator has handed out and not taken back.
pub(crate) fn in_use() -> usize {
    IN_USE.load(Ordering::Relaxed)
}

/// The alignment allocation `attributes` ask for, at least 16 bytes.
fn alignment(attributes: u64) -> usize {
    let log2 = ((attributes >> ALIGNMENT_SHIFT) & ALIGNMENT_MASK).max(MIN_ALIGNMENT_LOG2);
    1 << log2
}

/// The game's allocation hook (`which` 0) or free hook (1), when it set one.
fn hook(which: usize) -> Option<usize> {
    let hooks = *HOOKS.get_or_init(find_hooks);
    if hooks == 0 {
        return None;
    }
    let slot = (hooks + which * size_of::<usize>()) as *const usize;
    let routine = unsafe { slot.read_volatile() };
    (routine != 0).then_some(routine)
}

/// Looks the game's `__XMemAllocationHooks__` export up in the main
/// executable. Returns its address, or 0.
fn find_hooks() -> usize {
    let Ok(module) = (unsafe { GetModuleHandleW(None) }) else {
        return 0;
    };
    let found = unsafe { GetProcAddress(module, s!("__XMemAllocationHooks__")) };
    let address = found.map_or(0, |export| export as usize);
    tracing::debug!(target: "xmem", found = address != 0, "the game's allocation hooks");
    address
}

#[cfg(test)]
mod tests {
    use super::{
        ADDRESS_32BIT, ALIGNMENT_SHIFT, alignment, alloc_default, free_default, hysteresis, in_use,
        set_hysteresis,
    };

    /// The alignment field is a log2 with a 16-byte floor.
    #[test]
    fn alignment_field() {
        assert_eq!(alignment(0), 16);
        assert_eq!(alignment(0xc << ALIGNMENT_SHIFT), 4096);
        assert_eq!(alignment(0x10 << ALIGNMENT_SHIFT), 64 * 1024);
    }

    /// Blocks honour their alignment, can be written, and are given back.
    #[test]
    fn blocks_are_aligned_and_freed() {
        for field in [0_u64, 4, 0xc, 0x10] {
            let attributes = field << ALIGNMENT_SHIFT;
            let block = unsafe { alloc_default(100, attributes) };
            assert!(!block.is_null());
            assert_eq!(block.addr() % alignment(attributes), 0);
            unsafe { block.cast::<u8>().write_bytes(0xAB, 100) };
            unsafe { free_default(block, attributes) };
        }
        let low = unsafe { alloc_default(4096, ADDRESS_32BIT) };
        assert!(!low.is_null() && low.addr() < 1 << 32);
        unsafe { free_default(low, ADDRESS_32BIT) };
        let graphics = 1 << 29;
        let block = unsafe { alloc_default(100_000, graphics) };
        assert!((1_usize << 32..1 << 37).contains(&block.addr()));
        unsafe { free_default(block, graphics) };
        let _ = in_use();
    }

    /// Hysteresis reads back what was set, per type and size.
    #[test]
    fn hysteresis_round_trip() {
        assert_eq!(hysteresis(3, 1), 0);
        assert_eq!(set_hysteresis(3, 1, 4 << 20), 1);
        assert_eq!(hysteresis(3, 1), 4 << 20);
        assert_eq!(hysteresis(3, 0), 0);
    }
}
