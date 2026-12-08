//! What shaders wrote, landed at the game's first touch, behind
//! `RAVANA_LAND_LATE=1`. A landing still puts what the card wrote into the
//! copy's side on the PC, but keeps it out of title memory: the bytes the
//! card changed are kept here and the pages they fall on are held back from
//! the game through the watch ([`ravana_watch::held`]). The game's first
//! touch of them, or the first touch of one of Ravana's own routines, puts
//! the kept bytes in and lets the access run again. A reader that cannot
//! fault asks for them first ([`land_over`]).
//!
//! Some landings go in at once, as before:
//! - the game's read-back rings, which their own class lands unless
//!   `RAVANA_READBACKS=0`; the switch does nothing without that class;
//! - a 64 KiB block touched in the last [`HOT_FRAMES`] frames, which both
//!   sides use every frame;
//! - windows, whose bytes the card reads where they lie;
//! - whatever the watch will not hold.
//!
//! What shaders write into write-combined copies that keep it on the card
//! (`RAVANA_WC_NO_BACK`) is never landed, on the premise that the game's
//! processor does not read such memory: the ranges they declare are held
//! too, with nothing kept for them, so a touch there is counted, the
//! game's by reads and writes and Ravana's own apart, and the premise
//! becomes a count; the touch runs on as it did, over the bytes title
//! memory holds ([`watch_left`]).
//!
//! A line a second counts the runs held, the touches that landed one, by
//! the game and by Ravana, those asked for, the bytes landed late, the
//! landings that went in at once and why, and the touches of ranges left
//! on the card. The first touches are told with their addresses as they
//! come, so a reader can be named from the image, and the first touches
//! of ranges left on the card are warned of.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use ravana_core::switches::{Flag, Rule};

use super::census::Class;
use super::copy::Copy;

/// Whether what shaders wrote lands at the game's first touch:
/// `RAVANA_LAND_LATE`, only with 1, and only beside read-back objects
/// (`RAVANA_READBACKS`, on unless 0).
static LAND_LATE: Flag = Flag::new("RAVANA_LAND_LATE", Rule::OnlyIfOne);

#[cfg(test)]
thread_local! {
    /// Whether a test on this thread lands late whatever the switches say.
    pub(crate) static TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// A block of the game's memory, the unit [`HOT`] is kept in.
const BLOCK: usize = 64 << 10;

/// The frames a touched block lands at once for.
pub const HOT_FRAMES: u64 = 30;

/// How many blocks [`HOT`] keeps a touch of, by a hash of their numbers.
const HOT_PLACES: usize = 4096;

/// Each place's block number and the frame, plus one, it was last touched
/// in; 0 for none.
static HOT: [(AtomicU64, AtomicU64); HOT_PLACES] =
    [const { (AtomicU64::new(0), AtomicU64::new(0)) }; HOT_PLACES];

/// The bytes the card changed that are kept out of title memory, by their
/// first byte; no two overlap.
static KEPT: Mutex<BTreeMap<usize, Vec<u8>>> = Mutex::new(BTreeMap::new());

/// The ranges landed late whose notices are still to be given.
static TO_TELL: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());

/// Whether the lander was given to the watch.
static INSTALLED: OnceLock<bool> = OnceLock::new();

/// How many first touches are told.
const FIRST_TOUCHES: usize = 16;

/// The first touches: address, bytes landed, and whether Ravana's own
/// routine touched it.
static FIRSTS: Mutex<Vec<(usize, usize, bool)>> = Mutex::new(Vec::new());

/// How many of the first touches were told.
static FIRSTS_TOLD: AtomicUsize = AtomicUsize::new(0);

/// The ranges left on the card held only to count their touches: first
/// byte and end, as declared; two may overlap.
static LEFT: Mutex<BTreeMap<usize, usize>> = Mutex::new(BTreeMap::new());

/// The first touches of ranges left on the card: the run's first byte and
/// the touch.
static LEFT_FIRSTS: Mutex<Vec<(usize, ravana_watch::held::Touch)>> = Mutex::new(Vec::new());

/// How many of the first touches of ranges left on the card were told.
static LEFT_TOLD: AtomicUsize = AtomicUsize::new(0);

/// What [`COUNTS`] counts, in order.
#[derive(Debug, Clone, Copy)]
enum Counted {
    /// Landings held back.
    Held = 0,
    /// Their bytes.
    HeldBytes = 1,
    /// Runs the game's first touch landed.
    GameTouches = 2,
    /// Runs one of Ravana's own routines landed.
    OwnTouches = 3,
    /// Bytes landed late.
    LateBytes = 4,
    /// Landings that went in at once, their block touched lately.
    Hot = 5,
    /// Landings that went in at once over a window.
    Window = 6,
    /// Landings the watch would not hold.
    Refused = 7,
    /// Ranges left on the card held to count their touches.
    LeftHeld = 8,
    /// The game's reads of ranges left on the card.
    LeftReads = 9,
    /// The game's writes of ranges left on the card.
    LeftWrites = 10,
    /// Touches of ranges left on the card by Ravana's own routines, or
    /// asked for by a reader that cannot fault.
    LeftOwn = 11,
}

