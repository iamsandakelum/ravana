//! The console's general allocator. The game exports two words of its
//! own, its allocation and free routines, and while they are set every
//! `XMemAlloc` and `XMemFree` goes through them, its middleware's
//! included; the GPU side gets these two functions as its resource
//! allocator, so resource memory honours them too. Otherwise blocks come
//! from Ravana's own allocator, as the spec's do, at the alignment the
//! attributes ask for, with four words before the game's pointer that
//! give the block back, or for a 32-bit address from console virtual
//! memory. A block Ravana's allocator refuses is asked again after Ravana
//! gives memory back ([`super::again`]).

use std::alloc::Layout;
use std::ffi::c_void;
use std::sync::OnceLock;

use super::again::{self, NOT_ENOUGH_MEMORY};
use super::refused::Commit;
use super::virt::{self, ADDRESS_32, MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE};
use crate::process::record;

/// The attribute bit asking for a 32-bit address.
const ATTRIBUTE_32: u64 = 1 << 33;

/// The XMem flags of a 32-bit block: memory both processors reach, at a
/// 32-bit address.
const FLAGS_32: u64 = 3 | ADDRESS_32;

/// The game's export holding its two allocator words.
const HOOKS_EXPORT: &str = "__XMemAllocationHooks__";

/// The four words below a default block's pointer: the start of the block
/// Ravana's allocator gave, its bytes and its alignment, and the three
/// turned by [`VOUCH`], so a pointer the words do not vouch for is never
/// given back.
const HEADER: usize = 4 * size_of::<usize>();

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
/// console memory below 4 GiB. Else the block comes from Ravana's own
/// allocator, aligned as the attributes ask and at least to the header,
/// with the game's pointer that far into it and four words before the
/// pointer: the block's start, bytes and alignment, and their vouch; a
/// refused block is asked again after Ravana gives memory back.
///
/// # Safety
///
/// The game's arguments to `XMemAllocDefault`.
pub unsafe extern "system" fn alloc_default(size: usize, attributes: u64) -> *mut c_void {
    unsafe { default_block(size, attributes, false) }
}

/// [`alloc_default`] with the block's bytes zeroed: Ravana's allocator
/// hands over memory zeroed, which for a large block leaves its pages
/// untouched until used, as a 32-bit block's are anyway.
///
/// # Safety
///
/// The arguments of `XMemAllocDefault`.
pub unsafe extern "system" fn alloc_default_zeroed(size: usize, attributes: u64) -> *mut c_void {
    unsafe { default_block(size, attributes, true) }
}

/// A default block of `size` bytes as `attributes` ask, its bytes zeroed
/// when `zeroed`; null when refused.
///
/// # Safety
///
/// The arguments of `XMemAllocDefault`.
unsafe fn default_block(size: usize, attributes: u64, zeroed: bool) -> *mut c_void {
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
    let offset = alignment(attributes).max(HEADER);
    let Some(layout) = size
        .checked_add(offset)
        .and_then(|total| Layout::from_size_align(total, offset).ok())
    else {
        return std::ptr::null_mut();
    };
    let asked = again::asked(
        Commit::Block,
        layout.size(),
        |code: &u32| *code,
        || {
            let block = if zeroed {
                unsafe { std::alloc::alloc_zeroed(layout) }
            } else {
                unsafe { std::alloc::alloc(layout) }
            };
            if block.is_null() {
                Err(NOT_ENOUGH_MEMORY)
            } else {
                Ok(block)
            }
        },
    );
    let Ok(block) = asked else {
        tracing::warn!(target: "xmem", size, alignment = offset, "Ravana's allocator refused a block");
        return std::ptr::null_mut();
    };
    let start = block.expose_provenance();
    let words = [
        start,
        layout.size(),
        layout.align(),
        start ^ layout.size() ^ layout.align() ^ VOUCH,
    ];
    let at = block.wrapping_add(offset);
    let below = at.wrapping_sub(HEADER);
    unsafe { below.copy_from_nonoverlapping(words.as_ptr().cast::<u8>(), HEADER) };
    at.cast()
}

/// `XMemFreeDefault(address, attributes)`: a default block whose words
/// vouch for it goes back to Ravana's allocator, whatever the attributes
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
    if let Some((start, layout)) = vouched_block(address.addr()) {
        let block = std::ptr::with_exposed_provenance_mut::<u8>(start);
        unsafe { std::alloc::dealloc(block, layout) };
        return;
    }
    if !virt::release(address) {
        tracing::warn!(target: "xmem", address = format_args!("{:#x}", address.addr()), "freed a block with broken words");
    }
}

/// The start of the default block holding the game's pointer `address`,
/// when the words below it vouch for it, for the tests.
#[cfg(test)]
pub(crate) fn vouched(address: usize) -> Option<usize> {
    vouched_block(address).map(|(start, _)| start)
}

/// The start and layout of the default block holding the game's pointer
/// `address`, when the four words below it, read without faulting, vouch
/// for a start before them within the room an alignment takes and for a
/// layout that holds the pointer.
fn vouched_block(address: usize) -> Option<(usize, Layout)> {
    let below = address.checked_sub(HEADER)?;
    let mut bytes = [0_u8; HEADER];
    if !ravana_sys::safe::read(below, &mut bytes) {
        return None;
    }
    let word = |index: usize| {
        let at = index * size_of::<usize>();
        bytes[at..at + size_of::<usize>()]
            .try_into()
            .ok()
            .map(usize::from_le_bytes)
    };
    let (start, size, align, vouch) = (word(0)?, word(1)?, word(2)?, word(3)?);
    let sound = vouch == start ^ size ^ align ^ VOUCH
        && start <= below
        && below - start < MOST_ALIGNMENT
        && address - start <= size;
    let layout = Layout::from_size_align(size, align).ok()?;
    sound.then_some((start, layout))
}
