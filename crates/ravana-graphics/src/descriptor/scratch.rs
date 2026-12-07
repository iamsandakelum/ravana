//! The scratch slots of a PC view heap, spec 05 2.11 and 3.25: a flag per
//! slot, taken in runs by the lists that make tables afresh and given back
//! once the card has run them. A taker that finds no run free while the
//! slots of lists on the card could make one waits for them to come back,
//! spec 05 3.25.4, for `RAVANA_SCRATCH_WAIT` milliseconds at most; and a
//! line a minute says how many slots are kept and taken, the most taken at
//! once, how many lists on the card hold, and what was refused or waited
//! for, so a long session shows how near the slots run out.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, Once, PoisonError};
use std::time::{Duration, Instant};

use ravana_core::switches::Number;

/// The most milliseconds a take waits for slots of lists on the card:
/// `RAVANA_SCRATCH_WAIT`, 0 for none.
static SCRATCH_WAIT: Number = Number::new("RAVANA_SCRATCH_WAIT");

/// The milliseconds a take waits at most unless `RAVANA_SCRATCH_WAIT` says.
const WAIT_MS: i64 = 100;

/// The most milliseconds `RAVANA_SCRATCH_WAIT` may ask.
const MOST_WAIT_MS: i64 = 1_000;

/// How often the scratch line is said.
const EVERY: Duration = Duration::from_secs(60);

/// What every heap's scratch holds and did, for the line: slots kept,
/// slots taken now, the most taken at once since the line, slots of lists
/// sent to the card and not back, then since the line the takes refused,
/// the takes that waited, those of them that got their slots, and the
/// microseconds they waited.
static TALLY: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];

/// Where [`TALLY`] keeps the slots kept.
const KEPT: usize = 0;

/// Where [`TALLY`] keeps the slots taken now.
const TAKEN: usize = 1;

/// Where [`TALLY`] keeps the most taken at once since the line.
const PEAK: usize = 2;

/// Where [`TALLY`] keeps the slots of lists sent to the card.
const FLYING: usize = 3;

/// Where [`TALLY`] counts the takes refused.
const REFUSED: usize = 4;

/// Where [`TALLY`] counts the takes that waited.
const WAITED: usize = 5;

/// Where [`TALLY`] counts the waits that got their slots.
const MET: usize = 6;

/// Where [`TALLY`] keeps the microseconds waited.
const WAITED_US: usize = 7;

/// When the scratch line was last said; none before the first heap.
static SAID: Mutex<Option<Instant>> = Mutex::new(None);

/// The milliseconds a take waits at most for slots of lists on the card,
/// as `RAVANA_SCRATCH_WAIT` gives them, 0 to 1,000, else 100.
pub fn wait_most() -> Duration {
    let millis = SCRATCH_WAIT.or(WAIT_MS).clamp(0, MOST_WAIT_MS);
    Duration::from_millis(u64::try_from(millis).unwrap_or(0))
}

/// The scratch slots of a PC heap: which are taken, a cursor where the
/// next search starts, the free count, the shortest run refused since
/// slots were last given back, and how many of the taken ones lists sent
/// to the card hold.
#[derive(Debug)]
pub(crate) struct Ring {
    /// A flag per scratch slot.
    taken: Vec<bool>,
    /// Where the next search starts.
    cursor: u32,
    /// Free slots.
    free: u32,
    /// The shortest run refused since slots were last given back.
    refused: u32,
    /// Taken slots of lists sent to the card, not given back yet.
    flying: u32,
}

impl Ring {
    /// A ring of `count` free slots.
    pub(crate) fn new(count: u32) -> Self {
        Self {
            taken: vec![false; usize::try_from(count).unwrap_or(0)],
            cursor: 0,
            free: count,
            refused: u32::MAX,
            flying: 0,
        }
    }

    /// The slots it holds.
    pub(crate) fn slots(&self) -> u32 {
        u32::try_from(self.taken.len()).unwrap_or(u32::MAX)
    }

    /// The slots taken.
    pub(crate) fn in_use(&self) -> u32 {
        self.slots() - self.free
    }

    /// The taken slots of lists sent to the card.
    pub(crate) fn flying(&self) -> u32 {
        self.flying
    }

    /// The first of `count` free slots in a row, the cursor's side first,
    /// never wrapping round the ring's end; none when there is no such
    /// run, which a run at least as long as one refused since the last
    /// give-back is told without a search.
    pub(crate) fn take(&mut self, count: u32) -> Option<u32> {
        let length = self.slots();
        if count == 0 || count > length || count > self.free || count >= self.refused {
            return None;
        }
        let found = self
            .search(self.cursor, length, count)
            .or_else(|| self.search(0, (self.cursor + count - 1).min(length), count));
        let Some(first) = found else {
            self.refused = self.refused.min(count);
            return None;
        };
        for slot in first..first + count {
            if let Some(flag) = self
                .taken
                .get_mut(usize::try_from(slot).unwrap_or(usize::MAX))
            {
                *flag = true;
            }
        }
        self.free -= count;
        self.cursor = (first + count) % length;
        Some(first)
    }

