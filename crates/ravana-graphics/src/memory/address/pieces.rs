//! A page's pieces as the memory table answers them, for the address
//! map: the page cut at the ends of every buffer object meeting it and of
//! the fed heap, so each piece lies wholly in or out of each and one copy
//! answers it. The fed heap and the allotments answer whole pages.

use std::sync::Arc;

use super::map::Piece;
use super::{PAGE, title_memory};
use crate::host::Host;
use crate::memory::copy::Copy;
use crate::memory::{allotted, feed, table};

/// The bytes of a page, as an offset in it.
const PAGE_BYTES: u32 = 1 << 16;

/// How a page's pieces are had.
#[derive(Debug, Clone, Copy)]
pub(super) struct Making<'a> {
    /// The host copies are made on; none to make none.
    pub(super) host: Option<&'a Host>,
    /// Whether a window may be made for memory outside every buffer
    /// object, where the memory is the title's.
    pub(super) windows: bool,
}

/// The pieces of page `page`, each with the copy the memory table answers
/// it with: the whole page where the fed heap or an allotment's slot
/// holds it, else the page cut at the ends of the buffer objects meeting
/// it and of the fed heap. A piece meeting a range of `wanted` gets its
/// copy made as `making` allows where none is had; any other only one
/// already made.
pub(super) fn pieces(page: u64, wanted: &[(u64, u64)], making: Making<'_>) -> Vec<Piece<Copy>> {
    let start = page * PAGE;
    let end = start + PAGE;
    if allotted::holds(start) || feed::holds(start, PAGE) {
        return vec![Piece {
            from: 0,
            to: PAGE_BYTES,
            copy: answer(start, PAGE, wanted, making),
        }];
    }
    let mut cuts = vec![start, end];
    for (from, to) in table::extents_meeting(start, end) {
        cuts.push(from.clamp(start, end));
        cuts.push(to.clamp(start, end));
    }
    if let Some(fed) = feed::heap_copy() {
        let (from, bytes) = fed.range();
        cuts.push(from.clamp(start, end));
        cuts.push(from.saturating_add(bytes).clamp(start, end));
    }
    cuts.sort_unstable();
    cuts.dedup();
    cuts.windows(2)
        .filter_map(|pair| match *pair {
            [from, to] if from < to => Some(Piece {
                from: offset(from - start),
                to: offset(to - start),
                copy: answer(from, to - from, wanted, making),
            }),
            _ => None,
        })
        .collect()
}

/// A byte's offset in its page.
fn offset(bytes: u64) -> u32 {
    u32::try_from(bytes).unwrap_or(PAGE_BYTES).min(PAGE_BYTES)
}

/// The copy answering `[at, at + bytes)`: made on `making`'s host where
/// the range meets `wanted` and none is had, a window only where `making`
/// allows it and the memory is the title's, a window made so keeping what
/// shaders store in it; else the one already made.
fn answer(at: u64, bytes: u64, wanted: &[(u64, u64)], making: Making<'_>) -> Option<Arc<Copy>> {
    let end = at.saturating_add(bytes);
    let meets = wanted
        .iter()
        .any(|&(from, to)| from < end && at < to.max(from + 1));
    let Some(host) = making.host.filter(|_| meets) else {
        return table::answering(at, bytes);
    };
    let inside =
        table::containing(at, bytes).is_some() || feed::holds(at, bytes) || allotted::holds(at);
    let titled = || match (usize::try_from(at), usize::try_from(bytes)) {
        (Ok(at), Ok(bytes)) => title_memory(at, bytes),
        _ => false,
    };
    if !(inside || (making.windows && titled())) {
        return table::answering(at, bytes);
    }
    let copy = table::find(host, at, bytes)?;
    if copy.is_window() {
        copy.keep_stores();
    }
    Some(copy)
}
