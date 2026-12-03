//! Loads, stores and atomic exchanges at addresses of memory no Rust
//! reference covers: Ravana's own views of the game's sections, where it
//! performs stores the game faulted on. Each takes a size of 1, 2, 4 or 8
//! bytes; the atomic ones need an address aligned to it.

use std::sync::atomic::{AtomicU8, AtomicU16, AtomicU32, AtomicU64, Ordering};

/// Whether `address` is aligned to `size` and `size` is 1, 2, 4 or 8.
pub fn aligned(address: usize, size: usize) -> bool {
    matches!(size, 1 | 2 | 4 | 8) && address.is_multiple_of(size)
}

/// The `size` bytes at `address`, read as one load when aligned and byte
/// by byte otherwise, zero-extended.
///
/// # Safety
///
/// `[address, address + size)` must be readable memory no Rust reference
/// covers mutably.
pub unsafe fn load(address: usize, size: usize) -> u64 {
    let pointer = std::ptr::with_exposed_provenance::<u8>(address);
    match size {
        1 => u64::from(unsafe { pointer.read_volatile() }),
        2 => u64::from(unsafe { pointer.cast::<u16>().read_unaligned() }),
        4 => u64::from(unsafe { pointer.cast::<u32>().read_unaligned() }),
        _ => unsafe { pointer.cast::<u64>().read_unaligned() },
    }
}

/// Stores the low `size` bytes of `value` at `address`: one store when
/// aligned, byte by byte otherwise.
///
/// # Safety
///
/// `[address, address + size)` must be writable memory no Rust reference
/// covers.
pub unsafe fn store(address: usize, size: usize, value: u64) {
    let pointer = std::ptr::with_exposed_provenance_mut::<u8>(address);
    if aligned(address, size) {
        match size {
            1 => unsafe { pointer.write_volatile(value.to_le_bytes()[0]) },
            2 => unsafe {
                pointer
                    .cast::<u16>()
                    .write_unaligned(u16::try_from(value & 0xFFFF).unwrap_or(0));
            },
            4 => unsafe {
                pointer
                    .cast::<u32>()
                    .write_unaligned(u32::try_from(value & 0xFFFF_FFFF).unwrap_or(0));
            },
            _ => unsafe { pointer.cast::<u64>().write_unaligned(value) },
        }
        return;
    }
    for (offset, byte) in value.to_le_bytes().iter().take(size).enumerate() {
        unsafe { pointer.wrapping_add(offset).write_volatile(*byte) };
    }
}

/// Atomically puts the low `size` bytes of `value` at `address` and
/// returns what was there; `None` when the address is not aligned.
///
/// # Safety
///
/// `[address, address + size)` must be writable memory no Rust reference
/// covers.
pub unsafe fn swap(address: usize, size: usize, value: u64) -> Option<u64> {
    if !aligned(address, size) {
        return None;
    }
    let pointer = std::ptr::with_exposed_provenance_mut::<u8>(address);
    let order = Ordering::SeqCst;
    Some(match size {
        1 => u64::from(unsafe { AtomicU8::from_ptr(pointer) }.swap(value.to_le_bytes()[0], order)),
        2 => {
            let atomic = unsafe { AtomicU16::from_ptr(pointer.cast()) };
            u64::from(atomic.swap(u16::try_from(value & 0xFFFF).unwrap_or(0), order))
        }
        4 => {
            let atomic = unsafe { AtomicU32::from_ptr(pointer.cast()) };
            u64::from(atomic.swap(u32::try_from(value & 0xFFFF_FFFF).unwrap_or(0), order))
        }
        _ => unsafe { AtomicU64::from_ptr(pointer.cast()) }.swap(value, order),
    })
}

/// Atomically puts the low `size` bytes of `new` at `address` when what
/// is there equals `expected`; returns what was there either way; `None`
/// when the address is not aligned.
///
/// # Safety
///
/// `[address, address + size)` must be writable memory no Rust reference
/// covers.
pub unsafe fn compare_swap(address: usize, size: usize, expected: u64, new: u64) -> Option<u64> {
    if !aligned(address, size) {
        return None;
    }
    let pointer = std::ptr::with_exposed_provenance_mut::<u8>(address);
    let order = Ordering::SeqCst;
    let narrow = |value: u64, bits: u64| value & bits;
    Some(match size {
        1 => {
            let atomic = unsafe { AtomicU8::from_ptr(pointer) };
            let found = atomic.compare_exchange(
                expected.to_le_bytes()[0],
                new.to_le_bytes()[0],
                order,
                order,
            );
            u64::from(found.unwrap_or_else(|old| old))
        }
        2 => {
            let atomic = unsafe { AtomicU16::from_ptr(pointer.cast()) };
            let found = atomic.compare_exchange(
                u16::try_from(narrow(expected, 0xFFFF)).unwrap_or(0),
                u16::try_from(narrow(new, 0xFFFF)).unwrap_or(0),
                order,
                order,
            );
            u64::from(found.unwrap_or_else(|old| old))
        }
        4 => {
            let atomic = unsafe { AtomicU32::from_ptr(pointer.cast()) };
            let found = atomic.compare_exchange(
                u32::try_from(narrow(expected, 0xFFFF_FFFF)).unwrap_or(0),
                u32::try_from(narrow(new, 0xFFFF_FFFF)).unwrap_or(0),
                order,
                order,
            );
            u64::from(found.unwrap_or_else(|old| old))
        }
        _ => {
            let atomic = unsafe { AtomicU64::from_ptr(pointer.cast()) };
            atomic
                .compare_exchange(expected, new, order, order)
                .unwrap_or_else(|old| old)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::{aligned, compare_swap, load, store, swap};

    /// The mask of `size` bytes.
    fn mask(size: usize) -> u64 {
        if size >= 8 {
            u64::MAX
        } else {
            (1 << (size * 8)) - 1
        }
    }

    /// Loads, stores and exchanges see each other at every size, aligned
    /// or not, and atomics refuse addresses that are not aligned.
    #[test]
    fn operations_at_addresses() {
        let mut memory = [0_u8; 32];
        let base = memory.as_mut_ptr().addr();
        for size in [1, 2, 4, 8] {
            for offset in [0, 1, 8] {
                let at = base + offset;
                let value = 0x0102_0304_0506_0708_u64 & mask(size);
                unsafe { store(at, size, value) };
                assert_eq!(unsafe { load(at, size) }, value);
                if aligned(at, size) {
                    assert_eq!(unsafe { swap(at, size, 5) }, Some(value));
                    assert_eq!(unsafe { compare_swap(at, size, 4, 9) }, Some(5));
                    assert_eq!(unsafe { compare_swap(at, size, 5, 9) }, Some(5));
                    assert_eq!(unsafe { load(at, size) }, 9);
                } else {
                    assert_eq!(unsafe { swap(at, size, 5) }, None);
                    assert_eq!(unsafe { compare_swap(at, size, 4, 9) }, None);
                }
            }
        }
        assert_eq!(memory[31], 0);
    }
}
