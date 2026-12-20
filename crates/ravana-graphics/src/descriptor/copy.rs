//! Descriptor copies: the records' bytes are copied, slot by slot, only
//! where they differ (`RAVANA_SAME_RECORDS`, on unless 0), so copying a
//! record onto itself writes nothing; then the card side of the
//! destination follows, made at once on the copying thread, or with
//! `RAVANA_COPIES_TO_ROUNDS=1` left to the round before the next
//! submission and to the draws that read the slots, as the title's own
//! byte copies into its placed heaps are: the title's render threads copy
//! a descriptor for every draw, and made at once each copy waited on the
//! slots' gates and the heap state's lock behind Ravana's list threads and
//! round helpers. A copy of many ranges pours the source ranges in order
//! into the destination ranges in order, in plain copies split at every
//! range's end; a null range on either side is passed over. A line a
//! second tells the copies a frame, their slots, the microseconds the
//! copying threads spent in them, from one copy in sixteen timed on each
//! thread (`RAVANA_COPY_TIMES_SAMPLED`), where every copy read the clock
//! twice, and the slots rounds made from copies into heaps in Ravana's own
//! memory. The slots a copy changed are marked in their heap's image
//! (`super::heap_image`), and with `RAVANA_IMAGE_HANDLES=1` named with
//! their records' image handles first (`super::image_handles`).

use std::cell::Cell;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

use ravana_core::switches::{Flag, Rule};

use super::{heap, increment};

/// Whether only the slots that differ are written: `RAVANA_SAME_RECORDS`,
/// on unless 0.
static SAME_RECORDS: Flag = Flag::new("RAVANA_SAME_RECORDS", Rule::OnUnlessZero);

/// Whether copies leave the card side to the rounds and the draws:
/// `RAVANA_COPIES_TO_ROUNDS`, on unless 0.
static TO_ROUNDS: Flag = Flag::new("RAVANA_COPIES_TO_ROUNDS", Rule::OnUnlessZero);

/// Whether a thread times one copy in [`TIMED_ONE_IN`] for the copies'
/// line, its time standing for them all, rather than every copy:
/// `RAVANA_COPY_TIMES_SAMPLED`, on unless 0.
static TIMES_SAMPLED: Flag = Flag::new("RAVANA_COPY_TIMES_SAMPLED", Rule::OnUnlessZero);

/// One copy in this many on each thread is timed where copies' times are
/// sampled.
const TIMED_ONE_IN: u64 = 16;

#[cfg(test)]
thread_local! {
    /// Whether a test on this thread leaves copies to the rounds whatever
    /// the switch says.
    pub(crate) static TESTED: Cell<bool> = const { Cell::new(false) };
}

thread_local! {
    /// This thread's copies, their slots and the nanoseconds spent in
    /// them, not yet added to [`COUNTS`].
    static HELD: Cell<[u64; 3]> = const { Cell::new([0; 3]) };
}

/// The copies a thread holds before adding them to [`COUNTS`], so the
/// copying threads do not all write the counts' line at every copy.
const HELD_COPIES: u64 = 64;

/// Copies, their slots and the nanoseconds spent in them since the meter
/// last spoke.
static COUNTS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Whether the copies' line was given to the meter.
static SPEAKING: AtomicBool = AtomicBool::new(false);

/// Whether copies leave the card side to the rounds and the draws:
/// `RAVANA_COPIES_TO_ROUNDS`, or a test on this thread that turned it on.
pub fn to_rounds() -> bool {
    #[cfg(test)]
    if TESTED.get() {
        return true;
    }
    TO_ROUNDS.on()
}

/// When this thread times the copy it makes now: always, or with
/// `RAVANA_COPY_TIMES_SAMPLED` one copy in [`TIMED_ONE_IN`] of those it
/// counts, the time standing for that many.
fn timing() -> Option<(Instant, u64)> {
    if !TIMES_SAMPLED.on() {
        return Some((Instant::now(), 1));
    }
    let copies = HELD.with(|held| held.get()[0]);
    copies
        .is_multiple_of(TIMED_ONE_IN)
        .then(|| (Instant::now(), TIMED_ONE_IN))
}

