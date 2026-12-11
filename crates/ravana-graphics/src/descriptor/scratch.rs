//! The scratch slots of a PC view heap, spec 05 2.11 and 3.25: a flag per
//! slot, taken in runs by the lists that make tables afresh and given back
//! once the card has run them. No call goes without its slots while room
//! can still come back: a taker that finds no run waits, spec 05 3.25.4
//! widened, while lists on the card hold enough slots for its run, while
//! the submission line has work it can send without the taker, and, for
//! work recorded ahead of the title's submission, while work the line
//! waits for is being applied; for `RAVANA_SCRATCH_WAIT` milliseconds at
//! most, and not at all for a moment after a take waited out its whole
//! time. Work recorded ahead leaves the last free slots, the reserve,
//! `RAVANA_SCRATCH_RESERVE` (an eighth of the ring unless set), to the
//! work the line waits for, unless nothing can bring room back. A take
//! refused is counted and told, and the calls dropped for it are counted
//! by program and told each second there are any. A line a minute says
//! how many slots are kept and taken, the most taken at once and the most
//! held off the card, how many lists on the card hold, and what was
//! refused, held back, given reserve slots or waited for.

use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, Once, PoisonError};
use std::time::{Duration, Instant};

use ravana_core::switches::Number;

/// The most milliseconds a take waits for slots to come back:
/// `RAVANA_SCRATCH_WAIT`, 0 for none.
static SCRATCH_WAIT: Number = Number::new("RAVANA_SCRATCH_WAIT");

/// The milliseconds a take waits at most unless `RAVANA_SCRATCH_WAIT` says.
const WAIT_MS: i64 = 100;

/// The most milliseconds `RAVANA_SCRATCH_WAIT` may ask.
const MOST_WAIT_MS: i64 = 1_000;

/// Slots of a ring kept back from work recorded ahead of the title's
/// submission: `RAVANA_SCRATCH_RESERVE`, at most half the ring.
static SCRATCH_RESERVE: Number = Number::new("RAVANA_SCRATCH_RESERVE");

/// The share of a ring kept back unless `RAVANA_SCRATCH_RESERVE` says: one
/// slot in eight.
const RESERVE_SHARE: u32 = 8;

/// How long a waiting take sleeps between looks at whether room can still
/// come back, as the submission line's work tells no one.
const SLICE: Duration = Duration::from_millis(1);

/// Looks in a row finding nothing that can bring room back after which a
/// waiting take stops.
const HOPELESS_LOOKS: u32 = 2;

/// How long after a take of a ring waited out its whole time no take of
/// that ring waits, so a stall that no slot ends is not waited out again
/// call after call.
const SPENT_HOLD: Duration = Duration::from_millis(250);

/// How often the scratch line is said.
const EVERY: Duration = Duration::from_secs(60);

/// How many programs the line of calls dropped for want of slots names.
const PROGRAMS_TOLD: usize = 8;

/// What every heap's scratch holds and did, for the line, by the places
/// below.
static TALLY: [AtomicU64; 14] = [const { AtomicU64::new(0) }; 14];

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

/// Where [`TALLY`] keeps the slots kept back from work ahead.
const RESERVED: usize = 8;

/// Where [`TALLY`] counts the takes of work ahead that the reserve held
/// back from a run that was free.
const HELD_BACK: usize = 9;

/// Where [`TALLY`] counts the takes given reserve slots as nothing could
/// bring room back in time.
const DIPPED: usize = 10;

/// Where [`TALLY`] counts the waits begun with too few slots on the card
/// for the run, on the submission line or work the line waits for.
const LINE_WAITS: usize = 11;

/// Where [`TALLY`] counts the waits that ran out their whole time.
const SPENT: usize = 12;

/// Where [`TALLY`] keeps the most slots taken and not on the card at once
/// since the line.
const PEAK_OFF: usize = 13;

/// Takes waiting now for slots to come back.
static STARVING: AtomicU64 = AtomicU64::new(0);

