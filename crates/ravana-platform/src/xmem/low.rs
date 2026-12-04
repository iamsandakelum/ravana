//! The low 4 GiB kept for the game's 32-bit requests. The graphics driver
//! and the libraries it brings take address space below 4 GiB as they
//! please, and once they had cut the range into runs of a few megabytes
//! the game's own 32-bit graphics heap, one reservation of 185 MiB, was
//! refused and the game stopped at its assertion. So before any of them
//! loads, the runtime keeps the largest free run below 4 GiB, up to
//! 512 MiB, as plain reservations of 16 MiB at fixed addresses. When
//! Windows' own placement refuses a 32-bit request, the kept pieces of the
//! first run long enough are let go and the request is made once more, at
//! that run's start. The run is found by queries alone, and every call
//! after names its address: nothing here searches the range or keeps a
//! placeholder.

use std::sync::{Mutex, PoisonError};

use ravana_sys::vm::{self, Placement};

/// A kept piece's bytes.
const PIECE: usize = 16 << 20;

/// The most bytes the process keeps.
const MOST: usize = 512 << 20;

/// The end of the range.
const FOUR_GIB: usize = 1 << 32;

/// The first address looked at: the first 64 KiB are never given out.
const LOWEST: usize = 0x1_0000;

/// `MEM_RESERVE`.
const MEM_RESERVE: u32 = 0x2000;

/// `MEM_RELEASE`.
const MEM_RELEASE: u32 = 0x8000;

/// `MEM_FREE`, a region's state.
const MEM_FREE: u32 = 0x1_0000;

/// `PAGE_NOACCESS`.
const PAGE_NOACCESS: u32 = 0x01;

/// The process's kept pieces, once kept.
static KEPT: Mutex<Option<Kept>> = Mutex::new(None);

/// A run of address space as a query describes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Region {
    /// Its first byte.
    pub start: usize,
    /// Its bytes.
    pub bytes: usize,
    /// Whether nothing holds it.
    pub free: bool,
}

/// The largest run of whole `piece`s among the free `regions`, each run
/// starting on a piece's boundary and ending by `end`: its first byte and
/// bytes; the lowest of equal runs.
pub fn largest_run(regions: &[Region], piece: usize, end: usize) -> Option<(usize, usize)> {
    regions
        .iter()
        .filter(|region| region.free)
        .filter_map(|region| {
            let start = region.start.checked_next_multiple_of(piece)?;
            let stop = region.start.saturating_add(region.bytes).min(end);
            let whole = stop.saturating_sub(start) / piece * piece;
            (whole > 0).then_some((start, whole))
        })
        .min_by_key(|&(start, whole)| (std::cmp::Reverse(whole), start))
}

/// The regions below 4 GiB from the first 64 KiB, as queries give them.
fn regions_below_4_gib() -> Vec<Region> {
    let mut regions = Vec::new();
    let mut address = LOWEST;
    while address < FOUR_GIB {
        let Ok(region) = vm::query(address) else {
            break;
        };
        let end = region.base.saturating_add(region.size);
        if end <= address {
            break;
        }
        regions.push(Region {
            start: region.base.max(LOWEST),
            bytes: end.min(FOUR_GIB) - region.base.max(LOWEST),
            free: region.state == MEM_FREE,
        });
        address = end;
    }
    regions
}

/// Pieces of address space kept below 4 GiB: plain reservations of one
/// size at fixed addresses, in address order.
#[derive(Debug)]
pub struct Kept {
    /// A piece's bytes.
    piece: usize,
    /// The pieces' first bytes.
    starts: Vec<usize>,
}

