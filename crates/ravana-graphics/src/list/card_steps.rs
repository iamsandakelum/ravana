//! Steps of a submission done on the card, spec 03's steps on the card, at
//! stage 2 of flights and on: a fill of a constant buffer that table slots
//! alone read, whose title memory flights in the air may write, is copied
//! on the card, in front of the submission's lists and behind the flights,
//! out of the card side of the copy the flights write it through into a
//! buffer of the submission's own, and its slots are pointed there, where
//! the submission waited for the flights to land to fill it on the
//! processor. The card side then holds what the processor would have read
//! after the wait: every flight writing those bytes writes them through
//! that copy and runs ahead on the queue, and the title's own bytes reach
//! it through a refresh the submission asks for, merged under the flights'
//! writes as any refresh is. A submission is refused, and waits as before,
//! when anything else of it reaches what the flights write, a title copy
//! of it writes what such a fill reads, two copies or a value behind a
//! flight write those bytes, no copy with a card side holds them all, or a
//! page of them cannot be read.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use ravana_core::switches::Number;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_CONSTANT_BUFFER_VIEW_DESC, D3D12_CPU_DESCRIPTOR_HANDLE,
};

use super::flights::{Reached, Writers};
use super::handoff::Side;
use super::host::{HostList, Step};
use crate::host::Host;
use crate::memory::copy::Copy;
use crate::memory::factory::{self, Buffer, Kind};

/// Whether fills of constant buffers that flights may write are done on
/// the card: `RAVANA_CARD_STEPS`, unless 0.
static CARD_STEPS: Number = Number::new("RAVANA_CARD_STEPS");

/// The bytes of the buffer a submission's fills are copied into: the most
/// one submission does on the card.
const BETWEEN: u64 = 4 << 20;

/// The most bytes between two places of one copy that one copy into the
/// buffer takes together, the gap copied with them.
const JOIN: u64 = 4096;

/// The most buffers kept for the submissions to come.
const KEPT: usize = 16;

/// Buffers given back by submissions that landed.
static POOL: Mutex<Vec<Buffer>> = Mutex::new(Vec::new());

/// Since the last line: fills done on the card, their bytes, the copies
/// into the buffers, submissions done so and submissions refused.
static COUNTS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// Why submissions were refused since the last line, and how often.
static REFUSALS: Mutex<Vec<(&'static str, u64)>> = Mutex::new(Vec::new());

/// Whether the line speaks each meter second.
static SPEAKING: AtomicBool = AtomicBool::new(false);

/// What a submission done on the card made, for tests: its buffer, and
/// each slot pointed there, as its processor handle, with its offset and
/// bytes.
#[cfg(test)]
pub type Pointed = (Buffer, Vec<(usize, u64, u32)>);

#[cfg(test)]
thread_local! {
    /// A test's word, for its own thread alone, on the switch: none as it
    /// says.
    static FORCED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };

    /// What the calling test's last submission done on the card made: its
    /// buffer, and each slot pointed there with its offset and bytes.
    static LAST: std::cell::RefCell<Option<Pointed>> = const { std::cell::RefCell::new(None) };
}

/// Has the calling test's submissions do their steps on the card or not,
/// whatever the switch says; none goes back to it.
#[cfg(test)]
pub fn force(on: Option<bool>) {
    FORCED.set(on);
}

/// What the calling test's last submission done on the card made: its
/// buffer, and each slot pointed there with its offset and bytes.
#[cfg(test)]
pub fn last() -> Option<Pointed> {
    LAST.with_borrow_mut(Option::take)
}

/// Whether steps are done on the card: at stage 2 of flights and on,
/// unless `RAVANA_CARD_STEPS=0`.
fn on() -> bool {
    #[cfg(test)]
    if let Some(forced) = FORCED.get() {
        return forced && super::flights::stage() >= 2;
    }
    super::flights::stage() >= 2 && CARD_STEPS.get() != Some(0)
}

/// What a submission does on the card for its fills: its list, recorded
/// and closed, and the buffer the fills are copied into, both kept until
/// the submission has landed.
#[derive(Debug)]
pub struct Done {
    /// The list.
    list: HostList,
    /// The buffer.
    between: Buffer,
}

impl Done {
    /// Puts the list on `host`'s queue, behind the submission's sends and
    /// in front of its lists.
    pub fn queue(&self, host: &Host) {
        host.queue_lists(&[self.list.command_list()]);
    }