/// How many kinds [`COUNTS`] counts.
const COUNTED: usize = 12;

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

/// Whether landings are held back to the game's first touch: the switch,
/// beside the read-back rings' own class, or a test on this thread.
pub fn wanted() -> bool {
    #[cfg(test)]
    if TESTED.get() {
        return true;
    }
    LAND_LATE.on() && super::readbacks::wanted()
}

/// The kept bytes.
fn kept() -> MutexGuard<'static, BTreeMap<usize, Vec<u8>>> {
    KEPT.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Keeps `bytes` for title memory at `at`, over any part of older kept
/// bytes there, which is cut away.
fn keep(kept: &mut BTreeMap<usize, Vec<u8>>, at: usize, bytes: Vec<u8>) {
    let end = at + bytes.len();
    let over: Vec<usize> = kept
        .range(..end)
        .rev()
        .take_while(|&(&start, old)| start + old.len() > at)
        .map(|(&start, _)| start)
        .collect();
    for start in over {
        let Some(old) = kept.remove(&start) else {
            continue;
        };
        if start < at {
            kept.insert(start, old[..at - start].to_vec());
        }
        let old_end = start + old.len();
        if old_end > end {
            kept.insert(end, old[end - start..].to_vec());
        }
    }
    kept.insert(at, bytes);
}

/// The kept bytes whose first byte lies in `[start, end)`, taken out, in
/// address order.
fn take_kept(start: usize, end: usize) -> Vec<(usize, Vec<u8>)> {
    let mut kept = kept();
    let starts: Vec<usize> = kept.range(start..end).map(|(&at, _)| at).collect();
    starts
        .into_iter()
        .filter_map(|at| kept.remove(&at).map(|bytes| (at, bytes)))
        .collect()
}

/// The place in [`HOT`] of the block holding `address`.
const fn hot_place(address: usize) -> usize {
    (address / BLOCK).wrapping_mul(0x9E37_79B9) % HOT_PLACES
}

/// Notes the block holding `address` touched in the frame now.
fn note_touched(address: usize) {
    let (block, frame) = &HOT[hot_place(address)];
    block.store(
        u64::try_from(address / BLOCK).unwrap_or(0),
        Ordering::Relaxed,
    );
    frame.store(crate::queue::presents() + 1, Ordering::Relaxed);
}

/// Whether a block of `[start, end)` was touched in the last
/// [`HOT_FRAMES`] frames.
fn touched_lately(start: usize, end: usize) -> bool {
    let now = crate::queue::presents() + 1;
    (start / BLOCK..=end.saturating_sub(1) / BLOCK).any(|number| {
        let (block, frame) = &HOT[hot_place(number * BLOCK)];
        let last = frame.load(Ordering::Relaxed);
        last != 0
            && block.load(Ordering::Relaxed) == u64::try_from(number).unwrap_or(0)
            && now.saturating_sub(last) < HOT_FRAMES
    })
}

/// The runs of `parts`, offsets into a piece, where `fetched`, what the
/// card holds, differs from `held`, what the copy held before the card ran.
fn changed(fetched: &[u8], held: &[u8], parts: &[(usize, usize)]) -> Vec<(usize, usize)> {
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for &(from, to) in parts {
        let to = to.min(fetched.len()).min(held.len());
        for index in from..to {
            if fetched[index] == held[index] {
                continue;
            }
            match runs.last_mut() {
                Some((_, end)) if *end == index => *end = index + 1,
                _ => runs.push((index, index + 1)),
            }
        }
    }
    runs
}

/// A landing of `parts` of `fetched`, the card's bytes of one piece at the
/// game's address `title`, into `held`, the copy's side on the PC, held back
/// to the game's first touch: the bytes the card changed are kept and their
/// pages held, and `held` takes them now, as a landing does. Whether it was
/// held back; false lands it at once: the switch off, a read-back ring
/// (never landed here with its class on), a window, a block touched lately,
/// nothing changed, or pages the watch will not hold.
pub fn defer(
    copy: &Copy,
    title: usize,
    fetched: &[u8],
    held: &mut [u8],
    parts: &[(usize, usize)],
) -> bool {
    defer_in(copy.class(), title, (fetched, held), parts)
}