/// Counts a copy of `slots` slots among this thread's, with its time where
/// `timed` began timing it, times the copies that time stands for, adding
/// them to [`COUNTS`] every 64 copies, the line given to the meter with
/// the first.
fn counted(slots: u32, timed: Option<(Instant, u64)>) {
    let nanos = timed.map_or(0, |(began, standing)| {
        u64::try_from(began.elapsed().as_nanos())
            .unwrap_or(u64::MAX)
            .saturating_mul(standing)
    });
    HELD.with(|held| {
        let [copies, total, spent] = held.get();
        let now = [
            copies + 1,
            total.saturating_add(u64::from(slots)),
            spent.saturating_add(nanos),
        ];
        if now[0] < HELD_COPIES {
            held.set(now);
            return;
        }
        held.set([0; 3]);
        if !SPEAKING.load(Ordering::Relaxed) && !SPEAKING.swap(true, Ordering::Relaxed) {
            crate::output::meter::add_speaker(speak);
        }
        for (count, amount) in COUNTS.iter().zip(now) {
            count.fetch_add(amount, Ordering::Relaxed);
        }
    });
}

/// Tells, a frame over the second's `frames`, the descriptor copies the
/// title made, their slots, the microseconds its threads spent in them
/// together, the slots rounds made from copies into heaps in Ravana's own
/// memory and whether copies are left to the rounds, when any copy was
/// counted.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's copies, slots and nanoseconds are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    let [copies, slots, nanos] = COUNTS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    let made = heap::take_copied_made();
    if copies == 0 && made == 0 {
        return;
    }
    let frames = frames.max(1) as f64;
    tracing::info!(
        target: "d3d12",
        copies = format_args!("{:.0}", copies as f64 / frames),
        slots = format_args!("{:.0}", slots as f64 / frames),
        copying_us = format_args!("{:.1}", nanos as f64 / 1_000.0 / frames),
        made_by_rounds = format_args!("{:.1}", made as f64 / frames),
        to_rounds = to_rounds(),
        "descriptor copies a frame (RAVANA_COPIES_TO_ROUNDS)"
    );
}

/// Copies `count` slots of `step` bytes from `source` to `destination`,
/// writing only those that differ unless the ranges overlap or
/// `RAVANA_SAME_RECORDS=0`: the first slot written and the one past the
/// last, none where every slot held its bytes already.
///
/// # Safety
///
/// Both ranges are `count * step` bytes, the source readable and the
/// destination writable.
unsafe fn put(
    destination: usize,
    source: usize,
    count: usize,
    step: usize,
) -> Option<(usize, usize)> {
    let length = count.saturating_mul(step);
    let to = std::ptr::with_exposed_provenance_mut::<u8>(destination);
    let from = std::ptr::with_exposed_provenance::<u8>(source);
    let apart = destination.saturating_add(length) <= source
        || source.saturating_add(length) <= destination;
    if !apart || !SAME_RECORDS.on() {
        unsafe { std::ptr::copy(from, to, length) };
        return (count > 0).then_some((0, count));
    }
    let mut written: Option<(usize, usize)> = None;
    for slot in 0..count {
        let offset = slot * step;
        let (to, from) = (to.wrapping_add(offset), from.wrapping_add(offset));
        let held = unsafe { std::slice::from_raw_parts(to.cast_const(), step) };
        let given = unsafe { std::slice::from_raw_parts(from, step) };
        if held != given {
            unsafe { std::ptr::copy_nonoverlapping(from, to, step) };
            written = Some(written.map_or((slot, slot + 1), |(first, _)| (first, slot + 1)));
        }
    }
    written
}

