//! Flights, spec 03 3.9 and 3.10: with `RAVANA_LATE_WAIT` at 1, a
//! submission goes to the card without a wait and joins the landing line,
//! and a thread of its own, the relay, lands what is in the line as the
//! card finishes it, in the order it came: what shaders wrote brought
//! back, the lists' deferred writes done, the lists recycled. A queue's
//! fence signal given while anything is in the line goes into it behind
//! the flights and is set once they have landed. Whoever is about to read
//! or write title memory the flights may write waits until the flights
//! that may write it have landed, and below stage 3 a present until the
//! whole line has, each wait counted by its reason; the relay never waits
//! so, and never prepares a submission: what queues hold once values have
//! landed is released by a helper thread.

use std::cell::Cell;
use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, Once, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use ravana_core::switches::Number;

use crate::host::Host;

/// The stage of flights, spec 03 3.9: `RAVANA_LATE_WAIT`, 1 for flights
/// the relay lands, 2 for flights with the game's bytes merged under their
/// writes rather than waited for, 3 for those with presents that wait for
/// none; 0, the default while they settle, or any other value waits for
/// each submission.
static LATE_WAIT: Number = Number::new("RAVANA_LATE_WAIT");

/// The most PC lists in the air before a submission sent waits for some
/// to land, spec 03 3.7: `RAVANA_LATE_WAIT_LISTS`, 256 unless set, at
/// least 1.
static MOST_LISTS: Number = Number::new("RAVANA_LATE_WAIT_LISTS");

#[cfg(test)]
thread_local! {
    /// A test's word, for its own thread alone, on the stage of flights:
    /// 0 as the switch says, else one more than the stage.
    static FORCED: Cell<u8> = const { Cell::new(0) };

    /// A test's most PC lists in the air, for its own thread alone; 0 as
    /// the switch says.
    static MOST_FORCED: Cell<usize> = const { Cell::new(0) };
}

/// What lands a flight once the card has run it: its plan of what shaders
/// wrote, taken out so a batch of flights compares and fetches together,
/// spec 03 3.10, then the rest of its landing.
pub trait Lands: Send {
    /// The plan of what its shaders wrote, taken out; none the second time.
    fn plan(&mut self) -> Option<crate::memory::back::Plan>;

    /// Lands the rest once every plan of its batch is in title memory.
    fn land(self: Box<Self>, host: &Host);
}

/// What lands a flight once the card has run it.
pub type Land = Box<dyn Lands>;

/// One thing in the landing line, in the order it came.
enum Item {
    /// A submission on the card: the host fence's value signalled behind
    /// it, what lands it, the title memory it may write and how many PC
    /// lists it ran.
    Flight(u64, Land, Vec<(u64, u64)>, usize),
    /// A title fence, by address, to set to a value behind the flights
    /// before it.
    Signal(usize, u64),
}

/// The landing line.
struct Line {
    /// What waits for the card, in order.
    items: VecDeque<Item>,
    /// Whether the relay is landing items it took out of the line.
    landing: bool,
    /// The title memory the flights in the line, and those being landed,
    /// may write: sorted, joined.
    written: Vec<(u64, u64)>,
    /// The PC lists of the flights in the line and those being landed.
    lists: usize,
    /// How many times the relay has landed what it took, wrapping.
    landings: u64,
}

/// The line.
static LINE: Mutex<Line> = Mutex::new(Line {
    items: VecDeque::new(),
    landing: false,
    written: Vec::new(),
    lists: 0,
    landings: 0,
});

/// Why the line is waited for, spec 03 3.9's drain points, each counted a
/// frame with the time it took.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// A present, or work of ours run at once: point 1.
    Synchronous,
    /// The next submission reaches title memory flights may write: point 2.
    Read,
    /// A refresh would leave the title's bytes stale under a flight's
    /// writes: point 3.
    Stale,
    /// The title blocks on a fence with no event: point 5.
    Fence,
    /// The flights hold the most PC lists allowed: point 6.
    Most,
    /// Pages are mapped anew where flights may write, as their writes are
    /// for the pages mapped there before.
    Mapping,
    /// The sweep's turn at stage 3, as it may let go of what flights use.
    Sweep,
}