/// [`defer`] of a copy of class `class`.
fn defer_in(
    class: Class,
    title: usize,
    (fetched, held): (&[u8], &mut [u8]),
    parts: &[(usize, usize)],
) -> bool {
    if !wanted() {
        return false;
    }
    install();
    tell_landed();
    if matches!(class, Class::Window | Class::ArenaWindow) {
        tally(Counted::Window, 1);
        return false;
    }
    let runs = changed(fetched, held, parts);
    let (Some(&(low, _)), Some(&(_, high))) = (runs.first(), runs.last()) else {
        return false;
    };
    if touched_lately(title + low, title + high) {
        tally(Counted::Hot, 1);
        return false;
    }
    {
        let mut kept = kept();
        for &(from, to) in &runs {
            keep(&mut kept, title + from, fetched[from..to].to_vec());
        }
    }
    if ravana_watch::held::hold(title + low, title + high).is_none() {
        let _ = take_kept(title + low, title + high);
        tally(Counted::Refused, 1);
        return false;
    }
    let mut bytes = 0;
    for &(from, to) in &runs {
        held[from..to].copy_from_slice(&fetched[from..to]);
        bytes += to - from;
    }
    tally(Counted::Held, 1);
    tally(Counted::HeldBytes, u64::try_from(bytes).unwrap_or(u64::MAX));
    true
}

/// Gives the watch the lander and the forgetter, once.
fn install() {
    INSTALLED.get_or_init(|| ravana_watch::held::install(land, forget));
}

/// The watch's forgetter: lets go of the kept bytes of a run the game
/// freed, so memory made anew there never takes them, and of its ranges
/// left on the card. Under the watch's lock: it locks its own mutexes and
/// calls nothing.
fn forget(start: usize, end: usize) {
    let _ = take_kept(start, end);
    let _ = take_left(start, end);
}

/// The ranges left on the card.
fn left() -> MutexGuard<'static, BTreeMap<usize, usize>> {
    LEFT.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The ranges left on the card that meet `[start, end)`, taken out: how
/// many.
fn take_left(start: usize, end: usize) -> usize {
    let mut left = left();
    let met: Vec<usize> = left
        .range(..end)
        .filter(|&(_, &range_end)| range_end > start)
        .map(|(&at, _)| at)
        .collect();
    for at in &met {
        left.remove(at);
    }
    met.len()
}

/// Holds `[start, end)` of title memory, a write-combined copy's range
/// whose shaders' writes stay on the card, to count the touches of it:
/// nothing is kept for it, and a touch runs on over title memory as it
/// did. A range with a block touched in the last [`HOT_FRAMES`] frames is
/// left alone, so a range in use costs one touch in that many frames.
/// Nothing with the switch off.
pub fn watch_left(start: u64, end: u64) {
    let (Ok(start), Ok(end)) = (usize::try_from(start), usize::try_from(end)) else {
        return;
    };
    if !wanted() || end <= start || touched_lately(start, end) {
        return;
    }
    install();
    let before = left().insert(start, end);
    if ravana_watch::held::hold(start, end).is_some() {
        tally(Counted::LeftHeld, 1);
        return;
    }
    let mut left = left();
    if let Some(old_end) = before {
        left.insert(start, old_end);
    } else {
        left.remove(&start);
    }
}

/// Counts a touch of a range left on the card that landed the run at
/// `start`: the game's as a read or a write, Ravana's own apart, the first
/// few kept to be told.
fn count_left(start: usize, touch: ravana_watch::held::Touch) {
    let what = match (touch.ours, touch.write) {
        (true, _) => Counted::LeftOwn,
        (false, true) => Counted::LeftWrites,
        (false, false) => Counted::LeftReads,
    };
    tally(what, 1);
    let mut firsts = LEFT_FIRSTS.lock().unwrap_or_else(PoisonError::into_inner);
    if firsts.len() < FIRST_TOUCHES {
        firsts.push((start, touch));
    }
}

/// The watch's lander: puts every kept run in `[start, end)` into title
/// memory, whose pages hold their protection again, notes the block
/// touched and the run's notices to give, and counts it, by whose touch.
/// A run held only for ranges left on the card puts nothing in and gives
/// no notices: its touch is counted by [`count_left`].
fn land(start: usize, end: usize, touch: ravana_watch::held::Touch) {
    let ours = touch.ours;
    let left = take_left(start, end) > 0;
    if left {
        count_left(start, touch);
    }
    let kept = take_kept(start, end);
    note_touched(start);
    if left && kept.is_empty() {
        return;
    }
    let mut bytes = 0;
    for (at, run) in kept {
        let target = std::ptr::with_exposed_provenance_mut::<u8>(at);
        unsafe { std::ptr::copy_nonoverlapping(run.as_ptr(), target, run.len()) };
        bytes += run.len();
    }
    TO_TELL
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((start, end - start));
    tally(
        if ours {
            Counted::OwnTouches
        } else {
            Counted::GameTouches
        },
        1,
    );
    tally(Counted::LateBytes, u64::try_from(bytes).unwrap_or(u64::MAX));
    let mut firsts = FIRSTS.lock().unwrap_or_else(PoisonError::into_inner);
    if firsts.len() < FIRST_TOUCHES {
        firsts.push((start, bytes, ours));
    }
}

