//! Protection changes of the game's memory: the one place this crate asks
//! Windows to change what a page allows.

/// `PAGE_READONLY`.
pub(crate) const READ_ONLY: u32 = 0x02;

/// `PAGE_READWRITE`.
pub(crate) const READ_WRITE: u32 = 0x04;

/// Gives `[address, address + size)` the protection `protection` and
/// returns the protection its first page had, or `None` when Windows
/// refused. Only ever called on the game's memory, which no Rust
/// reference covers and whose users expect protection changes: the
/// guards' whole purpose.
pub(crate) fn protect(address: usize, size: usize, protection: u32) -> Option<u32> {
    unsafe { ravana_sys::vm::protect(address, size, protection) }.ok()
}

/// Whether `old` is a protection the guards may toggle: read-only or
/// read-write. Any other is not ours to change and is put back.
pub(crate) fn ours(old: u32) -> bool {
    old == READ_ONLY || old == READ_WRITE
}

/// The `size` bytes at `own`, an address in Ravana's own view of a
/// section, which no Rust reference covers and whose page is committed
/// while the guarded block it shows is read-only.
pub(crate) fn own_load(own: usize, size: usize) -> u64 {
    unsafe { ravana_sys::raw::load(own, size) }
}

/// Stores the low `size` bytes of `value` at `own`, as [`own_load`] reads.
pub(crate) fn own_store(own: usize, size: usize, value: u64) {
    unsafe { ravana_sys::raw::store(own, size, value) }
}

/// Atomically exchanges `size` bytes at `own` for `value`, as
/// [`own_load`] reads; `None` when `own` is not aligned to `size`.
pub(crate) fn own_swap(own: usize, size: usize, value: u64) -> Option<u64> {
    unsafe { ravana_sys::raw::swap(own, size, value) }
}

/// Atomically puts `new` at `own` where it holds `expected`, as
/// [`own_load`] reads; what was there, or `None` when `own` is not
/// aligned to `size`.
pub(crate) fn own_compare_swap(own: usize, size: usize, expected: u64, new: u64) -> Option<u64> {
    unsafe { ravana_sys::raw::compare_swap(own, size, expected, new) }
}
