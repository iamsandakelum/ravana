//! A line each meter second while DirectStorage has work, so a play log
//! shows where a load waits: the commands enqueued and not submitted, the
//! reads submitted and not started, those running and the status entries,
//! fence signals and events submitted and not yet written, each place with
//! how long its oldest has stood there; then what the second finished, its
//! bytes and the workers' busy share, the statuses, signals and events
//! written, the starts refused for staging, the enqueues that waited for
//! room in a full queue, and the file reads, page writes and page lists
//! tried again. A second with nothing done and nothing standing says
//! nothing. Unless `RAVANA_DSTORAGE_SECOND=0`.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Rule};

use super::request::Request;
use super::scheduler::{self, Standing};

/// `RAVANA_DSTORAGE_SECOND`, on unless 0: the line a second.
static SECOND: Flag = Flag::new("RAVANA_DSTORAGE_SECOND", Rule::OnUnlessZero);

/// What is counted between two lines.
#[derive(Debug, Clone, Copy)]
pub enum Counted {
    /// Reads finished.
    Done = 0,
    /// Of them, those that failed.
    Failed = 1,
    /// Their destination bytes.
    Bytes = 2,
    /// Their source bytes.
    SourceBytes = 3,
    /// Nanoseconds workers spent running them.
    BusyNs = 4,
    /// Status entries written.
    Statuses = 5,
    /// Fences signalled.
    Signals = 6,
    /// Events set.
    Events = 7,
    /// Enqueues that waited for room in a full queue.
    FullWaits = 8,
    /// File reads tried again.
    ReadRetries = 9,
    /// Page writes tried again, Windows not taking the pages.
    PageRetries = 10,
    /// Page lists read again while they named a page the game does not
    /// own yet.
    ListWaits = 11,
}

/// How many kinds are counted.
pub const COUNTED: usize = 12;

/// The counts since the last line.
static COUNTS: [AtomicU64; COUNTED] = [const { AtomicU64::new(0) }; COUNTED];

/// The workers started.
static WORKERS: AtomicUsize = AtomicUsize::new(0);

/// When the last line was asked for, and the starts refused for staging
/// then.
static LAST: Mutex<Option<(Instant, u64)>> = Mutex::new(None);

/// Counts `amount` of `what`.
pub fn count(what: Counted, amount: u64) {
    COUNTS[what as usize].fetch_add(amount, Ordering::Relaxed);
}

/// `request` finished after `busy` on a worker, `ok` or failed: counted
/// with its bytes and the worker's time.
pub fn read_done(request: &Request, busy: Duration, ok: bool) {
    count(Counted::Done, 1);
    count(Counted::Failed, u64::from(!ok));
    count(Counted::Bytes, u64::from(request.destination_size));
    count(Counted::SourceBytes, u64::from(request.source_size));
    count(
        Counted::BusyNs,
        u64::try_from(busy.as_nanos()).unwrap_or(u64::MAX),
    );
}

/// `workers` workers started: the line a second is given to the meter,
/// unless the switch is 0.
pub fn start(workers: usize) {
    WORKERS.store(workers, Ordering::Relaxed);
    if SECOND.on() {
        ravana_graphics::output::meter::add_speaker(speak);
        tracing::info!(target: "dstorage", workers, "a line each second tells where DirectStorage's work stands while it has any (RAVANA_DSTORAGE_SECOND)");
    }
}

/// The figures of one line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Figures {
    /// What was counted in the second, by [`Counted`].
    pub counts: [u64; COUNTED],
    /// Where the commands stand at its end.
    pub standing: Standing,
    /// The starts refused for staging in the second.
    pub refused: u64,
    /// The share of the workers' time spent running reads, in percent.
    pub busy_percent: u64,
}

/// The figures of a second of `elapsed` with `workers` workers, from its
/// `counts`, the commands' `standing` at its end and the starts `refused`
/// for staging in it; none when nothing was counted, nothing was refused
/// and nothing stands.
pub fn figures(
    counts: [u64; COUNTED],
    standing: Standing,
    refused: u64,
    workers: usize,
    elapsed: Duration,
) -> Option<Figures> {
    if counts.iter().all(|&count| count == 0) && refused == 0 && standing.idle() {
        return None;
    }
    let capacity = u64::try_from(elapsed.as_nanos())
        .unwrap_or(u64::MAX)
        .saturating_mul(u64::try_from(workers).unwrap_or(u64::MAX))
        .max(1);
    let busy = counts[Counted::BusyNs as usize];
    let busy_percent = u64::try_from(u128::from(busy) * 100 / u128::from(capacity))
        .unwrap_or(u64::MAX)
        .min(100);
    Some(Figures {
        counts,
        standing,
        refused,
        busy_percent,
    })
}

/// The meter's second: the counts taken, the standing asked of the
/// scheduler, and the line said when [`figures`] gives any.
fn speak(_frames: u64, _long: bool) {
    let Some((standing, refusals)) = scheduler::standing() else {
        return;
    };
    let counts: [u64; COUNTED] =
        std::array::from_fn(|index| COUNTS[index].swap(0, Ordering::Relaxed));
    let now = Instant::now();
    let (elapsed, refused) = {
        let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
        let (since, refused_then) = last.unwrap_or((now, refusals));
        *last = Some((now, refusals));
        (
            now.saturating_duration_since(since),
            refusals.saturating_sub(refused_then),
        )
    };
    let elapsed = if elapsed.is_zero() {
        Duration::from_secs(1)
    } else {
        elapsed
    };
    let workers = WORKERS.load(Ordering::Relaxed);
    if let Some(figures) = figures(counts, standing, refused, workers, elapsed) {
        say(&figures);
    }
}

/// Says the line of `figures`.
fn say(figures: &Figures) {
    let count = |what: Counted| figures.counts[what as usize];
    let standing = &figures.standing;
    tracing::info!(
        target: "dstorage",
        unsubmitted = standing.unsubmitted,
        waiting = standing.waiting,
        running = standing.running,
        unwritten = standing.unwritten,
        queues = standing.queues,
        oldest_unsubmitted_ms = standing.oldest_ms[0],
        oldest_waiting_ms = standing.oldest_ms[1],
        oldest_running_ms = standing.oldest_ms[2],
        oldest_unwritten_ms = standing.oldest_ms[3],
        done = count(Counted::Done),
        failed = count(Counted::Failed),
        mib = count(Counted::Bytes) >> 20,
        source_mib = count(Counted::SourceBytes) >> 20,
        busy_percent = figures.busy_percent,
        statuses = count(Counted::Statuses),
        signals = count(Counted::Signals),
        events = count(Counted::Events),
        staged_mib = standing.staged >> 20,
        staging_refused = figures.refused,
        full_waits = count(Counted::FullWaits),
        read_retries = count(Counted::ReadRetries),
        page_retries = count(Counted::PageRetries),
        list_waits = count(Counted::ListWaits),
        "DirectStorage in the last second: what stands unsubmitted, waiting, running and unwritten, the oldest of each, and what was done"
    );
}