/// When the scratch line was last said; none before the first heap.
static SAID: Mutex<Option<Instant>> = Mutex::new(None);

/// The calls dropped for want of scratch slots since the last line, by
/// program.
static DROPPED_BY: Mutex<Vec<(String, u64)>> = Mutex::new(Vec::new());

/// Gives the line of calls dropped for want of slots to the meter, once.
static DROPPED_SPEAKER: Once = Once::new();

thread_local! {
    /// Whether this thread's last take of scratch slots was refused.
    static REFUSED_HERE: Cell<bool> = const { Cell::new(false) };
}

/// The milliseconds a take waits at most for slots to come back, as
/// `RAVANA_SCRATCH_WAIT` gives them, 0 to 1,000, else 100.
pub fn wait_most() -> Duration {
    let millis = SCRATCH_WAIT.or(WAIT_MS).clamp(0, MOST_WAIT_MS);
    Duration::from_millis(u64::try_from(millis).unwrap_or(0))
}

/// The slots a ring of `slots` keeps back from work recorded ahead of the
/// title's submission: `RAVANA_SCRATCH_RESERVE` where it gives a number,
/// else an eighth of the ring, at most half of it either way.
pub fn reserve_for(slots: u32) -> u32 {
    SCRATCH_RESERVE
        .get()
        .and_then(|asked| u32::try_from(asked).ok())
        .unwrap_or(slots / RESERVE_SHARE)
        .min(slots / 2)
}

/// Whether any take waits now for slots to come back.
pub fn starving() -> bool {
    STARVING.load(Ordering::Relaxed) > 0
}

/// Notes whether this thread's take of scratch slots was refused, for the
/// call it drops to be counted by its program.
pub(crate) fn note_take(refused: bool) {
    REFUSED_HERE.set(refused);
}

/// Whether this thread's last take of scratch slots was refused, the note
/// taken.
fn take_refused_here() -> bool {
    REFUSED_HERE.replace(false)
}

/// Counts a call of `program` dropped, when it was for want of scratch
/// slots, as this thread's last take was refused; the line of such calls
/// given to the meter at the first.
pub fn note_if_refused(program: &str) {
    if !take_refused_here() {
        return;
    }
    DROPPED_SPEAKER.call_once(|| crate::output::meter::add_speaker(speak_dropped));
    let mut dropped = DROPPED_BY.lock().unwrap_or_else(PoisonError::into_inner);
    match dropped.iter_mut().find(|(known, _)| known == program) {
        Some((_, count)) => *count += 1,
        None => dropped.push((program.to_owned(), 1)),
    }
}

/// The calls of `program` dropped for want of scratch slots since the line
/// last took them.
#[cfg(test)]
pub(crate) fn dropped_for(program: &str) -> u64 {
    DROPPED_BY
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .find(|(known, _)| known == program)
        .map_or(0, |&(_, count)| count)
}

/// How a take that finds no run may wait: for `most` at most, the free
/// slots it leaves, the reserve for work recorded ahead of the title's
/// submission and none for work the line waits for, and what else than
/// lists on the card may bring room back without the taker.
#[derive(Clone, Copy)]
pub(crate) struct Patience<'a> {
    /// The most time it waits.
    pub(crate) most: Duration,
    /// The free slots it leaves.
    pub(crate) leave: u32,
    /// Whether room can come back without the taker besides lists on the
    /// card: the submission line at work, or work the line waits for being
    /// applied.
    pub(crate) coming: &'a dyn Fn() -> bool,
}

/// Nothing besides lists on the card brings room back.
#[cfg(test)]
const fn nothing_else() -> bool {
    false
}

#[cfg(test)]
impl Patience<'static> {
    /// Waiting for `most` at most, leaving no slot, with nothing besides
    /// lists on the card to bring room back.
    pub(crate) fn of_the_card(most: Duration) -> Self {
        Self {
            most,
            leave: 0,
            coming: &nothing_else,
        }
    }
}

