//! Write-combined memory: the regions the game asked for write-combined,
//! which its processor writes and the card reads, and never the other
//! way. Regions are hundreds of megabytes to gigabytes; a copy on the
//! card's side asks once whether one region holds its whole range.

use std::sync::{PoisonError, RwLock};

/// The regions, `[start, end)`, in the order they were made.
static REGIONS: RwLock<Vec<(usize, usize)>> = RwLock::new(Vec::new());

/// Notes the write-combined region `[at, at + len)`; an empty one is left
/// out.
pub(crate) fn add(at: usize, len: usize) {
    if len == 0 {
        return;
    }
    REGIONS
        .write()
        .unwrap_or_else(PoisonError::into_inner)
        .push((at, at.saturating_add(len)));
}

/// Forgets the regions the game freed: with a length, every region that
/// overlaps `[at, at + len)`, whole; without (a whole allocation), those
/// starting at `at`.
pub(crate) fn forget(at: usize, len: usize) {
    let end = at.saturating_add(len);
    REGIONS
        .write()
        .unwrap_or_else(PoisonError::into_inner)
        .retain(|&(start, stop)| {
            if len == 0 {
                start != at
            } else {
                stop <= at || start >= end
            }
        });
}

/// Whether one write-combined region holds all of `[at, at + len)`.
pub fn contains(at: usize, len: usize) -> bool {
    let end = at.saturating_add(len);
    REGIONS
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .any(|&(start, stop)| start <= at && end <= stop)
}

#[cfg(test)]
mod tests {
    use super::contains;
    use crate::notices::{freed, write_combined};

    /// Spec 01 case 8.5.26: ranges at a region's start and end count,
    /// ranges past either end do not; a part freed forgets the region
    /// whole, and so does freeing the whole allocation.
    #[test]
    fn write_combined_regions() {
        let base = 0x7A_0000_0000;
        let size = 16 << 20;
        write_combined(base, size);
        assert!(contains(base, 4096));
        assert!(contains(base + size - 4096, 4096));
        assert!(!contains(base + size - 4096, 8192));
        assert!(!contains(base - 4096, 8192));
        freed(base + 4096, 4096);
        assert!(!contains(base, 4096));
        let other = 0x7B_0000_0000;
        write_combined(other, size);
        assert!(contains(other + 4096, 4096));
        freed(other, 0);
        assert!(!contains(other + 4096, 4096));
        write_combined(other, 0);
        assert!(!contains(other, 0));
    }
}
