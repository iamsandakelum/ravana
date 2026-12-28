//! The size of the game's main graphics heap, which the console model picks
//! from a table in the executable's read-only data: 1,277 MiB on a Series S
//! and 2,199 MiB on a Series X. The heap holds the game's render targets,
//! buffers and its ray tracing's structures; its allocator stops the game
//! at an assertion when a block finds no room, so a Series S game running
//! anything heavier than the console's own settings, ray tracing among
//! them, fills it with time.

/// Where build 1.0.2.1 keeps the Series S's size of the heap, eight bytes.
pub const SERIES_S_AT: usize = 0x618_6268;

/// Where build 1.0.2.1 keeps the Series X's size of the heap, eight bytes.
pub const SERIES_X_AT: usize = 0x618_62B8;

/// The Series S's size of the heap, in bytes.
pub const SERIES_S_BYTES: u64 = 1_277 << 20;

/// The Series X's size of the heap, in bytes.
pub const SERIES_X_BYTES: u64 = 2_199 << 20;

#[cfg(test)]
mod tests {
    use super::{SERIES_S_AT, SERIES_S_BYTES, SERIES_X_AT, SERIES_X_BYTES};

    /// The two sizes stand where the table puts them, the Series X's 0x50
    /// bytes after the Series S's, and in the order the consoles' memory
    /// gives them.
    #[test]
    fn sizes_stand_in_the_table() {
        assert_eq!(SERIES_X_AT - SERIES_S_AT, 0x50);
        assert_eq!(SERIES_S_BYTES.to_le_bytes(), [0, 0, 0xD0, 0x4F, 0, 0, 0, 0]);
        assert_eq!(SERIES_X_BYTES.to_le_bytes(), [0, 0, 0x70, 0x89, 0, 0, 0, 0]);
    }
}