/// Gives the notices of the ranges landed late since the last call, as a
/// landing at the game's address gives them: the write log, the fed heap,
/// final ranges and buffer objects told of Ravana's write.
fn tell_landed() {
    let ranges = std::mem::take(&mut *TO_TELL.lock().unwrap_or_else(PoisonError::into_inner));
    for (at, length) in ranges {
        ravana_watch::ask::our_writes(at, length);
        super::feed::layer_wrote(at, length);
        super::finals::written(at, length, true);
        super::uploaded::our_write(at, length);
    }
}

/// Lands now every run held back that meets `[start, start + length)`, for
/// a reader of title memory that cannot fault, the kernel's or the card's;
/// the runs landed.
pub fn land_over(start: usize, length: usize) -> usize {
    if !wanted() {
        return 0;
    }
    ravana_watch::held::land_over(start, start.saturating_add(length))
}

/// Tells, a frame over the second's `frames`, what the landings held back
/// came to, and the first touches with their addresses as they come.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    let counts: [u64; COUNTED] = std::array::from_fn(|at| COUNTS[at].swap(0, Ordering::Relaxed));
    let watch = ravana_watch::held::tallied();
    let held_now = ravana_watch::held::runs().len();
    if held_now == 0 && counts.iter().all(|&amount| amount == 0) {
        return;
    }
    let frames = frames.max(1) as f64;
    let per = |what: Counted| format!("{:.1}", counts[what as usize] as f64 / frames);
    tracing::info!(
        target: "d3d12",
        held = %per(Counted::Held),
        held_kib = counts[Counted::HeldBytes as usize] >> 10,
        runs_held_now = held_now,
        game_touches = counts[Counted::GameTouches as usize],
        own_touches = counts[Counted::OwnTouches as usize],
        asked = watch[ravana_watch::held::Counted::Asked as usize],
        late_kib = counts[Counted::LateBytes as usize] >> 10,
        hot = counts[Counted::Hot as usize],
        window = counts[Counted::Window as usize],
        refused = counts[Counted::Refused as usize] + watch[ravana_watch::held::Counted::Refused as usize],
        forgotten = watch[ravana_watch::held::Counted::Forgotten as usize],
        left_held = counts[Counted::LeftHeld as usize],
        left_reads = counts[Counted::LeftReads as usize],
        left_writes = counts[Counted::LeftWrites as usize],
        left_own = counts[Counted::LeftOwn as usize],
        "shader writes landed at their first touch, per frame (RAVANA_LAND_LATE)"
    );
    tell_left_firsts();
    let told: Vec<String> = untold(&FIRSTS, &FIRSTS_TOLD)
        .iter()
        .map(|&(at, bytes, ours)| format!("{at:#x} {bytes} B{}", if ours { " (ours)" } else { "" }))
        .collect();
    if !told.is_empty() {
        tracing::info!(target: "d3d12", touches = %told.join(", "), "first touches of shader writes held back, by the game unless ours");
    }
}

/// The entries of `firsts` past the `told` first, which count as told
/// from now on.
fn untold<T: Clone>(firsts: &Mutex<Vec<T>>, told: &AtomicUsize) -> Vec<T> {
    let kept = firsts.lock().unwrap_or_else(PoisonError::into_inner);
    let from = told.swap(kept.len(), Ordering::Relaxed);
    kept.get(from..).map_or_default(<[T]>::to_vec)
}

/// Warns of the first touches of ranges left on the card as they come:
/// the premise that leaves them there says none come.
fn tell_left_firsts() {
    let told: Vec<String> = untold(&LEFT_FIRSTS, &LEFT_TOLD)
        .iter()
        .map(|&(at, touch)| {
            let kind = match (touch.ours, touch.write) {
                (true, _) => "ours",
                (false, true) => "write",
                (false, false) => "read",
            };
            format!("{at:#x} {kind}")
        })
        .collect();
    if !told.is_empty() {
        tracing::warn!(target: "d3d12", touches = %told.join(", "), "shader writes left on the card in write-combined memory were touched on the processor, which reads what the game's memory holds there (RAVANA_WC_NO_BACK)");
    }
}

#[cfg(test)]
mod tests;