/// `CopyDescriptorsSimple(count, destination, source, kind)`, device slot
/// 0xc0: nothing for a kind there are no heaps of; the bytes copied when
/// both handles are given, the view slots written named with their
/// records' image handles where slots name them; the destination's card
/// side follows, made at once, or left to the rounds and the draws with
/// `RAVANA_COPIES_TO_ROUNDS=1`; the slots written marked in the image of
/// the heap they lie in; the copy counted for the copies' line.
///
/// # Safety
///
/// Both handles are 0 or `count` slots of a heap of `kind`.
pub unsafe extern "system" fn simple(
    _device: *mut c_void,
    count: u32,
    destination: usize,
    source: usize,
    kind: u32,
) {
    let step = increment(kind);
    if step == 0 || count == 0 {
        return;
    }
    let timed = timing();
    let bytes = usize::try_from(step).unwrap_or(0);
    let written = if destination != 0 && source != 0 {
        let slots = usize::try_from(count).unwrap_or(0);
        unsafe { put(destination, source, slots, bytes) }
    } else {
        None
    };
    if let Some((first, end)) = written
        && kind == super::VIEWS
        && let Some(images) = super::image_handles::active()
    {
        images.copied(destination + first * bytes, end - first);
    }
    if let Some((first, end)) = written
        && kind == super::VIEWS
        && let Some(buffers) = super::buffer_handles::active()
    {
        buffers.copied(destination + first * bytes, end - first);
    }
    if to_rounds() {
        heap::copied_range(destination, count, step);
    } else {
        heap::follow_range(destination, count, step);
    }
    if let Some((first, end)) = written
        && super::heap_image::on()
    {
        let slots = u32::try_from(end - first).unwrap_or(count);
        heap::image_written(
            destination + first * bytes,
            slots,
            step,
            super::heap_image::Writer::Copies,
        );
    }
    counted(count, timed);
}

/// The ranges `count` starts at `starts` give, each `sizes`' count of
/// slots or one when `sizes` is null.
///
/// # Safety
///
/// `starts` is null or `count` handles; `sizes` is null or `count` words.
unsafe fn ranges(count: u32, starts: *const usize, sizes: *const u32) -> Vec<(usize, u32)> {
    if starts.is_null() {
        return Vec::new();
    }
    let length = usize::try_from(count).unwrap_or(0);
    let starts = unsafe { std::slice::from_raw_parts(starts, length) };
    let sizes: &[u32] = if sizes.is_null() {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(sizes, length) }
    };
    starts
        .iter()
        .enumerate()
        .map(|(index, &start)| (start, sizes.get(index).copied().unwrap_or(1)))
        .collect()
}

/// The plain copies `(destination, source, slots)` that pour `sources`
/// into `destinations` in order, `step` bytes a slot: split at every
/// range's end, null ranges passed over, ending when the destinations
/// run out.
pub fn poured(
    destinations: &[(usize, u32)],
    sources: &[(usize, u32)],
    step: u32,
) -> Vec<(usize, usize, u32)> {
    let advance = |start: usize, slots: u32| {
        start.wrapping_add(usize::try_from(u64::from(slots) * u64::from(step)).unwrap_or(0))
    };
    let mut copies = Vec::new();
    let mut targets = destinations
        .iter()
        .copied()
        .filter(|&(start, slots)| start != 0 && slots > 0);
    let mut target = targets.next();
    for (mut from, mut left) in sources.iter().copied().filter(|&(start, _)| start != 0) {
        while left > 0 {
            let Some((to, room)) = target else {
                return copies;
            };
            let slots = left.min(room);
            copies.push((to, from, slots));
            from = advance(from, slots);
            left -= slots;
            target = if slots == room {
                targets.next()
            } else {
                Some((advance(to, slots), room - slots))
            };
        }
    }
    copies
}

/// `CopyDescriptors(destination count, starts, sizes, source count,
/// starts, sizes, kind)`, device slot 0xb8: the source ranges poured into
/// the destination ranges as plain copies; nothing for null start arrays
/// or a kind there are no heaps of.
///
/// # Safety
///
/// Each array is null or as long as its count says; every range given is
/// slots of a heap of `kind`.
pub unsafe extern "system" fn many(
    device: *mut c_void,
    destination_count: u32,
    destination_starts: *const usize,
    destination_sizes: *const u32,
    source_count: u32,
    source_starts: *const usize,
    source_sizes: *const u32,
    kind: u32,
) {
    let step = increment(kind);
    if step == 0 || destination_starts.is_null() || source_starts.is_null() {
        return;
    }
    let destinations = unsafe { ranges(destination_count, destination_starts, destination_sizes) };
    let sources = unsafe { ranges(source_count, source_starts, source_sizes) };
    for (to, from, slots) in poured(&destinations, &sources, step) {
        unsafe { simple(device, slots, to, from, kind) };
    }
}
