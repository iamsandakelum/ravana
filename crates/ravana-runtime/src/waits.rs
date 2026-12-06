//! The game's waits, timed with `RAVANA_TITLE_WAITS=1`: code put in the
//! place of each function it waits in or hands its work over through
//! (`ravana_title::hooks::Waits`) runs the function as it was and counts
//! the call and the time it took; a list ring's take is counted only when
//! its ring had no list free. The one function every wait on a card fence
//! goes through is timed too, its outermost call on a thread only, as it
//! calls itself for the scheduler's queues, and its time is credited to
//! each of those functions open on the thread, or else to the waits made
//! elsewhere. Each meter second one line tells, a frame, the calls and
//! milliseconds of each, the card's waits within the frame-end wait, the
//! flushes that wait and the async batches, and the faults the processor
//! took on the console's monitor and wait instructions, which the card
//! wait spins on and `crate::cpu` answers one at a time. With
//! `RAVANA_FENCE_SLEEP=1` the fence wait behind the card wait sleeps on the
//! fence value's address instead of spinning ([`sleep`]).

mod sleep;

use std::cell::Cell;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Instant;

use ravana_core::switches::{Flag, Rule};
use ravana_sys::patch::{self, detour};
use ravana_title::hooks::{RING_ONE_FREE, Waits};

/// `RAVANA_TITLE_WAITS`, only with 1: the game's waits are timed.
static TITLE_WAITS: Flag = Flag::new("RAVANA_TITLE_WAITS", Rule::OnlyIfOne);

/// What a tally counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Site {
    /// The frame-end waits for the frame before, those made for every
    /// frame aside.
    Frame,
    /// The waits for every frame in flight.
    EveryFrame,
    /// The present semaphore and the present's post.
    Present,
    /// The flushes that wait for their context's fence.
    FlushAndWait,
    /// The synchronous read-backs.
    ReadBack,
    /// The drains run from the update side.
    Drain,
    /// The waits for all queues.
    AllQueues,
    /// The list rings' takes with no list free, of both kinds of context.
    Ring,
    /// The kicks.
    Kick,
    /// The async batches handed to the scheduler.
    AsyncBatch,
    /// Every outermost wait on a card fence.
    Card,
    /// The card waits made outside all the functions above.
    Elsewhere,
}

/// How many tallies there are, one for each [`Site`].
const SITES: usize = 12;

/// The sites that stand open on a thread while their function runs.
const OPENABLE: [Site; 10] = [
    Site::Frame,
    Site::EveryFrame,
    Site::Present,
    Site::FlushAndWait,
    Site::ReadBack,
    Site::Drain,
    Site::AllQueues,
    Site::Ring,
    Site::Kick,
    Site::AsyncBatch,
];

/// One site's figures since the last line.
#[derive(Debug)]
struct Tally {
    /// The calls.
    calls: AtomicU64,
    /// Nanoseconds inside them.
    nanos: AtomicU64,
    /// Nanoseconds of card waits made while one of them stood open.
    card: AtomicU64,
}

impl Tally {
    /// A tally of nothing.
    const fn new() -> Self {
        Self {
            calls: AtomicU64::new(0),
            nanos: AtomicU64::new(0),
            card: AtomicU64::new(0),
        }
    }

    /// Adds a call that took `nanos` nanoseconds.
    fn add(&self, nanos: u64) {
        self.calls.fetch_add(1, Ordering::Relaxed);
        self.nanos.fetch_add(nanos, Ordering::Relaxed);
    }

    /// The calls, nanoseconds and card nanoseconds since the last take,
    /// each set back to nothing.
    fn take(&self) -> [u64; 3] {
        [&self.calls, &self.nanos, &self.card].map(|count| count.swap(0, Ordering::Relaxed))
    }
}

/// The tallies, one for each [`Site`].
static TALLIES: [Tally; SITES] = [const { Tally::new() }; SITES];