impl Why {
    /// Every reason, in the order the counts line says them.
    const ALL: [Self; 7] = [
        Self::Synchronous,
        Self::Read,
        Self::Stale,
        Self::Fence,
        Self::Most,
        Self::Mapping,
        Self::Sweep,
    ];

    /// The reason's place among the counts.
    const fn slot(self) -> usize {
        match self {
            Self::Synchronous => 0,
            Self::Read => 1,
            Self::Stale => 2,
            Self::Fence => 3,
            Self::Most => 4,
            Self::Mapping => 5,
            Self::Sweep => 6,
        }
    }

    /// The reason's word in the counts line.
    const fn word(self) -> &'static str {
        match self {
            Self::Synchronous => "synchronous",
            Self::Read => "read",
            Self::Stale => "stale",
            Self::Fence => "fence",
            Self::Most => "most",
            Self::Mapping => "mapping",
            Self::Sweep => "sweep",
        }
    }
}

/// Told when something joins the line.
static MOVED: Condvar = Condvar::new();

/// Told when the relay has landed what it took.
static LANDED: Condvar = Condvar::new();

/// Whether the helper is to release what queues hold.
static POKED: Mutex<bool> = Mutex::new(false);

/// Told when the helper is poked.
static POKE: Condvar = Condvar::new();

/// Whether levels' slots are due to be made again on the submitting side,
/// as the relay leaves that to it.
static LEVELS_DUE: AtomicU8 = AtomicU8::new(0);

/// A test's hold on the relay: while set, it lands nothing.
#[cfg(test)]
static HELD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

thread_local! {
    /// Whether this thread is the relay.
    static RELAY: Cell<bool> = const { Cell::new(false) };
}

/// Since the last counts line: flights sent and landed, signals set
/// behind flights, then the relay's microseconds landing and waiting for
/// the card.
static COUNTS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// Since the last counts line, by reason: waits for the line and their
/// microseconds.
static WAITS: [[AtomicU64; 2]; 7] = [const { [const { AtomicU64::new(0) }; 2] }; 7];

/// The line, locked.
fn line() -> MutexGuard<'static, Line> {
    LINE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether submissions fly; always on the relay's thread, which only
/// lands flights.
pub fn on() -> bool {
    RELAY.get() || stage() > 0
}

/// The stage of flights, spec 03 3.9, read once: 0 none, 1 flights, 2
/// flights with the game's bytes merged under their writes, 3 those with
/// presents that wait for none.
pub fn stage() -> u8 {
    static STAGE: OnceLock<u8> = OnceLock::new();
    #[cfg(test)]
    if let Some(forced) = FORCED.get().checked_sub(1) {
        return forced;
    }
    *STAGE.get_or_init(|| stage_of(LATE_WAIT.get()))
}

/// The stage `RAVANA_LATE_WAIT` gives as `asked`: 1, 2 and 3 as they are;
/// unset, 0 and any other value none.
pub(crate) const fn stage_of(asked: Option<i64>) -> u8 {
    match asked {
        Some(1) => 1,
        Some(2) => 2,
        Some(3) => 3,
        _ => 0,
    }
}

/// Has the submissions of the calling test's thread fly at stage 1 or
/// not, whatever the switch says; other threads' go as it says.
#[cfg(test)]
pub fn force(flying: bool) {
    force_stage(u8::from(flying));
}

/// Has the submissions of the calling test's thread fly at `stage`,
/// whatever the switch says.
#[cfg(test)]
pub fn force_stage(stage: u8) {
    FORCED.set(stage + 1);
}

/// Has the submissions of the calling test's thread wait for landings
/// once `lists` PC lists are in the air, whatever the switch says; 0 goes
/// back to the switch.
#[cfg(test)]
pub fn force_most(lists: usize) {
    MOST_FORCED.set(lists);
}

/// Holds the relay from landing anything, or lets it go on, for a test
/// that needs flights landed in one batch.
#[cfg(test)]
pub fn hold_relay(held: bool) {
    HELD.store(held, Ordering::SeqCst);
}