/// The scratch slots of a PC heap: which are taken, a cursor where the
/// next search starts, the free count, the shortest run refused since
/// slots were last given back, how many of the taken ones lists sent to
/// the card hold, and when a take last waited out its whole time.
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
    /// When a take last waited out its whole time.
    spent: Option<Instant>,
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
            spent: None,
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

    /// As [`Ring::take`], with at least `leave` slots left free after it:
    /// none, without a search, when fewer would be.
    pub(crate) fn take_leaving(&mut self, count: u32, leave: u32) -> Option<u32> {
        if count.saturating_add(leave) > self.free {
            return None;
        }
        self.take(count)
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

    /// Whether a take waited out its whole time less than [`SPENT_HOLD`]
    /// before `now`.
    fn spent_lately(&self, now: Instant) -> bool {
        self.spent
            .is_some_and(|at| now.saturating_duration_since(at) < SPENT_HOLD)
    }
}

/// A heap's scratch slots, spec 05 3.25: the ring under its lock, and the
/// takers waiting for slots told as slots come back and as lists go to the
/// card.
#[derive(Debug)]
pub(crate) struct Scratch {
    /// The ring.
    ring: Mutex<Ring>,
    /// Told whenever slots come back or lists holding them go to the card.
    back: Condvar,
    /// The slots kept back from work ahead, counted for the line.
    reserve: u32,
}

impl Scratch {
    /// Scratch of `count` free slots, `reserve` of them kept back from work
    /// ahead, counted among those kept; the line a minute starts with the
    /// first that has any.
    pub(crate) fn new(count: u32, reserve: u32) -> Self {
        if count > 0 {
            TALLY[KEPT].fetch_add(u64::from(count), Ordering::Relaxed);
            TALLY[RESERVED].fetch_add(u64::from(reserve), Ordering::Relaxed);
            start_line();
        }
        Self {
            ring: Mutex::new(Ring::new(count)),
            back: Condvar::new(),
            reserve: if count > 0 { reserve } else { 0 },
        }
    }

    /// The ring, locked.
    fn ring(&self) -> MutexGuard<'_, Ring> {
        self.ring.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The first of `count` free slots in a row, taken; none when no such
    /// run is free, nothing waited for.
    #[cfg(test)]
    pub(crate) fn take(&self, count: u32) -> Option<u32> {
        self.take_leaving(count, 0)
    }

    /// The first of `count` free slots in a row, taken, at least `leave`
    /// left free; none when no such run is, nothing waited for.
    pub(crate) fn take_leaving(&self, count: u32, leave: u32) -> Option<u32> {
        let mut ring = self.ring();
        let first = ring.take_leaving(count, leave)?;
        let off = ring.in_use() - ring.flying();
        drop(ring);
        taken(count, off);
        Some(first)
    }