    /// The first run of `count` free slots starting in `[from, to)` and
    /// lying wholly before the ring's end.
    fn search(&self, from: u32, to: u32, count: u32) -> Option<u32> {
        let length = self.slots();
        let mut start = from;
        while start < to && start + count <= length {
            let blocked = (start..start + count)
                .rev()
                .find(|&slot| self.taken[usize::try_from(slot).unwrap_or(0)]);
            match blocked {
                None => return Some(start),
                Some(slot) => start = slot + 1,
            }
        }
        None
    }

    /// Gives back `count` slots from `first`, the ones taken among them
    /// counted free again, the run cleared in one step: how many were.
    pub(crate) fn give_back(&mut self, first: u32, count: u32) -> u32 {
        let length = self.taken.len();
        let start = usize::try_from(first).unwrap_or(length).min(length);
        let end = usize::try_from(first.saturating_add(count))
            .unwrap_or(length)
            .min(length);
        let Some(run) = self.taken.get_mut(start..end) else {
            return 0;
        };
        let freed = u32::try_from(run.iter().filter(|&&taken| taken).count()).unwrap_or(0);
        run.fill(false);
        self.free += freed;
        self.refused = u32::MAX;
        freed
    }

    /// Counts `count` taken slots as held by a list sent to the card.
    pub(crate) fn fly(&mut self, count: u32) {
        self.flying = self.flying.saturating_add(count).min(self.in_use());
    }

    /// Counts `count` slots of a list sent to the card as back.
    pub(crate) fn landed(&mut self, count: u32) {
        self.flying = self.flying.saturating_sub(count);
    }
}

/// A heap's scratch slots, spec 05 3.25: the ring under its lock, and the
/// takers waiting for slots of lists on the card told as slots come back.
#[derive(Debug)]
pub(crate) struct Scratch {
    /// The ring.
    ring: Mutex<Ring>,
    /// Told whenever slots come back.
    back: Condvar,
}

impl Scratch {
    /// Scratch of `count` free slots, counted among those kept; the line a
    /// minute starts with the first that has any.
    pub(crate) fn new(count: u32) -> Self {
        if count > 0 {
            TALLY[KEPT].fetch_add(u64::from(count), Ordering::Relaxed);
            start_line();
        }
        Self {
            ring: Mutex::new(Ring::new(count)),
            back: Condvar::new(),
        }
    }

    /// The ring, locked.
    fn ring(&self) -> MutexGuard<'_, Ring> {
        self.ring.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The first of `count` free slots in a row, taken; none when no such
    /// run is free, nothing waited for.
    pub(crate) fn take(&self, count: u32) -> Option<u32> {
        let mut ring = self.ring();
        let first = ring.take(count)?;
        drop(ring);
        taken(count);
        Some(first)
    }

    /// The first of `count` free slots in a row, taken, spec 05 3.25.4:
    /// when no such run is free while the slots lists on the card hold
    /// could make one, waits for them to come back, as the card runs those
    /// lists, for `most` at most, trying again each time some do; none,
    /// counted as refused, when no run is free by then or nothing on the
    /// card holds enough.
    pub(crate) fn take_waiting(&self, count: u32, most: Duration) -> Option<u32> {
        let mut ring = self.ring();
        if let Some(first) = ring.take(count) {
            drop(ring);
            taken(count);
            return Some(first);
        }
        if most.is_zero() || count == 0 || ring.flying() < count {
            drop(ring);
            TALLY[REFUSED].fetch_add(1, Ordering::Relaxed);
            return None;
        }
        let started = Instant::now();
        let mut found = None;
        while found.is_none() && ring.flying() >= count {
            let left = most.saturating_sub(started.elapsed());
            if left.is_zero() {
                break;
            }
            ring = self
                .back
                .wait_timeout(ring, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
            found = ring.take(count);
        }
        drop(ring);
        TALLY[WAITED].fetch_add(1, Ordering::Relaxed);
        TALLY[WAITED_US].fetch_add(
            u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX),
            Ordering::Relaxed,
        );
        if found.is_some() {
            TALLY[MET].fetch_add(1, Ordering::Relaxed);
            taken(count);
        } else {
            TALLY[REFUSED].fetch_add(1, Ordering::Relaxed);
        }
        found
    }

