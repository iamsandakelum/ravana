//! Worker threads for audio work. Opus decoding and DSP convolution run
//! here instead of on the game's audio mixer thread. The workers run above
//! normal priority on any core. With `RAVANA_AUDIO_WORKERS=0` the work runs
//! on the game's thread as before.
//!
//! Each stream's work always goes to the same lane, so a stream's commands
//! run in the order the game sent them. Different streams spread across
//! the lanes. Every job completes its command, so the game never waits on
//! a job that will not finish. A panic in a job ends the process in release
//! builds; where panics unwind, the job reports a failure and its lane goes
//! on. The lanes' busy time, the jobs run and the late DSP blocks are
//! counted for F3.

use std::collections::VecDeque;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, OnceLock, PoisonError};
use std::time::Instant;

use ravana_core::switches::{Flag, Rule};
use ravana_sys::cpu::{Priority, set_current_thread_priority};

/// Whether audio work runs on worker threads: `RAVANA_AUDIO_WORKERS`, on
/// unless 0.
static WORKERS: Flag = Flag::new("RAVANA_AUDIO_WORKERS", Rule::OnUnlessZero);

/// The fewest lanes.
const FEWEST: usize = 2;

/// The most lanes.
const MOST: usize = 4;

/// One command's work. The job completes its command itself.
pub(crate) type Job = Box<dyn FnOnce() + Send + 'static>;

/// One lane: its queued jobs and a signal for new ones.
#[derive(Default)]
struct Lane {
    /// Jobs waiting to run, oldest first.
    jobs: Mutex<VecDeque<Job>>,
    /// Signalled when a job is added.
    queued: Condvar,
}

/// The lanes. Their threads start when the first job arrives.
static LANES: OnceLock<Vec<&'static Lane>> = OnceLock::new();

/// Nanoseconds the lanes spent on jobs since the last take.
static BUSY: AtomicU64 = AtomicU64::new(0);

/// Jobs run since the last take.
static RUN: AtomicU64 = AtomicU64::new(0);

/// DSP blocks that completed more than one block length after submission,
/// since the last take.
static LATE: AtomicU64 = AtomicU64::new(0);

/// Whether audio work runs on worker threads.
pub(crate) fn on() -> bool {
    WORKERS.on()
}

/// The lane count for `processors` logical processors: a third of them,
/// between [`FEWEST`] and [`MOST`].
fn lanes_for(processors: usize) -> usize {
    (processors / 3).clamp(FEWEST, MOST)
}

/// The lanes, starting their threads on first use.
fn lanes() -> &'static [&'static Lane] {
    LANES.get_or_init(|| {
        let processors = std::thread::available_parallelism().map_or(FEWEST, usize::from);
        (0..lanes_for(processors))
            .map(|index| {
                let lane: &'static Lane = Box::leak(Box::default());
                let spawned = std::thread::Builder::new()
                    .name(format!("ravana audio {index}"))
                    .spawn(move || serve(lane));
                if let Err(error) = spawned {
                    tracing::warn!(target: "audio", %error, "an audio worker could not be started");
                }
                lane
            })
            .collect()
    })
}

/// Queues `job` on the lane for `key`. A stream uses one key for all its
/// work.
pub(crate) fn run(key: usize, job: Job) {
    let lanes = lanes();
    let Some(lane) = lanes.get(key % lanes.len().max(1)) else {
        job();
        return;
    };
    lane.jobs
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push_back(job);
    lane.queued.notify_one();
}

/// Runs `lane`'s jobs in order, at above normal priority.
fn serve(lane: &'static Lane) {
    if let Err(error) = set_current_thread_priority(Priority::AboveNormal) {
        tracing::debug!(target: "audio", %error, "an audio worker keeps its priority");
    }
    loop {
        let job = {
            let mut jobs = lane.jobs.lock().unwrap_or_else(PoisonError::into_inner);
            loop {
                if let Some(job) = jobs.pop_front() {
                    break job;
                }
                jobs = lane
                    .queued
                    .wait(jobs)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        };
        let started = Instant::now();
        if std::panic::catch_unwind(AssertUnwindSafe(job)).is_err() {
            tracing::warn!(target: "audio", "an audio job panicked; its lane goes on");
        }
        let nanos = u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX);
        BUSY.fetch_add(nanos, Ordering::Relaxed);
        RUN.fetch_add(1, Ordering::Relaxed);
    }
}

/// Counts one late DSP block.
pub(crate) fn late() {
    LATE.fetch_add(1, Ordering::Relaxed);
}

/// The lanes' work since the last take: busy nanoseconds, jobs run and
/// late DSP blocks. Resets the counts.
pub fn take() -> (u64, u64, u64) {
    (
        BUSY.swap(0, Ordering::Relaxed),
        RUN.swap(0, Ordering::Relaxed),
        LATE.swap(0, Ordering::Relaxed),
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::mpsc;

    use super::{lanes_for, run};

    /// The lane count is a third of the processors, from two to four.
    #[test]
    fn lanes_by_processors() {
        assert_eq!(lanes_for(1), 2);
        assert_eq!(lanes_for(8), 2);
        assert_eq!(lanes_for(12), 4);
        assert_eq!(lanes_for(32), 4);
    }

    /// Jobs for one key run in the order queued. A panicking job does not
    /// stop the lane.
    #[test]
    fn runs_a_key_in_order() {
        let (send, receive) = mpsc::channel();
        let order = Arc::new(std::sync::Mutex::new(Vec::new()));
        for number in 0..32 {
            let order = Arc::clone(&order);
            let send = send.clone();
            run(
                7,
                Box::new(move || {
                    order.lock().unwrap().push(number);
                    if number == 31 {
                        send.send(()).unwrap();
                    }
                }),
            );
            if number == 10 {
                run(7, Box::new(|| panic!("a job that fails")));
            }
        }
        receive
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        assert_eq!(*order.lock().unwrap(), (0..32).collect::<Vec<_>>());
    }
}