    /// The submission has landed: the list goes to the pool and the buffer
    /// is kept for the submissions to come.
    pub fn landed(self) {
        self.list.recycle();
        let mut pool = POOL.lock().unwrap_or_else(PoisonError::into_inner);
        if pool.len() < KEPT {
            pool.push(self.between);
        }
    }
}

/// A fill of the submission whose title memory flights may write: its
/// side, its piece, its title range and the slots that read it.
#[derive(Debug)]
struct Fill {
    /// The side, by index.
    side: usize,
    /// The piece, by processor address.
    into: usize,
    /// The title address filled from.
    from: u64,
    /// The bytes.
    length: u64,
}

/// A copy whose card side fills read: the copy, the side of the first
/// fill reading it, and the title memory they read of it, from the lowest
/// address to the highest end, which that side asks to be brought up.
#[derive(Debug)]
struct Read {
    /// The copy.
    copy: Arc<Copy>,
    /// The side, by index.
    side: usize,
    /// The lowest title address read.
    from: u64,
    /// The highest end read.
    to: u64,
}

/// A range of a copy's card side fills read, and where it goes in the
/// buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Place {
    /// The copy, by its place among those read.
    copy: usize,
    /// The title address.
    from: u64,
    /// The bytes.
    length: u64,
    /// Its offset in the buffer.
    at: u64,
}

/// One copy into the buffer: of copy `copy`'s card side, title memory
/// `[from, from + length)` to offset `at`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Span {
    /// The copy, by its place among those read.
    copy: usize,
    /// The title address.
    from: u64,
    /// The bytes.
    length: u64,
    /// Its offset in the buffer.
    at: u64,
}

/// Lays `places` out in the buffer, setting their offsets: the places of
/// one copy in address order, one copy into the buffer for each run of
/// them on 256 bytes whose gaps are at most `gap` bytes, each as far from
/// its run's start as its address is, every run starting on 256 bytes, so
/// a place on 256 bytes in title memory is on 256 bytes in the buffer, as
/// a constant view asks; a place off 256 bytes is a run of its own. The
/// runs and the bytes they take.
fn lay_out(places: &mut [Place], gap: u64) -> (Vec<Span>, u64) {
    let mut order: Vec<usize> = (0..places.len()).collect();
    order.sort_unstable_by_key(|&index| (places[index].copy, places[index].from));
    let mut spans: Vec<Span> = Vec::new();
    let mut open = false;
    let mut end = 0;
    for index in order {
        let place = places[index];
        let aligned = place.from.is_multiple_of(256);
        let joined = spans.last_mut().filter(|span| {
            open && aligned
                && span.copy == place.copy
                && place.from <= span.from + span.length + gap
        });
        if let Some(span) = joined {
            span.length = span.length.max(place.from + place.length - span.from);
            places[index].at = span.at + (place.from - span.from);
            end = end.max(span.at + span.length);
            continue;
        }
        let at = end.next_multiple_of(256);
        places[index].at = at;
        spans.push(Span {
            copy: place.copy,
            from: place.from,
            length: place.length,
            at,
        });
        end = at + place.length;
        open = aligned;
    }
    (spans, end)
}

/// Why a submission is refused when a step of `kind` other than a fill
/// reaches what flights write: none for a fill.
const fn reached_why(kind: Reached) -> Option<&'static str> {
    match kind {
        Reached::Copy | Reached::Placed => Some("a title copy reaches what flights write"),
        Reached::Expand => Some("vertices expanded read what flights write"),
        Reached::Snapshot => Some("a snapshot reads what flights write"),
        Reached::Upload => Some("a texture uploaded reads what flights write"),
        Reached::Fill => None,
    }
}

/// Does on the card what keeps the submission of `sides` waiting for the
/// flights, `reach` what its steps reach in title memory, when all of it
/// is fills of constant buffers that can be: their list recorded, their
/// slots pointed at its buffer, their fills left by the processor and the
/// refreshes of the copies they read asked of the sides. None when steps
/// are not done on the card, nothing waits, or the submission is refused,
/// counted with why.
pub fn take(host: &Host, sides: &mut [Side], reach: &[(Reached, (u64, u64))]) -> Option<Done> {
    if !on() {
        return None;
    }
    if !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
    let writers = super::flights::writers();
    let refused = reach
        .iter()
        .filter(|&&(_, (from, to))| writers.touches(from, to))
        .find_map(|&(kind, _)| reached_why(kind));
    let taken = match refused {
        Some(why) => Err(why),
        None => take_fills(host, sides, &writers),
    };
    match taken {
        Ok(done) => done,
        Err(why) => {
            COUNTS[4].fetch_add(1, Ordering::Relaxed);
            let mut refusals = REFUSALS.lock().unwrap_or_else(PoisonError::into_inner);
            match refusals
                .iter_mut()
                .find(|(known, _)| std::ptr::eq(*known, why))
            {
                Some((_, count)) => *count += 1,
                None => refusals.push((why, 1)),
            }
            None
        }
    }
}

