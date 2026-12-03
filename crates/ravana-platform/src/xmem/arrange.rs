//! Putting the 32-bit heap's pages in address order
//! (`RAVANA_PORT_CONSTANTS=1`, off by default). The game takes all pages
//! of its 185 MB heap in one call and maps its five pieces in another
//! order than their addresses; given the pages of their addresses, the
//! reservation becomes one stretch of its section in address order, which
//! the GPU side can open as one heap. Only fresh pages move: pages never
//! committed still read as zeros, so which page a number names cannot be
//! seen.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use ravana_core::switches::Text;

use super::{PAGE, pages, virt};

/// `RAVANA_PORT_CONSTANTS`: `1` puts the 32-bit heap's pages in address
/// order.
static PORT_CONSTANTS: Text = Text::new("RAVANA_PORT_CONSTANTS");

/// Refusals warned of so far; the first four are.
static WARNED: AtomicU32 = AtomicU32::new(0);

/// Pages moved so far.
static MOVED: AtomicU64 = AtomicU64::new(0);

/// Pages left where they were, not fresh, so far.
static UNMOVED: AtomicU64 = AtomicU64::new(0);

/// Whether the switch is on.
pub fn on() -> bool {
    PORT_CONSTANTS.get().is_some_and(|text| text.trim() == "1")
}

/// Gives `numbers`, about to be mapped at `base`, the pages of their
/// addresses when `[base, base + their bytes)` lies in a 32-bit
/// reservation whose pages are all of one section at least as large.
pub fn arrange(base: usize, numbers: &[u64]) {
    let Some(len) = numbers.len().checked_mul(PAGE) else {
        return;
    };
    let Some((start, bytes)) = virt::reservation_32(base, len) else {
        return;
    };
    match pages::arrange(start, bytes, base, numbers) {
        Ok((moved, left)) => {
            let to_u64 = |count: usize| u64::try_from(count).unwrap_or(u64::MAX);
            let all_moved = MOVED.fetch_add(to_u64(moved), Ordering::Relaxed) + to_u64(moved);
            let all_left = UNMOVED.fetch_add(to_u64(left), Ordering::Relaxed) + to_u64(left);
            tracing::info!(target: "xmem", moved, left, all_moved, all_left, "the 32-bit heap's pages put in address order");
        }
        Err(why) => {
            if WARNED.fetch_add(1, Ordering::Relaxed) < 4 {
                tracing::warn!(target: "xmem", base = format_args!("{base:#x}"), ?why, "the 32-bit heap's pages left in their order");
            }
        }
    }
}
