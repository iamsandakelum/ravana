//! Memory that graphics objects own and the game reaches at one address
//! from the CPU and the GPU. Committed resources and heaps take theirs from
//! the game's own allocator, as the console's runtime does, since the game
//! hooks that allocator to place some of them itself; everything else, and
//! everything when no allocator is named, is host pages placed below the
//! graphics layer's reach.

use std::ffi::c_void;
use std::sync::OnceLock;

use ravana_sys::vm::{self, Placement};

/// Where graphics memory may lie: above 4 GiB and below 2^37, from the top
/// down like the game's own.
pub(crate) const PLACEMENT: Placement = Placement {
    lowest: 1 << 32,
    highest: (1 << 37) - 1,
    alignment: 0,
    top_down: true,
};

/// `MEM_COMMIT | MEM_RESERVE`.
const COMMIT_RESERVE: u32 = 0x3000;

/// `MEM_RELEASE`.
const MEM_RELEASE: u32 = 0x8000;

/// `PAGE_READWRITE`.
const PAGE_READWRITE: u32 = 0x04;

/// The host's allocation granularity.
const GRANULARITY: usize = 0x1_0000;

/// `XMemAlloc(size, attributes)`: the game's general allocator.
pub type AllocRoutine = unsafe extern "system" fn(usize, u64) -> *mut c_void;

/// `XMemFree(address, attributes)`.
pub type FreeRoutine = unsafe extern "system" fn(*mut c_void, u64);

/// The game's allocator, once the runtime names it.
static ALLOCATOR: OnceLock<(AllocRoutine, FreeRoutine)> = OnceLock::new();

/// Names the game's allocator, which committed resources and heaps then
/// take their memory from. Only the first call counts.
pub fn use_allocator(alloc: AllocRoutine, free: FreeRoutine) {
    let _ = ALLOCATOR.set((alloc, free));
}

/// Where a block's memory came from, which decides how it goes back.
#[derive(Debug, Clone, Copy)]
enum Origin {
    /// Pages Ravana committed.
    Host,
    /// The game's allocator, with these allocation attributes.
    Game(u64),
}

/// A block of graphics memory, given back when dropped.
#[derive(Debug)]
pub(crate) struct Block {
    /// First byte.
    address: usize,
    /// Bytes.
    size: usize,
    /// Where it came from.
    origin: Origin,
}

impl Block {
    /// A zeroed block of committed host pages of at least `size` bytes
    /// aligned to `alignment`, or `None` when the host has no memory.
    pub(crate) fn new(size: usize, alignment: usize) -> Option<Self> {
        let placement = Placement {
            alignment: if alignment > GRANULARITY {
                alignment.next_power_of_two()
            } else {
                0
            },
            ..PLACEMENT
        };
        let size = size.max(1);
        match vm::allocate(None, size, COMMIT_RESERVE, PAGE_READWRITE, placement) {
            Ok(address) => Some(Self {
                address,
                size,
                origin: Origin::Host,
            }),
            Err(error) => {
                tracing::warn!(target: "d3d12", size, %error, "no memory for a graphics object");
                None
            }
        }
    }

    /// A block of `size` bytes from the game's allocator with allocation
    /// `attributes`, zeroed when `zeroed`; host pages aligned to
    /// `alignment` when no allocator is named. `None` when there is no
    /// memory.
    pub(crate) fn from_game(
        size: usize,
        alignment: usize,
        attributes: u64,
        zeroed: bool,
    ) -> Option<Self> {
        let Some(&(alloc, _)) = ALLOCATOR.get() else {
            return Self::new(size, alignment);
        };
        let size = size.max(1);
        let address = unsafe { alloc(size, attributes) };
        if address.is_null() {
            tracing::warn!(target: "d3d12", size, attributes = format_args!("{attributes:#x}"), "the game's allocator has no memory for a graphics object");
            return None;
        }
        if zeroed {
            unsafe { address.cast::<u8>().write_bytes(0, size) };
        }
        Some(Self {
            address: address.expose_provenance(),
            size,
            origin: Origin::Game(attributes),
        })
    }

    /// First byte, which is also the GPU address.
    pub(crate) fn address(&self) -> u64 {
        self.address as u64
    }

    /// Bytes.
    pub(crate) fn size(&self) -> usize {
        self.size
    }
}

impl Drop for Block {
    /// Gives the block back to where it came from.
    fn drop(&mut self) {
        match self.origin {
            Origin::Host => {
                let _ = unsafe { vm::free(self.address, 0, MEM_RELEASE) };
            }
            Origin::Game(attributes) => {
                if let Some(&(_, free)) = ALLOCATOR.get() {
                    let address = std::ptr::with_exposed_provenance_mut(self.address);
                    unsafe { free(address, attributes) };
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Block;

    /// Blocks are aligned, zeroed and inside the graphics range.
    #[test]
    fn blocks() {
        let block = Block::new(100_000, 4 << 20).unwrap();
        let address = usize::try_from(block.address()).unwrap();
        assert_eq!(address % (4 << 20), 0);
        assert!((1_usize << 32..1 << 37).contains(&address));
        assert_eq!(unsafe { (address as *const u64).read() }, 0);
        assert!(block.size() >= 100_000);
    }

    /// With no allocator named, game blocks are host pages.
    #[test]
    fn game_blocks_without_an_allocator() {
        let block = Block::from_game(3 << 20, 1 << 16, 2 << 14, true).unwrap();
        let address = usize::try_from(block.address()).unwrap();
        assert!((1_usize << 32..1 << 37).contains(&address));
        assert_eq!(address % (1 << 16), 0);
    }
}
