//! Steps of a submission done on the card, spec 03's steps on the card, at
//! stage 2 of flights and on: the fills of constant buffers and the title
//! copies that flights in the air stop, with every one in their way, are
//! done by a list of the submission's own, in front of its lists and
//! behind the flights, where the submission waited for the flights to land
//! to do them on the processor. The list copies the bytes they read out
//! of the buffer shaders bind of the copy that holds them, its card side
//! or its PC buffer, into a buffer of its own, level by level, then from
//! there into that buffer of each copy's destination, and the table slots
//! that read each fill are pointed at its bytes there. Those buffers hold
//! what the processor would have read after the wait: every flight writing
//! those bytes writes them through the same copy, the one taken, and runs
//! ahead on the queue, and the title's own bytes reach them through
//! refreshes the submission asks for, merged under the flights' writes as
//! any refresh is. A copy's destination is declared
//! written, as a shader's write is, so the landing puts it into title
//! memory and later submissions reading it wait for it or take it on the
//! card too. A submission is refused, and waits as before, when a texture
//! upload or a snapshot reaches what the flights write or what a copy on
//! the card writes, or the plan or the copies holding the bytes say no.
//! A fill or a title copy that reads a buffer taken as the card's or the
//! alias pool while the pool is the card's, or a title copy that writes
//! either, is taken on the card whatever the flights write, reading or
//! writing the card's copy there, as title memory there holds none of what
//! the card wrote and the card reads none of what the processor writes
//! there.
//! With `RAVANA_CARD_STEP_EACH`, on unless 0, and its read waits left to
//! its lists, a submission the plan would refuse whole has its steps taken
//! group by group of those that clash, a group that cannot go staying with
//! the processor, its lists waiting for the flights that stop it.

mod plan;

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use ravana_core::switches::{Flag, Number, Rule};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_CONSTANT_BUFFER_VIEW_DESC, D3D12_CPU_DESCRIPTOR_HANDLE, ID3D12CommandList,
    ID3D12GraphicsCommandList,
};
use windows::core::Interface;

use self::plan::Item;
use super::flights::{Reached, Through, Writers};
use super::handoff::Side;
use super::host::{HostList, Step};
use crate::host::Host;
use crate::memory::back::Declared;
use crate::memory::copy::Copy;
use crate::memory::factory::{self, Buffer, Kind};

/// What is done on the card: `RAVANA_CARD_STEPS`, 0 nothing, 1 fills of
/// constant buffers alone, unset or any other value fills and title
/// copies.
static CARD_STEPS: Number = Number::new("RAVANA_CARD_STEPS");

/// Whether a submission the plan would refuse whole has its steps taken
/// group by group, where its read waits are left to its lists:
/// `RAVANA_CARD_STEP_EACH`, on unless 0.
static EACH: Flag = Flag::new("RAVANA_CARD_STEP_EACH", Rule::OnUnlessZero);

/// Whether a title copy at its place in a list is in the way only of steps
/// on the card standing behind it, and fills behind it that read only what
/// it writes read its source: `RAVANA_CARD_STEPS_ORDERED`, on unless 0.
static ORDERED: Flag = Flag::new("RAVANA_CARD_STEPS_ORDERED", Rule::OnUnlessZero);

/// Whether table fills are planned by the bytes the title's views read:
/// `RAVANA_FILL_TRUE_SIZE`, on unless 0.
static TRUE_SIZE: Flag = Flag::new("RAVANA_FILL_TRUE_SIZE", Rule::OnUnlessZero);

/// Refusals for a title copy at its place in the way so far.
static CLASHES: AtomicU64 = AtomicU64::new(0);

/// The bytes of the buffer a submission's steps are copied through: the
/// most one submission does on the card.
const BETWEEN: u64 = 4 << 20;

/// The most bytes between two places of one copy that one copy into the
/// buffer takes together, the gap copied with them.
const JOIN: u64 = 4096;

/// The most buffers kept for the submissions to come.
const KEPT: usize = 16;

/// `D3D12_RESOURCE_STATE_COPY_DEST`.
const COPY_DEST: u32 = 0x400;

/// `D3D12_RESOURCE_STATE_COPY_SOURCE`.
const COPY_SOURCE: u32 = 0x800;

/// The common state, which a buffer is promoted out of on its next use.
const COMMON: u32 = 0;

/// Buffers given back by submissions that landed.
static POOL: Mutex<Vec<Buffer>> = Mutex::new(Vec::new());

/// Since the last line: fills and title copies done on the card, their
/// bytes, the copies into the buffers, submissions done so, submissions
/// refused, submissions done so in part, the steps flights stop those left
/// to their lists, and fills moved to read through copies at their place.
static COUNTS: [AtomicU64; 9] = [const { AtomicU64::new(0) }; 9];

/// Why submissions were refused since the last line, and how often.
static REFUSALS: Mutex<Vec<(&'static str, u64)>> = Mutex::new(Vec::new());

/// Steps whose bytes were taken piece by piece from several copies since
/// the last line.
static PIECEWISE: AtomicU64 = AtomicU64::new(0);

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
    static FORCED: std::cell::Cell<Option<u8>> = const { std::cell::Cell::new(None) };

    /// A test's word, for its own thread alone, on taking steps group by
    /// group: none as `RAVANA_CARD_STEP_EACH` says.
    static EACH_FORCED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };

    /// A test's word, for its own thread alone, on copies at their place in
    /// order: none as `RAVANA_CARD_STEPS_ORDERED` says.
    static ORDERED_FORCED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };

    /// A test's word, for its own thread alone, on planning fills by the
    /// bytes their views read: none as `RAVANA_FILL_TRUE_SIZE` says.
    static TRUE_SIZE_FORCED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };

    /// What the calling test's last submission done on the card made: its
    /// buffer, and each slot pointed there with its offset and bytes.
    static LAST: std::cell::RefCell<Option<Pointed>> = const { std::cell::RefCell::new(None) };
}

