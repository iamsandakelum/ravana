//! The console's general allocator. The game exports two words of its
//! own, its allocation and free routines, and while they are set every
//! `XMemAlloc` and `XMemFree` goes through them, its middleware's
//! included; the GPU side gets these two functions as its resource
//! allocator, so resource memory honours them too. Otherwise blocks come
//! from the process heap at the alignment the attributes ask for, or for
//! a 32-bit address from console virtual memory. The process heap is the
//! title's own; Ravana's Rust code allocates elsewhere, spec 02 3.10.

use std::ffi::c_void;
use std::sync::OnceLock;

use windows::Win32::System::Memory::{GetProcessHeap, HEAP_FLAGS, HeapAlloc, HeapFree};

use super::virt::{self, ADDRESS_32, MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE};
use crate::process::record;

/// The attribute bit asking for a 32-bit address.
const ATTRIBUTE_32: u64 = 1 << 33;

/// The XMem flags of a 32-bit block: memory both processors reach, at a
/// 32-bit address.
const FLAGS_32: u64 = 3 | ADDRESS_32;

/// The game's export holding its two allocator words.
const HOOKS_EXPORT: &str = "__XMemAllocationHooks__";

/// The two words below a heap block's pointer: the start of the block the
/// process heap gave, and that start turned by [`VOUCH`], so a pointer the
/// words do not vouch for is never given back to the heap.
const HEADER: usize = 2 * size_of::<usize>();

/// What turns a block's start into the second word below its pointer.
const VOUCH: usize = 0x9E37_79B9_7F4A_7C15;

/// The most an alignment the attributes name can take: 2 to the power of
/// 31.
const MOST_ALIGNMENT: usize = 1 << 31;

/// The smallest alignment, as a power of two: 16 bytes.
const LEAST_ALIGNMENT: u64 = 4;

/// The address of the game's two allocator words, 0 when it has none;
/// looked up once its main image is known.
static HOOKS: OnceLock<usize> = OnceLock::new();

/// The address of the game's two allocator words, or 0: none yet while
/// the main image is unknown, when the lookup is tried again next time.
fn hooks() -> usize {
    if let Some(&address) = HOOKS.get() {
        return address;
    }
    let base = record::main_image();
    if base == 0 {
        return 0;
    }
    *HOOKS.get_or_init(|| ravana_sys::library::procedure(base, HOOKS_EXPORT).unwrap_or(0))
}

/// The game's routine in allocator word `index`, read afresh; 0 for none.
fn hook(index: usize) -> usize {
    let words = hooks();
    if words == 0 {
        return 0;
    }
    let word: *const usize = std::ptr::with_exposed_provenance(words + index * 8);
    unsafe { word.read_volatile() }
}

/// `XMemAlloc(size, attributes)`: the game's allocation routine when it
/// set one, else [`alloc_default`].
///
/// # Safety
///
/// The game's arguments to `XMemAlloc`.
pub unsafe extern "system" fn alloc(size: usize, attributes: u64) -> *mut c_void {
    let routine = hook(0);
    if routine == 0 {
        return unsafe { alloc_default(size, attributes) };
    }
    let routine = unsafe {
        std::mem::transmute::<usize, unsafe extern "system" fn(usize, u64) -> *mut c_void>(routine)
    };
    unsafe { routine(size, attributes) }
}

/// `XMemFree(address, attributes)`: the game's free routine when it set
/// one, else [`free_default`].
///
/// # Safety
///
/// The game's arguments to `XMemFree`.
pub unsafe extern "system" fn free(address: *mut c_void, attributes: u64) {
    let routine = hook(1);
    if routine == 0 {
        unsafe { free_default(address, attributes) };
        return;
    }
    let routine = unsafe {
        std::mem::transmute::<usize, unsafe extern "system" fn(*mut c_void, u64)>(routine)
    };
    unsafe { routine(address, attributes) };
}

/// The alignment attributes ask for: 2 to the power of bits 24 to 28, at
/// least 16 bytes.
pub fn alignment(attributes: u64) -> usize {
    1 << ((attributes >> 24) & 0x1F).max(LEAST_ALIGNMENT)
}

/// `XMemAllocDefault(size, attributes)`. A 32-bit block is committed
/// console memory below 4 GiB. Else the block comes from the process heap
/// with room for the alignment and two words before the game's pointer,
/// which hold the block's start and its vouch.
///
/// # Safety
///
/// The game's arguments to `XMemAllocDefault`.
pub unsafe extern "system" fn alloc_default(size: usize, attributes: u64) -> *mut c_void {
    if attributes & ATTRIBUTE_32 != 0 {
        return unsafe {
            virt::virtual_alloc(
                std::ptr::null_mut(),
                size,
                MEM_RESERVE | MEM_COMMIT,
                FLAGS_32,
                PAGE_READWRITE,
            )
        };
    }
    let alignment = alignment(attributes);
    let Some(total) = size
        .checked_add(alignment)
        .and_then(|total| total.checked_add(HEADER))
    else {
        return std::ptr::null_mut();
    };
    let block = unsafe { GetProcessHeap() }.map_or(std::ptr::null_mut(), |heap| unsafe {
        HeapAlloc(heap, HEAP_FLAGS(0), total)
    });
    if block.is_null() {
        tracing::warn!(target: "xmem", size, alignment, "the process heap refused a block");
        return std::ptr::null_mut();
    }
    let start = block.addr();
    let pointer = (start + HEADER).next_multiple_of(alignment);
    let words = [start, start ^ VOUCH];
    let at = block.cast::<u8>().wrapping_add(pointer - start);
    let below = at.wrapping_sub(HEADER);
    unsafe { below.copy_from_nonoverlapping(words.as_ptr().cast::<u8>(), HEADER) };
    at.cast()
}

/// `XMemFreeDefault(address, attributes)`: a block of the process heap
/// whose words vouch for it goes back to the heap, whatever the attributes
/// name, its alignment or a 32-bit address among them; else a 32-bit block
/// is released whole, and anything else is kept and told. Null does
/// nothing.
///
/// # Safety
///
/// `address` is null or a block [`alloc_default`] gave.
pub unsafe extern "system" fn free_default(address: *mut c_void, _attributes: u64) {
    if address.is_null() {
        return;
    }
    if let Some(start) = vouched(address.addr()) {
        let given = std::ptr::with_exposed_provenance::<c_void>(start);
        let freed = unsafe { GetProcessHeap() }
            .and_then(|heap| unsafe { HeapFree(heap, HEAP_FLAGS(0), Some(given)) });
        if freed.is_err() {
            tracing::warn!(target: "xmem", address = format_args!("{:#x}", address.addr()), "the process heap refused a block back");
        }
        return;
    }
    if !virt::release(address) {
        tracing::warn!(target: "xmem", address = format_args!("{:#x}", address.addr()), "freed a block with broken words");
    }
}

/// The start of the process heap block holding the game's pointer
/// `address`, when the two words below it, read without faulting, vouch
/// for a start before them within the room an alignment takes.
pub(crate) fn vouched(address: usize) -> Option<usize> {
    let below = address.checked_sub(HEADER)?;
    let mut bytes = [0_u8; HEADER];
    if !ravana_sys::safe::read(below, &mut bytes) {
        return None;
    }
    let start = usize::from_le_bytes(bytes[..HEADER / 2].try_into().ok()?);
    let vouch = usize::from_le_bytes(bytes[HEADER / 2..].try_into().ok()?);
    (vouch == start ^ VOUCH && start <= below && below - start < MOST_ALIGNMENT).then_some(start)
}