impl Kept {
    /// Keeps up to `most` bytes of the largest free run below 4 GiB, as
    /// pieces of `piece` bytes (a multiple of 64 KiB), each reserved at its
    /// own address; as many as Windows grants in order.
    pub fn keep(most: usize, piece: usize) -> Self {
        let mut starts = Vec::new();
        if let Some((start, bytes)) = largest_run(&regions_below_4_gib(), piece, FOUR_GIB) {
            for at in (start..start + bytes.min(most) / piece * piece).step_by(piece) {
                let placed = vm::allocate(
                    Some(at),
                    piece,
                    MEM_RESERVE,
                    PAGE_NOACCESS,
                    Placement::ANYWHERE,
                );
                if !matches!(placed, Ok(address) if address == at) {
                    break;
                }
                starts.push(at);
            }
        }
        Self { piece, starts }
    }

    /// The pieces' first bytes.
    pub fn starts(&self) -> &[usize] {
        &self.starts
    }

    /// Lets go of the first run of neighbouring pieces that holds `bytes`
    /// from a start aligned to `alignment`; that start.
    pub fn release_for(&mut self, bytes: usize, alignment: usize) -> Option<usize> {
        let count = bytes.max(1).div_ceil(self.piece);
        let piece = self.piece;
        let first = (0..self.starts.len()).find(|&index| {
            let start = self.starts[index];
            index + count <= self.starts.len()
                && (alignment <= 1 || start.is_multiple_of(alignment))
                && (1..count).all(|step| self.starts[index + step] == start + step * piece)
        })?;
        let start = self.starts[first];
        for at in self.starts.drain(first..first + count) {
            let _ = unsafe { vm::free(at, 0, MEM_RELEASE) };
        }
        Some(start)
    }

    /// A 32-bit request of `bytes` at `alignment`: `windows`, Windows' own
    /// placement, first; when it refuses, the pieces of a run that holds
    /// the request are let go and `at` makes the request once more at the
    /// run's start.
    ///
    /// # Errors
    ///
    /// Windows' refusal when no kept run holds the request, or the second
    /// try's.
    pub fn place<E>(
        &mut self,
        bytes: usize,
        alignment: usize,
        windows: impl FnOnce() -> Result<usize, E>,
        at: impl FnOnce(usize) -> Result<usize, E>,
    ) -> Result<usize, E> {
        let refusal = match windows() {
            Ok(address) => return Ok(address),
            Err(refusal) => refusal,
        };
        let Some(start) = self.release_for(bytes, alignment) else {
            return Err(refusal);
        };
        tracing::info!(target: "xmem", bytes, at = format_args!("{start:#x}"), left = self.starts.len(), "a 32-bit request Windows refused takes kept address space");
        at(start)
    }
}

impl Drop for Kept {
    /// Lets go of the pieces still kept.
    fn drop(&mut self) {
        for at in self.starts.drain(..) {
            let _ = unsafe { vm::free(at, 0, MEM_RELEASE) };
        }
    }
}

/// Keeps the process's pieces once: up to 512 MiB of the largest free run
/// below 4 GiB, in pieces of 16 MiB. The first byte and bytes kept;
/// `None` when nothing could be kept or pieces are kept already.
pub fn keep() -> Option<(usize, usize)> {
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    if kept.is_some() {
        return None;
    }
    let pieces = Kept::keep(MOST, PIECE);
    let span = pieces
        .starts
        .first()
        .map(|&start| (start, pieces.starts.len() * PIECE));
    if let Some((start, bytes)) = span {
        tracing::info!(target: "xmem", start = format_args!("{start:#x}"), mib = bytes >> 20, "address space below 4 GiB kept for the game's 32-bit requests");
    } else {
        tracing::warn!(target: "xmem", "no address space below 4 GiB could be kept for the game's 32-bit requests");
    }
    *kept = Some(pieces);
    span
}

/// A 32-bit request through the process's kept pieces, as
/// [`Kept::place`]; without kept pieces, Windows' own placement alone.
///
/// # Errors
///
/// As [`Kept::place`].
pub(crate) fn place<E>(
    bytes: usize,
    alignment: usize,
    windows: impl FnOnce() -> Result<usize, E>,
    at: impl FnOnce(usize) -> Result<usize, E>,
) -> Result<usize, E> {
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    match kept.as_mut() {
        Some(pieces) => pieces.place(bytes, alignment, windows, at),
        None => windows(),
    }
}
