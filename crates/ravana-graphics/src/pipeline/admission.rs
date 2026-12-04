//! Memory admission for making host pipelines: a worker starts making one
//! only while the PC's free commit, less what the makings already running
//! are expected to take, stays above 4 GB, so cold compiles running
//! together do not run commit out while the title holds most of it. A
//! making that does not fit waits for room, never refused, and one making
//! always runs. What a making takes is learnt from the most private bytes
//! the process held over it, as a thread looking every 10 ms sees them,
//! starting from a guess of 1 GB; makings running together each count the
//! others' growth too, which errs on the side of room.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, PoisonError};
use std::time::Duration;

/// The free commit kept beside the makings.
pub const FLOOR: u64 = 4 << 30;

/// What a making is taken to cost before any was measured.
pub const FIRST_GUESS: u64 = 1 << 30;

/// How often the process's private bytes are looked at while makings run.
const LOOK_EVERY: Duration = Duration::from_millis(10);

/// How long a deferred making waits before it looks at the room again.
const RETRY: Duration = Duration::from_millis(50);

/// Whether a making fits with `free` commit while `running` others are
/// expected to take `expected` each, `floor` kept: always when none runs.
pub const fn fits(free: u64, running: u64, expected: u64, floor: u64) -> bool {
    running == 0 || free.saturating_sub(expected.saturating_mul(running)) >= floor
}

/// What a making is expected to take after one that took `cost`, from
/// `expected` before: a quarter of the way towards it.
pub const fn learnt(expected: u64, cost: u64) -> u64 {
    expected - expected / 4 + cost / 4
}

/// What the gate counts.
#[derive(Debug)]
struct Counts {
    /// Makings running.
    running: u64,
    /// What one is expected to take, in bytes.
    expected: u64,
    /// Makings that waited for room.
    deferred: u64,
}

/// The gate makings pass, with the commit it keeps free.
#[derive(Debug)]
pub struct Gate {
    /// The free commit kept.
    floor: u64,
    /// What it counts.
    counts: Mutex<Counts>,
    /// Woken as a making ends.
    ended: Condvar,
    /// The most private bytes each running making has seen.
    peaks: Mutex<Vec<Arc<AtomicU64>>>,
}

/// A making let through, counted until it is dropped; what it took is
/// learnt when it is ended, not when it is dropped unmade.
#[derive(Debug)]
pub struct Ticket<'a> {
    /// The gate.
    gate: &'a Gate,
    /// The process's private bytes as it began.
    before: u64,
    /// The most it has seen since.
    peak: Arc<AtomicU64>,
    /// Whether the making ran, so what it took is learnt.
    made: bool,
}

impl Gate {
    /// A gate keeping `floor` of commit free, a making first taken to cost
    /// `guess`.
    pub const fn new(floor: u64, guess: u64) -> Self {
        Self {
            floor,
            counts: Mutex::new(Counts {
                running: 0,
                expected: guess,
                deferred: 0,
            }),
            ended: Condvar::new(),
            peaks: Mutex::new(Vec::new()),
        }
    }

    /// Lets a making through once it fits with the free commit `free`
    /// gives, none when unknown counting as room, with the process's
    /// private bytes `private` at that moment; waits for room meanwhile,
    /// said the first time.
    pub fn admit(&self, free: impl Fn() -> Option<u64>, private: u64) -> Ticket<'_> {
        let mut counts = self.counts.lock().unwrap_or_else(PoisonError::into_inner);
        let mut said = false;
        while !free().is_none_or(|free| fits(free, counts.running, counts.expected, self.floor)) {
            if !said {
                said = true;
                counts.deferred += 1;
                if counts.deferred == 1 {
                    tracing::info!(target: "pipelines", running = counts.running, expected_mib = counts.expected >> 20, floor_mib = self.floor >> 20, "a pipeline waits for free commit before it is made");
                }
            }
            counts = self
                .ended
                .wait_timeout(counts, RETRY)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        counts.running += 1;
        drop(counts);
        let peak = Arc::new(AtomicU64::new(private));
        self.peaks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Arc::clone(&peak));
        Ticket {
            gate: self,
            before: private,
            peak,
            made: false,
        }
    }

    /// Notes `private` bytes in every running making's peak.
    fn look(&self, private: u64) {
        for peak in self
            .peaks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
        {
            peak.fetch_max(private, Ordering::Relaxed);
        }
    }

    /// What one making is expected to take now, in bytes.
    pub fn expected(&self) -> u64 {
        self.counts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .expected
    }

    /// Makings running now.
    pub fn running(&self) -> u64 {
        self.counts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .running
    }
}

impl Ticket<'_> {
    /// Ends the making with the process at `private` bytes, learning what
    /// it took.
    pub fn end(mut self, private: u64) {
        self.peak.fetch_max(private, Ordering::Relaxed);
        self.made = true;
    }
}

impl Drop for Ticket<'_> {
    /// Takes the making off the gate, learning what it took when it ran,
    /// and wakes the makings waiting for room.
    fn drop(&mut self) {
        let cost = self.made.then(|| {
            self.peak
                .load(Ordering::Relaxed)
                .saturating_sub(self.before)
        });
        self.gate
            .peaks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|peak| !Arc::ptr_eq(peak, &self.peak));
        let mut counts = self
            .gate
            .counts
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        counts.running = counts.running.saturating_sub(1);
        if let Some(cost) = cost {
            counts.expected = learnt(counts.expected, cost);
        }
        drop(counts);
        self.gate.ended.notify_all();
    }
}

/// The run's gate, with the thread that looks at the process's private
/// bytes every 10 ms while makings run.
static GATE: LazyLock<Gate> = LazyLock::new(|| {
    let _ = std::thread::Builder::new()
        .name(String::from("ravana pipeline memory"))
        .spawn(|| {
            loop {
                std::thread::sleep(LOOK_EVERY);
                if GATE.running() > 0 {
                    GATE.look(ravana_sys::memory::process().private);
                }
            }
        });
    Gate::new(FLOOR, FIRST_GUESS)
});

/// Lets a worker's making through the run's gate once the PC's free commit
/// has room for it.
pub fn admit() -> Ticket<'static> {
    GATE.admit(
        || {
            ravana_sys::memory::status()
                .ok()
                .map(|status| status.commit_available)
        },
        ravana_sys::memory::process().private,
    )
}

/// Ends a making the run's gate let through, learning what it took.
pub fn end(ticket: Ticket<'static>) {
    ticket.end(ravana_sys::memory::process().private);
}

#[cfg(test)]
mod tests;
