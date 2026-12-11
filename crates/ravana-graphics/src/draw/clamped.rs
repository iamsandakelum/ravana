//! How the title's indirect executions were clamped, spec 06 3.10.2: in
//! the list's open pass of many, by a pass opened for them, with what
//! closed the one before, or alone; or not at all, run from the record as
//! made as `RAVANA_CLAMP_MADE` lets it. Each second with any, a line after the
//! frame line says how many a frame went each way, so how many passes and
//! how many waits on the card a frame takes can be read beside the
//! executions.

use std::cell::Cell;
use std::sync::Once;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::output::tally::{self, Held};

/// What closed a list's last pass of clamps.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Closed {
    /// Nothing: no pass was open yet in this recording.
    #[default]
    Nothing,
    /// A dispatch, whose programs may write what later executions read.
    Dispatch,
    /// A draw whose program may store.
    Store,
    /// A call of the title that may write buffer memory: a copy or a clear.
    Write,
    /// A wait of the title's, a barrier or a pipeline sync, or an indirect
    /// draw, after a dispatch, whose programs may have written what later
    /// executions read.
    Wait,
}

/// How one execution was clamped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    /// In the list's open pass.
    Joined,
    /// By a pass opened for it, after what closed the one before.
    Opened(Closed),
    /// By a pass opened for it as the open one could not take its record:
    /// a fifth argument copy, or a full table.
    Untaken,
    /// Alone: more records than one, a count, or passes turned off.
    Alone,
    /// Not clamped: run from the record as made, `ordered` when a barrier
    /// was recorded for it, else under the one standing.
    Made {
        /// Whether a barrier was recorded for it.
        ordered: bool,
    },
    /// Not clamped: run from the record as made under a barrier of the
    /// title's own that orders the argument fetch, no barrier of Ravana's
    /// recorded for it.
    TitleOrdered,
}

/// The ways counted here.
const WAYS: usize = 11;

/// The executions clamped each way so far, in the order of [`How::index`].
static COUNTS: [AtomicU64; WAYS] = [const { AtomicU64::new(0) }; WAYS];

/// The barriers recorded for records run as made since the last line:
/// those right behind a barrier of the title's, no work of the title's
/// recorded between, and those alone among work.
static MADE_WHERE: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

thread_local! {
    /// This thread's counts of [`MADE_WHERE`] not yet added to it.
    static MADE_HELD: Held<2> = const { Cell::new(([0; 2], 0)) };
}

/// The budget's words the lists' runs left since the last line: the most
/// mesh groups one record asked, the mesh groups asked, the records run
/// empty for want of budget, the largest cost of those, 0 under 2^22, and
/// the records passes of many wrote empty.
static BUDGET_WORDS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

impl How {
    /// Its place among the counts.
    const fn index(self) -> usize {
        match self {
            Self::Joined => 0,
            Self::Opened(Closed::Nothing) => 1,
            Self::Opened(Closed::Dispatch) => 2,
            Self::Opened(Closed::Store) => 3,
            Self::Opened(Closed::Write) => 4,
            Self::Opened(Closed::Wait) => 5,
            Self::Untaken => 6,
            Self::Alone => 7,
            Self::Made { ordered: false } => 8,
            Self::Made { ordered: true } => 9,
            Self::TitleOrdered => 10,
        }
    }
}

/// Counts an execution clamped as `how`, the speaker added at the first.
pub fn count(how: How) {
    static SPEAKER: Once = Once::new();
    SPEAKER.call_once(|| crate::output::meter::add_speaker(speak));
    COUNTS[how.index()].fetch_add(1, Ordering::Relaxed);
}

/// Counts a barrier recorded for a record run as made, right behind a
/// barrier of the title's with no work of the title's recorded between
/// when `behind`, else alone among work.
pub fn made_barrier(behind: bool) {
    tally::add(&MADE_HELD, &MADE_WHERE, usize::from(!behind));
}

/// Takes the budget's words a list's last run left, read at its
/// submission: spent, the most mesh groups one record asked, the mesh
/// groups asked, the records run empty for want of budget, the largest
/// cost of those and the records passes of many wrote empty; the line's
/// speaker added at the first.
pub fn budget(words: [u32; super::clamp::BUDGET_LENGTH]) {
    static SPEAKER: Once = Once::new();
    SPEAKER.call_once(|| crate::output::meter::add_speaker(speak_budget));
    let [_, largest, asked, refused, biggest, empty] = words.map(u64::from);
    BUDGET_WORDS[0].fetch_max(largest, Ordering::Relaxed);
    BUDGET_WORDS[1].fetch_add(asked, Ordering::Relaxed);
    BUDGET_WORDS[2].fetch_add(refused, Ordering::Relaxed);
    BUDGET_WORDS[3].fetch_max(biggest, Ordering::Relaxed);
    BUDGET_WORDS[4].fetch_add(empty, Ordering::Relaxed);
}