/// The functions as they were, in the order [`Waits::functions`] names
/// them.
static ORIGINALS: [AtomicUsize; 12] = [const { AtomicUsize::new(0) }; 12];

/// Where [`ORIGINALS`] keeps the frame-end wait.
const FRAME: usize = 0;

/// Where it keeps the wait for every frame.
const EVERY_FRAME: usize = 1;

/// Where it keeps the present.
const PRESENT: usize = 2;

/// Where it keeps the flush that waits.
const FLUSH_AND_WAIT: usize = 3;

/// Where it keeps the synchronous read-back.
const READ_BACK: usize = 4;

/// Where it keeps the drain.
const DRAIN: usize = 5;

/// Where it keeps the wait for all queues.
const ALL_QUEUES: usize = 6;

/// Where it keeps the compute contexts' list ring.
const RING_COMPUTE: usize = 7;

/// Where it keeps the graphics contexts' list ring.
const RING_GRAPHICS: usize = 8;

/// Where it keeps the kick.
const KICK: usize = 9;

/// Where it keeps the async batch.
const ASYNC_BATCH: usize = 10;

/// Where it keeps the card wait.
const CARD_WAIT: usize = 11;

thread_local! {
    /// The sites open on this thread, a bit for each.
    static OPEN: Cell<u32> = const { Cell::new(0) };

    /// Whether a card wait is open on this thread.
    static WAITING: Cell<bool> = const { Cell::new(false) };
}

/// The bit of `site` among a thread's open sites.
const fn bit(site: Site) -> u32 {
    1 << site as u32
}

/// Nanoseconds since `start`.
fn nanos_since(start: Instant) -> u64 {
    u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX)
}

/// Runs `call` with `site` open on this thread, and adds the call and the
/// time it took to the site's tally.
fn timed(site: Site, call: impl FnOnce() -> u64) -> u64 {
    let before = OPEN.get();
    OPEN.set(before | bit(site));
    let start = Instant::now();
    let result = call();
    TALLIES[site as usize].add(nanos_since(start));
    OPEN.set(before);
    result
}

/// Runs `call`, a frame-end wait, timed as the frame's unless a wait for
/// every frame is open on this thread, whose part it then is.
fn frame_timed(call: impl FnOnce() -> u64) -> u64 {
    if OPEN.get() & bit(Site::EveryFrame) != 0 {
        return call();
    }
    timed(Site::Frame, call)
}

/// Whether the semaphore word `word` of a list ring, read as the game
/// reads it, has a list free.
const fn has_free(word: i64) -> bool {
    word >= RING_ONE_FREE
}

/// Runs `call`, a list ring's take whose semaphore word read `word`
/// before it, timed only when no list was free.
fn ring_timed(word: Option<i64>, call: impl FnOnce() -> u64) -> u64 {
    match word {
        Some(word) if !has_free(word) => timed(Site::Ring, call),
        _ => call(),
    }
}

/// Runs `call`, a card wait, timed when no other card wait is open on this
/// thread, the time credited as [`credit`] says.
fn card_timed(call: impl FnOnce() -> u64) -> u64 {
    if WAITING.get() {
        return call();
    }
    WAITING.set(true);
    let start = Instant::now();
    let result = call();
    let nanos = nanos_since(start);
    WAITING.set(false);
    credit(OPEN.get(), nanos);
    result
}

/// Adds a card wait of `nanos` nanoseconds to the card's tally, and credits
/// it to every site of `open`, or to the waits made elsewhere when `open`
/// holds none.
fn credit(open: u32, nanos: u64) {
    TALLIES[Site::Card as usize].add(nanos);
    if open == 0 {
        TALLIES[Site::Elsewhere as usize].add(nanos);
        return;
    }
    for site in OPENABLE {
        if open & bit(site) != 0 {
            TALLIES[site as usize]
                .card
                .fetch_add(nanos, Ordering::Relaxed);
        }
    }
}