    /// Gives back every run of `runs`, each its first slot and its count,
    /// under one lock of the ring, `flew` of their slots held by lists sent
    /// to the card; the takers waiting are told once.
    pub(crate) fn give_back_runs(&self, runs: impl IntoIterator<Item = (u32, u32)>, flew: u32) {
        let mut ring = self.ring();
        let freed: u32 = runs
            .into_iter()
            .map(|(first, count)| ring.give_back(first, count))
            .sum();
        let before = ring.flying();
        ring.landed(flew);
        let landed = before - ring.flying();
        drop(ring);
        TALLY[FLYING].fetch_sub(u64::from(landed), Ordering::Relaxed);
        TALLY[TAKEN].fetch_sub(u64::from(freed), Ordering::Relaxed);
        self.back.notify_all();
    }

    /// Counts `count` taken slots as held by a list sent to the card.
    pub(crate) fn fly(&self, count: u32) {
        let mut ring = self.ring();
        let before = ring.flying();
        ring.fly(count);
        TALLY[FLYING].fetch_add(u64::from(ring.flying() - before), Ordering::Relaxed);
    }

    /// The slots taken now and those of them lists sent to the card hold.
    pub(crate) fn held(&self) -> (u32, u32) {
        let ring = self.ring();
        (ring.in_use(), ring.flying())
    }
}

impl Drop for Scratch {
    /// Takes its slots out of the line's counts.
    fn drop(&mut self) {
        let ring = self.ring();
        let (kept, in_use, flying) = (ring.slots(), ring.in_use(), ring.flying());
        drop(ring);
        TALLY[KEPT].fetch_sub(u64::from(kept), Ordering::Relaxed);
        TALLY[TAKEN].fetch_sub(u64::from(in_use), Ordering::Relaxed);
        TALLY[FLYING].fetch_sub(u64::from(flying), Ordering::Relaxed);
    }
}

/// Counts `count` slots taken, and the most taken at once.
fn taken(count: u32) {
    let now = TALLY[TAKEN].fetch_add(u64::from(count), Ordering::Relaxed) + u64::from(count);
    TALLY[PEAK].fetch_max(now, Ordering::Relaxed);
}

/// Starts the line a minute, once.
fn start_line() {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        *SAID.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
        crate::output::meter::add_speaker(speak);
    });
}

/// What the line says: slots kept, taken now, the most taken at once,
/// those of lists on the card, then the takes refused, those that waited,
/// those of them that got their slots and the milliseconds waited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Said {
    /// Slots kept.
    pub kept: u64,
    /// Slots taken now.
    pub in_use: u64,
    /// The most taken at once since the last line.
    pub peak: u64,
    /// Slots of lists on the card.
    pub on_the_card: u64,
    /// Takes refused.
    pub refused: u64,
    /// Takes that waited.
    pub waited: u64,
    /// Waits that got their slots.
    pub met: u64,
    /// Microseconds waited.
    pub waited_us: u64,
}

/// Takes what the line says since the last line, the peak starting again
/// from the slots taken now.
pub fn take_said() -> Said {
    let in_use = TALLY[TAKEN].load(Ordering::Relaxed);
    Said {
        kept: TALLY[KEPT].load(Ordering::Relaxed),
        in_use,
        peak: TALLY[PEAK].swap(in_use, Ordering::Relaxed).max(in_use),
        on_the_card: TALLY[FLYING].load(Ordering::Relaxed),
        refused: TALLY[REFUSED].swap(0, Ordering::Relaxed),
        waited: TALLY[WAITED].swap(0, Ordering::Relaxed),
        met: TALLY[MET].swap(0, Ordering::Relaxed),
        waited_us: TALLY[WAITED_US].swap(0, Ordering::Relaxed),
    }
}

/// Says, once a minute, what the scratch slots of every view heap hold
/// and did.
fn speak(_frames: u64, _long: bool) {
    {
        let mut said = SAID.lock().unwrap_or_else(PoisonError::into_inner);
        let now = Instant::now();
        if said.is_some_and(|at| now.duration_since(at) < EVERY) {
            return;
        }
        *said = Some(now);
    }
    let said = take_said();
    tracing::info!(target: "d3d12", slots = said.kept, in_use = said.in_use, peak = said.peak, on_the_card = said.on_the_card, refused = said.refused, waited = said.waited, waits_met = said.met, waited_ms = format_args!("{:.1}", milliseconds(said.waited_us)), wait_most_ms = wait_most().as_millis(), "scratch descriptor slots in the last minute: those kept, taken now, the most taken at once, those lists on the card hold, the takes refused and those that waited for lists on the card, at most wait_most_ms each (RAVANA_SCRATCH_WAIT)");
}

/// `micros` in milliseconds.
#[expect(
    clippy::cast_precision_loss,
    reason = "a minute's microseconds are far below 2^52"
)]
fn milliseconds(micros: u64) -> f64 {
    micros as f64 / 1000.0
}