/// [`take`] for the fills of `sides` that `writers` may write.
fn take_fills(
    host: &Host,
    sides: &mut [Side],
    writers: &Writers,
) -> Result<Option<Done>, &'static str> {
    let (fills, copied) = fills_and_copies(sides, writers);
    if fills.is_empty() {
        return Ok(None);
    }
    let mut reads: Vec<Read> = Vec::new();
    let mut places = Vec::with_capacity(fills.len());
    let mut readable = HashSet::new();
    for fill in &fills {
        let to = fill.from + fill.length;
        if copied
            .iter()
            .any(|&(low, high)| low < to && fill.from < high)
        {
            return Err("a title copy writes what a fill on the card reads");
        }
        if sides[fill.side].host.slots_of(fill.into).is_none() {
            return Err("a fill something other than table slots reads");
        }
        let copy = holder(writers, &reads, (fill.from, to))?;
        if !all_readable(fill.from, to, &mut readable) {
            return Err("not all of what a fill reads can be read");
        }
        places.push(Place {
            copy: take_in_read(&mut reads, copy, fill),
            from: fill.from,
            length: fill.length,
            at: 0,
        });
    }
    let (spans, end) = lay_out(&mut places, JOIN);
    if end > BETWEEN {
        return Err("more than a submission's buffer holds");
    }
    let between = buffer(host).ok_or("no buffer for the copies")?;
    let list = record(host, &between, &spans, &reads).ok_or("no PC list for the copies")?;
    point_slots(host, sides, &fills, &places, &between);
    for read in &reads {
        sides[read.side]
            .host
            .refresh(&read.copy, read.from, read.to - read.from);
    }
    COUNTS[0].fetch_add(fills.len() as u64, Ordering::Relaxed);
    COUNTS[1].fetch_add(
        spans.iter().map(|span| span.length).sum(),
        Ordering::Relaxed,
    );
    COUNTS[2].fetch_add(spans.len() as u64, Ordering::Relaxed);
    COUNTS[3].fetch_add(1, Ordering::Relaxed);
    Ok(Some(Done { list, between }))
}

/// Notes `fill` reading `copy` among `reads`, the copy's range read grown
/// to take it in: the copy's place among them.
fn take_in_read(reads: &mut Vec<Read>, copy: Arc<Copy>, fill: &Fill) -> usize {
    let to = fill.from + fill.length;
    if let Some(index) = reads.iter().position(|read| Arc::ptr_eq(&read.copy, &copy)) {
        let read = &mut reads[index];
        (read.from, read.to) = (read.from.min(fill.from), read.to.max(to));
        return index;
    }
    reads.push(Read {
        copy,
        side: fill.side,
        from: fill.from,
        to,
    });
    reads.len() - 1
}

/// The fills of `sides` not done on the card yet whose title memory
/// `writers` may write, and the title memory the sides' title copies
/// write.
fn fills_and_copies(sides: &[Side], writers: &Writers) -> (Vec<Fill>, Vec<(u64, u64)>) {
    let mut fills = Vec::new();
    let mut copied = Vec::new();
    for (side, held) in sides.iter().enumerate() {
        for step in held.host.steps() {
            match step {
                Step::Fill { from, into, length }
                    if !held.host.filled_on_card(*into)
                        && writers.touches(*from, from + length) =>
                {
                    fills.push(Fill {
                        side,
                        into: *into,
                        from: *from,
                        length: *length,
                    });
                }
                Step::Copy { to, length, .. } => copied.push((*to, to + length)),
                Step::Placed(placed) => copied.push((placed.to, placed.to + placed.length)),
                _ => {}
            }
        }
    }
    (fills, copied)
}

