//! The title's alias pool as the card's, behind `RAVANA_OWNED_POOL=1`: a
//! buffer the game made whose bytes lie all in one reservation of the
//! pool, the memory it aliases its passes' scratch over and only the card
//! reads and writes, gets a copy in the card's memory alone that is the
//! buffer: nothing asks the write log about it, refreshes it, compares it
//! or brings it back, and what shaders write stays there, as the console's
//! card keeps it. Buffers over the same pool memory no longer see each
//! other's bytes through title memory, and the processor reading title
//! memory there reads bytes the card never wrote back, so each of Ravana's
//! own reads of it is counted by reader, expected none; a line a second
//! gives the copies made and the reads. Windows over the pool stay as they
//! are. While the pool is shared (`crate::resource::shared`) a copy lies at
//! its buffer's place in the pool's shared heap, where buffers and textures
//! the title gives the same pages share the card's memory too, and buffers
//! over the same pages see each other's bytes again, as on the console;
//! else it is a buffer of its own.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use ravana_core::switches::{Flag, Rule};

use super::census;
use super::copy::Copy;
use super::factory;
use super::taken::{READERS, Reader};
use crate::host::Host;

/// Whether the alias pool is the card's: `RAVANA_OWNED_POOL`, on unless 0.
#[cfg_attr(
    test,
    expect(dead_code, reason = "tests own the pool only where a test turns it on")
)]
static OWNED_POOL: Flag = Flag::new("RAVANA_OWNED_POOL", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// Whether a test on this thread owns the pool whatever the switch
    /// says.
    pub(crate) static TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The step a copy's bytes are made on.
const COPY_STEP: u64 = 64 << 10;

/// What [`COUNTS`] counts, in order.
#[derive(Debug, Clone, Copy)]
enum Counted {
    /// Copies of buffers made.
    Buffers = 0,
    /// Their bytes.
    Bytes = 1,
    /// Copies the card gave no memory for, left to the usual copies.
    NoMemory = 2,
    /// Reads of the pool's title memory, by [`Reader`], from here.
    Read = 3,
}

/// Where [`COUNTS`] counts reads.
const READ: usize = Counted::Read as usize;

/// Where [`COUNTS`] counts copies placed in the PC's memory the card
/// reads, the card past four fifths of its budget.
const IN_PC: usize = READ + READERS;

/// How many kinds [`COUNTS`] counts.
const COUNTED: usize = IN_PC + 1;

/// What was counted since the meter last spoke.
static COUNTS: [AtomicU64; COUNTED] = [const { AtomicU64::new(0) }; COUNTED];

/// Whether any copy was made, asked first on the readers' paths.
static ANY: AtomicBool = AtomicBool::new(false);

/// Whether the line was given to the meter.
static SPEAKING: AtomicBool = AtomicBool::new(false);

/// Counts `amount` at `at` of [`COUNTS`].
fn count(at: usize, amount: u64) {
    COUNTS[at].fetch_add(amount, Ordering::Relaxed);
}

/// Whether the pool is the card's: `RAVANA_OWNED_POOL`, on unless 0; in
/// tests only where a test on the thread turned it on.
pub fn wanted() -> bool {
    #[cfg(test)]
    {
        TESTED.get()
    }
    #[cfg(not(test))]
    {
        OWNED_POOL.on()
    }
}

/// Whether all of `[start, start + length)` lies in one reservation of the
/// alias pool, [`census::in_pool`].
pub fn in_pool(start: u64, length: u64) -> bool {
    census::in_pool(start, length)
}

/// The card's own copy of the buffer over `[start, start + length)`,
/// made on `host` when the pool is the card's and the buffer lies all in
/// it: placed in the pool's shared heap where the pool is shared and the
/// buffer has a place there, else a buffer of its own; none otherwise, or
/// when the card gives no buffer, where the usual copy is made instead.
pub fn made(host: &Host, start: u64, length: u64) -> Option<Arc<Copy>> {
    if !wanted() || !in_pool(start, length) {
        return None;
    }
    let size = length.next_multiple_of(COPY_STEP);
    let (buffer, on_card) =
        if let Some(buffer) = crate::resource::shared::placed_buffer(host, start, length) {
            (buffer, true)
        } else {
            let Some((buffer, on_card)) = factory::placeable(host, size) else {
                count(Counted::NoMemory as usize, 1);
                return None;
            };
            crate::removal::name(&buffer.resource, || {
                format!("the alias pool at {start:#x}, {length} bytes, the card's")
            });
            (buffer, on_card)
        };
    if !on_card {
        count(IN_PC, 1);
    }
    let copy = Arc::new_cyclic(|myself| Copy::fed(start, length, buffer, myself.clone()));
    if super::ledger::on() {
        COUNTED_COPIES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((start, length, Arc::downgrade(&copy)));
    }
    ANY.store(true, Ordering::Release);
    count(Counted::Buffers as usize, 1);
    count(Counted::Bytes as usize, size);
    if !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
    Some(copy)
}

/// Has the readers' paths ask about the pool as they do once a copy of it
/// was made, for a bench; it stays so, as it does once one is made.
#[cfg(test)]
pub(crate) fn as_if_made() {
    ANY.store(true, Ordering::Release);
}

/// `reader` read `[at, at + length)` of title memory on the processor:
/// counted when it lies in the pool while the pool is the card's.
pub fn note_read(reader: Reader, at: u64, length: u64) {
    if ANY.load(Ordering::Acquire) && in_pool(at, length) {
        count(READ + reader as usize, 1);
    }
}

/// The copies made while allocations are counted, each with the title
/// range it stands for, for the ledger.
static COUNTED_COPIES: std::sync::Mutex<Vec<(u64, u64, std::sync::Weak<Copy>)>> =
    std::sync::Mutex::new(Vec::new());

/// The title ranges, start and length, of the copies made while
/// allocations were counted that live now, for the ledger's census of the
/// pool's pages.
pub fn ranges() -> Vec<(u64, u64)> {
    let mut copies = COUNTED_COPIES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    copies.retain(|(_, _, copy)| copy.strong_count() > 0);
    copies
        .iter()
        .map(|&(start, length, _)| (start, length))
        .collect()
}

/// The copies made while allocations were counted that live now, their
/// bytes, and the bytes of title memory they stand for, each byte once:
/// as much more as the first is than the last, the buffers over the same
/// pool memory hold it again; for the ledger.
pub fn counted() -> (u64, u64, u64) {
    let mut copies = COUNTED_COPIES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    copies.retain(|(_, _, copy)| copy.strong_count() > 0);
    let mut ranges: Vec<(u64, u64)> = copies
        .iter()
        .map(|&(start, length, _)| (start, start + length))
        .collect();
    let live = u64::try_from(copies.len()).unwrap_or(u64::MAX);
    let bytes = copies
        .iter()
        .map(|&(_, length, _)| length.next_multiple_of(COPY_STEP))
        .sum();
    drop(copies);
    (live, bytes, covered(&mut ranges))
}

/// The bytes the ranges `[start, end)` of `ranges` cover, each byte once;
/// the ranges are sorted on the way.
pub fn covered(ranges: &mut [(u64, u64)]) -> u64 {
    ranges.sort_unstable();
    let mut covered = 0;
    let mut reach = 0;
    for &(start, end) in ranges.iter() {
        let from = start.max(reach);
        if end > from {
            covered += end - from;
        }
        reach = reach.max(end);
    }
    covered
}

/// Tells the alias pool's buffers of the last second when there were any.
fn speak(_frames: u64, _long: bool) {
    let counts: [u64; COUNTED] = std::array::from_fn(|at| COUNTS[at].swap(0, Ordering::Relaxed));
    if counts.iter().all(|&amount| amount == 0) {
        return;
    }
    let at = |what: Counted| counts[what as usize];
    tracing::info!(
        target: "d3d12",
        buffers = at(Counted::Buffers),
        kib = at(Counted::Bytes) >> 10,
        no_memory = at(Counted::NoMemory),
        read_fills = counts[READ],
        read_title_copies = counts[READ + 1],
        read_refreshes = counts[READ + 2],
        in_pc = counts[IN_PC],
        "the alias pool's buffers, the card's, in the last second"
    );
}

#[cfg(test)]
mod tests;
