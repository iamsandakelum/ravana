//! What a submission's shaders wrote, copied with its flight,
//! `RAVANA_FETCH_WITH_FLIGHT`: a list of its own, in a queue call behind a
//! submission's lists, of its own unless the read-back objects' copies
//! make one there, copies every range they declare written of a copy with
//! a card side into read-back memory of the plan's own, so the copies hold
//! what the card held right behind those lists, every byte declared,
//! whatever the compare finds; the line a second counts the bytes and the
//! calls the copies took of their own. A
//! landing whose batch holds that plan alone among those with pieces to
//! fetch takes the pieces its compare flagged from there, merged by spec
//! 01 3.13's rules behind that plan's own last send, in place of a fetch
//! on the copy queue it would wait for: the batch's other flights declared
//! nothing of copies with card sides, and changed them only by sends,
//! which those rules leave out. The memory comes from a pool of read-back
//! buffers of 64 KiB to 1 MiB, 64 MiB in all. A plan declaring more than a
//! mebibyte, or finding no buffer, copies nothing; a batch with two plans
//! or more to fetch, or whose one is such a plan, fetches as before, and so
//! do landings off the relay and runs with a second host queue. A plan
//! copies only where its compare kept the hashes of every piece it
//! declared, so that a later flight's compare finds whatever it changed
//! after this one, and that flight's landing brings it back even where a
//! fetch of an earlier landing on the copy queue had brought it already
//! and this plan's older bytes went in after.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList;

use crate::host::Host;
use crate::memory::card::Ranges;
use crate::memory::copy::Copy;
use crate::memory::factory::{self, Buffer, Kind};
use crate::output::costs::{self, Cost};

/// Whether compare lists copy what their submissions declared written for
/// the landing: `RAVANA_FETCH_WITH_FLIGHT`, on unless 0.
static WITH_FLIGHT: Flag = Flag::new("RAVANA_FETCH_WITH_FLIGHT", Rule::OnUnlessZero);

/// A test's word on copies with flights, for every thread, as the relay
/// that lands them reads it too: 0 as the switch says, 1 none, 2 copied.
#[cfg(test)]
static FORCED: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Has compare lists copy with their flights, and the relay land from
/// those copies, or neither, whatever the switch says; none goes back to
/// it.
#[cfg(test)]
pub(super) fn force(on: Option<bool>) {
    FORCED.store(on.map_or(0, |on| 1 + u8::from(on)), Ordering::SeqCst);
}

/// Whether compare lists copy with their flights.
fn on() -> bool {
    #[cfg(test)]
    if let Some(forced) = FORCED.load(Ordering::SeqCst).checked_sub(1) {
        return forced == 1;
    }
    WITH_FLIGHT.on()
}

/// The most bytes one plan copies with its flight.
const MOST: u64 = 1 << 20;

/// The pool's smallest buffer; each of its sizes is twice the one below.
const LEAST: u64 = 64 << 10;

/// How many sizes the pool keeps, the largest [`MOST`].
const SIZES: usize = 5;

/// The most bytes the pool's buffers take, kept and given out together.
const POOL_MOST: u64 = 64 << 20;

/// The read-back buffers copies with flights go into.
#[derive(Debug)]
struct Pool {
    /// The buffers kept for plans to come, by size.
    kept: [Vec<Buffer>; SIZES],
    /// The bytes of the buffers made and not let go, kept or given out.
    alive: u64,
}

/// The process's pool.
static POOL: Mutex<Pool> = Mutex::new(Pool {
    kept: [const { Vec::new() }; SIZES],
    alive: 0,
});

/// The pool, locked.
fn pool() -> MutexGuard<'static, Pool> {
    POOL.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The place among the pool's sizes of the smallest that holds `bytes`;
/// none past [`MOST`].
fn fitting(bytes: u64) -> Option<usize> {
    (0..SIZES).find(|&size| LEAST << size >= bytes)
}

/// A buffer of the pool, given back to it when let go.
#[derive(Debug)]
struct Area {
    /// The buffer.
    buffer: Buffer,
    /// Its place among the pool's sizes.
    size: usize,
}

impl Drop for Area {
    /// Gives the buffer back to the pool for plans to come: the card is
    /// done with it, as the plan holding it has landed, or, let go
    /// unlanded, as a later plan's copy into it runs behind this one's on
    /// the same queue.
    fn drop(&mut self) {
        if let Some(kept) = pool().kept.get_mut(self.size) {
            kept.push(self.buffer.clone());
        }
    }
}