/// A function of the game's that takes at most four arguments, all in
/// registers.
type Four = extern "system" fn(u64, u64, u64, u64) -> u64;

/// A function of the game's that takes six arguments.
type Six = extern "system" fn(u64, u64, u64, u64, u64, u64) -> u64;

/// A function of the game's that takes eight arguments.
type Eight = extern "system" fn(u64, u64, u64, u64, u64, u64, u64, u64) -> u64;

/// The function kept at `place` of [`ORIGINALS`], called with the four
/// register arguments `args`.
fn call4(place: usize, args: [u64; 4]) -> u64 {
    let at = ORIGINALS[place].load(Ordering::Acquire);
    let function = unsafe { std::mem::transmute::<usize, Four>(at) };
    function(args[0], args[1], args[2], args[3])
}

/// The function kept at `place` of [`ORIGINALS`], called with the six
/// arguments `args`.
fn call6(place: usize, args: [u64; 6]) -> u64 {
    let at = ORIGINALS[place].load(Ordering::Acquire);
    let function = unsafe { std::mem::transmute::<usize, Six>(at) };
    function(args[0], args[1], args[2], args[3], args[4], args[5])
}

/// The function kept at `place` of [`ORIGINALS`], called with the eight
/// arguments `args`.
fn call8(place: usize, args: [u64; 8]) -> u64 {
    let at = ORIGINALS[place].load(Ordering::Acquire);
    let function = unsafe { std::mem::transmute::<usize, Eight>(at) };
    function(
        args[0], args[1], args[2], args[3], args[4], args[5], args[6], args[7],
    )
}

/// In place of the frame-end wait, as [`frame_timed`] says.
extern "system" fn frame(rcx: u64, rdx: u64, r8: u64, r9: u64) -> u64 {
    frame_timed(|| call4(FRAME, [rcx, rdx, r8, r9]))
}

/// In place of the wait for every frame.
extern "system" fn every_frame(rcx: u64, rdx: u64, r8: u64, r9: u64) -> u64 {
    timed(Site::EveryFrame, || call4(EVERY_FRAME, [rcx, rdx, r8, r9]))
}

/// In place of the present.
extern "system" fn present(rcx: u64, rdx: u64, r8: u64, r9: u64, fifth: u64, sixth: u64) -> u64 {
    timed(Site::Present, || {
        call6(PRESENT, [rcx, rdx, r8, r9, fifth, sixth])
    })
}

/// In place of the flush that waits.
extern "system" fn flush_and_wait(rcx: u64, rdx: u64, r8: u64, r9: u64) -> u64 {
    timed(Site::FlushAndWait, || {
        call4(FLUSH_AND_WAIT, [rcx, rdx, r8, r9])
    })
}

/// In place of the synchronous read-back.
extern "system" fn read_back(rcx: u64, rdx: u64, r8: u64, r9: u64) -> u64 {
    timed(Site::ReadBack, || call4(READ_BACK, [rcx, rdx, r8, r9]))
}

/// In place of the drain.
extern "system" fn drain(rcx: u64, rdx: u64, r8: u64, r9: u64) -> u64 {
    timed(Site::Drain, || call4(DRAIN, [rcx, rdx, r8, r9]))
}

/// In place of the wait for all queues.
extern "system" fn all_queues(rcx: u64, rdx: u64, r8: u64, r9: u64) -> u64 {
    timed(Site::AllQueues, || call4(ALL_QUEUES, [rcx, rdx, r8, r9]))
}

/// The semaphore word at `semaphore`, read through the guarded copy;
/// `None` at no address or when it cannot be read.
fn semaphore_word(semaphore: u64) -> Option<i64> {
    let at = usize::try_from(semaphore).ok().filter(|&at| at != 0)?;
    let mut bytes = [0_u8; 8];
    ravana_sys::safe::read(at, &mut bytes).then(|| i64::from_le_bytes(bytes))
}