/// `ranges` joined into `into`, which stays sorted and joined.
fn join(into: &mut Vec<(u64, u64)>, ranges: &[(u64, u64)]) {
    into.extend(ranges.iter().copied().filter(|&(from, to)| from < to));
    into.sort_unstable();
    into.dedup_by(|next, kept| {
        if next.0 <= kept.1 {
            kept.1 = kept.1.max(next.1);
            return true;
        }
        false
    });
}

/// Sends a submission into the line as a flight, the host's fence at
/// `value` behind it, `written` the title memory it may write, `lists` the
/// PC lists it ran, at least one counted, and `land` what lands it once
/// the card has run it. The relay and the helper start with the first.
/// Once the line holds the most lists allowed, it waits for landings
/// until it holds fewer, spec 03 3.7.
pub fn fly(value: u64, written: &[(u64, u64)], lists: usize, land: Land) {
    start();
    {
        let mut line = line();
        join(&mut line.written, written);
        line.lists += lists.max(1);
        line.items
            .push_back(Item::Flight(value, land, written.to_vec(), lists.max(1)));
    }
    COUNTS[0].fetch_add(1, Ordering::Relaxed);
    MOVED.notify_all();
    let most = most_lists();
    settle(Why::Most, || line().lists >= most);
}

/// The most PC lists in the air, read once: `RAVANA_LATE_WAIT_LISTS`, 256
/// unless set, at least 1.
fn most_lists() -> usize {
    static MOST: OnceLock<usize> = OnceLock::new();
    #[cfg(test)]
    if MOST_FORCED.get() > 0 {
        return MOST_FORCED.get();
    }
    *MOST.get_or_init(|| usize::try_from(MOST_LISTS.or(256).max(1)).unwrap_or(256))
}

/// A queue's signal of the fence at `fence` to `value`, spec 03 3.9: with
/// anything in the line or being landed, it goes into the line behind it
/// and is set once that has landed. Whether it went in; if not, the
/// caller sets the fence now.
pub fn behind(fence: *const c_void, value: u64) -> bool {
    if !on() || RELAY.get() {
        return false;
    }
    let mut line = line();
    if line.items.is_empty() && !line.landing {
        return false;
    }
    line.items.push_back(Item::Signal(fence.addr(), value));
    drop(line);
    COUNTS[2].fetch_add(1, Ordering::Relaxed);
    MOVED.notify_all();
    true
}

/// Waits until everything in the line has landed, for a present or work
/// of ours run at once; nothing on the relay or with flights off. Whether
/// it waited.
pub fn drain() -> bool {
    drain_for(Why::Synchronous)
}

/// A present's wait for the line, spec 03 3.9 point 1: until everything
/// in it has landed, below stage 3; at stage 3 none, the present's list
/// going to the card behind the flights, which land as the card finishes
/// them. Whether it waited.
pub fn settle_for_present() -> bool {
    stage() < 3 && drain()
}

/// Waits until everything in the line has landed, for `why`; nothing on
/// the relay or with flights off. Whether it waited.
pub fn drain_for(why: Why) -> bool {
    settle(why, || true)
}

/// Waits for the line to land until `still` says no more or nothing is
/// left in it, `still` asked first and again each time the relay has
/// landed something, spec 03 3.7 step 7's wait for landings: a submission
/// goes on once the flights it reaches have landed, those after them left
/// in the air. Nothing on the relay or with flights off. Whether it
/// waited, counted for `why` with the time.
pub fn settle(why: Why, still: impl Fn() -> bool) -> bool {
    if !on() || RELAY.get() {
        return false;
    }
    let started = Instant::now();
    let mut waited = false;
    loop {
        let seen = {
            let line = line();
            if line.items.is_empty() && !line.landing {
                break;
            }
            line.landings
        };
        if !still() {
            break;
        }
        waited = true;
        let mut line = line();
        while line.landings == seen && (!line.items.is_empty() || line.landing) {
            line = LANDED.wait(line).unwrap_or_else(PoisonError::into_inner);
        }
    }
    if waited {
        let [count, micros] = &WAITS[why.slot()];
        count.fetch_add(1, Ordering::Relaxed);
        micros.fetch_add(
            u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX),
            Ordering::Relaxed,
        );
    }
    waited
}

