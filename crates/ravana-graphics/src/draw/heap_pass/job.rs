//! The heap buffer pass as a job, with `RAVANA_BUFFER_PASS_JOB=1`. Begun at the
//! frame's first bind of a view heap's table of strides, the pass looks at
//! the heap's buffer slots on a wide helper, the heap held meanwhile, while
//! the binding list goes on with its calls; the looks of 1,024 slots or
//! more are spread over the helpers free to help. The ranges it finds are asked
//! of that list as its submission is prepared, before anything there reads
//! its steps, at the place among them where the pass began, so its
//! refreshes stand among the list's title copies as the pass in the call
//! put them. The submission waits for the job only while it has not ended,
//! and runs it itself when no helper took it by then. A line a second
//! tells the jobs begun, their milliseconds waiting for a helper and on
//! the helpers, the milliseconds from their begin to their submission's
//! taking, and the waits of the submissions that found theirs unfinished.

use std::sync::PoisonError;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

use ravana_core::switches::{Flag, Rule};

use super::{Asked, PassSwitches, Turn};
use crate::descriptor::heap::DescriptorHeap;
use crate::memory::wide::{self, Later};

/// Whether the buffer pass runs as a job: `RAVANA_BUFFER_PASS_JOB`, only
/// with 1.
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "tests run the pass as a job only as each test says"
    )
)]
static PASS_JOB: Flag = Flag::new("RAVANA_BUFFER_PASS_JOB", Rule::OnlyIfOne);

