//! Streamed resources' physical chunks final, behind
//! `RAVANA_STREAMED_FINALS=1` (`super::finals`, class
//! [`Class::Streamed`]): every place function of the game's streaming
//! stores ends by handing the resource's map to the pager's write-back,
//! after which nothing of the game's writes its physical chunks until it
//! gives them back, so each chunk is final from its placement to its
//! release, at the address the card is given for it in the pager's card
//! window: a copy takes its bytes once and neither asks the write log
//! about them nor copies them again. A vertex copy the game fills on the
//! processor is the one write it makes there afterwards: the final ranges
//! over its buffer take a new generation, so copies take its bytes again.
//! The runtime tells this module what the game's calls say, with the
//! pager's or Ravana's arena in its place; with the arena the chunks are
//! final unless `RAVANA_STREAMED_FINALS=0`, as its memory is plain memory
//! the kernel's write watch would otherwise be asked about page by page. A line a frame counts the
//! placements, the chunks made final and their bytes, the releases and the
//! fills.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use ravana_core::switches::{Flag, Rule};

use super::finals::{self, Class, Ended};

/// Whether streamed chunks are final: `RAVANA_STREAMED_FINALS`, only with
/// 1, with final ranges kept at all.
static STREAMED_FINALS: Flag = Flag::new("RAVANA_STREAMED_FINALS", Rule::OnlyIfOne);

/// `RAVANA_STREAMED_FINALS` as Ravana's arena reads it: on unless 0.
static ARENA_FINALS: Flag = Flag::new("RAVANA_STREAMED_FINALS", Rule::OnUnlessZero);

/// Whether Ravana's arena is in the streaming pager's place.
static ARENA: AtomicBool = AtomicBool::new(false);

/// Ravana's arena's first address and the address past its end, once
/// reserved; none before.
static SPAN: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

/// Ravana's arena `[base, base + length)` was reserved in the streaming
/// pager's place: the census tells the windows over it from the rest.
pub fn arena_span(base: usize, length: usize) {
    SPAN[0].store(base, Ordering::Release);
    SPAN[1].store(base.saturating_add(length), Ordering::Release);
}

/// Whether `at` lies in Ravana's arena.
pub fn in_arena(at: u64) -> bool {
    let Ok(at) = usize::try_from(at) else {
        return false;
    };
    let (start, end) = (
        SPAN[0].load(Ordering::Acquire),
        SPAN[1].load(Ordering::Acquire),
    );
    start <= at && at < end
}

/// What [`COUNTS`] counts, in order.
#[derive(Debug, Clone, Copy)]
enum Counted {
    /// Placements told.
    Placements = 0,
    /// Chunks made final.
    Chunks = 1,
    /// Their bytes.
    Bytes = 2,
    /// Chunks given back.
    Releases = 3,
    /// Vertex copies filled over final ranges.
    Fills = 4,
}

/// How many kinds [`COUNTS`] counts.
const COUNTED: usize = 5;

/// What was counted since the meter last spoke.
static COUNTS: [AtomicU64; COUNTED] = [const { AtomicU64::new(0) }; COUNTED];

/// Whether the line was given to the meter.
static SPEAKING: AtomicBool = AtomicBool::new(false);

/// Counts `amount` of `what`.
fn tally(what: Counted, amount: u64) {
    if !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
    COUNTS[what as usize].fetch_add(amount, Ordering::Relaxed);
}

/// Whether streamed chunks are final: `RAVANA_STREAMED_FINALS`, or with
/// Ravana's arena in the pager's place unless it is 0, with final ranges
/// kept.
pub fn wanted() -> bool {
    finals_wanted(
        finals::wanted(),
        STREAMED_FINALS.on(),
        ARENA.load(Ordering::Acquire) && ARENA_FINALS.on(),
    )
}

/// Whether streamed chunks are final: with final ranges kept at all
/// (`ranges`), asked for (`asked`) or, with the arena in the pager's
/// place, not refused (`arena`).
const fn finals_wanted(ranges: bool, asked: bool, arena: bool) -> bool {
    ranges && (asked || arena)
}

/// Ravana's arena took the streaming pager's place: its streamed chunks are
/// final from now on unless `RAVANA_STREAMED_FINALS=0`. Called before the
/// game runs, ahead of the releases' and the chunks' code.
pub fn arena_placed() {
    ARENA.store(true, Ordering::Release);
}

/// The game placed a streamed resource whose physical chunks are `chunks`,
/// each its first byte at the address the card is given for it and its
/// bytes: each is final from now on, its own origin, with a new
/// generation, in place of any final range it overlaps.
pub fn placed(chunks: &[(usize, usize)]) {
    tally(Counted::Placements, 1);
    for &(start, bytes) in chunks {
        let Some(end) = start
            .checked_add(bytes)
            .filter(|_| start != 0 && bytes != 0)
        else {
            continue;
        };
        finals::make(Class::Streamed, (start, end), start);
        tally(Counted::Chunks, 1);
        tally(Counted::Bytes, u64::try_from(bytes).unwrap_or(0));
    }
}

/// The game gives back the chunk of `bytes` bytes at `start`, the address
/// the card is given for it: what is final there ends, before the range
/// can be handed out again.
pub fn released(start: usize, bytes: usize) {
    if start == 0 {
        return;
    }
    finals::end(start, start.saturating_add(bytes.max(1)), Ended::Released);
    tally(Counted::Releases, 1);
}

/// The game filled a vertex copy's buffer, `bytes` bytes at `start`, on the
/// processor: each streamed final range over it takes a new generation,
/// so copies take its bytes again.
pub fn filled(start: usize, bytes: usize) {
    if start == 0 || bytes == 0 {
        return;
    }
    if finals::renew(Class::Streamed, start, start.saturating_add(bytes)) > 0 {
        tally(Counted::Fills, 1);
    }
}

/// Tells, a frame over the second's `frames`, what streamed chunks did,
/// when anything did.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    let counts: [u64; COUNTED] = std::array::from_fn(|at| COUNTS[at].swap(0, Ordering::Relaxed));
    if counts.iter().all(|&amount| amount == 0) {
        return;
    }
    let frames = frames.max(1) as f64;
    let per = |what: Counted| format!("{:.1}", counts[what as usize] as f64 / frames);
    let mib = counts[Counted::Bytes as usize] as f64 / frames / f64::from(1 << 20);
    tracing::info!(
        target: "host",
        placements = %per(Counted::Placements),
        chunks = %per(Counted::Chunks),
        mib = format_args!("{mib:.2}"),
        releases = %per(Counted::Releases),
        fills = %per(Counted::Fills),
        "streamed chunks final per frame (RAVANA_STREAMED_FINALS)"
    );
}

#[cfg(test)]
mod tests;