/// Whether nothing is in the line or being landed.
pub fn idle() -> bool {
    let line = line();
    line.items.is_empty() && !line.landing
}

/// Whether any of `ranges` of title memory touches what the flights in the
/// line, or being landed, may write: overlaps it, a range that only meets
/// another's end not touching it.
pub fn touches(ranges: &[(u64, u64)]) -> bool {
    let line = line();
    ranges.iter().any(|&(from, to)| {
        let at = line.written.partition_point(|&(_, end)| end <= from);
        from < to && line.written.get(at).is_some_and(|&(start, _)| start < to)
    })
}

/// Notes that levels' slots are due to be made again; the submitting side
/// makes them before its next preparing.
pub fn levels_due() {
    LEVELS_DUE.store(1, Ordering::Release);
}

/// Whether levels' slots were due, the note taken.
pub fn take_levels_due() -> bool {
    LEVELS_DUE.swap(0, Ordering::AcqRel) != 0
}

/// Starts the relay and the helper, once.
fn start() {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        let relay = std::thread::Builder::new()
            .name(String::from("ravana-relay"))
            .spawn(relay);
        if let Err(error) = relay {
            crate::failure::fail(&format!("no thread to land flights: {error}"));
        }
        let helper = std::thread::Builder::new()
            .name(String::from("ravana-late-wait"))
            .spawn(helper);
        if let Err(error) = helper {
            crate::failure::fail(&format!("no thread to release what queues hold behind flights: {error}"));
        }
        crate::output::meter::add_speaker(speak);
        tracing::info!(target: "d3d12", "submissions go to the card without a wait each, landed by a thread of their own (RAVANA_LATE_WAIT)");
    });
}

/// The relay's life, spec 03 3.10: everything ahead of the first flight
/// the card has not run is taken out of the line and landed in order, the
/// flights first done, then the signals behind them set; with nothing to
/// land it waits for the card on an event of its own.
fn relay() {
    RELAY.set(true);
    ravana_watch::place_helper();
    crate::queue::line::never_drain_here();
    let Some(host) = crate::host::made() else {
        return;
    };
    let Ok(event) = crate::residency::Event::new() else {
        crate::failure::fail("no event for the thread that lands flights");
    };
    loop {
        #[cfg(test)]
        while HELD.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(1));
        }
        let next = {
            let mut line = line();
            loop {
                if line.items.is_empty() {
                    line = MOVED.wait(line).unwrap_or_else(PoisonError::into_inner);
                    continue;
                }
                let finished = host.finished();
                let ready = landable(&line.items, finished);
                if ready == 0 {
                    let value = match line.items.front() {
                        Some(Item::Flight(value, ..)) => *value,
                        _ => finished,
                    };
                    break Err(value);
                }
                line.landing = true;
                break Ok(line.items.drain(..ready).collect::<Vec<Item>>());
            }
        };
        let started = Instant::now();
        let slot = match next {
            Ok(items) => {
                land(host, items);
                3
            }
            Err(value) => {
                if !host.wait_for(value, &event) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                4
            }
        };
        COUNTS[slot].fetch_add(
            u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX),
            Ordering::Relaxed,
        );
    }
}

/// How many of `items`, from the front, may land with the card's fence at
/// `finished`, spec 03 3.10: everything ahead of the first flight the card
/// has not run, so what is queued behind that flight waits too.
fn landable(items: &VecDeque<Item>, finished: u64) -> usize {
    items
        .iter()
        .position(|item| matches!(item, Item::Flight(value, ..) if *value > finished))
        .unwrap_or(items.len())
}