/// Has the calling test's submissions do on the card what `steps` says, 0
/// nothing, 1 fills, 2 fills and title copies, whatever the switch says;
/// none goes back to it.
#[cfg(test)]
pub fn force(steps: Option<u8>) {
    FORCED.set(steps);
}

/// What the calling test's last submission done on the card made: its
/// buffer, and each slot pointed there with its offset and bytes.
#[cfg(test)]
pub fn last() -> Option<Pointed> {
    LAST.with_borrow_mut(Option::take)
}

/// Has the calling test's submissions take their steps group by group, or
/// not, whatever `RAVANA_CARD_STEP_EACH` says; none goes back to it.
#[cfg(test)]
pub fn force_each(each: Option<bool>) {
    EACH_FORCED.set(each);
}

/// Has the calling test's submissions take copies at their place in order,
/// or not, whatever `RAVANA_CARD_STEPS_ORDERED` says; none goes back to it.
#[cfg(test)]
pub fn force_ordered(ordered: Option<bool>) {
    ORDERED_FORCED.set(ordered);
}

/// Whether copies at their place are taken in order:
/// `RAVANA_CARD_STEPS_ORDERED`, or a test's word.
fn ordered() -> bool {
    #[cfg(test)]
    if let Some(forced) = ORDERED_FORCED.get() {
        return forced;
    }
    ORDERED.on()
}

/// Whether a submission the plan would refuse whole has its steps taken
/// group by group: `RAVANA_CARD_STEP_EACH`, or a test's word.
fn each() -> bool {
    #[cfg(test)]
    if let Some(forced) = EACH_FORCED.get() {
        return forced;
    }
    EACH.on()
}

/// What is done on the card now: at stage 2 of flights and on, as
/// `RAVANA_CARD_STEPS` says, 0 nothing, 1 fills, 2 fills and title copies.
fn stage() -> u8 {
    if super::flights::stage() < 2 {
        return 0;
    }
    #[cfg(test)]
    if let Some(forced) = FORCED.get() {
        return forced;
    }
    match CARD_STEPS.get() {
        Some(0) => 0,
        Some(1) => 1,
        _ => 2,
    }
}

/// What a submission does on the card: its list, recorded and closed, the
/// buffer its steps are copied through, both kept until the submission
/// has landed, and its title copies' destinations, declared written.
#[derive(Debug)]
pub struct Done {
    /// The list.
    list: HostList,
    /// The buffer.
    between: Buffer,
    /// The title copies' destinations, declared written, for the
    /// submission's plan, until it takes them.
    declared: Vec<Declared>,
    /// The title copies' destinations, by the destination copy's serial,
    /// with the title range each writes.
    copied: Vec<Through>,
    /// The steps flights stop left to the processor, their lists to wait
    /// for those flights: groups of clashing steps that could not go.
    left: usize,
}

impl Done {
    /// The steps flights stop that were left to the processor, whose lists
    /// wait for those flights before their steps.
    pub const fn left(&self) -> usize {
        self.left
    }

    /// The list, which goes first in the submission's own call to the
    /// queue, behind its sends and in front of its lists.
    pub fn command_list(&self) -> Option<ID3D12CommandList> {
        self.list.command_list()
    }

    /// Notes on its list the value of the submit fence its submission was
    /// given, for its reset.
    pub fn sent_under(&mut self, value: u64) {
        self.list.sent_under(value);
    }

    /// The title copies' destinations, declared written as shaders' writes
    /// are, taken for the submission's plan.
    pub fn take_declared(&mut self) -> Vec<Declared> {
        std::mem::take(&mut self.declared)
    }

    /// The title copies done on the card, by the destination copy's serial,
    /// with the title range each writes.
    pub fn copied(&self) -> &[Through] {
        &self.copied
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

/// A step of the submission, by its side and its place among the side's
/// steps, as the plan sees it.
#[derive(Debug, Clone, Copy)]
struct Seen {
    /// The side, by index.
    side: usize,
    /// The step's place among the side's steps.
    step: usize,
    /// A fill's piece, by processor address; 0 for anything else.
    into: usize,
}

/// Where a step done on the card puts the bytes it reads.
#[derive(Debug)]
enum To {
    /// A title copy's destination: its copy and title address.
    Copy(Arc<Copy>, u64),
    /// A fill's table slots.
    Slots,
}

/// A step done on the card: what it is, its bytes, the room its place
/// takes, its level, its place in the buffer and where it puts the bytes.
#[derive(Debug)]
struct Op {
    /// The step.
    seen: Seen,
    /// The bytes.
    length: u64,
    /// The bytes its place takes in the buffer: a fill's whole piece, whose
    /// slots' views reach past the bytes the title's views read.
    room: u64,
    /// Its level.
    level: u32,
    /// Its place among the buffer's places.
    place: usize,
    /// Where it puts the bytes.
    to: To,
}

/// A copy steps on the card read or write: the copy, the side of the
/// first step reaching it, and the title memory they reach of it, from the
/// lowest address to the highest end, which that side asks to be brought
/// up.
#[derive(Debug)]
struct Read {
    /// The copy.
    copy: Arc<Copy>,
    /// The side, by index.
    side: usize,
    /// The lowest title address reached.
    from: u64,
    /// The highest end reached.
    to: u64,
}

/// A range of the buffer shaders bind of a copy steps read, of a level,
/// and where it goes in the buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Place {
    /// The copy, by its place among those read.
    copy: usize,
    /// The title address.
    from: u64,
    /// The bytes.
    length: u64,
    /// The level.
    level: u32,
    /// Its offset in the buffer.
    at: u64,
}

/// One copy into the buffer: of the buffer shaders bind of copy `copy`,
/// title memory `[from, from + length)` to offset `at`, at level `level`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Span {
    /// The copy, by its place among those read.
    copy: usize,
    /// The title address.
    from: u64,
    /// The bytes.
    length: u64,
    /// The level.
    level: u32,
    /// Its offset in the buffer.
    at: u64,
}

