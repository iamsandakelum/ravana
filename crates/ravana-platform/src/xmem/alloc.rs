//! The console's general allocator. The game exports two words of its
//! own, its allocation and free routines, and while they are set every
//! `XMemAlloc` and `XMemFree` goes through them, its middleware's
//! included; the GPU side gets these two functions as its resource
//! allocator, so resource memory honours them too. Otherwise blocks come
//! from the process heap at the alignment the attributes ask for, or for
//! a 32-bit address from console virtual memory.

use std::alloc::Layout;
use std::ffi::c_void;
use std::sync::OnceLock;

use super::virt::{self, ADDRESS_32, MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE};
use crate::process::record;

/// The attribute bit asking for a 32-bit address.
const ATTRIBUTE_32: u64 = 1 << 33;

/// The XMem flags of a 32-bit block: memory both processors reach, at a
/// 32-bit address.
const FLAGS_32: u64 = 3 | ADDRESS_32;

/// The game's export holding its two allocator words.
const HOOKS_EXPORT: &str = "__XMemAllocationHooks__";

/// The two words below a heap block's pointer: its size and alignment.
const HEADER: usize = 2 * size_of::<usize>();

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
/// with room for the alignment before the game's pointer, and the two
/// words just below the pointer hold the block's size and alignment.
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
    let Some(layout) = size
        .checked_add(alignment)
        .and_then(|total| Layout::from_size_align(total, alignment).ok())
    else {
        return std::ptr::null_mut();
    };
    let block = unsafe { std::alloc::alloc(layout) };
    if block.is_null() {
        tracing::warn!(target: "xmem", size, alignment, "the process heap refused a block");
        return std::ptr::null_mut();
    }
    let pointer = block.wrapping_add(alignment);
    let words = [layout.size(), alignment];
    let below = pointer.wrapping_sub(HEADER);
    unsafe { below.copy_from_nonoverlapping(words.as_ptr().cast::<u8>(), HEADER) };
    pointer.cast()
}

/// `XMemFreeDefault(address, attributes)`: a 32-bit block is released
/// whole; any other gives its block back to the heap by the two words
/// below the pointer. Null does nothing.
///
/// # Safety
///
/// `address` must be null or a block [`alloc_default`] gave with the same
/// attributes.
pub unsafe extern "system" fn free_default(address: *mut c_void, attributes: u64) {
    if address.is_null() {
        return;
    }
    if attributes & ATTRIBUTE_32 != 0 {
        virt::release(address);
        return;
    }
    let mut words = [0_usize; 2];
    let below = address.cast::<u8>().wrapping_sub(HEADER);
    unsafe { below.copy_to_nonoverlapping(words.as_mut_ptr().cast::<u8>(), HEADER) };
    let [total, alignment] = words;
    let Ok(layout) = Layout::from_size_align(total, alignment) else {
        tracing::warn!(target: "xmem", address = format_args!("{:#x}", address.addr()), "freed a block with broken words");
        return;
    };
    let block = address.cast::<u8>().wrapping_sub(alignment);
    unsafe { std::alloc::dealloc(block, layout) };
}