    /// The first of `count` free slots in a row, taken, `patience.leave`
    /// left free, spec 05 3.25.4 widened: where no such run is, waits while
    /// room can come back without the taker, lists on the card holding at
    /// least `count` slots or `patience.coming` saying so, looking again
    /// each time slots come back or lists go to the card and every
    /// [`SLICE`], until a run is free, nothing can bring one for
    /// [`HOPELESS_LOOKS`] looks in a row, or `patience.most` is spent;
    /// nothing waited for when nothing could at first, or a take waited
    /// out its whole time a moment ago. A take that leaves slots and found
    /// none by then takes a run of the reserve, if one is free, counted.
    /// None, counted as refused, when no run is free at all.
    pub(crate) fn take_waiting(&self, count: u32, patience: Patience<'_>) -> Option<u32> {
        debug_assert!(
            !crate::queue::line::holds_line(),
            "a take of scratch slots under the submission line's lock"
        );
        let mut ring = self.ring();
        if let Some(first) = ring.take_leaving(count, patience.leave) {
            let off = ring.in_use() - ring.flying();
            drop(ring);
            taken(count, off);
            return Some(first);
        }
        if patience.leave > 0 && ring.free >= count {
            TALLY[HELD_BACK].fetch_add(1, Ordering::Relaxed);
        }
        let started = Instant::now();
        let on_the_card = ring.flying() >= count;
        let hoping = count > 0
            && !patience.most.is_zero()
            && !ring.spent_lately(started)
            && (on_the_card || (patience.coming)());
        let mut found = None;
        if hoping {
            STARVING.fetch_add(1, Ordering::Relaxed);
            if !on_the_card {
                TALLY[LINE_WAITS].fetch_add(1, Ordering::Relaxed);
            }
            let mut hopeless = 0;
            loop {
                let left = patience.most.saturating_sub(started.elapsed());
                if left.is_zero() {
                    ring.spent = Some(Instant::now());
                    TALLY[SPENT].fetch_add(1, Ordering::Relaxed);
                    break;
                }
                ring = self
                    .back
                    .wait_timeout(ring, left.min(SLICE))
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
                found = ring.take_leaving(count, patience.leave);
                if found.is_some() {
                    break;
                }
                if ring.flying() >= count || (patience.coming)() {
                    hopeless = 0;
                } else {
                    hopeless += 1;
                    if hopeless >= HOPELESS_LOOKS {
                        break;
                    }
                }
            }
            STARVING.fetch_sub(1, Ordering::Relaxed);
            crate::output::frame_records::add(
                crate::output::frame_records::Event::Scratch,
                started.elapsed(),
            );
            TALLY[WAITED].fetch_add(1, Ordering::Relaxed);
            TALLY[WAITED_US].fetch_add(
                u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX),
                Ordering::Relaxed,
            );
        }
        if found.is_none() && patience.leave > 0 {
            found = ring.take(count);
            if found.is_some() {
                TALLY[DIPPED].fetch_add(1, Ordering::Relaxed);
            }
        }
        let off = ring.in_use() - ring.flying();
        drop(ring);
        match found {
            Some(_) => {
                if hoping {
                    TALLY[MET].fetch_add(1, Ordering::Relaxed);
                }
                taken(count, off);
            }
            None => {
                TALLY[REFUSED].fetch_add(1, Ordering::Relaxed);
            }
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

    /// Counts `count` taken slots as held by a list sent to the card; the
    /// takers waiting are told, as those slots will come back.
    pub(crate) fn fly(&self, count: u32) {
        let mut ring = self.ring();
        let before = ring.flying();
        ring.fly(count);
        let flown = ring.flying() - before;
        drop(ring);
        TALLY[FLYING].fetch_add(u64::from(flown), Ordering::Relaxed);
        if flown > 0 {
            self.back.notify_all();
        }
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
        TALLY[RESERVED].fetch_sub(u64::from(self.reserve), Ordering::Relaxed);
        TALLY[TAKEN].fetch_sub(u64::from(in_use), Ordering::Relaxed);
        TALLY[FLYING].fetch_sub(u64::from(flying), Ordering::Relaxed);
    }
}

/// Counts `count` slots taken, the most taken at once, and the most taken
/// and not on the card at once, `off` of this ring's being so now.
fn taken(count: u32, off: u32) {
    let now = TALLY[TAKEN].fetch_add(u64::from(count), Ordering::Relaxed) + u64::from(count);
    TALLY[PEAK].fetch_max(now, Ordering::Relaxed);
    TALLY[PEAK_OFF].fetch_max(u64::from(off), Ordering::Relaxed);
}

/// Starts the line a minute, once.
fn start_line() {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        *SAID.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
        crate::output::meter::add_speaker(speak);
    });
}

