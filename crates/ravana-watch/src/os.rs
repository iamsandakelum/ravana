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
