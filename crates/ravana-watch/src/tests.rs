//! Helpers the tests of every module share: one lock that keeps tests of
//! the process-wide tracking state from running at once, the game's kinds
//! of memory, and its plain loads and stores.

use std::sync::{Mutex, MutexGuard, PoisonError};

use ravana_sys::vm::{self, Placement};

use crate::quiet::BLOCK;

/// Held by each test that touches the process-wide tracking state.
static SERIAL: Mutex<()> = Mutex::new(());

/// Keeps other tracking tests out until dropped.
pub(crate) fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Where the tests place the game's memory: above 4 GiB, as the platform
/// does.
pub(crate) const HIGH: Placement = Placement {
    lowest: 1 << 32,
    highest: (1 << 40) - 1,
    alignment: 0,
    top_down: false,
};

/// Stores `value` at `address` as the game would: one plain store, which
/// faults into the handler where the block is guarded. Only ever given
/// addresses of memory a test made for the game.
pub(crate) fn poke(address: usize, value: u8) {
    let pointer = std::ptr::with_exposed_provenance_mut::<u8>(address);
    unsafe { pointer.write_volatile(value) }
}

/// Write-watched private memory of whole blocks, freed on drop.
pub(crate) struct Watched {
    /// The first byte.
    pub(crate) base: usize,
}

impl Watched {
    /// Commits `blocks` blocks with write watch, the watch then emptied.
    pub(crate) fn new(blocks: usize) -> Self {
        let kind = 0x3000 | vm::WRITE_WATCH;
        let base = vm::allocate(None, blocks * BLOCK, kind, 0x04, HIGH).unwrap();
        let mut answer = vec![0; blocks * 16];
        vm::written_pages(base, blocks * BLOCK, &mut answer).unwrap();
        Self { base }
    }

    /// The address of block `block`, plus `offset`.
    pub(crate) fn at(&self, block: usize, offset: usize) -> usize {
        self.base + block * BLOCK + offset
    }
}

impl Drop for Watched {
    /// Frees the memory.
    fn drop(&mut self) {
        let _ = unsafe { vm::free(self.base, 0, 0x8000) };
    }
}