/// In place of the compute contexts' list ring, as [`ring_timed`] says.
extern "system" fn ring_compute(semaphore: u64, rdx: u64, r8: u64, r9: u64) -> u64 {
    ring_timed(semaphore_word(semaphore), || {
        call4(RING_COMPUTE, [semaphore, rdx, r8, r9])
    })
}

/// In place of the graphics contexts' list ring, as [`ring_timed`] says.
extern "system" fn ring_graphics(semaphore: u64, rdx: u64, r8: u64, r9: u64) -> u64 {
    ring_timed(semaphore_word(semaphore), || {
        call4(RING_GRAPHICS, [semaphore, rdx, r8, r9])
    })
}

/// In place of the kick.
extern "system" fn kick(rcx: u64, rdx: u64, r8: u64, r9: u64) -> u64 {
    timed(Site::Kick, || call4(KICK, [rcx, rdx, r8, r9]))
}

/// In place of the async batch.
extern "system" fn async_batch(
    rcx: u64,
    rdx: u64,
    r8: u64,
    r9: u64,
    fifth: u64,
    sixth: u64,
    seventh: u64,
    eighth: u64,
) -> u64 {
    timed(Site::AsyncBatch, || {
        call8(
            ASYNC_BATCH,
            [rcx, rdx, r8, r9, fifth, sixth, seventh, eighth],
        )
    })
}

/// In place of the card wait, as [`card_timed`] says.
extern "system" fn card_wait(rcx: u64, rdx: u64, r8: u64, r9: u64) -> u64 {
    card_timed(|| call4(CARD_WAIT, [rcx, rdx, r8, r9]))
}

/// The code put in each function's place, in the order
/// [`Waits::functions`] names them, the order of [`ORIGINALS`] too.
fn hooks() -> [usize; 12] {
    [
        frame as *const () as usize,
        every_frame as *const () as usize,
        present as *const () as usize,
        flush_and_wait as *const () as usize,
        read_back as *const () as usize,
        drain as *const () as usize,
        all_queues as *const () as usize,
        ring_compute as *const () as usize,
        ring_graphics as *const () as usize,
        kick as *const () as usize,
        async_batch as *const () as usize,
        card_wait as *const () as usize,
    ]
}

/// `count` a frame of `frames` frames.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts and nanoseconds are far below 2^52"
)]
fn per_frame(count: u64, frames: u64) -> f64 {
    count as f64 / frames.max(1) as f64
}

/// A site's figures a frame of `frames` frames, from its tally's calls,
/// nanoseconds and card nanoseconds `taken`: calls, milliseconds and card
/// milliseconds, each with two decimals.
fn figures(taken: [u64; 3], frames: u64) -> [String; 3] {
    let [calls, nanos, card] = taken;
    [
        format!("{:.2}", per_frame(calls, frames)),
        format!("{:.2}", per_frame(nanos, frames) / 1e6),
        format!("{:.2}", per_frame(card, frames) / 1e6),
    ]
}