/// What the line says: slots kept and kept back, taken now, the most taken
/// at once and the most held off the card, those of lists on the card,
/// then the takes refused, those that waited, those of them that got their
/// slots and the milliseconds waited, the waits begun for the line, those
/// that waited out their time, the takes held back by the reserve and
/// those given reserve slots.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Said {
    /// Slots kept.
    pub kept: u64,
    /// Slots kept back from work ahead.
    pub reserve: u64,
    /// Slots taken now.
    pub in_use: u64,
    /// The most taken at once since the last line.
    pub peak: u64,
    /// The most taken and not on the card at once in one ring since the
    /// last line.
    pub peak_off: u64,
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
    /// Waits begun with too few slots on the card, for the line.
    pub for_the_line: u64,
    /// Waits that waited out their whole time.
    pub spent: u64,
    /// Takes of work ahead the reserve held back from a free run.
    pub held_back: u64,
    /// Takes given reserve slots as nothing could bring room back.
    pub dipped: u64,
}

/// Takes what the line says since the last line, the peaks starting again
/// from the slots taken now.
pub fn take_said() -> Said {
    let in_use = TALLY[TAKEN].load(Ordering::Relaxed);
    let on_the_card = TALLY[FLYING].load(Ordering::Relaxed);
    let off = in_use.saturating_sub(on_the_card);
    let count = |at: usize| TALLY[at].swap(0, Ordering::Relaxed);
    Said {
        kept: TALLY[KEPT].load(Ordering::Relaxed),
        reserve: TALLY[RESERVED].load(Ordering::Relaxed),
        in_use,
        peak: TALLY[PEAK].swap(in_use, Ordering::Relaxed).max(in_use),
        peak_off: TALLY[PEAK_OFF].swap(off, Ordering::Relaxed).max(off),
        on_the_card,
        refused: count(REFUSED),
        waited: count(WAITED),
        met: count(MET),
        waited_us: count(WAITED_US),
        for_the_line: count(LINE_WAITS),
        spent: count(SPENT),
        held_back: count(HELD_BACK),
        dipped: count(DIPPED),
    }
}

/// Says, once a minute, what the scratch slots of every view heap hold
/// and did, the takes refused and those that waited handed to Ravana's
/// panels too while one shows.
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
    let figure = |count: u64| f64::from(u32::try_from(count).unwrap_or(u32::MAX));
    crate::output::overlay::scratch_minute(figure(said.refused), figure(said.waited));
    tracing::info!(target: "d3d12", slots = said.kept, reserve = said.reserve, in_use = said.in_use, peak = said.peak, peak_off_the_card = said.peak_off, on_the_card = said.on_the_card, refused = said.refused, waited = said.waited, waits_met = said.met, waited_ms = format_args!("{:.1}", milliseconds(said.waited_us)), waits_for_the_line = said.for_the_line, waits_spent = said.spent, held_back = said.held_back, given_reserve = said.dipped, wait_most_ms = wait_most().as_millis(), "scratch descriptor slots in the last minute: those kept and kept back for work the line waits for (RAVANA_SCRATCH_RESERVE), taken now, the most taken at once and off the card, those lists on the card hold; the takes refused, those that waited for slots to come back, at most wait_most_ms each (RAVANA_SCRATCH_WAIT), those of them begun for the submission line and those that waited out their time; takes of work ahead the reserve held back and those given reserve slots");
}

/// Says, each second any were, the calls dropped for want of scratch slots
/// in it, with the programs that dropped most.
fn speak_dropped(_frames: u64, _long: bool) {
    let mut dropped =
        std::mem::take(&mut *DROPPED_BY.lock().unwrap_or_else(PoisonError::into_inner));
    if dropped.is_empty() {
        return;
    }
    let calls: u64 = dropped.iter().map(|&(_, count)| count).sum();
    dropped.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let programs = dropped
        .iter()
        .take(PROGRAMS_TOLD)
        .map(|(program, count)| format!("{program} {count}"))
        .collect::<Vec<String>>()
        .join(", ");
    tracing::warn!(target: "d3d12", calls, programs = dropped.len(), most = %programs, "calls dropped for want of scratch descriptor slots in the last second, by program");
}

/// `micros` in milliseconds.
#[expect(
    clippy::cast_precision_loss,
    reason = "a minute's microseconds are far below 2^52"
)]
fn milliseconds(micros: u64) -> f64 {
    micros as f64 / 1000.0
}