/// A buffer of the pool holding `bytes` on `host`: the smallest kept that
/// does, else one made while the pool stays within [`POOL_MOST`], kept
/// buffers of smaller sizes let go to make room; none past [`MOST`], or
/// when no room is left.
fn take(host: &Host, bytes: u64) -> Option<Area> {
    let size = fitting(bytes)?;
    let wanted = LEAST << size;
    let mut locked = pool();
    let found = locked
        .kept
        .iter_mut()
        .enumerate()
        .skip(size)
        .find_map(|(kept, buffers)| buffers.pop().map(|buffer| (buffer, kept)));
    if let Some((buffer, kept)) = found {
        return Some(Area { buffer, size: kept });
    }
    let mut freed = Vec::new();
    while locked.alive + wanted > POOL_MOST {
        let Some(smallest) = (0..SIZES).find(|&kept| !locked.kept[kept].is_empty()) else {
            break;
        };
        if let Some(buffer) = locked.kept[smallest].pop() {
            locked.alive -= LEAST << smallest;
            freed.push(buffer);
        }
    }
    let room = locked.alive + wanted <= POOL_MOST;
    if room {
        locked.alive += wanted;
    }
    drop(locked);
    drop(freed);
    if !room {
        return None;
    }
    let made = factory::make(host, Kind::ReadBack, wanted);
    if made.is_none() {
        pool().alive -= wanted;
    }
    made.map(|buffer| Area { buffer, size })
}

/// Lets go of every buffer the pool keeps, for a test that takes from an
/// empty pool; those given out stay theirs.
#[cfg(test)]
fn let_go_kept() {
    let mut locked = pool();
    let held = &mut *locked;
    let mut freed = Vec::new();
    for (size, kept) in held.kept.iter_mut().enumerate() {
        while let Some(buffer) = kept.pop() {
            held.alive -= LEAST << size;
            freed.push(buffer);
        }
    }
    drop(locked);
    drop(freed);
}

/// A range a plan declared written of a copy with a card side, copied
/// with its flight: the copy, the range as offsets of it, where its bytes
/// lie in the plan's buffer, and the landings' fetches its card side had
/// seen when the copy was recorded.
#[derive(Debug)]
struct Carried {
    /// The copy.
    copy: Arc<Copy>,
    /// The range's first byte, as an offset of the copy.
    from: u64,
    /// Its end.
    to: u64,
    /// Where its bytes lie in the buffer.
    place: u64,
    /// The landings' fetches its card side had seen.
    seen: u64,
}

/// What a submission's compare list copies with its flight: the pool's
/// buffer, and each range declared written of a copy with a card side,
/// sorted by the copy's serial and the range's start.
#[derive(Debug)]
pub(super) struct Copied {
    /// The buffer.
    area: Area,
    /// The ranges.
    ranges: Vec<Carried>,
}

impl Copied {
    /// The copies with the flight of `declared`, each copy with a card side
    /// and its joined ranges as offsets, on `host`: every range placed one
    /// after another in a buffer of the pool, its bytes counted. None with
    /// the switch at 0, flights off, a second host queue or nothing
    /// declared; and none, counted, for more than [`MOST`] bytes or with no
    /// buffer to be had.
    pub(super) fn of(host: &Host, declared: &[Ranges]) -> Option<Self> {
        if !on() || !crate::list::flights::on() || host.has_second() {
            return None;
        }
        let bytes: u64 = declared
            .iter()
            .filter(|(copy, _)| copy.card().is_some())
            .flat_map(|(_, ranges)| ranges.iter())
            .map(|&(from, to)| to.saturating_sub(from))
            .sum();
        if bytes == 0 {
            return None;
        }
        if bytes > MOST {
            tally(LARGE, 1);
            return None;
        }
        let Some(area) = take(host, bytes) else {
            tally(NO_ROOM, 1);
            return None;
        };
        let mut ranges = Vec::new();
        let mut place = 0;
        for (copy, joined) in declared {
            let Some(card) = copy.card() else {
                continue;
            };
            let seen = card.fetched();
            for &(from, to) in joined.iter().filter(|(from, to)| from < to) {
                ranges.push(Carried {
                    copy: Arc::clone(copy),
                    from,
                    to,
                    place,
                    seen,
                });
                place += to - from;
            }
        }
        ranges.sort_unstable_by_key(|range| (range.copy.serial(), range.from));
        tally(COPIED, place);
        Some(Self { area, ranges })
    }