/// Lays `places` out in the buffer, setting their offsets: the places of
/// one copy and level in address order, one copy into the buffer for each
/// run of them on 256 bytes whose gaps are at most `gap` bytes, each as far
/// from its run's start as its address is, every run starting on 256
/// bytes, so a place on 256 bytes in title memory is on 256 bytes in the
/// buffer, as a constant view asks; a place off 256 bytes is a run of its
/// own. The runs and the bytes they take.
fn lay_out(places: &mut [Place], gap: u64) -> (Vec<Span>, u64) {
    let mut order: Vec<usize> = (0..places.len()).collect();
    order.sort_unstable_by_key(|&index| {
        let place = places[index];
        (place.copy, place.level, place.from)
    });
    let mut spans: Vec<Span> = Vec::new();
    let mut open = false;
    let mut end = 0;
    for index in order {
        let place = places[index];
        let aligned = place.from.is_multiple_of(256);
        let joined = spans.last_mut().filter(|span| {
            open && aligned
                && span.copy == place.copy
                && span.level == place.level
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
            level: place.level,
            at,
        });
        end = at + place.length;
        open = aligned;
    }
    (spans, end)
}

/// A piece of title memory a step reads: the copy holding it, and its
/// first byte and its end.
type Piece = (Arc<Copy>, u64, u64);

/// A step taken piece by piece: its place among the ops, its first title
/// address, and each piece, by its copy's place among those read, with
/// its first byte and its end.
type Pieced = (usize, u64, Vec<(usize, u64, u64)>);

/// Where a title copy done on the card puts its `length` bytes, at title
/// address `to`, for side `side`: the copy holding them that `holders`
/// gives, reached and noted as written on the card, the pages it reaches
/// checked against `readable`.
///
/// # Errors
///
/// Why it cannot be done on the card: no one copy holds its bytes,
/// another copy of them is brought up by the submission, or not all of
/// them can be reached.
fn destination(
    holders: &mut Holders<'_>,
    sides: &[Side],
    (to, length, side): (u64, u64, usize),
    readable: &mut HashSet<u64>,
) -> Result<To, &'static str> {
    let end = to + length;
    let target = holders.holder((to, end))?;
    if brought_up_elsewhere(sides, &target, (to, end)) {
        return Err("another copy of what a title copy on the card writes is brought up");
    }
    if !all_readable(to, end, readable) {
        return Err("not all of what a title copy on the card writes can be reached");
    }
    holders.reached(Arc::clone(&target), side, (to, end));
    holders.own.push((Arc::clone(&target), to, end));
    Ok(To::Copy(target, to))
}

/// The copy a step reading `length` bytes of title memory from `from`
/// for side `side` takes them from, by its place among those `holders`
/// reached: the first of the copies holding its pieces, each reached, the
/// step noted in `pieced` as op `op` when it takes several.
///
/// # Errors
///
/// Why no copies hold its bytes, as [`Holders::pieces`] says.
fn source_of(
    host: &Host,
    holders: &mut Holders<'_>,
    (from, length, side): (u64, u64, usize),
    (op, pieced): (usize, &mut Vec<Pieced>),
) -> Result<usize, &'static str> {
    let found = holders.pieces(host, (from, from + length))?;
    let reached: Vec<(usize, u64, u64)> = found
        .into_iter()
        .map(|(copy, low, high)| (holders.reached(copy, side, (low, high)), low, high))
        .collect();
    let source = reached.first().map_or(0, |&(copy, ..)| copy);
    if reached.len() > 1 {
        pieced.push((op, from, reached));
    }
    Ok(source)
}

/// Lays out in the buffer, past `end`, the bytes of each step `pieced`
/// gives: a place of its own on 256 bytes for the step among `places`,
/// which its op of `ops` takes, and a copy into it of each piece from its
/// copy among `spans`, as far into the place as the piece lies into the
/// step's bytes; `end` moved past them.
fn place_pieced(
    pieced: Vec<Pieced>,
    ops: &mut [Op],
    places: &mut Vec<Place>,
    (spans, end): (&mut Vec<Span>, &mut u64),
) {
    for (op, from, pieces) in pieced {
        let Some(op) = ops.get_mut(op) else {
            continue;
        };
        let at = end.next_multiple_of(256);
        *end = at + op.length;
        places.push(Place {
            copy: pieces.first().map_or(0, |&(copy, ..)| copy),
            from,
            length: op.length,
            level: op.level,
            at,
        });
        op.place = places.len() - 1;
        spans.extend(pieces.into_iter().map(|(copy, low, high)| Span {
            copy,
            from: low,
            length: high - low,
            level: op.level,
            at: at + (low - from),
        }));
    }
}

/// Why a submission is refused when a part of it of `kind` that the plan
/// does not see reaches what flights write: none for the steps it sees.
const fn reached_why(kind: Reached) -> Option<&'static str> {
    match kind {
        Reached::Snapshot => Some("a snapshot reads what flights write"),
        Reached::Upload => Some("a texture uploaded reads what flights write"),
        Reached::Copy | Reached::Placed | Reached::Fill | Reached::Expand => None,
    }
}

