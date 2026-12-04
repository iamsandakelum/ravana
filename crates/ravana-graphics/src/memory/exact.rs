//! Exact copies of buffer views, spec 01 3.5 at its plainest. A console
//! buffer view may start at any address, while a PC view counts its first
//! element from its buffer's start, so a view that does not start on an
//! element of its buffer's copy was refused and its slot read zeros. An
//! exact copy starts at the view's own address and holds the view's bytes
//! alone; whenever a list brings title memory over it up to date, the
//! exact copies inside are brought up to date with it, and what shaders
//! write into one through an unordered view goes back to title memory as
//! any copy's writes do. Copies are kept by address and length; once 256
//! are kept, a make lets go of those that stood two frames unasked and
//! that the table alone holds.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, PoisonError, RwLock};

use super::copy::Copy;
use super::factory::{self, Kind};
use crate::host::Host;

/// The most bytes an exact copy holds.
pub const MOST: u64 = 64 << 20;

/// The copies kept before a make looks for idle ones to let go.
const KEPT: usize = 256;

/// The frames an exact copy stands unasked before it may go.
const IDLE_FRAMES: u64 = 2;

/// An exact copy and the frame it was last asked for in.
#[derive(Debug)]
struct Exact {
    /// The copy.
    copy: Arc<Copy>,
    /// The frame it was last asked for in.
    frame: AtomicU64,
}

/// The exact copies by (address, length).
static EXACT: LazyLock<RwLock<BTreeMap<(u64, u64), Exact>>> =
    LazyLock::new(|| RwLock::new(BTreeMap::new()));

/// Exact copies made so far.
static MADE: AtomicU64 = AtomicU64::new(0);

/// Whether an exact copy may hold `length` bytes from title `address`:
/// some bytes, at most 64 MiB, from a dword.
pub const fn fits(address: u64, length: u64) -> bool {
    length > 0 && length <= MOST && address.is_multiple_of(4)
}

/// The exact copy of `length` bytes from title `address`, made when there
/// is none, its frame noted; none where no exact copy may hold them, the
/// PC's memory has no room for its buffer, or no buffer can be made.
pub fn get_or_make(host: &Host, address: u64, length: u64) -> Option<Arc<Copy>> {
    if !fits(address, length) {
        return None;
    }
    let frame = crate::queue::presents();
    let key = (address, length);
    if let Some(exact) = EXACT
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&key)
    {
        exact.frame.store(frame, Ordering::Relaxed);
        return Some(Arc::clone(&exact.copy));
    }
    let size = length.next_multiple_of(256);
    if !crate::resource::room::take_pc(size) {
        return None;
    }
    let buffer = factory::make(host, Kind::Shared, size)?;
    crate::removal::name(&buffer.resource, || {
        format!("exact copy of title memory at {address:#x}, {length} bytes")
    });
    let mut exact = EXACT.write().unwrap_or_else(PoisonError::into_inner);
    if let Some(kept) = exact.get(&key) {
        kept.frame.store(frame, Ordering::Relaxed);
        return Some(Arc::clone(&kept.copy));
    }
    let copy =
        Arc::new_cyclic(|myself| Copy::new(address, length, (buffer, None), false, myself.clone()));
    if exact.len() >= KEPT {
        exact.retain(|_, kept| {
            Arc::strong_count(&kept.copy) > 1
                || kept
                    .frame
                    .load(Ordering::Relaxed)
                    .saturating_add(IDLE_FRAMES)
                    > frame
        });
    }
    exact.insert(
        key,
        Exact {
            copy: Arc::clone(&copy),
            frame: AtomicU64::new(frame),
        },
    );
    let made = MADE.fetch_add(1, Ordering::Relaxed) + 1;
    if made == 1 || made.is_power_of_two() {
        tracing::info!(target: "d3d12", made, kept = exact.len(), "exact copies of buffer views made");
    }
    Some(copy)
}

/// Brings the exact copies over title memory `[from, to)` up to date, as
/// a list brings that memory up to date for its commands: the bytes
/// taken.
pub fn refresh_within(from: u64, to: u64) -> u64 {
    let within: Vec<Arc<Copy>> = {
        let exact = EXACT.read().unwrap_or_else(PoisonError::into_inner);
        if exact.is_empty() {
            return 0;
        }
        exact
            .range((from.saturating_sub(MOST), 0)..(to, 0))
            .filter(|((start, length), _)| start.saturating_add(*length) > from)
            .map(|(_, kept)| Arc::clone(&kept.copy))
            .collect()
    };
    within
        .iter()
        .map(|copy| {
            let (start, length) = copy.range();
            copy.refresh(start, length)
        })
        .sum()
}

/// How many exact copies are kept.
pub fn kept() -> usize {
    EXACT.read().unwrap_or_else(PoisonError::into_inner).len()
}

/// How many exact copies are kept and their buffers' bytes.
pub fn totals() -> (u64, u64) {
    EXACT
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .values()
        .fold((0, 0), |(count, bytes), kept| {
            (count + 1, bytes + kept.copy.buffer().size)
        })
}