/// The copy whose card side holds title memory `[from, to)` once the
/// flights `writers` stands for have run: the one they write it through,
/// or the one found for it when none does; one of `known` first.
///
/// # Errors
///
/// Why none does: the flights write it through two copies or another
/// copy than the one found, a value behind one is written there, or no
/// copy with a card side holds all of it.
fn holder(
    writers: &Writers,
    known: &[Read],
    (from, to): (u64, u64),
) -> Result<Arc<Copy>, &'static str> {
    let through = writers.holder(from, to)?;
    let holds = |copy: &Copy| {
        let (start, length) = copy.range();
        copy.card().is_some() && start <= from && to <= start + length
    };
    let fits = |copy: &Copy| through.map_or_else(|| holds(copy), |serial| copy.serial() == serial);
    let copy = known
        .iter()
        .map(|read| &read.copy)
        .find(|copy| fits(copy))
        .cloned()
        .or_else(|| crate::memory::table::existing(from, to - from))
        .filter(|copy| holds(copy))
        .ok_or("no copy with a card side holds all of it")?;
    match through {
        Some(serial) if serial != copy.serial() => Err("flights write it through another copy"),
        _ => Ok(copy),
    }
}

/// Whether every page of title memory `[from, to)` can be read, `known`
/// the pages found readable for this submission so far.
fn all_readable(from: u64, to: u64, known: &mut HashSet<u64>) -> bool {
    const PAGE: u64 = 4096;
    (from / PAGE..to.div_ceil(PAGE)).all(|page| {
        if known.contains(&page) {
            return true;
        }
        let Ok(at) = usize::try_from((page * PAGE).max(from)) else {
            return false;
        };
        let readable = crate::memory::copy::read_whole(at, &mut [0]);
        if readable {
            known.insert(page);
        }
        readable
    })
}

/// A buffer for a submission's copies: one kept, or made.
fn buffer(host: &Host) -> Option<Buffer> {
    let kept = POOL.lock().unwrap_or_else(PoisonError::into_inner).pop();
    kept.or_else(|| factory::make(host, Kind::Unordered, BETWEEN))
}

/// The list copying `spans` of `reads`' card sides into `between`, behind
/// every unordered write before it, closed; none when no list could be
/// had or it was refused.
fn record(host: &Host, between: &Buffer, spans: &[Span], reads: &[Read]) -> Option<HostList> {
    let mut list = HostList::fresh(host).ok()?;
    let commands = list.list();
    unsafe { commands.ResourceBarrier(&[crate::draw::clamp::all_written()]) };
    for span in spans {
        let copy = &reads.get(span.copy)?.copy;
        let card = copy.card()?;
        let offset = span.from - copy.range().0;
        unsafe {
            commands.CopyBufferRegion(
                &between.resource,
                span.at,
                &card.card.resource,
                offset,
                span.length,
            );
        }
    }
    if list.close().is_err() {
        list.recycle();
        return None;
    }
    Some(list)
}

/// Points the slots of each of `fills`, laid out at `places`, at its bytes
/// in `between`, and notes its fill done on the card, which its side's
/// processor leaves.
fn point_slots(
    host: &Host,
    sides: &mut [Side],
    fills: &[Fill],
    places: &[Place],
    between: &Buffer,
) {
    let device = host.device();
    #[cfg(test)]
    let mut pointed = Vec::new();
    for (fill, place) in fills.iter().zip(places) {
        let host_list = &mut sides[fill.side].host;
        for &(slot, size) in host_list.slots_of(fill.into).unwrap_or_default() {
            let description = D3D12_CONSTANT_BUFFER_VIEW_DESC {
                BufferLocation: between.gpu + place.at,
                SizeInBytes: size,
            };
            let handle = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: slot };
            unsafe { device.CreateConstantBufferView(Some(&raw const description), handle) };
            #[cfg(test)]
            pointed.push((slot, place.at, size));
        }
        host_list.fill_on_card(fill.into);
    }
    #[cfg(test)]
    LAST.set(Some((between.clone(), pointed)));
}

/// Says each meter second what was done on the card and why submissions
/// were refused, a frame of `frames`.
fn speak(frames: u64, _long: bool) {
    let [fills, bytes, spans, done, refused] = COUNTS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    let reasons = std::mem::take(&mut *REFUSALS.lock().unwrap_or_else(PoisonError::into_inner));
    if done + refused == 0 {
        return;
    }
    let per = |count: u64| format!("{:.2}", per_frame(count, frames));
    let reasons = reasons
        .iter()
        .map(|&(why, count)| format!("{} {why}", per(count)))
        .collect::<Vec<String>>()
        .join("; ");
    tracing::info!(target: "host", fills = per(fills), kib = format!("{:.1}", per_frame(bytes, frames) / 1024.0), copies = per(spans), submissions = per(done), refused = per(refused), reasons, "steps done on the card per frame (RAVANA_CARD_STEPS)");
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
mod tests;