/// Does on the card what keeps the submission of `sides`, run in `order`,
/// waiting for the flights, `reach` what it reaches in title memory, when
/// all of it can be: its list recorded, the slots of its fills pointed at
/// the list's buffer, its fills and title copies left by the processor and
/// the refreshes of the copies they reach asked of the sides. With its
/// read waits left to its lists, `late`, and steps taken group by group, a
/// submission the plan would refuse whole has the groups that can go done
/// so and the rest left to the processor, the steps left told by the
/// result. None when steps are not done on the card, nothing waits, or the
/// submission is refused, counted with why.
pub fn take(
    host: &Host,
    sides: &mut [Side],
    order: &[usize],
    reach: &[(Reached, (u64, u64))],
    late: bool,
) -> Option<Done> {
    let stage = stage();
    if stage == 0 {
        return None;
    }
    if !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
    let writers = super::flights::writers();
    LAST_UNHELD.with(|last| last.borrow_mut().take());
    let refused = reach
        .iter()
        .filter(|&&(_, (from, to))| writers.touches(from, to))
        .find_map(|&(kind, _)| reached_why(kind));
    let taken = match refused {
        Some(why) => Err(why),
        None => take_steps(
            host,
            (sides, order),
            reach,
            &writers,
            (stage >= 2, late && each(), ordered()),
        ),
    };
    match taken {
        Ok(done) => {
            if let Some(left) = done.as_ref().map(Done::left).filter(|&left| left > 0) {
                COUNTS[6].fetch_add(1, Ordering::Relaxed);
                COUNTS[7].fetch_add(left as u64, Ordering::Relaxed);
            }
            done
        }
        Err(why) => {
            COUNTS[5].fetch_add(1, Ordering::Relaxed);
            refusal_told(why);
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

/// Where the buffer's bytes end with the room each of `ops` takes from its
/// place among `places`, past `end`, the end of the bytes copied in.
fn room_end(ops: &[Op], places: &[Place], end: u64) -> u64 {
    ops.iter()
        .filter_map(|op| places.get(op.place).map(|place| place.at + op.room))
        .fold(end, u64::max)
}

/// The bytes the step `seen` of `sides` takes in a buffer: a fill's whole
/// piece; 0 for any other step, which takes its bytes alone.
fn room_of(sides: &[Side], seen: Seen) -> u64 {
    sides
        .get(seen.side)
        .and_then(|side| side.host.steps().get(seen.step))
        .map_or(0, |step| match step {
            Step::Fill { length, .. } => *length,
            _ => 0,
        })
}

/// Whether table fills are planned by the bytes the title's views read,
/// with `RAVANA_FILL_TRUE_SIZE=1`: a piece's bytes past those, there for
/// the PC's 256, are left out of what the plan reads and of the copy into
/// the steps' buffer, so a fill behind a title copy at its place that
/// writes all the title's view reads goes to the card from the copy's
/// source.
pub fn true_size() -> bool {
    #[cfg(test)]
    if let Some(forced) = TRUE_SIZE_FORCED.get() {
        return forced;
    }
    TRUE_SIZE.on()
}

/// Makes this thread's tests plan fills by the bytes their views read or
/// not as `forced` says; none to follow the switch again.
#[cfg(test)]
pub fn force_true_size(forced: Option<bool>) {
    TRUE_SIZE_FORCED.set(forced);
}

/// Whether title memory `[from, to)` holds bytes only the card has: a
/// buffer taken as the card's holds some of it, or it lies in the alias
/// pool while the pool is the card's; title memory there has none of the
/// card's writes.
pub fn card_only(from: u64, to: u64) -> bool {
    let length = to.saturating_sub(from);
    crate::memory::taken::meets(from, length)
        || (crate::memory::owned::wanted() && crate::memory::owned::in_pool(from, length))
}

/// The steps of `sides`, run in `order`, as items the plan chooses from,
/// each with which step it is, `writers` what flights write: a title copy
/// done at its place in a list is never one they stop, and a step that
/// reads or writes bytes only the card has, [`card_only`], is asked to go
/// on the card whatever they write. A fill copied on the card in front of
/// its list, behind what wrote its bytes, is none: the steps on the card
/// go in front of the submission, before the writes it is copied behind.
fn items_of(sides: &[Side], order: &[usize], writers: &Writers) -> (Vec<Item>, Vec<Seen>) {
    let mut items = Vec::new();
    let mut seen = Vec::new();
    for &index in order {
        let Some(held) = sides.get(index) else {
            continue;
        };
        for (step, at) in held.host.steps().iter().zip(0..) {
            let (kind, read, write, into) = match step {
                Step::Fill { into, .. } if held.host.copied_behind(*into) => continue,
                Step::Copy { to, from, length } => (
                    plan::Kind::TitleCopy,
                    (*from, from + length),
                    (*to, to + length),
                    0,
                ),
                Step::Fill { from, into, length } => {
                    let kind = if held.host.slots_of(*into).is_some() {
                        plan::Kind::SlotFill
                    } else {
                        plan::Kind::SharedFill
                    };
                    let read = held.host.fill_read(*into, *length);
                    (kind, (*from, from + read), (0, 0), *into)
                }
                Step::Expand(expansion) => {
                    let bytes = (expansion.rectangles * 3 * expansion.stride) as u64;
                    (
                        plan::Kind::Expansion,
                        (expansion.from, expansion.from + bytes),
                        (0, 0),
                        0,
                    )
                }
                Step::Placed(placed) => (
                    plan::Kind::CopyInList,
                    (placed.from, placed.from + placed.length),
                    (placed.to, placed.to + placed.length),
                    0,
                ),
                Step::Refresh { .. } => continue,
            };
            let asked = kind != plan::Kind::CopyInList
                && (writers.touches(read.0, read.1)
                    || writers.touches(write.0, write.1)
                    || card_only(read.0, read.1)
                    || card_only(write.0, write.1));
            items.push(Item {
                kind,
                read,
                write,
                asked,
            });
            seen.push(Seen {
                side: index,
                step: at,
                into,
            });
        }
    }
    (items, seen)
}

/// [`take`] for the steps of `sides` run in `order` that `writers` may
/// stop, chosen as [`choose_steps`] says.
fn take_steps(
    host: &Host,
    (sides, order): (&mut [Side], &[usize]),
    reach: &[(Reached, (u64, u64))],
    writers: &Writers,
    rules: (bool, bool, bool),
) -> Result<Option<Done>, &'static str> {
    let (mut items, seen) = items_of(sides, order, writers);
    let (chosen, left) = choose_steps(&mut items, &seen, writers, rules)?;
    if chosen.is_empty() {
        return Ok(None);
    }
    let unique: HashSet<usize> = order.iter().copied().collect();
    if unique.len() != order.len() {
        return Err("a list named twice in the submission");
    }
    let mut holders = Holders::new(writers);
    let mut ops: Vec<Op> = Vec::with_capacity(chosen.len());
    let mut places: Vec<Place> = Vec::new();
    let mut pieced: Vec<Pieced> = Vec::new();
    let mut readable = HashSet::new();
    for &(index, level) in &chosen {
        let item = items[index];
        let (from, length) = (item.read.0, item.read.1 - item.read.0);
        let to = match item.kind {
            plan::Kind::TitleCopy => Some(item.write.0),
            plan::Kind::SlotFill => None,
            plan::Kind::SharedFill | plan::Kind::Expansion | plan::Kind::CopyInList => continue,
        };
        if length == 0 {
            return Err("nothing to read");
        }
        if !all_readable(from, from + length, &mut readable) {
            return Err("not all of what a step on the card reads can be read");
        }
        let source = source_of(
            host,
            &mut holders,
            (from, length, seen[index].side),
            (ops.len(), &mut pieced),
        )?;
        let to = match to {
            Some(to) => destination(
                &mut holders,
                sides,
                (to, length, seen[index].side),
                &mut readable,
            )?,
            None => To::Slots,
        };
        let place = if pieced.last().is_some_and(|&(op, ..)| op == ops.len()) {
            usize::MAX
        } else {
            places.push(Place {
                copy: source,
                from,
                length,
                level,
                at: 0,
            });
            places.len() - 1
        };
        ops.push(Op {
            seen: seen[index],
            length,
            room: room_of(sides, seen[index]).max(length),
            level,
            place,
            to,
        });
    }
    if late_reads_written(reach, &ops) {
        return Err("a texture uploaded or a snapshot reads what a title copy on the card writes");
    }
    let (mut spans, mut end) = lay_out(&mut places, JOIN);
    place_pieced(pieced, &mut ops, &mut places, (&mut spans, &mut end));
    let end = room_end(&ops, &places, end);
    if end > BETWEEN {
        return Err("more than a submission's buffer holds");
    }
    let between = buffer(host).ok_or("no buffer for the steps")?;
    let reads = holders.reads;
    let list = record(host, &between, (&spans, &reads), (&ops, &places))
        .ok_or("no PC list for the steps")?;
    point_slots(host, sides, (&ops, &places), &between);
    for op in &ops {
        if matches!(op.to, To::Copy(..))
            && let Some(side) = sides.get_mut(op.seen.side)
        {
            side.host.copy_on_card(op.seen.step);
        }
    }
    for read in &reads {
        if let Some(side) = sides.get_mut(read.side) {
            side.host
                .refresh(&read.copy, read.from, read.to - read.from);
        }
    }
    let (declared, copied) = destinations(&ops);
    count(&ops, &spans);
    Ok(Some(Done {
        list,
        between,
        declared,
        copied,
        left,
    }))
}

/// The title copies of `ops`' destinations, declared written as shaders'
/// writes are, and by the destination copy's serial with each title range.
fn destinations(ops: &[Op]) -> (Vec<Declared>, Vec<Through>) {
    let mut declared = Vec::new();
    let mut copied = Vec::new();
    for op in ops {
        if let To::Copy(target, to) = &op.to {
            declared.extend(crate::memory::back::declared(target, *to, op.length));
            copied.push((target.serial(), (*to, to + op.length)));
        }
    }
    (declared, copied)
}

/// Counts what `ops` and `spans` did on the card for the line.
fn count(ops: &[Op], spans: &[Span]) {
    let copies = ops
        .iter()
        .filter(|op| matches!(op.to, To::Copy(..)))
        .count() as u64;
    COUNTS[0].fetch_add(ops.len() as u64 - copies, Ordering::Relaxed);
    COUNTS[1].fetch_add(copies, Ordering::Relaxed);
    COUNTS[2].fetch_add(ops.iter().map(|op| op.length).sum(), Ordering::Relaxed);
    COUNTS[3].fetch_add(spans.len() as u64, Ordering::Relaxed);
    COUNTS[4].fetch_add(1, Ordering::Relaxed);
}

/// Whether a texture upload or a snapshot of `reach`, which read title
/// memory after every step, reads what a title copy of `ops` writes.
fn late_reads_written(reach: &[(Reached, (u64, u64))], ops: &[Op]) -> bool {
    let written: Vec<(u64, u64)> = ops
        .iter()
        .filter_map(|op| match &op.to {
            To::Copy(_, to) => Some((*to, to + op.length)),
            To::Slots => None,
        })
        .collect();
    !written.is_empty()
        && reach
            .iter()
            .filter(|(kind, _)| matches!(kind, Reached::Upload | Reached::Snapshot))
            .any(|&(_, (from, to))| written.iter().any(|&(low, high)| low < to && from < high))
}

/// Whether a refresh of `sides` brings up a copy other than `target` over
/// title memory `[from, to)`, which would take the title's bytes there
/// before the copy on the card has put its own.
fn brought_up_elsewhere(sides: &[Side], target: &Arc<Copy>, (from, to): (u64, u64)) -> bool {
    sides
        .iter()
        .flat_map(|side| side.host.steps())
        .any(|step| match step {
            Step::Refresh {
                copy,
                from: low,
                to: high,
            } => !Arc::ptr_eq(copy, target) && *low < to && from < *high,
            _ => false,
        })
}

/// What holds the bytes steps on the card reach: the flights' writes, the
/// title copies on the card planned so far, and the copies reached.
struct Holders<'a> {
    /// What the flights write.
    flights: &'a Writers,
    /// The destinations of the title copies on the card planned so far,
    /// each with its copy.
    own: Vec<(Arc<Copy>, u64, u64)>,
    /// The copies reached.
    reads: Vec<Read>,
}

/// The second, by the room's clock, a refused step on the card was last
/// told.
static REFUSAL_TOLD: AtomicU64 = AtomicU64::new(0);

/// A range no copy holds, as the planning thread last met it: the range,
/// whose copy it was, and the copy that came nearest, said as text.
type Unheld = ((u64, u64), &'static str, String);

thread_local! {
    /// The last range no copy holds that planning met on this thread.
    static LAST_UNHELD: std::cell::RefCell<Option<Unheld>> = const { std::cell::RefCell::new(None) };
}

/// The refusal for title memory `(from, to)`, which no copy holds whole.
/// The range, `whose` copy it was and `nearest`, the copy that came
/// nearest, are kept for the planning thread, so a refusal that stands can
/// be told.
fn unheld((from, to): (u64, u64), nearest: Option<&Copy>, whose: &'static str) -> &'static str {
    let copy = nearest.map_or_else(
        || String::from("none"),
        |copy| {
            let (start, length) = copy.range();
            let kind = if copy.is_window() {
                "a window"
            } else {
                "a buffer object's copy"
            };
            format!("copy {}, {kind} of {start:#x}+{length:#x}", copy.serial())
        },
    );
    LAST_UNHELD.with(|last| *last.borrow_mut() = Some(((from, to), whose, copy)));
    "no copy holds all of it"
}

/// Tells a submission's refused steps on the card, `why`, at most once a
/// second, with the last range no copy held on this thread when that is
/// why.
fn refusal_told(why: &'static str) {
    let unheld = LAST_UNHELD.with(|last| last.borrow_mut().take());
    let second = crate::resource::room::now_ms() / 1000;
    if REFUSAL_TOLD.swap(second, Ordering::Relaxed) == second {
        return;
    }
    match unheld.filter(|_| why == "no copy holds all of it") {
        Some(((from, to), whose, nearest)) => {
            tracing::info!(target: "d3d12", from = format_args!("{from:#x}"), to = format_args!("{to:#x}"), whose, nearest = %nearest, "a step on the card refused, one a second: no copy holds all of what it reaches");
        }
        None => {
            tracing::info!(target: "d3d12", why, "a step on the card refused, one a second");
        }
    }
}

impl<'a> Holders<'a> {
    /// Nothing reached yet, `flights` what the flights write.
    const fn new(flights: &'a Writers) -> Self {
        Self {
            flights,
            own: Vec::new(),
            reads: Vec::new(),
        }
    }

    /// The copy whose buffer shaders bind holds title memory `[from, to)`
    /// once the flights and the copies on the card before have run: the
    /// one they write it through, as the spec's holder takes it, else one
    /// reached, else the one found for it, its card side or its PC buffer.
    ///
    /// # Errors
    ///
    /// Why none does: two copies write it, a value behind a flight does,
    /// or no copy holds all of it.
    fn holder(&self, (from, to): (u64, u64)) -> Result<Arc<Copy>, &'static str> {
        let through = self.flights.holder(from, to)?;
        let holds = |copy: &Copy| {
            let (start, length) = copy.range();
            start <= from && to <= start + length
        };
        let mut mine = self
            .own
            .iter()
            .filter(|(_, low, high)| *low < to && from < *high)
            .map(|(copy, ..)| copy);
        if let Some(first) = mine.next() {
            if mine.any(|other| !Arc::ptr_eq(other, first)) {
                return Err("title copies on the card write it through two copies");
            }
            if through.is_some_and(|serial| serial != first.serial()) {
                return Err("flights and a title copy on the card write it through two copies");
            }
            return holds(first).then(|| Arc::clone(first)).ok_or_else(|| {
                unheld(
                    (from, to),
                    Some(first),
                    "a title copy on the card writes it",
                )
            });
        }
        if let Some(serial) = through {
            let copy = self
                .flights
                .copy(serial)
                .ok_or("the copy the flights write it through is not known")?;
            return holds(copy)
                .then(|| Arc::clone(copy))
                .ok_or_else(|| unheld((from, to), Some(copy), "the flights write it"));
        }
        let found = self
            .reads
            .iter()
            .map(|read| &read.copy)
            .find(|copy| holds(copy))
            .cloned()
            .or_else(|| crate::memory::table::existing(from, to - from));
        match found {
            Some(copy) if holds(&copy) => Ok(copy),
            other => Err(unheld(
                (from, to),
                other.as_deref(),
                "the copy found for it",
            )),
        }
    }

    /// The copies holding title memory `[from, to)` once the flights and
    /// the copies on the card before have run, piece by piece where no one
    /// copy holds it all, as `host`'s copies stand: the one copy
    /// [`Holders::holder`] gives for all of it, else each run the flights
    /// write through the copy they write it through and each run between
    /// through a copy holding it, made where none is, as nothing writes
    /// those bytes but the title. A fill over neighbouring buffer objects,
    /// some of which the flights write, is so taken on the card piece by
    /// piece, where it waited for the flights.
    ///
    /// # Errors
    ///
    /// Why none do: a value behind a flight is written there, the flights
    /// write a byte through two copies, a title copy on the card reaches
    /// it, or no copy holds a piece.
    fn pieces(&self, host: &Host, (from, to): (u64, u64)) -> Result<Vec<Piece>, &'static str> {
        let refused = match self.holder((from, to)) {
            Ok(copy) => return Ok(vec![(copy, from, to)]),
            Err(why) => why,
        };
        let piecewise = refused == "no copy holds all of it"
            || refused == "flights write it through two copies";
        if !piecewise
            || self
                .own
                .iter()
                .any(|(_, low, high)| *low < to && from < *high)
        {
            return Err(refused);
        }
        let holds = |copy: &Copy, low: u64, high: u64| {
            let (start, length) = copy.range();
            start <= low && high <= start + length
        };
        let between = |low: u64, high: u64| {
            crate::memory::table::find(host, low, high - low)
                .filter(|copy| holds(copy, low, high))
                .ok_or_else(|| unheld((low, high), None, "a piece between the flights' runs"))
        };
        let mut pieces = Vec::new();
        let mut at = from;
        for (serial, low, high) in self.flights.runs(from, to)? {
            if at < low {
                pieces.push((between(at, low)?, at, low));
            }
            let copy = self
                .flights
                .copy(serial)
                .ok_or("the copy the flights write it through is not known")?;
            if !holds(copy, low, high) {
                return Err(unheld(
                    (low, high),
                    Some(copy),
                    "the flights write the piece",
                ));
            }
            pieces.push((Arc::clone(copy), low, high));
            at = high;
        }
        if at < to {
            pieces.push((between(at, to)?, at, to));
        }
        PIECEWISE.fetch_add(1, Ordering::Relaxed);
        Ok(pieces)
    }

    /// Notes `copy` reached over `[from, to)` by a step of `side`, its range
    /// grown to take it in: its place among those reached.
    fn reached(&mut self, copy: Arc<Copy>, side: usize, (from, to): (u64, u64)) -> usize {
        if let Some(index) = self
            .reads
            .iter()
            .position(|read| Arc::ptr_eq(&read.copy, &copy))
        {
            let read = &mut self.reads[index];
            (read.from, read.to) = (read.from.min(from), read.to.max(to));
            return index;
        }
        self.reads.push(Read {
            copy,
            side,
            from,
            to,
        });
        self.reads.len() - 1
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

/// A buffer for a submission's steps: one kept, or made.
fn buffer(host: &Host) -> Option<Buffer> {
    let kept = POOL.lock().unwrap_or_else(PoisonError::into_inner).pop();
    kept.or_else(|| factory::make(host, Kind::Unordered, BETWEEN))
}

/// The states the buffers a list of steps touches are in, each with the
/// buffer, none for one not touched yet, which takes its first state as it
/// is used.
#[derive(Debug, Default)]
struct States(Vec<(windows::Win32::Graphics::Direct3D12::ID3D12Resource, u32)>);

impl States {
    /// Moves `resource` to `state` in `list` when it is in another one
    /// already, noting it there.
    fn to(
        &mut self,
        list: &ID3D12GraphicsCommandList,
        resource: &windows::Win32::Graphics::Direct3D12::ID3D12Resource,
        state: u32,
    ) {
        match self
            .0
            .iter_mut()
            .find(|(known, _)| known.as_raw() == resource.as_raw())
        {
            Some((_, now)) if *now != state => {
                crate::resource::copies::transition(list, resource, *now, state);
                *now = state;
            }
            Some(_) => {}
            None => self.0.push((resource.clone(), state)),
        }
    }

    /// Moves every buffer touched back to the common state at the end of
    /// `list`: the lists it goes in front of, in the same call to the
    /// queue, then take each in whatever state they use it in, where a
    /// buffer promoted on its first use would keep that state to the end
    /// of the call and a shader reading what a copy wrote would find it a
    /// copy's destination still.
    fn to_common(&self, list: &ID3D12GraphicsCommandList) {
        for (resource, state) in &self.0 {
            if *state != COMMON {
                crate::resource::copies::transition(list, resource, *state, COMMON);
            }
        }
    }
}

/// The list doing `ops` level by level behind every unordered write
/// before it: of each level, `spans` of the buffers shaders bind of
/// `reads` copied into `between` first, then each title copy's bytes, at
/// its place of `places`, copied on into that buffer of its destination;
/// closed, or none when no list could be had or it was refused.
fn record(
    host: &Host,
    between: &Buffer,
    (spans, reads): (&[Span], &[Read]),
    (ops, places): (&[Op], &[Place]),
) -> Option<HostList> {
    let mut list = HostList::fresh(host).ok()?;
    list.time_work(host, crate::output::card_times::Program::Own("card steps"));
    let commands = list.list();
    unsafe { commands.ResourceBarrier(&[crate::draw::clamp::all_written()]) };
    let mut states = States::default();
    let levels = ops.iter().map(|op| op.level).max().unwrap_or(0);
    for level in 0..=levels {
        states.to(commands, &between.resource, COPY_DEST);
        for span in spans.iter().filter(|span| span.level == level) {
            let copy = &reads.get(span.copy)?.copy;
            let source = copy.shader_buffer();
            states.to(commands, &source.resource, COPY_SOURCE);
            let offset = source.at + span.from - copy.range().0;
            unsafe {
                commands.CopyBufferRegion(
                    &between.resource,
                    span.at,
                    &source.resource,
                    offset,
                    span.length,
                );
            }
        }
        states.to(commands, &between.resource, COPY_SOURCE);
        for op in ops.iter().filter(|op| op.level == level) {
            let To::Copy(target, to) = &op.to else {
                continue;
            };
            let destination = target.shader_buffer();
            states.to(commands, &destination.resource, COPY_DEST);
            let at = places.get(op.place)?.at;
            let offset = destination.at + to - target.range().0;
            unsafe {
                commands.CopyBufferRegion(
                    &destination.resource,
                    offset,
                    &between.resource,
                    at,
                    op.length,
                );
            }
        }
    }
    states.to_common(commands);
    if list.close().is_err() {
        list.recycle();
        return None;
    }
    Some(list)
}

/// Points the slots of each fill of `ops`, laid out at `places`, at its
/// bytes in `between`, and notes its fill done on the card, which its
/// side's processor leaves; for a submission sent apart the views are
/// collected for the sender to write, `RAVANA_OFF_LINE`.
fn point_slots(
    host: &Host,
    sides: &mut [Side],
    (ops, places): (&[Op], &[Place]),
    between: &Buffer,
) {
    let device = host.device();
    #[cfg(test)]
    let mut pointed = Vec::new();
    for op in ops.iter().filter(|op| matches!(op.to, To::Slots)) {
        let Some(at) = places.get(op.place).map(|place| place.at) else {
            continue;
        };
        let Some(side) = sides.get_mut(op.seen.side) else {
            continue;
        };
        let host_list = &mut side.host;
        for &(slot, size) in host_list.slots_of(op.seen.into).unwrap_or_default() {
            #[cfg(test)]
            pointed.push((slot, at, size));
            if super::send::collect_view(slot, between.gpu + at, size) {
                continue;
            }
            let description = D3D12_CONSTANT_BUFFER_VIEW_DESC {
                BufferLocation: between.gpu + at,
                SizeInBytes: size,
            };
            let handle = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: slot };
            unsafe { device.CreateConstantBufferView(Some(&raw const description), handle) };
        }
        host_list.fill_on_card(op.seen.into);
    }
    #[cfg(test)]
    LAST.set(Some((between.clone(), pointed)));
}

/// The items of `items` that go to the card and the steps flights stop left
/// to the processor, title copies among them with `with_copies`, group by
/// group when `each`; with `ordered`, a title copy at its place in the way
/// only of what stands behind it and the fills behind it that read only
/// what it writes moved to read its source, `writers` what flights write.
/// A refusal for a copy at its place in the way is noted now and then with
/// the item that met it, `seen` telling which steps they are.
///
/// # Errors
///
/// Why the submission is refused.
fn choose_steps(
    items: &mut [Item],
    seen: &[Seen],
    writers: &Writers,
    (with_copies, each, ordered): (bool, bool, bool),
) -> Result<(plan::Chosen, usize), &'static str> {
    if ordered {
        let flights = |(from, to): (u64, u64)| writers.touches(from, to);
        let moved = plan::read_behind_copies(items, flights);
        if moved > 0 {
            COUNTS[8].fetch_add(moved as u64, Ordering::Relaxed);
            if plan::reads_behind_copy(items, flights) {
                return Err(
                    "a step left to the processor reads what a title copy at its place writes, flights writing its bytes",
                );
            }
        }
    }
    plan::choose_by(items, (with_copies, ordered), each).map_err(|refused| {
        if let Some(clash) = refused.clash {
            note_clash(items, seen, clash);
        }
        refused.why
    })
}

/// Notes, the first sixteen times and every 256th after, the title copy at
/// its place in a list and the item going to the card that met it, their
/// places among `items` in `clash`, `seen` telling which list and step each
/// is.
fn note_clash(items: &[Item], seen: &[Seen], (copy, item): (usize, usize)) {
    let count = CLASHES.fetch_add(1, Ordering::Relaxed);
    if count >= 16 && !count.is_multiple_of(256) {
        return;
    }
    let (Some(copied), Some(met), Some(at_copy), Some(at_item)) = (
        items.get(copy),
        items.get(item),
        seen.get(copy),
        seen.get(item),
    ) else {
        return;
    };
    let span = |range: (u64, u64)| format!("{:#x}..{:#x}", range.0, range.1);
    tracing::info!(target: "host", count = count + 1, copy_list = at_copy.side, copy_step = at_copy.step, copy_reads = %span(copied.read), copy_writes = %span(copied.write), item = ?met.kind, item_list = at_item.side, item_step = at_item.step, item_reads = %span(met.read), item_writes = %span(met.write), "a title copy at its place in a list in the way of a step on the card");
}

/// Says each meter second what was done on the card, the submissions done
/// so in part with the steps they left to their lists, the fills moved to
/// read through copies at their place, and why submissions were refused, a
/// frame of `frames`.
fn speak(frames: u64, _long: bool) {
    let [
        fills,
        copies,
        bytes,
        spans,
        done,
        refused,
        partial,
        left,
        through,
    ] = COUNTS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    let reasons = std::mem::take(&mut *REFUSALS.lock().unwrap_or_else(PoisonError::into_inner));
    let pieced = PIECEWISE.swap(0, Ordering::Relaxed);
    if done + refused == 0 {
        return;
    }
    let per = |count: u64| format!("{:.2}", per_frame(count, frames));
    let reasons = reasons
        .iter()
        .map(|&(why, count)| format!("{} {why}", per(count)))
        .collect::<Vec<String>>()
        .join("; ");
    tracing::info!(target: "host", fills = per(fills), title_copies = per(copies), kib = format!("{:.1}", per_frame(bytes, frames) / 1024.0), buffer_copies = per(spans), submissions = per(done), in_part = per(partial), left_to_lists = per(left), through_copies = per(through), refused = per(refused), piecewise = per(pieced), reasons, "steps done on the card per frame (RAVANA_CARD_STEPS)");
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