#[cfg(test)]
thread_local! {
    /// What the tests take [`on`] to say on their thread.
    pub(crate) static TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether the buffer pass runs as a job, `RAVANA_BUFFER_PASS_JOB` only
/// at 1; in tests only as the test on the thread says.
pub(super) fn on() -> bool {
    #[cfg(test)]
    {
        TESTED.get()
    }
    #[cfg(not(test))]
    {
        PASS_JOB.on()
    }
}

/// Since the line last spoke: jobs begun, their nanoseconds on the
/// helpers, submissions that found their job unfinished, the nanoseconds
/// they waited, jobs a submission ran itself, the jobs' nanoseconds
/// before a helper took them, and those from their begin to their
/// submission's taking, by the places below.
static COUNTS: [AtomicU64; 7] = [const { AtomicU64::new(0) }; 7];

/// The place in [`COUNTS`] of jobs begun.
const BEGUN: usize = 0;

/// The place in [`COUNTS`] of the jobs' nanoseconds.
const WORKED: usize = 1;

/// The place in [`COUNTS`] of submissions that found their job unfinished.
const WAITS: usize = 2;

/// The place in [`COUNTS`] of the nanoseconds they waited.
const WAITED: usize = 3;

/// The place in [`COUNTS`] of jobs a submission ran itself.
const RAN_HERE: usize = 4;

/// The place in [`COUNTS`] of the jobs' nanoseconds before a helper, or
/// their submission, took them.
const QUEUED: usize = 5;

/// The place in [`COUNTS`] of the nanoseconds from the jobs' begin to
/// their submission's taking.
const WINDOW: usize = 6;

/// Whether the line was given to the meter.
static SPEAKING: AtomicBool = AtomicBool::new(false);

/// Adds `amount` at `which` of [`COUNTS`].
fn count(which: usize, amount: u64) {
    COUNTS[which].fetch_add(amount, Ordering::Relaxed);
}

/// The nanoseconds since `since`.
fn nanos_since(since: Instant) -> u64 {
    u64::try_from(since.elapsed().as_nanos()).unwrap_or(u64::MAX)
}

/// A reference to a title view heap taken for a job, or for a pass in the
/// call spreading its looks, given back when it goes: the heap stays while
/// they read it, though the title may let it go meanwhile.
#[derive(Debug)]
pub(super) struct Held(pub(super) usize);

impl Held {
    /// A reference to `heap`.
    pub(super) fn of(heap: &DescriptorHeap) -> Self {
        Self(crate::descriptor::heap::hold(heap))
    }
}

impl Drop for Held {
    /// Gives the reference back.
    fn drop(&mut self) {
        unsafe { crate::descriptor::heap::let_go(self.0) };
    }
}

/// A buffer pass running as a job, until a submission takes what it found.
#[derive(Debug)]
pub struct Coming {
    /// The job.
    job: Later<Asked>,
    /// When it was begun, at its bind.
    bound: Instant,
}

impl Coming {
    /// What the pass found, once it has ended: waited for, and counted,
    /// only while it has not, or run here when no helper took it yet;
    /// nothing when it failed. The time since its begin is counted.
    pub fn wait(self) -> Asked {
        let began = Instant::now();
        count(WINDOW, nanos_since(self.bound));
        let unfinished = !self.job.ended();
        let (asked, here) = self.job.wait();
        if unfinished {
            count(WAITS, 1);
            count(WAITED, nanos_since(began));
        }
        if here {
            count(RAN_HERE, 1);
        }
        asked.unwrap_or_default()
    }

    /// `look` given what the pass found, when it has ended, without waiting
    /// and leaving it for the submission to take; none while it runs.
    pub fn peek<R>(&self, look: impl FnOnce(&Asked) -> R) -> Option<R> {
        self.job.peek(look)
    }
}

/// Begins the buffer pass over `heap` in its `turn`, with the `switches`
/// read as it began, as a job on a wide helper, the heap held until it
/// ends; none without a host device or the heap's pass state, for the
/// pass to run in the call. The heap's jobs look one at a time; a job
/// whose pass is older than one that looked already asks what the heap's
/// passes know then, without a look, so nothing older is put over newer.
pub(super) fn begin(heap: &DescriptorHeap, turn: Turn, switches: PassSwitches) -> Option<Coming> {
    let host = crate::host::made()?;
    heap.passes_made()?;
    if !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
    let held = Held::of(heap);
    count(BEGUN, 1);
    let bound = Instant::now();
    let job = wide::later(move || {
        count(QUEUED, nanos_since(bound));
        let began = Instant::now();
        let heap = unsafe { crate::descriptor::heap::held(held.0) };
        let asked = super::state_of(heap).map_or_else(Asked::default, |state| {
            let mut newest = state.jobs.lock().unwrap_or_else(PoisonError::into_inner);
            if newest.is_some_and(|newest| turn.number < newest) {
                return super::known_spans(state, switches.keeps());
            }
            *newest = Some(turn.number);
            let mut asked =
                super::find_spans(host, (state, heap), turn, switches, Some((host, held.0)));
            asked.objects = super::open_objects(state);
            asked
        });
        drop(held);
        count(WORKED, nanos_since(began));
        asked
    });
    Some(Coming { job, bound })
}

/// The line each meter second while passes run as jobs, a frame of
/// `frames`: the jobs begun, their milliseconds waiting for a helper and
/// on the helpers, the milliseconds from their begin to their
/// submission's taking, the submissions that found theirs unfinished and
/// their milliseconds waiting, and the jobs a submission ran itself.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts and nanoseconds are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    let frames = frames.max(1) as f64;
    let [begun, worked, waits, waited, here, queued, window] = COUNTS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    if begun + waits == 0 {
        return;
    }
    let ms = |nanos: u64| format!("{:.2}", nanos as f64 / 1e6 / frames);
    tracing::info!(target: "d3d12", begun, queued_ms = %ms(queued), job_ms = %ms(worked), window_ms = %ms(window), waits, waited_ms = %ms(waited), ran_here = here, "the heap buffer passes run as jobs, a frame: the jobs begun, their milliseconds waiting for a helper and on the helpers, the milliseconds from their begin to their submission's taking, the submissions that found theirs unfinished and their wait, and the jobs a submission ran itself (RAVANA_BUFFER_PASS_JOB)");
}
