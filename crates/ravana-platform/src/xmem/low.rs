//! The game's 32-bit requests, placed below 4 GiB without a search. The
//! graphics driver and the libraries it brings take address space below
//! 4 GiB as they please, and once they had cut the range into runs of a
//! few megabytes the game's own 32-bit graphics heap, one reservation of
//! 185 MiB, was refused and the game stopped at its assertion. So before
//! any of them loads, the runtime keeps the largest free run below 4 GiB,
//! up to 512 MiB, as plain reservations of 16 MiB at fixed addresses. A
//! 32-bit request takes the lowest free run below 4 GiB that holds it,
//! found by queries and asked for at its own address, as Windows would
//! place it bottom-up; when no free run holds it, the kept pieces of the
//! first run long enough are let go and the request is made at that run's
//! start. Every call here names its address: Windows is never asked to
//! search the range, as a search there that finds no room is what stalled
//! a process in the kernel beyond ending, and nothing keeps a placeholder.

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

/// Windows' allocation granularity, the least alignment of a start.
const GRANULE: usize = 0x1_0000;

/// How many times a free run found is asked for before the kept pieces,
/// as another thread may take a run between the query and the request.
const TRIES: usize = 2;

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

/// Where `bytes` fit in `region` from a start aligned to `alignment` (the
/// granularity at least), ending by `end`; `None` when the region is held
/// or too short.
fn fit_in(region: &Region, bytes: usize, alignment: usize, end: usize) -> Option<usize> {
    if !region.free {
        return None;
    }
    let start = region
        .start
        .checked_next_multiple_of(alignment.max(GRANULE))?;
    let stop = region.start.saturating_add(region.bytes).min(end);
    (start.checked_add(bytes.max(1))? <= stop).then_some(start)
}

/// The lowest start among `regions` (in address order) where `bytes` fit
/// at `alignment`, ending by `end`.
pub fn first_fit(regions: &[Region], bytes: usize, alignment: usize, end: usize) -> Option<usize> {
    regions
        .iter()
        .find_map(|region| fit_in(region, bytes, alignment, end))
}

/// The regions below 4 GiB from the first 64 KiB, one query at a time, in
/// address order.
fn regions_below_4_gib() -> impl Iterator<Item = Region> {
    let mut address = LOWEST;
    std::iter::from_fn(move || {
        if address >= FOUR_GIB {
            return None;
        }
        let region = vm::query(address).ok()?;
        let end = region.base.saturating_add(region.size);
        if end <= address {
            return None;
        }
        let start = region.base.max(LOWEST);
        address = end;
        Some(Region {
            start,
            bytes: end.min(FOUR_GIB) - start,
            free: region.state == MEM_FREE,
        })
    })
}

/// The lowest start below 4 GiB where `bytes` fit at `alignment` now, by
/// queries, stopping at the first that fits.
pub fn first_fit_below_4_gib(bytes: usize, alignment: usize) -> Option<usize> {
    regions_below_4_gib().find_map(|region| fit_in(&region, bytes, alignment, FOUR_GIB))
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
        let regions: Vec<Region> = regions_below_4_gib().collect();
        if let Some((start, bytes)) = largest_run(&regions, piece, FOUR_GIB) {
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

    /// No pieces at all.
    const fn none() -> Self {
        Self {
            piece: PIECE,
            starts: Vec::new(),
        }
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

    /// A 32-bit request of `bytes` at `alignment`, placed without a search:
    /// at the start `fit` finds (the lowest free run that holds it), asked
    /// for with `at`, twice at most; else at the start of the kept pieces
    /// of a run that holds it, let go for it.
    ///
    /// # Errors
    ///
    /// `refused()` when no free run and no kept run holds the request, or
    /// the request's own error at the kept run.
    pub fn place<E>(
        &mut self,
        bytes: usize,
        alignment: usize,
        fit: impl Fn() -> Option<usize>,
        at: impl Fn(usize) -> Result<usize, E>,
        refused: impl FnOnce() -> E,
    ) -> Result<usize, E> {
        for _ in 0..TRIES {
            let Some(start) = fit() else {
                break;
            };
            if let Ok(address) = at(start) {
                return Ok(address);
            }
        }
        let Some(start) = self.release_for(bytes, alignment) else {
            return Err(refused());
        };
        tracing::info!(target: "xmem", bytes, at = format_args!("{start:#x}"), left = self.starts.len(), "a 32-bit request no free run held takes kept address space");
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

/// A 32-bit request of `bytes` at `alignment`, placed below 4 GiB as
/// [`Kept::place`] places it, from the free runs queries find and the
/// process's kept pieces, if any: `at` makes the request at an address.
///
/// # Errors
///
/// As [`Kept::place`].
pub(crate) fn place<E>(
    bytes: usize,
    alignment: usize,
    at: impl Fn(usize) -> Result<usize, E>,
    refused: impl FnOnce() -> E,
) -> Result<usize, E> {
    let fit = || first_fit_below_4_gib(bytes, alignment);
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    match kept.as_mut() {
        Some(pieces) => pieces.place(bytes, alignment, fit, at, refused),
        None => Kept::none().place(bytes, alignment, fit, at, refused),
    }
}