/// Lands `items` taken out of the line, spec 03 3.10's batch: what the
/// shaders of all its flights wrote compared, fetched together and merged,
/// before anything else; then in order each flight's landing done and
/// each signal set; then the line's written memory made again of what is
/// left, the waiters told and the helper poked.
fn land(host: &Host, mut items: Vec<Item>) {
    if host.removed().is_some() {
        crate::failure::fail("flights on the card");
    }
    let plans: Vec<crate::memory::back::Plan> = items
        .iter_mut()
        .filter_map(|item| match item {
            Item::Flight(_, landing, ..) => landing.plan(),
            Item::Signal(..) => None,
        })
        .collect();
    if !plans.is_empty() {
        let bringing_back = Instant::now();
        crate::memory::back::after_all(host, plans);
        crate::output::costs::add(
            crate::output::costs::Cost::CopyBack,
            bringing_back.elapsed(),
            0,
        );
    }
    for item in items {
        match item {
            Item::Flight(_, landing, ..) => {
                landing.land(host);
                COUNTS[1].fetch_add(1, Ordering::Relaxed);
            }
            Item::Signal(fence, value) => unsafe {
                crate::fence::set_now(std::ptr::with_exposed_provenance(fence), value);
            },
        }
    }
    {
        let mut line = line();
        line.landing = false;
        line.landings = line.landings.wrapping_add(1);
        let mut written = Vec::new();
        let mut lists = 0;
        for item in &line.items {
            if let Item::Flight(_, _, ranges, count) = item {
                join(&mut written, ranges);
                lists += count;
            }
        }
        line.written = written;
        line.lists = lists;
    }
    LANDED.notify_all();
    *POKED.lock().unwrap_or_else(PoisonError::into_inner) = true;
    POKE.notify_one();
}

/// The helper's life: each time the relay has landed something, what the
/// queues hold is released, as values flights wrote may meet their waits.
fn helper() {
    ravana_watch::place_helper();
    loop {
        {
            let mut poked = POKED.lock().unwrap_or_else(PoisonError::into_inner);
            while !*poked {
                poked = POKE.wait(poked).unwrap_or_else(PoisonError::into_inner);
            }
            *poked = false;
        }
        crate::queue::fallback::release(false);
    }
}

/// Says once a meter second, when anything flew, what the flights did a
/// frame: sent, landed, waits for the line and their milliseconds, signals
/// set behind flights, the waits by reason with their milliseconds, the
/// relay's milliseconds landing and waiting for the card, and the merges
/// under flights' writes.
fn speak(frames: u64, _long: bool) {
    let [sent, landed, behind, landing, idle] = COUNTS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    let waits = WAITS.each_ref().map(|[count, micros]| {
        (
            count.swap(0, Ordering::Relaxed),
            micros.swap(0, Ordering::Relaxed),
        )
    });
    if sent + landed == 0 {
        return;
    }
    let per = |count: u64| format!("{:.1}", per_frame(count, frames));
    let millis = |micros: u64| format!("{:.1}", per_frame(micros, frames) / 1000.0);
    let (all, waited) = waits
        .iter()
        .fold((0, 0), |(all, waited), &(count, micros)| {
            (all + count, waited + micros)
        });
    let reasons = Why::ALL
        .iter()
        .zip(waits)
        .filter(|&(_, (count, _))| count > 0)
        .map(|(why, (count, micros))| {
            format!("{} {} for {} ms", why.word(), per(count), millis(micros))
        })
        .collect::<Vec<String>>()
        .join(", ");
    let [pages, runs, bytes, unwatched, silent, alone, over] = crate::memory::copy::under_tally();
    let refused = format!(
        "not watched {}, log silent {}, no card side {}, budget {}",
        per(unwatched),
        per(silent),
        per(alone),
        per(over)
    );
    tracing::info!(target: "host", sent = per(sent), landed = per(landed), waits = per(all), waited_ms = millis(waited), signals_behind = per(behind), reasons, relay_landing_ms = millis(landing), relay_waiting_ms = millis(idle), under_pages = per(pages), under_runs = per(runs), under_kib = format!("{:.1}", per_frame(bytes, frames) / 1024.0), under_refused = refused, "flights per frame");
}