    /// Records on `list`, a list that begins behind every unordered access
    /// before it and runs in a queue call behind the submission's lists,
    /// the copy of every range from its copy's card side into the buffer.
    pub(super) fn record(&self, list: &ID3D12GraphicsCommandList) {
        let target = &self.area.buffer;
        for range in &self.ranges {
            let Some(card) = range.copy.card() else {
                continue;
            };
            let (source, length) = (&card.card, range.to - range.from);
            unsafe {
                list.CopyBufferRegion(
                    &target.resource,
                    target.at + range.place,
                    &source.resource,
                    source.at + range.from,
                    length,
                );
            }
        }
    }

    /// Where the bytes of `[from, to)` of `copy` lie in the buffer; none
    /// outside every range copied.
    fn place_of(&self, copy: &Copy, from: u64, to: u64) -> Option<u64> {
        let key = (copy.serial(), from);
        let after = self
            .ranges
            .partition_point(|range| (range.copy.serial(), range.from) <= key);
        let range = self.ranges.get(after.checked_sub(1)?)?;
        (range.copy.serial() == copy.serial() && range.from <= from && to <= range.to)
            .then(|| range.place + (from - range.from))
    }

    /// Whether a landing's fetch read the card side of a copy it copied
    /// since its copies were recorded, after which they may be older than
    /// what that fetch put into title memory.
    fn fetched_since(&self) -> bool {
        self.ranges.iter().any(|range| {
            range
                .copy
                .card()
                .is_some_and(|card| card.fetched() != range.seen)
        })
    }
}

/// Of the counts below, plans copying nothing for their size.
const LARGE: usize = 0;

/// Plans copying nothing for want of a buffer.
const NO_ROOM: usize = 1;

/// Bytes copied with flights.
const COPIED: usize = 2;

/// Landings with parts to bring back that merged them from their flight's
/// copies.
const MERGED: usize = 3;

/// Bytes merged from flights' copies.
const MERGED_BYTES: usize = 4;

/// Landings with parts to bring back that fetched them.
const FETCHED: usize = 5;

/// Of those, the landings whose batch held two plans or more to fetch.
const SEVERAL: usize = 6;

/// The landings whose one plan to fetch had copied nothing.
const UNCOPIED: usize = 7;

/// The landings a part of which lay outside its plan's copies.
const MISSING: usize = 8;

/// Batches the relay landed with plans.
const BATCHES: usize = 9;

/// Their plans.
const PLANS: usize = 10;

/// Their plans with pieces to fetch.
const FETCHING: usize = 11;

/// Merges from copies over a card side a landing's fetch read since they
/// were recorded.
const OVER_FETCHED: usize = 12;

/// Queue calls copies with flights took of their own, as no read-back
/// objects' copies went behind their submission.
const OWN_CALLS: usize = 13;

/// Queue calls they shared with read-back objects' copies.
const SHARED_CALLS: usize = 14;

/// How many counts there are.
const KINDS: usize = 15;

/// The counts since the last line.
static COUNTS: [AtomicU64; KINDS] = [const { AtomicU64::new(0) }; KINDS];

/// Landings merged from their flights' copies in all.
static MERGED_ALL: AtomicU64 = AtomicU64::new(0);

/// Adds `amount` to the count at `kind`.
fn tally(kind: usize, amount: u64) {
    if let Some(count) = COUNTS.get(kind) {
        count.fetch_add(amount, Ordering::Relaxed);
    }
}

/// Landings merged from their flights' copies so far.
pub(super) fn merged() -> u64 {
    MERGED_ALL.load(Ordering::Relaxed)
}

/// Counts a queue call carrying a submission's copies with its flight:
/// `alone`, a call of their own, else one read-back objects' copies share.
pub(super) fn queued(alone: bool) {
    tally(if alone { OWN_CALLS } else { SHARED_CALLS }, 1);
}

/// The batches the relay landed with plans while the switch was on, and
/// the queue calls copies with flights took of their own, since the last
/// line; the meter speaks in no test unless one asks.
#[cfg(test)]
pub(super) fn counted() -> (u64, u64) {
    (
        COUNTS[BATCHES].load(Ordering::Relaxed),
        COUNTS[OWN_CALLS].load(Ordering::Relaxed),
    )
}