/// Says after the frame line, for a second of `frames` frames, the most
/// mesh groups one record asked, the mesh groups asked a frame, the
/// records a frame run empty for want of their list's budget of 2^27, the
/// largest cost of those, 0 under 2^22, and the records a frame passes of
/// many wrote empty, which `RAVANA_CLAMP_EMPTY` skips; nothing for a
/// second without frames.
#[expect(
    clippy::cast_precision_loss,
    reason = "groups and records in a second are far below 2^52"
)]
fn speak_budget(frames: u64, _long: bool) {
    if frames == 0 {
        return;
    }
    let [largest, asked, refused, biggest, empty] =
        std::array::from_fn(|index| BUDGET_WORDS[index].swap(0, Ordering::Relaxed));
    let asked = asked as f64 / frames as f64;
    let refused = refused as f64 / frames as f64;
    let empty = empty as f64 / frames as f64;
    tracing::info!(
        target: "d3d12",
        mesh_largest = largest,
        mesh_groups = format_args!("{asked:.0}"),
        refused = format_args!("{refused:.2}"),
        largest_cost = biggest,
        written_empty = format_args!("{empty:.1}"),
        skipped = super::batch::EMPTY.on(),
        "indirect records run empty for want of their list's budget of 2^27, and written empty by passes of many, a frame"
    );
}

/// The executions clamped each way so far, in the order of [`How::index`].
fn totals() -> [u64; WAYS] {
    std::array::from_fn(|index| COUNTS[index].load(Ordering::Relaxed))
}

/// Each of `totals` a frame over the `frames` since the counts in `last`
/// were taken, which become `totals`.
#[expect(
    clippy::cast_precision_loss,
    reason = "executions and frames in a second are far below 2^52"
)]
fn per_frame<const N: usize>(totals: [u64; N], last: &[AtomicU64; N], frames: u64) -> [f64; N] {
    std::array::from_fn(|index| {
        let since =
            totals[index].saturating_sub(last[index].swap(totals[index], Ordering::Relaxed));
        if frames == 0 {
            0.0
        } else {
            since as f64 / frames as f64
        }
    })
}

/// Says after the frame line, for a second of `frames` frames, how many
/// executions a frame joined an open pass, the passes opened, what closed
/// the pass before each, those opened as the open one could not take a
/// record, those clamped alone, those run as made with the barriers
/// recorded for them, those barriers right behind one of the title's and
/// alone among work, and those run as made under the title's own barrier;
/// nothing for a second with none.
fn speak(frames: u64, _long: bool) {
    static LAST: [AtomicU64; WAYS] = [const { AtomicU64::new(0) }; WAYS];
    static MADE_LAST: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
    let rates = per_frame(totals(), &LAST, frames);
    let made_where = per_frame(
        std::array::from_fn(|at| MADE_WHERE[at].load(Ordering::Relaxed)),
        &MADE_LAST,
        frames,
    );
    if rates.iter().all(|&rate| rate == 0.0) {
        return;
    }
    let [
        joined,
        first,
        dispatch,
        store,
        write,
        wait,
        untaken,
        alone,
        made,
        ordered,
        title_ordered,
    ] = rates;
    tracing::info!(
        target: "d3d12",
        joined = format_args!("{joined:.1}"),
        passes = format_args!("{:.1}", first + dispatch + store + write + wait + untaken),
        first_in_list = format_args!("{first:.1}"),
        after_a_dispatch = format_args!("{dispatch:.1}"),
        after_a_storing_draw = format_args!("{store:.1}"),
        after_a_copy_or_clear = format_args!("{write:.1}"),
        after_a_wait = format_args!("{wait:.1}"),
        record_not_taken = format_args!("{untaken:.1}"),
        alone = format_args!("{alone:.1}"),
        as_made = format_args!("{:.1}", made + ordered + title_ordered),
        made_barriers = format_args!("{ordered:.1}"),
        made_behind = format_args!("{:.1}", made_where[0]),
        made_alone = format_args!("{:.1}", made_where[1]),
        title_ordered = format_args!("{title_ordered:.1}"),
        "indirect executions' clamps, a frame"
    );
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicU64;

    use super::{Closed, How, WAYS, per_frame};

    /// Each way has a place of its own.
    #[test]
    fn each_way_has_a_place() {
        let ways = [
            How::Joined,
            How::Opened(Closed::Nothing),
            How::Opened(Closed::Dispatch),
            How::Opened(Closed::Store),
            How::Opened(Closed::Write),
            How::Opened(Closed::Wait),
            How::Untaken,
            How::Alone,
            How::Made { ordered: false },
            How::Made { ordered: true },
            How::TitleOrdered,
        ];
        let mut places: Vec<usize> = ways.iter().map(|how| how.index()).collect();
        places.sort_unstable();
        places.dedup();
        assert_eq!(places, (0..WAYS).collect::<Vec<_>>());
    }

    /// A second's counts come a frame each, what came since the last
    /// reading shared by its frames, and nothing for a second without
    /// frames.
    #[test]
    fn counts_come_a_frame_each() {
        let last: [AtomicU64; WAYS] = [const { AtomicU64::new(0) }; WAYS];
        let first = per_frame([40, 4, 2, 0, 0, 2, 0, 6, 8, 2, 4], &last, 2);
        assert_eq!(
            first,
            [20.0, 2.0, 1.0, 0.0, 0.0, 1.0, 0.0, 3.0, 4.0, 1.0, 2.0]
        );
        let second = per_frame([100, 4, 2, 0, 0, 2, 0, 6, 8, 2, 4], &last, 3);
        assert_eq!(
            second,
            [20.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]
        );
        assert_eq!(
            per_frame([110, 4, 2, 0, 0, 2, 0, 6, 8, 2, 4], &last, 0),
            [0.0; WAYS]
        );
    }
}