/// `count` a frame of `frames` frames.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts are far below 2^52"
)]
fn per_frame(count: u64, frames: u64) -> f64 {
    count as f64 / frames.max(1) as f64
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use super::{Item, Lands, join, landable, stage_of};
    use crate::host::Host;
    use crate::list::handoff::{Turn, sweep_turn};

    /// A flight's landing that does nothing, for the line's order alone.
    struct Nothing;

    impl Lands for Nothing {
        /// No plan.
        fn plan(&mut self) -> Option<crate::memory::back::Plan> {
            None
        }

        /// Nothing to land.
        fn land(self: Box<Self>, _host: &Host) {}
    }

    /// A line of our own: `F` and a fence value for a flight, `W` for a
    /// signal to set behind the flights before it.
    fn line_of(items: &[(char, u64)]) -> VecDeque<Item> {
        items
            .iter()
            .map(|&(kind, value)| {
                if kind == 'F' {
                    Item::Flight(value, Box::new(Nothing), Vec::new(), 1)
                } else {
                    Item::Signal(0, value)
                }
            })
            .collect()
    }

    /// Spec 03 case 1 with values of our own: landing stops at the first
    /// flight the card has not run, items behind it waiting too. Of
    /// [flight 5, signal, signal, flight 6, signal], none lands at 4, three
    /// at 5, all at 6 and 7; an empty line lands nothing; two signals alone
    /// land at 0; [signal, flight 9, signal] lands the first at 8; the tail
    /// [flight 6, signal] lands nothing at 5 and both at 6.
    #[test]
    fn landing_stops_at_the_first_flight_not_run() {
        let line = line_of(&[('F', 5), ('W', 0), ('W', 0), ('F', 6), ('W', 0)]);
        let landed: Vec<usize> = [4, 5, 6, 7].iter().map(|&at| landable(&line, at)).collect();
        assert_eq!(landed, [0, 3, 5, 5]);
        assert_eq!(landable(&VecDeque::new(), 9), 0);
        assert_eq!(landable(&line_of(&[('W', 0), ('W', 0)]), 0), 2);
        assert_eq!(landable(&line_of(&[('W', 0), ('F', 9), ('W', 0)]), 8), 1);
        let tail = line_of(&[('F', 6), ('W', 0)]);
        assert_eq!((landable(&tail, 5), landable(&tail, 6)), (0, 2));
    }

    /// Spec 03 3.9's stages from `RAVANA_LATE_WAIT`: 1, 2 and 3 as they
    /// are; unset, 0, 4 and -1 none.
    #[test]
    fn stages_from_the_switch() {
        let stages: Vec<u8> = [Some(1), Some(2), Some(3), None, Some(0), Some(4), Some(-1)]
            .into_iter()
            .map(stage_of)
            .collect();
        assert_eq!(stages, [1, 2, 3, 0, 0, 0, 0]);
    }

    /// Spec 03 3.9's sweep: submissions waited for, or none in the air,
    /// sweep now; below stage 3 flights in the air leave it to the
    /// submission after a present's wait, due or not; at stage 3 the one
    /// finding it due waits for them to land first, and one finding it not
    /// due leaves it.
    #[test]
    fn the_sweeps_turn() {
        assert_eq!(sweep_turn(false, false, 0, false), Turn::Now);
        assert_eq!(sweep_turn(true, true, 3, false), Turn::Now);
        assert_eq!(sweep_turn(true, false, 2, true), Turn::Not);
        assert_eq!(sweep_turn(true, false, 1, false), Turn::Not);
        assert_eq!(sweep_turn(true, false, 3, true), Turn::Landed);
        assert_eq!(sweep_turn(true, false, 3, false), Turn::Not);
    }

    /// The line's written memory with values of our own: ranges join where
    /// they overlap or meet, stay sorted, and empty ones are left out.
    #[test]
    fn written_ranges_join() {
        let mut written = vec![(10, 20)];
        join(&mut written, &[(40, 50), (18, 30), (30, 35), (60, 60)]);
        assert_eq!(written, [(10, 35), (40, 50)]);
        join(&mut written, &[(0, 5), (34, 41)]);
        assert_eq!(written, [(0, 5), (10, 50)]);
    }
}