/// Lands a batch's parts to bring back, `cut`, from the copies of its one
/// plan to fetch when the relay lands it with flights on (`relayed`):
/// whether it did. `plans` is the batch's count of plans and `fetching`
/// those with pieces to fetch, each with its copies and its last send;
/// each batch is counted, and each landing with parts to bring back as
/// merged or fetched, with why. False, nothing merged, for a batch with
/// several plans to fetch, one that copied nothing or a part outside its
/// copies: the landing fetches; and with the switch at 0, nothing counted.
pub(super) fn land(
    relayed: bool,
    plans: usize,
    fetching: &[(Option<Copied>, u64)],
    cut: &[(Arc<Copy>, u64, u64)],
) -> bool {
    if !relayed || !on() {
        return false;
    }
    tally(BATCHES, 1);
    tally(PLANS, plans as u64);
    tally(FETCHING, fetching.len() as u64);
    if cut.is_empty() {
        return false;
    }
    let why = match fetching {
        [(Some(copied), behind)] => {
            if merge(cut, copied, *behind) {
                return true;
            }
            MISSING
        }
        [(None, _)] => UNCOPIED,
        _ => SEVERAL,
    };
    tally(why, 1);
    tally(FETCHED, 1);
    false
}

/// Merges `cut` from `copied`, by spec 01 3.13's rules for a fetch behind
/// send `behind`, as the landing's fetch would merge it: whether every
/// part lay in a range copied; nothing merged when one does not. The bytes
/// are counted as copied back, the merging as the landing's.
fn merge(cut: &[(Arc<Copy>, u64, u64)], copied: &Copied, behind: u64) -> bool {
    let mut places = Vec::with_capacity(cut.len());
    for (copy, from, to) in cut {
        let Some(place) = copied.place_of(copy, *from, *to) else {
            return false;
        };
        places.push(place);
    }
    let bytes: u64 = cut.iter().map(|(_, from, to)| to - from).sum();
    costs::add(Cost::CopyBack, Duration::ZERO, bytes);
    if copied.fetched_since() {
        tally(OVER_FETCHED, 1);
    }
    let merging = Instant::now();
    super::merge_fetched(cut, &places, copied.area.buffer.cpu, Some(behind));
    super::spent_since(1, merging);
    tally(MERGED, 1);
    tally(MERGED_BYTES, bytes);
    MERGED_ALL.fetch_add(1, Ordering::Relaxed);
    true
}

/// `count` a frame of `frames`, or a batch of `batches`, with one
/// decimal.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts are far below 2^52"
)]
fn per(count: u64, of: u64) -> String {
    format!("{:.1}", count as f64 / of.max(1) as f64)
}

/// Says once a meter second, when a compare copied with its flight or the
/// relay landed plans, what landings bringing shader writes back did, a
/// frame of `frames`: those merging from their flights' copies and those
/// fetching, with why they fetched; the plans and the plans with pieces to
/// fetch a batch; the kilobytes copied with flights and those merged; the
/// plans that copied nothing for their size or for want of a buffer; the
/// merges over a card side a landing's fetch read meanwhile; and what the
/// copies cost the queue: the calls they took of their own, each one more
/// point where the card finishes a submission's lists before it goes on,
/// and those they shared with read-back objects' copies.
pub(super) fn speak(frames: u64) {
    let counts = COUNTS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    if counts[COPIED] + counts[BATCHES] == 0 {
        return;
    }
    let a_frame = |kind: usize| per(counts[kind], frames);
    let a_batch = |kind: usize| per(counts[kind], counts[BATCHES]);
    let kilobytes = |kind: usize| per(counts[kind], frames.max(1) << 10);
    tracing::info!(target: "d3d12", merged = a_frame(MERGED), fetched = a_frame(FETCHED), several = a_frame(SEVERAL), uncopied = a_frame(UNCOPIED), missing = a_frame(MISSING), plans_a_batch = a_batch(PLANS), fetching_a_batch = a_batch(FETCHING), copied_kb = kilobytes(COPIED), merged_kb = kilobytes(MERGED_BYTES), too_large = a_frame(LARGE), no_room = a_frame(NO_ROOM), over_fetched = a_frame(OVER_FETCHED), own_calls = a_frame(OWN_CALLS), shared_calls = a_frame(SHARED_CALLS), "landings bringing shader writes back, a frame (RAVANA_FETCH_WITH_FLIGHT): merged from their flights' own copies and fetched, the fetched for several plans to fetch, for copies not made or a part outside them, the plans and the plans to fetch a batch, the kilobytes copied with flights and merged from them, the plans copying nothing for their size or for want of a buffer, the merges over a card side a landing's fetch read since, and the queue calls the copies took of their own and those they shared with read-back objects' copies");
}

#[cfg(test)]
mod tests;