/// The line each meter second of `frames` frames: for each site its calls
/// and the milliseconds inside them a frame, the card's waits within the
/// frame-end wait, the flushes that wait and the async batches, and the
/// monitor and wait faults a frame; nothing when nothing was counted.
fn speak(frames: u64, _long: bool) {
    let taken = TALLIES.each_ref().map(Tally::take);
    let faults = crate::cpu::take_wait_faults();
    if taken.iter().all(|[calls, ..]| *calls == 0) {
        return;
    }
    let all = taken.map(|tally| figures(tally, frames));
    let of = |site: Site| &all[site as usize];
    tracing::info!(
        target: "host",
        frame_ends = %of(Site::Frame)[0],
        frame_end_ms = %of(Site::Frame)[1],
        frame_fence_ms = %of(Site::Frame)[2],
        every_frame = %of(Site::EveryFrame)[0],
        every_frame_ms = %of(Site::EveryFrame)[1],
        presents = %of(Site::Present)[0],
        present_ms = %of(Site::Present)[1],
        flush_waits = %of(Site::FlushAndWait)[0],
        flush_wait_ms = %of(Site::FlushAndWait)[1],
        flush_card_ms = %of(Site::FlushAndWait)[2],
        read_backs = %of(Site::ReadBack)[0],
        read_back_ms = %of(Site::ReadBack)[1],
        drains = %of(Site::Drain)[0],
        drain_ms = %of(Site::Drain)[1],
        all_queues = %of(Site::AllQueues)[0],
        all_queues_ms = %of(Site::AllQueues)[1],
        ring_waits = %of(Site::Ring)[0],
        ring_wait_ms = %of(Site::Ring)[1],
        kicks = %of(Site::Kick)[0],
        kick_ms = %of(Site::Kick)[1],
        async_batches = %of(Site::AsyncBatch)[0],
        async_ms = %of(Site::AsyncBatch)[1],
        async_card_ms = %of(Site::AsyncBatch)[2],
        card_waits = %of(Site::Card)[0],
        card_wait_ms = %of(Site::Card)[1],
        elsewhere = %of(Site::Elsewhere)[0],
        elsewhere_ms = %of(Site::Elsewhere)[1],
        wait_faults = format_args!("{:.0}", per_frame(faults, frames)),
        "the game's waits, a frame (RAVANA_TITLE_WAITS)"
    );
}

/// The functions the game waits in, of the build whose executable hashes
/// to `build`; `None` for a build Ravana does not know.
fn table(build: Option<&str>) -> Option<Waits> {
    build
        .and_then(ravana_title::hooks::hooks)
        .map(|hooks| hooks.waits)
}

/// Puts code in the place of the functions the game waits in or hands its
/// work over through, in the image at `base` whose executable hashes to
/// `build`: the timing with `RAVANA_TITLE_WAITS=1` or `RAVANA_GAME_SPLIT=1`,
/// the slept fence wait with `RAVANA_FENCE_SLEEP=1` ([`sleep`]), each start
/// checked first.
/// Called before the game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    let timing = TITLE_WAITS.on() || crate::split::on();
    let sleeping = sleep::asked();
    if !timing && !sleeping {
        return;
    }
    let Some(waits) = table(build) else {
        tracing::info!(target: "host", "this build is unknown to Ravana; the game's waits are left as they are (RAVANA_TITLE_WAITS, RAVANA_FENCE_SLEEP)");
        return;
    };
    if sleeping {
        sleep::install(base, &waits);
    }
    if timing {
        time(base, &waits);
    }
}

/// Puts the timing code in the place of every function of `waits` in the
/// image at `base`: none when one start differs; one that still cannot be
/// placed goes untimed, said. The line joins the meter's.
fn time(base: usize, waits: &Waits) {
    if let Some(offset) = waits.verify(base, patch::holds) {
        tracing::warn!(target: "host", function = format_args!("{offset:#x}"), "a function the game waits in differs from the known build's; the game's waits are not timed");
        return;
    }
    let mut placed = 0_usize;
    for (place, ((name, function), hook)) in waits.functions().into_iter().zip(hooks()).enumerate()
    {
        let done = unsafe {
            detour::detour(
                base + function.offset,
                function.start,
                function.moved,
                hook,
                &ORIGINALS[place],
            )
        };
        match done {
            Ok(()) => placed += 1,
            Err(error) => {
                tracing::warn!(target: "host", name, offset = format_args!("{:#x}", function.offset), %error, "a function the game waits in could not be taken over; it goes untimed");
            }
        }
    }
    ravana_graphics::output::meter::add_speaker(speak);
    tracing::info!(target: "host", placed, "the game's waits are timed, a line each second (RAVANA_TITLE_WAITS)");
}

#[cfg(test)]
mod tests;
