//! What the heap passes keep for each title view heap, spec 05 3.13 steps
//! 1 and 2, 3.16 and 3.17, and spec 06 3.20's texture pass at its
//! plainest. Each slot made, as the title writes it or a draw or pass
//! makes it, changes the pick backlog: a slot showing a texture is queued
//! for the pass, any other taken out; tables' reads stamp their slots and
//! take them out, as their draws bring their textures up to date, and the
//! texture slots a table made afresh reads are made in place as the pass
//! would, for programs that pick them by index. The texture pass takes the
//! due slots in the backlog's order and makes each for a draw, its
//! texture's copy made and an upload asked of the list, decided at
//! submission, the slot keeping what it showed until the copy is on the
//! card, within its time and bytes; it looks again at
//! 4, 12, 40, 120 and 400 frames for memory the title fills later, and is
//! done after the last look. Only textures the title fills itself are
//! queued, a texture the card writes found nothing to bring up to date;
//! `RAVANA_QUEUE_HOST_TEXTURES=1` queues those too. The slots showing buffer views are
//! kept too, for the heap buffer pass a shader picking buffers by index
//! asks for once a frame: it looks at a sixteenth of them in turn, and at
//! those made since, for the copy of title memory each reads, and asks
//! the list for every range it knows, joined by copy, to be brought up to
//! date; `RAVANA_HEAP_SPREAD=0` looks at all of them every time, and
//! `RAVANA_BUFFER_KEEP=1` keeps a slot's range while what it rests on
//! stands; with `RAVANA_PASS_QUIET`, on unless 0, a slot reading a fed
//! copy keeps only what asking a list for it does, and with
//! `RAVANA_QUIET_SLOTS`, on unless 0, a slot made over such a copy is not
//! named to the pass while it holds nothing the slot asks, `quiet`. With
//! `RAVANA_PASS_EVENTS`, on unless 0, it looks only at the
//! slots something named since its last pass: the title wrote them, or
//! the memory table's answers moved over the memory their views read, a
//! buffer object made or released among them; at all of them at the
//! first pass, and at a sixteenth in turn when the moves since are not all
//! known, a move everywhere among them; a sixteenth in turn beside them
//! only with `RAVANA_PASS_EVENTS_CHECK=1`, counting a change it finds
//! that no event named. A
//! placed texture view the title writes notes where its texture lies, and
//! the views of other textures it makes stale, as the footprints' rule
//! says, are taken out of the backlog and handed back for the PC heap to
//! make null. Ahead of its due slots the texture pass takes the memory
//! notices into the backlog, spec 05 3.19, and a placed texture whose
//! memory is away keeps what it shows until its wait has passed, spec 05
//! 3.21. While neither the card nor the PC's memory it reads has room for
//! more copies, the pass refreshes only textures that have their copies
//! and holds the other slots back until room comes back, spec 06 3.20;
//! with `RAVANA_SHOWN_ALWAYS=1` it holds back no texture the title shows:
//! their copies are made from the levels
//! that fit 256 KiB, 512 a pass, and grow once there is room, and a cut's
//! burst of due slots takes three times the pass's time and bytes.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Number, Rule};

use self::quiet::Shown;
use super::backlog::{Backlog, Batch, Census, Due, Print, Shadow, Verdict, serve};
use super::footprints::{Footprints, Levels, Rule as Staleness};
use super::stamps::{Stamps, Switches};
use super::{away, notices};
use crate::descriptor::VIEWS;
use crate::descriptor::heap::{DescriptorHeap, Marked, heap_of};
use crate::descriptor::pc::{PcHeap, null_slot, readied_by_list, rebuild_slot, rebuild_slot_with};
use crate::descriptor::record::{self, VIEW_TAG};
use crate::descriptor::standin;
use crate::descriptor::view::TitleView;
use crate::descriptor::write::view_at;
use crate::host::Host;
use crate::list::host::HostList;
use crate::memory::copy::Copy as TitleCopy;
use crate::memory::table::Kept;
use crate::object::Object;
use crate::resource::copies::{
    self, Ask, DEPTH_STENCIL, PcTexture, RENDER_TARGET, UNORDERED, host_flags,
};
use crate::resource::formats::footprint;
use crate::resource::objects::{buffer_memory_at, description_at};
use crate::resource::placed::{description_of, placed_texture};
use crate::resource::tokens;

/// Queues textures the card writes too: `RAVANA_QUEUE_HOST_TEXTURES=1`.
/// The title writes views of its targets and of textures its shaders write
/// into its tables' slots every frame, and each queued again took the
/// backlog's lock and stood among the due slots for a pass that found
/// nothing to bring up to date.
static QUEUE_HOST_TEXTURES: Flag = Flag::new("RAVANA_QUEUE_HOST_TEXTURES", Rule::OnlyIfOne);

/// Whether a bake is running, which takes more due slots.
static BAKING: AtomicBool = AtomicBool::new(false);

/// Whether a slot's write of no placed texture view leaves the footprints'
/// lock alone when the slot may hold none there: `RAVANA_SPANS_QUICK`, on
/// unless 0. Every view the record rounds made went by that one lock of
/// the heap from all their threads, beside the title's own and the texture
/// passes; forgetting a slot that is not there does nothing.
static SPANS_QUICK: Flag = Flag::new("RAVANA_SPANS_QUICK", Rule::OnUnlessZero);

/// Whether a buffer pass in the call spreads its looks of 1,024 slots or
/// more over the helpers free to help, as a pass run as a job does:
/// `RAVANA_PASS_LOOKS_WIDE`, only with 1.
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "tests spread a pass's looks only as each test says"
    )
)]
static LOOKS_WIDE: Flag = Flag::new("RAVANA_PASS_LOOKS_WIDE", Rule::OnlyIfOne);

#[cfg(test)]
thread_local! {
    /// What the tests take [`looks_wide`] to say on their thread.
    pub(crate) static LOOKS_WIDE_TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether a buffer pass in the call spreads its looks,
/// `RAVANA_PASS_LOOKS_WIDE` only with 1; in tests only as the test on the
/// thread says.
fn looks_wide() -> bool {
    #[cfg(test)]
    {
        LOOKS_WIDE_TESTED.get()
    }
    #[cfg(not(test))]
    {
        LOOKS_WIDE.on()
    }
}

/// Spreads the buffer pass's looks over passes: `RAVANA_HEAP_SPREAD`, on
/// unless 0.
static HEAP_SPREAD: Flag = Flag::new("RAVANA_HEAP_SPREAD", Rule::OnUnlessZero);

/// Whether the buffer pass looks only at the slots events named since its
/// last pass: `RAVANA_PASS_EVENTS`, on unless 0; else a sixteenth in turn
/// besides those made.
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "tests look by events unless each test says otherwise"
    )
)]
static PASS_EVENTS: Flag = Flag::new("RAVANA_PASS_EVENTS", Rule::OnUnlessZero);

/// Whether a pass looking by events looks at a sixteenth in turn as well
/// and counts each change it finds there that no event named:
/// `RAVANA_PASS_EVENTS_CHECK`, only with 1.
#[cfg_attr(
    test,
    expect(dead_code, reason = "tests check the events only as each test says")
)]
static PASS_EVENTS_CHECK: Flag = Flag::new("RAVANA_PASS_EVENTS_CHECK", Rule::OnlyIfOne);

#[cfg(test)]
thread_local! {
    /// What the tests take [`by_events`] and [`events_checked`] to say on
    /// their thread: whether the pass looks by events, on unless a test
    /// says, and whether it checks them.
    pub(crate) static EVENTS_TESTED: std::cell::Cell<(bool, bool)> =
        const { std::cell::Cell::new((true, false)) };
}

/// Whether the buffer pass looks by events, `RAVANA_PASS_EVENTS` on unless
/// 0; in tests as the test on the thread says.
fn by_events() -> bool {
    #[cfg(test)]
    {
        EVENTS_TESTED.get().0
    }
    #[cfg(not(test))]
    {
        PASS_EVENTS.on()
    }
}

/// Whether a pass looking by events checks them with a sixteenth in turn,
/// `RAVANA_PASS_EVENTS_CHECK=1`; in tests as the test on the thread says.
fn events_checked() -> bool {
    #[cfg(test)]
    {
        EVENTS_TESTED.get().1
    }
    #[cfg(not(test))]
    {
        PASS_EVENTS_CHECK.on()
    }
}

/// The parts the buffer slots are looked at in, one a pass.
const SPREAD_PARTS: u32 = 16;

const _: () = assert!(64 % SPREAD_PARTS == 0);

/// The places in a word of slot bits of the slots in part `part`, those
/// whose number leaves `part` over [`SPREAD_PARTS`], as a word starts on
/// a multiple of 64; every place for the `whole` heap.
const fn part_mask(whole: bool, part: u32) -> u64 {
    if whole {
        return u64::MAX;
    }
    let mut mask = 0;
    let mut place = part % SPREAD_PARTS;
    while place < 64 {
        mask |= 1 << place;
        place += SPREAD_PARTS;
    }
    mask
}

/// The frames after a look the next is due, in turn; the last look ends
/// the slot's watch.
const LOOKS: [u64; 5] = [4, 12, 40, 120, 400];

/// The due slots a pass takes at most.
const MOST_DUE: usize = 4096;

/// The frames a slot made null to free room waits before the pass may
/// make it again.
const HOLD_BACK: u64 = 64;

/// The due slots a pass takes at most while a bake runs.
const MOST_DUE_BAKING: usize = 65_536;

/// The frames a slot whose placed texture's memory is away waits before
/// the pass looks at it again.
const AWAY_LOOK: u64 = 4;

/// Refreshes a slot whose texture has its copy already while the card has
/// no room: `RAVANA_REUPLOAD_WHEN_FULL`, on unless 0.
static REUPLOAD_WHEN_FULL: Flag = Flag::new("RAVANA_REUPLOAD_WHEN_FULL", Rule::OnUnlessZero);

/// Holds slots back while the card has no room and goes on with the pass:
/// `RAVANA_FULL_CARD_PASS`, on unless 0; off, they stay due and the pass
/// stops sooner.
static FULL_CARD_PASS: Flag = Flag::new("RAVANA_FULL_CARD_PASS", Rule::OnUnlessZero);

/// The slots a pass refuses for room before it stops: those held back, and
/// those left due.
const MOST_REFUSED: (usize, usize) = (1024, 256);

/// The slots a pass makes at most with copies made small for want of room,
/// the rest left due for the next.
const SMALL_PER_PASS: usize = 512;

/// The slots due from which a pass whose textures are never held back takes
/// a cut's burst at three times its time and bytes.
const BURST_DUE: usize = 256;

/// The bytes asked for between two looks at the card's room.
const ROOM_EVERY: u64 = 32 << 20;

/// The milliseconds a frame's passes other than a bake's take together at
/// most: `RAVANA_TEXTURE_PASSES_MS`, 8 unless set; 0 lets each take its
/// own.
static PASSES_MS: Number = Number::new("RAVANA_TEXTURE_PASSES_MS");

/// The frame passes' milliseconds when the switch is unset.
const PASSES_MS_DEFAULT: i64 = 8;

/// The most milliseconds a frame's passes are given together.
const MOST_PASSES_MS: u64 = 1_000;

/// The card line over which, with room for copies and the PC not short of
/// memory, a frame's passes take twice their milliseconds.
const LARGE_CARD: u64 = 12 << 30;

/// The frame whose passes' spending is counted.
static SPENT_FRAME: AtomicU64 = AtomicU64::new(u64::MAX);

/// The bytes of the textures the frame's passes asked uploads of.
static SPENT_BYTES: AtomicU64 = AtomicU64::new(0);

/// The nanoseconds the frame's passes other than a bake's took.
static SPENT_NANOS: AtomicU64 = AtomicU64::new(0);

/// When the last texture pass ran, in milliseconds since the first.
static LAST_PASS: AtomicU64 = AtomicU64::new(0);

/// Passes that found no room on the card or in the PC's memory.
static NO_ROOM: AtomicU64 = AtomicU64::new(0);

/// Whether the card has room for more copies of the title's textures, and
/// whether the PC's memory it reads has when the card has none, as the
/// reference's pass reads them, the PC's only while it is not short of
/// memory, as copies there take the very memory it lacks, and its pool is
/// short of its most blocks; the pass alone asks.
fn rooms() -> (bool, bool) {
    let room = crate::resource::room::has_room();
    let pc_room = !room && crate::resource::room::pc_has_room() && !crate::resource::room::short();
    (room, pc_room)
}

/// The frames a slot refused for room is held back, with `since`
/// milliseconds since the last pass: 4,000 over them, from 16 to 256.
fn hold_back(since: u64) -> u64 {
    (4_000 / since.max(1)).clamp(16, 256)
}

/// Where a pass makes a slot's copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Admitted {
    /// On the card.
    Card,
    /// In the PC's memory the card reads.
    Pc,
    /// On the card from the levels that fit 256 KiB, for want of room.
    Small,
}

/// Whether a pass makes a slot whose texture `has_copy` already or not,
/// and where, with the card's `room` and the PC's `pc_room` as last read,
/// as the reference's pass decides: on the card while the card has room or,
/// a copy refreshed anyway when `reupload_when_full`, for a texture with
/// its copy; else in the PC's memory while it has room; else small on the
/// card when textures shown are never held back (`shown`); none, the slot
/// held back, else.
const fn admission(
    (room, pc_room): (bool, bool),
    has_copy: bool,
    reupload_when_full: bool,
    shown: bool,
) -> Option<Admitted> {
    if room || (has_copy && reupload_when_full) {
        Some(Admitted::Card)
    } else if pc_room {
        Some(Admitted::Pc)
    } else if shown {
        Some(Admitted::Small)
    } else {
        None
    }
}

/// The milliseconds since the last texture pass, which is now.
fn since_last_pass() -> u64 {
    static FIRST: LazyLock<Instant> = LazyLock::new(Instant::now);
    let now = u64::try_from(FIRST.elapsed().as_millis()).unwrap_or(u64::MAX);
    now.saturating_sub(LAST_PASS.swap(now, Ordering::Relaxed))
}

/// What the passes of `frame` spent so far, the bytes asked and the
/// nanoseconds taken, counted from nothing again at a new frame.
fn spent_in(frame: u64) -> (u64, u64) {
    if SPENT_FRAME.swap(frame, Ordering::Relaxed) != frame {
        SPENT_BYTES.store(0, Ordering::Relaxed);
        SPENT_NANOS.store(0, Ordering::Relaxed);
    }
    (
        SPENT_BYTES.load(Ordering::Relaxed),
        SPENT_NANOS.load(Ordering::Relaxed),
    )
}

/// The milliseconds a frame's passes other than a bake's take together of
/// the `passes` asked: twice them over a card `line` of 12 GiB while there
/// is `room` for copies and the PC is not `short` of memory; 1,000 at most.
pub const fn frame_cap(passes: u64, line: u64, room: bool, short: bool) -> u64 {
    let cap = if room && !short && line > LARGE_CARD {
        passes.saturating_mul(2)
    } else {
        passes
    };
    if cap < MOST_PASSES_MS {
        cap
    } else {
        MOST_PASSES_MS
    }
}

/// The time a pass of `milliseconds` has of a frame's `cap` milliseconds
/// when the frame's passes took `spent` nanoseconds.
pub fn span_left(milliseconds: u64, cap: u64, spent: u64) -> Duration {
    Duration::from_millis(milliseconds)
        .min(Duration::from_millis(cap).saturating_sub(Duration::from_nanos(spent)))
}

/// The time a pass of `milliseconds` has now: all of it for a `bake`'s, or
/// with the frame passes' switch at 0; else what the frame's cap leaves of
/// it after the frame's passes took `spent` nanoseconds, with `room` for
/// copies or not, the cap three times the frame passes' milliseconds while
/// it is `catching_up` with room and the PC not short of memory.
fn pass_span(
    milliseconds: u64,
    (bake, catching_up): (bool, bool),
    spent: u64,
    room: bool,
) -> Duration {
    let passes = u64::try_from(PASSES_MS.or(PASSES_MS_DEFAULT)).unwrap_or(0);
    if bake || passes == 0 {
        return Duration::from_millis(milliseconds);
    }
    let line = crate::resource::room::accounts()[0].1;
    let short = crate::resource::room::short();
    let cap = if catching_up && ((room && !short) || crate::resource::room::shown_always()) {
        passes.saturating_mul(3).min(MOST_PASSES_MS)
    } else {
        frame_cap(passes, line, room, short)
    };
    span_left(milliseconds, cap, spent)
}

/// A pass of `budget` as it catches up on a long backlog: a cut's burst
/// whatever the room, as [`bursts`] says, while textures shown are never
/// held back; and whether it catches up.
fn catch_up(budget: Budget, due: usize, baking: bool) -> (Budget, bool) {
    if bursts(due, baking, crate::resource::room::shown_always()) {
        (tripled(budget), true)
    } else {
        (budget, false)
    }
}

/// Whether a pass not for a bake (`baking`), with `due` slots, takes a
/// cut's burst at three times its time and bytes whatever the room or the
/// PC's memory: with textures shown never held back (`shown`), whose
/// copies are small while there is no room, and 256 or more slots due.
pub const fn bursts(due: usize, baking: bool, shown: bool) -> bool {
    shown && !baking && due >= BURST_DUE
}

/// `budget` with three times its milliseconds and bytes.
const fn tripled(budget: Budget) -> Budget {
    Budget {
        milliseconds: budget.milliseconds.saturating_mul(3),
        bytes: budget.bytes.saturating_mul(3),
        ..budget
    }
}

/// The bytes the frame's passes may have asked when a pass of `budget`
/// stops, the frame's passes having asked `spent` before it: the frame
/// pass's own bytes, which count the frame's whole, and another's on top
/// of `spent`.
pub const fn frame_bytes(budget: Budget, spent: u64) -> u64 {
    if budget.frame {
        budget.bytes
    } else {
        spent.saturating_add(budget.bytes)
    }
}

/// [`frame_bytes`] for a pass of `budget` after `spent`, held to the
/// prefetch limit unless for a bake or with the staging window's bytes set
/// by hand.
fn pass_bytes(budget: Budget, spent: u64) -> u64 {
    let most = frame_bytes(budget, spent);
    if budget.bake || copies::window_set() {
        most
    } else {
        crate::resource::room::prefetch_limit(most)
    }
}

/// The [`rooms`] as a pass begins, the first pass to find none on the
/// card or in the PC's memory saying so.
fn room_at_start() -> (bool, bool) {
    let rooms = rooms();
    if rooms == (false, false) && NO_ROOM.fetch_add(1, Ordering::Relaxed) == 0 {
        tracing::info!(target: "d3d12", "no room for more copies of the title's textures on the card or in the PC's memory: the texture pass holds slots back until there is");
    }
    rooms
}

/// Whether slots refused for room are held back, and the refusals after
/// which a pass stops: held back and 1,024, or left due and 256 with
/// `RAVANA_FULL_CARD_PASS=0`.
fn refusal_rule() -> (bool, usize) {
    if FULL_CARD_PASS.on() {
        (true, MOST_REFUSED.0)
    } else {
        (false, MOST_REFUSED.1)
    }
}

/// Makes slot `slot` of the title heap on its PC heap, `heaps`, for a
/// draw, a pass's slot with room: for a bake readied by its list, whose own
/// submission uploads the copy, else for programs that pick it by index, a
/// slot whose copy is not on the card keeping what it showed until it is,
/// as [`standin::holding`] says, its copy in the PC's memory
/// when `in_pc`, as the reference's pass makes one once the card has no
/// room. False, the pass to stop, when the PC's free commit does not admit
/// a pass, or once an upload buffer was refused as the slot was made.
fn make_admitted(
    host: &Host,
    (pc, title): (&PcHeap, &DescriptorHeap),
    slot: u32,
    (baking, in_pc): (bool, bool),
) -> bool {
    if !crate::resource::room::admit_texture_pass(baking) {
        return false;
    }
    let make = || {
        if baking {
            readied_by_list(|| rebuild_slot(host, pc, title, slot, true));
        } else {
            standin::holding(false, || {
                rebuild_slot(host, pc, title, slot, true);
            });
        }
    };
    if in_pc {
        copies::in_pc_mode(make);
    } else {
        make();
    }
    !crate::resource::room::uploads_refused()
}

/// Asks `list` for the upload of the title texture at `resource`, at once
/// for a bake and ahead otherwise, the slots waiting for its copy made once
/// it is on the card: the bytes asked, none when it was not asked.
///
/// # Safety
///
/// `resource` is a live object.
unsafe fn ask_upload(list: &mut HostList, resource: usize, baking: bool) -> u64 {
    let ask = if baking {
        copies::ask_upload_now
    } else {
        copies::ask_upload_ahead
    };
    if unsafe { ask(list, resource) } {
        texture_bytes(resource)
    } else {
        0
    }
}

/// The bytes a pass asked of `list` on `host` for the slot it made showing
/// `view`, of the title texture at `resource`, for a bake when `baking`:
/// none for a texture filled from the one the card writes at its address,
/// else those of the upload asked, counted as the bytes the card gave its
/// copy for one made `small` for want of room.
///
/// # Safety
///
/// `resource` is a live object.
unsafe fn upload_bytes(
    host: &Host,
    list: &mut HostList,
    view: Option<&TitleView>,
    resource: usize,
    (baking, small): (bool, bool),
) -> u64 {
    if unsafe { filled_from_writer(host, list, view, resource) } {
        return 0;
    }
    let asked = unsafe { ask_upload(list, resource, baking) };
    if !small || asked == 0 {
        return asked;
    }
    unsafe { copies::copy_of(resource, Ask::Peek) }.map_or(asked, |(copy, _)| copy.bytes())
}

/// The PC side of the title view heap at `heap`, the heap and the pass
/// state kept on it; none for no heap, no PC side or no state.
///
/// # Safety
///
/// `heap` is 0 or a live title descriptor heap that outlives `'a`.
unsafe fn pass_heaps<'a>(heap: usize) -> Option<(Arc<PcHeap>, &'a DescriptorHeap, &'a HeapState)> {
    if heap == 0 {
        return None;
    }
    let pc = unsafe { heap_of(heap) }?;
    let object = std::ptr::with_exposed_provenance::<c_void>(heap);
    let title = unsafe { Object::<DescriptorHeap>::state(object) };
    Some((pc, title, state_of(title)?))
}

/// Whether the placed texture `view` shows, the object at `resource`, is
/// the alias of a texture the card writes and was filled from that
/// writer on `list` of `host`'s device, as the reference's pass reads an
/// alias before it asks an upload: title memory holds nothing the card
/// wrote, so such a texture is never uploaded from it.
///
/// # Safety
///
/// `resource` is a live object.
unsafe fn filled_from_writer(
    host: &Host,
    list: &mut HostList,
    view: Option<&TitleView>,
    resource: usize,
) -> bool {
    let Some(address) = view.and_then(placed_at) else {
        return false;
    };
    let Ok(address) = u64::try_from(address) else {
        return false;
    };
    unsafe { crate::resource::alias::fill(host, list, resource, address) }
}

/// Counts the time since a pass `began` among the frame's passes, unless
/// it ran for a bake, `baking`.
fn count_time(began: Instant, baking: bool) {
    if !baking {
        let took = u64::try_from(began.elapsed().as_nanos()).unwrap_or(u64::MAX);
        SPENT_NANOS.fetch_add(took, Ordering::Relaxed);
    }
}

/// A range of title memory and the copy holding it.
type Range = (Arc<TitleCopy>, u64, u64);

/// Why a slot is found again beside what named it: for the keep's check,
/// for the check of answers kept by their regions alone, and for the check
/// of the events, a sixteenth in turn that nothing named.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Again {
    /// For the keep's check.
    keep: bool,
    /// For the check of answers kept by their regions alone.
    region: bool,
    /// For the check of the events.
    swept: bool,
}

/// A slot the buffer pass looked at.
#[derive(Debug)]
struct Seen {
    /// Its number.
    slot: u32,
    /// Its record words, those its view was read from.
    record: u64,
    /// What its range was found from, when it may be kept.
    looked: Option<keep::Looked>,
    /// Why it was found again when kept.
    again: Again,
    /// The title memory its view looks up.
    memory: Option<(u64, u64)>,
    /// What its view reads, as the pass keeps it.
    shown: Shown,
    /// The range found, kept for the check of quiet passes alone.
    full: Option<Range>,
}

/// What a pass's looks read as it began.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Looks {
    /// Whether ranges are kept, the views then read from the records read
    /// before.
    keeps: bool,
    /// The memory table's answers.
    answers: u64,
    /// Whether slots are kept by what asking a list for them does.
    quiet: bool,
    /// Whether every range found is kept beside for the check.
    checks: bool,
}

/// What the buffer pass found of one slot: what its view reads, and,
/// while ranges are kept, what that was found from.
#[derive(Debug, Default)]
struct SlotFound {
    /// What its view reads, as the pass keeps it.
    shown: Shown,
    /// What its range was found from, while ranges are kept.
    looked: Option<keep::Looked>,
}

/// What the buffer pass found of each slot, by slot number: what a slot's
/// view reads and what it was found from lie side by side, so noting a
/// slot touches one place in memory. Grows to the highest slot noted.
/// Counts the slots with a range found and those with what their range
/// was found from.
#[derive(Debug, Default)]
struct Found {
    /// Each slot's findings, by slot number.
    slots: Vec<SlotFound>,
    /// How many slots have a range found.
    ranges: usize,
    /// How many slots have what their range was found from.
    looked: usize,
}

impl Found {
    /// What slot `slot`'s view reads, as kept; none past the slots noted.
    fn shown(&self, slot: u32) -> Option<&Shown> {
        Some(&self.slots.get(usize::try_from(slot).ok()?)?.shown)
    }

    /// What slot `slot`'s range was found from, when kept.
    fn looked(&self, slot: u32) -> Option<&keep::Looked> {
        self.slots.get(usize::try_from(slot).ok()?)?.looked.as_ref()
    }

    /// The findings of slot `slot`, the table grown to reach it.
    fn place(&mut self, slot: u32) -> Option<&mut SlotFound> {
        let at = usize::try_from(slot).ok()?;
        if at >= self.slots.len() {
            let len = at.checked_add(1)?.next_power_of_two();
            self.slots.resize_with(len, SlotFound::default);
        }
        self.slots.get_mut(at)
    }

    /// Forgets what every slot's range was found from.
    fn clear_looked(&mut self) {
        if self.looked == 0 {
            return;
        }
        for found in &mut self.slots {
            found.looked = None;
        }
        self.looked = 0;
    }

    /// The ranges asked.
    fn asked(&self) -> impl Iterator<Item = &Range> {
        self.slots.iter().filter_map(|found| found.shown.asked())
    }
}

/// What the buffer pass of a view heap learnt, its own: the slots showing
/// buffer views are kept beside it, a bit each, as every slot made changes
/// them.
#[derive(Debug, Default)]
struct BufferSlots {
    /// What each slot looked at reads, and, while ranges are kept, what
    /// each range was found from.
    found: Found,
    /// While ranges are kept, the ranges asked joined by copy.
    joined: Option<keep::Joined>,
    /// The buffer objects' copies the slots read, counted.
    objects: quiet::Objects,
    /// With the check of quiet passes, every range found joined beside.
    check: Option<Box<quiet::Check>>,
    /// The slots whose views read other memory than when last found, with
    /// that memory, in the order found, for the heap's slots by memory;
    /// kept only while the pass looks by events.
    unplaced: Vec<by_memory::Change>,
}

impl BufferSlots {
    /// Notes that slot `slot` shows `shown`, its view reading the title
    /// memory `memory`, `(start, bytes)`, from the record and rest `looked`
    /// when it may be kept: the joined ranges and the objects' copies kept
    /// in step, and, while the pass looks by events, `indexed`, the slot
    /// listed to be kept by the memory its view reads, unless what it was
    /// last found from read that memory, by which it was kept then.
    /// Whether the pass asks something for the slot now, where that
    /// changed; none where it did not.
    fn put(
        &mut self,
        (slot, memory): (u32, Option<(u64, u64)>),
        (shown, looked): (Shown, Option<keep::Looked>),
        indexed: bool,
    ) -> Option<bool> {
        let Self {
            found,
            joined,
            objects,
            unplaced,
            ..
        } = self;
        let place = found.place(slot)?;
        let old = std::mem::replace(&mut place.shown, shown);
        let before = std::mem::replace(&mut place.looked, looked);
        let new = &place.shown;
        let now = (!new.is_nothing(), place.looked.is_some());
        let flipped = (old.asks() != new.asks()).then_some(new.asks());
        if !quiet::same_shown(&old, new) {
            if let Some(joined) = joined.as_mut() {
                if let Some(range) = old.asked() {
                    joined.take(range);
                }
                if let Some(range) = new.asked() {
                    joined.add(range);
                }
            }
            objects.swap(&old, new);
        }
        found.ranges = found.ranges + usize::from(now.0) - usize::from(!old.is_nothing());
        found.looked = found.looked + usize::from(now.1) - usize::from(before.is_some());
        if indexed && before.is_none_or(|before| Some(before.memory) != memory) {
            unplaced.push((slot, memory));
        }
        flipped
    }

    /// The ranges asked joined by copy, kept in step while `keeps`, else
    /// joined afresh.
    fn spans(&mut self, keeps: bool) -> Vec<Range> {
        if !keeps {
            self.joined = None;
            self.found.clear_looked();
            return spans_of(self.found.asked());
        }
        self.joined
            .get_or_insert_with(|| keep::Joined::of(self.found.asked()))
            .spans()
    }

    /// What a pass asks once its slots are noted: the ranges asked joined
    /// by copy, as [`BufferSlots::spans`] joins them while `keeps` or not,
    /// and the buffer objects' copies counted; `open`, the objects of the
    /// class behind them, brought up to date, as [`quiet::behind`] says,
    /// and, with the check, what the two ask compared with what joining
    /// every range asks. The objects are left to a job to fill.
    fn asking(
        &mut self,
        keeps: bool,
        open: &mut Vec<Arc<crate::memory::uploaded::Object>>,
    ) -> Asked {
        let spans = self.spans(keeps);
        let fed = self.objects.copies();
        quiet::behind(open, (&spans, &fed), self.objects.take_moved());
        if let Some(check) = self.check.as_deref() {
            quiet::checked(check.compare((&spans, &fed), open));
        }
        Asked {
            spans,
            fed,
            objects: Vec::new(),
        }
    }
}

/// The slots with ranges and the copies they join into, over every view
/// heap's buffer pass that keeps its ranges joined.
fn kept_totals() -> (usize, usize) {
    every_state().iter().fold((0, 0), |(slots, copies), state| {
        let buffers = state.buffers.lock().unwrap_or_else(PoisonError::into_inner);
        let joined = buffers.joined.as_ref().map_or(0, keep::Joined::count);
        (slots + buffers.found.ranges, copies + joined)
    })
}

/// What the passes keep for one title view heap.
#[derive(Debug)]
pub struct HeapState {
    /// Its pick backlog.
    pub backlog: Mutex<Backlog>,
    /// What the backlog tells without its lock.
    pub shadow: Arc<Shadow>,
    /// The backlog's write counter as the last texture pass over the heap
    /// began.
    passed: AtomicU64,
    /// Its table stamps.
    pub stamps: Stamps,
    /// What its buffer pass learnt, locked by the pass alone.
    buffers: Mutex<BufferSlots>,
    /// Its buffer slots by the title memory their views read, for the pass
    /// looking by events, placed on a helper.
    placing: Arc<by_memory::Placing>,
    /// The frame of its last buffer pass, `u64::MAX` before the first.
    pass_frame: AtomicU64,
    /// The buffer passes begun.
    passes: AtomicU32,
    /// The memory table's moves its buffer pass has heard of, the newest
    /// move's value as the last pass began.
    moves_heard: AtomicU64,
    /// The number of the newest buffer pass run as a job that looked,
    /// locked while one looks, so a job begun before it finds nothing older
    /// to put over what it found.
    jobs: Mutex<Option<u32>>,
    /// The buffer objects of the class its buffer slots show, as the last
    /// buffer pass found them, apart from what the pass locks so a list
    /// noting the open ones never waits for a pass.
    open_objects: Mutex<Vec<Arc<crate::memory::uploaded::Object>>>,
    /// The slots showing buffer views, a bit each, changed with no lock as
    /// slots are made.
    buffer_slots: Marked,
    /// The slots made since the last buffer pass that show buffer views or
    /// did, a bit each, taken by the pass.
    changed_buffers: Marked,
    /// The slots the buffer pass holds a range or a buffer object's copy
    /// for, a bit each, changed by the pass under its lock and read with
    /// no lock by the slots' makers.
    asking: Marked,
    /// Where its placed texture views lie.
    footprints: Mutex<Footprints>,
    /// The slots that may be noted in the footprints, a bit each: set
    /// under their lock as a slot is noted there, cleared as it is
    /// forgotten; a slot another's view made stale keeps its bit, so a set
    /// bit says only that it may.
    spanned: Box<[AtomicU64]>,
}

impl HeapState {
    /// The state of a heap of `slots` slots, its backlog empty.
    fn new(slots: u32) -> Self {
        let shadow = Arc::new(Shadow::new(slots));
        Self {
            backlog: Mutex::new(Backlog::new(Arc::clone(&shadow))),
            shadow,
            passed: AtomicU64::new(0),
            stamps: Stamps::new(slots),
            buffers: Mutex::new(BufferSlots::default()),
            placing: Arc::default(),
            pass_frame: AtomicU64::new(u64::MAX),
            passes: AtomicU32::new(0),
            moves_heard: AtomicU64::new(0),
            jobs: Mutex::new(None),
            open_objects: Mutex::new(Vec::new()),
            buffer_slots: Marked::new(slots),
            changed_buffers: Marked::new(slots),
            asking: Marked::new(slots),
            footprints: Mutex::new(Footprints::new(Staleness::chosen())),
            spanned: (0..slots.div_ceil(64)).map(|_| AtomicU64::new(0)).collect(),
        }
    }

    /// Whether slot `slot` may be noted in the footprints; a slot past the
    /// heap may be.
    fn spanned(&self, slot: u32) -> bool {
        self.spanned
            .get(usize::try_from(slot / 64).unwrap_or(usize::MAX))
            .is_none_or(|word| word.load(Ordering::Acquire) & (1 << (slot % 64)) != 0)
    }

    /// Notes whether slot `slot` may be noted in the footprints, `noted`,
    /// with their lock held.
    fn mark_spanned(&self, slot: u32, noted: bool) {
        let Some(word) = self
            .spanned
            .get(usize::try_from(slot / 64).unwrap_or(usize::MAX))
        else {
            return;
        };
        let bit = 1 << (slot % 64);
        if noted {
            word.fetch_or(bit, Ordering::AcqRel);
        } else {
            word.fetch_and(!bit, Ordering::AcqRel);
        }
    }

    /// The backlog and its shadow.
    fn queue(&self) -> (&Mutex<Backlog>, &Shadow) {
        (&self.backlog, &self.shadow)
    }

    /// Its footprints, locked.
    pub fn footprints(&self) -> MutexGuard<'_, Footprints> {
        self.footprints
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// The states of the view heaps alive, for the rare readers that look at
/// every heap's: each put in once, as its heap's state is made, and taken
/// out as its heap goes. A slot made, a table read and a pass reach their
/// own heap's state through the heap, without this lock.
static STATES: Mutex<Vec<Arc<HeapState>>> = Mutex::new(Vec::new());

/// Whether the backlogs' line was given to the meter.
static TELLING: AtomicBool = AtomicBool::new(false);

/// The slots the texture passes made, the uploads they asked and those
/// uploads' bytes, the slots made with copies small for want of room, and
/// the microseconds their making took, since the backlogs' line last
/// spoke.
static PASSED: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// Counts a slot a texture pass made in `making`, which asked an upload of
/// `bytes` when they are not 0.
fn count_made(bytes: u64, small: bool, making: Duration) {
    PASSED[0].fetch_add(1, Ordering::Relaxed);
    PASSED[3].fetch_add(u64::from(small), Ordering::Relaxed);
    let micros = u64::try_from(making.as_micros()).unwrap_or(u64::MAX);
    PASSED[4].fetch_add(micros, Ordering::Relaxed);
    if bytes != 0 {
        PASSED[1].fetch_add(1, Ordering::Relaxed);
        PASSED[2].fetch_add(bytes, Ordering::Relaxed);
    }
}

/// The state of the title view heap `heap`, kept on the heap: made at its
/// first asking, when it is put among the states every heap's readers look
/// at and the backlogs' line is given to the meter with the first; after
/// that one atomic load, with no lock and no count of references taken.
/// None for a sampler heap.
pub fn state_of(heap: &DescriptorHeap) -> Option<&HeapState> {
    if heap.kind() != VIEWS {
        return None;
    }
    Some(heap.passes(|| {
        if !TELLING.swap(true, Ordering::Relaxed) {
            crate::output::meter::add_speaker(speak_backlogs);
        }
        let state = Arc::new(HeapState::new(heap.count()));
        STATES
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Arc::clone(&state));
        state
    }))
}

/// The states of the view heaps alive, each with its count of references
/// taken, for a reader that looks at every heap's.
fn every_state() -> Vec<Arc<HeapState>> {
    STATES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// Tells, on the meter's longer lines, what the view heaps' pick backlogs
/// hold together: the slots queued, those due and how many frames the
/// oldest not uploaded has waited since its write, those waiting for their
/// memory, those uploaded in part and those uploaded whole and waiting to
/// be looked at again; with the slots the texture passes made since the
/// line before, those of them made small for want of room, the uploads
/// they asked and those uploads' MiB, the microseconds a slot's making
/// took on average, and of the slots made at their first look how many,
/// and the frames from their write to it on average and at most; nothing
/// while the backlogs hold none and the passes made none.
#[expect(
    clippy::cast_precision_loss,
    reason = "MiB and means told to a tenth, far below 2^52"
)]
fn speak_backlogs(_frames: u64, long: bool) {
    if !long {
        return;
    }
    let [made, asked, bytes, small, micros] = PASSED
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    let frame = crate::frames_begun();
    let mut all = Census::default();
    let mut first = super::backlog::Waited::default();
    for state in every_state() {
        let mut backlog = state.backlog.lock().unwrap_or_else(PoisonError::into_inner);
        let census = backlog.census(frame);
        let [looked, _] = backlog.take_waited();
        drop(backlog);
        first.count += looked.count;
        first.sum += looked.sum;
        first.most = first.most.max(looked.most);
        all.entries += census.entries;
        all.due += census.due;
        all.waiting += census.waiting;
        all.partly += census.partly;
        all.fingerprinted += census.fingerprinted;
        all.oldest = all.oldest.max(census.oldest);
    }
    if all.entries == 0 && made == 0 {
        return;
    }
    let mean = |sum: u64, count: u64| sum as f64 / count.max(1) as f64;
    tracing::info!(
        target: "d3d12",
        slots = all.entries,
        due = all.due,
        oldest_frames = all.oldest,
        waiting_for_memory = all.waiting,
        in_part = all.partly,
        whole = all.fingerprinted,
        made,
        small,
        asked,
        asked_mib = format_args!("{:.1}", bytes as f64 / f64::from(1_u32 << 20)),
        making_us = format_args!("{:.1}", mean(micros, made)),
        first_looks = first.count,
        first_look_frames = format_args!("{:.1}", mean(first.sum, first.count)),
        first_look_frames_most = first.most,
        "textures picked by index waiting for the texture pass"
    );
}

/// Takes the state of the view heap `heap` out of those every heap's
/// readers look at, as the title lets the heap go and its state goes with
/// it; a heap made later at its start begins with a state of its own.
pub fn forget_heap(heap: &DescriptorHeap) {
    let Some(state) = heap.passes_made() else {
        return;
    };
    STATES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .retain(|kept| !Arc::ptr_eq(kept, state));
}

/// Whether the pick backlog of the title view heap at `heap` was written
/// since the last texture pass over it began, a slot queued or written
/// again: one atomic load of its write counter, with no lock; false for no
/// heap or no state.
///
/// # Safety
///
/// `heap` is 0 or a live title descriptor heap.
pub unsafe fn has_news(heap: usize) -> bool {
    if heap == 0 {
        return false;
    }
    let object = std::ptr::with_exposed_provenance::<c_void>(heap);
    let title = unsafe { Object::<DescriptorHeap>::state(object) };
    state_of(title)
        .is_some_and(|state| state.shadow.counter() != state.passed.load(Ordering::Acquire))
}

/// What changed in the backlogs: their write numbers summed, which grows
/// with every slot queued or written again.
pub fn news() -> u64 {
    STATES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .map(|state| state.shadow.counter())
        .sum()
}

/// Marks a bake running or not.
pub fn set_baking(baking: bool) {
    BAKING.store(baking, Ordering::Relaxed);
}

/// Whether `view` shows a texture the pass brings up to date, spec 05
/// 3.13 step 1: a shader-resource view of a placed texture, or of a
/// texture object the title fills itself, or of any texture object while
/// textures the card writes are queued too.
fn shows_texture(view: Option<&TitleView>) -> bool {
    match view {
        Some(TitleView::Placed {
            unordered: false,
            resource,
            view,
        }) => resource[0] != 1 && !tokens::is_token(placed_address_of(view)),
        Some(&TitleView::Resource { resource, .. }) if resource != 0 => {
            if unsafe { buffer_memory_at(resource) }.is_some() {
                return false;
            }
            let Some(description) = (unsafe { description_at(resource) }) else {
                return false;
            };
            QUEUE_HOST_TEXTURES.on()
                || host_flags(description.flags) & (RENDER_TARGET | DEPTH_STENCIL | UNORDERED) == 0
        }
        _ => false,
    }
}

/// The title memory the buffer view `view` reads, as the binder readies
/// it: the whole buffer object, or the placed buffer's address and width;
/// none for any other view.
fn buffer_memory(view: &TitleView) -> Option<(u64, u64)> {
    match view {
        TitleView::Resource { resource, .. } | TitleView::Unordered { resource, .. } => unsafe {
            buffer_memory_at(*resource)
        },
        TitleView::Placed { resource, view, .. } if resource[0] == 1 => Some((
            u64::from(view[11]) << 32 | u64::from(view[10]),
            description_of(resource).width,
        )),
        _ => None,
    }
}

/// The copy the buffer view `view` reads as its slot shows it, and the
/// bytes it covers there, as [`crate::descriptor::pc::shown_copy`] finds
/// them for its buffer's memory and description, and whether that is
/// settled; none for any other view.
fn shown_range(host: &Host, view: &TitleView) -> Option<(Range, bool)> {
    let memory = buffer_memory(view)?;
    let (description, unordered) = match view {
        TitleView::Resource { description, .. } => (*description, false),
        TitleView::Unordered { description, .. } => (*description, true),
        TitleView::Placed {
            unordered, view, ..
        } => {
            let mut words = [0_u32; 10];
            words.copy_from_slice(&view[..10]);
            (Some(words), *unordered)
        }
        _ => return None,
    };
    crate::descriptor::pc::shown_copy(host, memory, description.as_ref(), unordered)
}

/// Where the placed texture `view` shows lies at full size, spec 05 3.13
/// step 3: from its address over the bytes its description takes; none
/// for any other view or a size not known.
fn placed_span(view: &TitleView) -> Option<(u64, u64)> {
    let TitleView::Placed {
        unordered: false,
        resource,
        view,
    } = view
    else {
        return None;
    };
    let start = placed_address_of(view);
    if resource[0] == 1 || tokens::is_token(start) {
        return None;
    }
    let (bytes, _) = footprint(&description_of(resource))?;
    Some((start, start.checked_add(bytes)?))
}

/// What the placed texture view `view`, its texture at `start`, reads,
/// spec 05 2.13: the first level the view shows, its fifth word whatever
/// its dimension, as the reference notes it, and the end of the memory
/// the level title memory is read from for a 2D view's first level, 0 for
/// any other view, and the smaller ones take; none for a texture without
/// a console layout.
fn placed_levels(view: &TitleView, start: u64) -> Option<Levels> {
    let TitleView::Placed { resource, view, .. } = view else {
        return None;
    };
    let most = crate::resource::levels::MOST_FIRST;
    let reads_from = if view[1] == 4 { view[4].min(most) } else { 0 };
    let texture = crate::resource::formats::layout(&description_of(resource))?;
    let plane = texture.planes.first()?;
    let read = crate::resource::levels::read_from(&plane.layout, reads_from);
    let end = start
        .checked_add(plane.offset)?
        .checked_add(plane.layout.bytes_from(read))?;
    Some(Levels {
        first: view[4].min(most),
        end,
    })
}

/// The lowest first level the placed views of the texture at `start` in
/// the view heaps' slots show, spec 05 2.13, the level a copy of it may
/// start at; none where no noted slot views it.
pub fn first_viewed(start: u64) -> Option<u32> {
    every_state()
        .iter()
        .filter_map(|state| state.footprints().lowest_level_at(start))
        .min()
}

/// The texture object `view` shows: its resource, or the one standing for
/// the placed texture it views; none for a view of a token's texture,
/// which no object stands for.
fn texture_object(view: &TitleView) -> Option<usize> {
    match view {
        TitleView::Resource { resource, .. } => Some(*resource),
        TitleView::Placed { resource, view, .. } => {
            placed_texture(placed_address_of(view), resource)
        }
        _ => None,
    }
}

/// The title address a placed texture view `view` lies at; none for any
/// other view, and for a view of a token's texture, which lies at no
/// address.
fn placed_at(view: &TitleView) -> Option<usize> {
    match view {
        TitleView::Placed { resource, view, .. } if resource[0] != 1 => {
            let address = placed_address_of(view);
            if tokens::is_token(address) {
                return None;
            }
            usize::try_from(address).ok()
        }
        _ => None,
    }
}

/// The address at words 10 and 11 of the placed view `view`, or the token
/// standing there.
fn placed_address_of(view: &[u32; 16]) -> u64 {
    u64::from(view[11]) << 32 | u64::from(view[10])
}

/// The bytes the texture object at `resource` takes in title memory; 0
/// when unknown or when it is no object of Ravana's.
fn texture_bytes(resource: usize) -> u64 {
    unsafe { description_at(resource) }
        .and_then(|description| footprint(&description))
        .map_or(0, |(bytes, _)| bytes)
}

/// Slot `slot` of the title heap `heap` was made showing `view`, as the
/// title wrote it or, when `seen`, by a draw or pass, spec 05 3.13 step
/// 2: for a view heap the pick backlog changes as 3.17.1 says, and steps 3
/// to 5: a placed texture view not a table's lately notes its span, newer
/// when the title wrote it, and any other view forgets the slot's. The
/// slots it made stale, out of the backlog, for the caller to make null
/// once it let go of the slot; a buffer view's slot is named to the buffer
/// pass at once.
pub fn slot_made(
    heap: &DescriptorHeap,
    slot: u32,
    view: Option<&TitleView>,
    seen: bool,
) -> Vec<u32> {
    slot_made_with(heap, (slot, view, seen), None).stale
}

/// What [`slot_made_with`] leaves its caller: the slots the view made
/// stale, to make null once it let go of the slot, and, for a buffer
/// view's slot with `RAVANA_QUIET_SLOTS`, its mark for the buffer pass,
/// set as it goes unless the view's making finds it quiet.
#[derive(Debug)]
pub struct SlotMade<'a> {
    /// The slots made stale.
    pub stale: Vec<u32>,
    /// The buffer view's mark held for its making.
    pub mark: Option<BufferMark<'a>>,
}

/// [`slot_made`] with the pick backlog's change held in `batch` when there
/// is one, to be applied with a table's others, and a buffer view's mark
/// for the buffer pass held for its making with `RAVANA_QUIET_SLOTS`.
pub fn slot_made_with<'a>(
    heap: &'a DescriptorHeap,
    (slot, view, seen): (u32, Option<&TitleView>, bool),
    batch: Option<&mut Batch<'_>>,
) -> SlotMade<'a> {
    let Some(state) = state_of(heap) else {
        return SlotMade {
            stale: Vec::new(),
            mark: None,
        };
    };
    let frame = crate::frames_begun();
    let switches = Switches::chosen();
    state.stamps.change(
        (slot, shows_texture(view), seen),
        frame,
        state.queue(),
        (batch, switches),
    );
    let span = view
        .and_then(placed_span)
        .filter(|_| !state.stamps.lately(slot, frame, switches));
    let quick = span.is_none() && SPANS_QUICK.on() && !state.spanned(slot);
    let outdated = if quick {
        Vec::new()
    } else {
        let mut footprints = state
            .footprints
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some((start, end)) = span {
            state.mark_spanned(slot, true);
            let outdated = footprints.note(slot, start, end, !seen);
            if let Some(levels) = view.and_then(|view| placed_levels(view, start)) {
                footprints.note_levels(slot, levels);
            }
            if !seen && let Some(TitleView::Placed { resource, view, .. }) = view {
                crate::resource::levels::note_view(
                    view[1],
                    view[4],
                    crate::resource::formats::levels(&description_of(resource)),
                );
            }
            outdated
        } else {
            footprints.forget(slot);
            state.mark_spanned(slot, false);
            Vec::new()
        }
    };
    if outdated
        .iter()
        .any(|&old| state.shadow.untaken(old) != Some(0))
    {
        let mut backlog = state.backlog.lock().unwrap_or_else(PoisonError::into_inner);
        for &old in &outdated {
            backlog.remove(old);
        }
    }
    let mut made = SlotMade {
        stale: outdated,
        mark: None,
    };
    if view.and_then(buffer_memory).is_some() {
        state.buffer_slots.mark_one(slot);
        if quiet::slots_on() {
            made.mark = Some(BufferMark::new(state, slot));
        } else {
            state.changed_buffers.mark_one(slot);
        }
    } else if state.buffer_slots.unmark(slot) {
        state.changed_buffers.mark_one(slot);
    }
    made
}

/// The heap buffer pass over the title view heap `heap` on `list`, spec
/// 06 3.20 and spec 05 3.27 at their plainest, once a frame: the buffer
/// slots looked at, all of them at the first pass and after it a
/// sixteenth in turn and those made since, each slot's view found in the
/// copy its slot shows over the bytes it covers, the copy holding its
/// buffer or an exact copy of its own bytes where it starts on no element
/// of that copy, unless it keeps its range with `RAVANA_BUFFER_KEEP=1`;
/// then every range known, joined by copy and cut to the copy's end, asked
/// of the list to be brought up to date at submission, and the open write
/// locks of the buffer objects' copies kept apart noted as asking theirs
/// would note them, timed; the buffer objects behind the joined copies
/// noted once each, by a set of their addresses.
/// Unless `RAVANA_BUFFER_PASS_JOB=0`, the slots are looked at by a job on
/// a helper, the list going on, and the ranges are asked of it as its
/// submission is prepared, at the place among its steps where the pass
/// began, as `job` says; in the call, with `RAVANA_PASS_LOOKS_WIDE=1`,
/// looks of 1,024 slots or more are spread over the helpers free to help,
/// the heap held meanwhile. Whether it ran, or began, the first time this
/// frame for the heap.
pub fn buffer_pass(host: &Host, list: &mut HostList, heap: &DescriptorHeap) -> bool {
    let Some(state) = state_of(heap) else {
        return false;
    };
    let Some(turn) = pass_turn(state, crate::frames_begun()) else {
        return false;
    };
    let switches = PassSwitches::chosen();
    if job::on()
        && let Some(coming) = job::begin(heap, turn, switches)
    {
        list.pass_coming(coming);
        return true;
    }
    let held = looks_wide().then(|| job::Held::of(heap));
    let spread = held
        .as_ref()
        .and_then(|held| crate::host::made().map(|made| (made, held.0)));
    let asked = find_spans(host, (state, heap), turn, switches, spread);
    drop(held);
    ask_of(list, &asked);
    true
}

/// Asks `list` for what a buffer pass found, `asked`, timed for the passes'
/// line: each span brought up to date at submission, and the buffer object
/// behind each fed copy kept apart noted while a write lock on it is open,
/// as asking a range of it would note it.
fn ask_of(list: &mut HostList, asked: &Asked) {
    let began = Instant::now();
    for (copy, from, to) in &asked.spans {
        if to > from {
            list.refresh(copy, *from, to - from);
        }
    }
    for copy in &asked.fed {
        list.note_fed(copy);
    }
    phases::asked(began);
}

/// Which buffer slots a pass looks at: all of them, or the part of a
/// sixteenth whose number is beside it; and the pass's number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Turn {
    /// Whether it looks at all of them.
    whole: bool,
    /// The part it looks at when not all.
    part: u32,
    /// The pass's number among the heap's, from 0.
    number: u32,
}

/// The turn of the heap that keeps `state` for its buffer pass in
/// `frame`, the pass counted: all of its slots at the first pass or
/// without `RAVANA_HEAP_SPREAD`, else the next sixteenth; none when a pass
/// ran in `frame` already.
fn pass_turn(state: &HeapState, frame: u64) -> Option<Turn> {
    if state.pass_frame.swap(frame, Ordering::AcqRel) == frame {
        return None;
    }
    let number = state.passes.fetch_add(1, Ordering::AcqRel);
    Some(Turn {
        whole: number == 0 || !HEAP_SPREAD.on(),
        part: number % SPREAD_PARTS,
        number,
    })
}

/// What the buffer passes of the heap keeping `state` know now, as a pass
/// would ask it, without a look: the ranges asked joined by copy, kept in
/// step when `keeps`, the buffer objects' copies kept apart, and the
/// objects behind them the last pass found.
fn known_spans(state: &HeapState, keeps: bool) -> Asked {
    let (spans, fed) = {
        let mut buffers = state.buffers.lock().unwrap_or_else(PoisonError::into_inner);
        (buffers.spans(keeps), buffers.objects.copies())
    };
    Asked {
        spans,
        fed,
        objects: open_objects(state),
    }
}

/// The buffer objects of the class the last buffer pass over the heap
/// keeping `state` found behind the copies it asks of.
fn open_objects(state: &HeapState) -> Vec<Arc<crate::memory::uploaded::Object>> {
    state
        .open_objects
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// A switch a buffer pass reads and the check beside it, as read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Checked {
    /// Whether the switch is on.
    on: bool,
    /// Whether its check is on.
    checks: bool,
}

/// The switches a buffer pass reads, read once as it begins on the
/// thread whose call asked for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PassSwitches {
    /// Whether it keeps ranges, `RAVANA_BUFFER_KEEP`, and checks a sample
    /// of those kept, `RAVANA_BUFFER_KEEP_CHECK`.
    keep: Checked,
    /// Whether the memory table's answers are trusted by their regions,
    /// `RAVANA_ANSWERS_BY_REGION`, and those trusted by their regions alone
    /// found again, `RAVANA_ANSWERS_BY_REGION_CHECK`.
    region: Checked,
    /// Whether the pass looks by events, `RAVANA_PASS_EVENTS`, the slots
    /// then kept by the memory their views read, and checks the events with
    /// a sixteenth in turn, `RAVANA_PASS_EVENTS_CHECK`.
    events: Checked,
    /// Whether the pass keeps slots by what asking a list for them does,
    /// `RAVANA_PASS_QUIET`, and every range beside for its check,
    /// `RAVANA_PASS_QUIET_CHECK`.
    quiet: Checked,
    /// Whether slots made over quiet copies may go unnamed to the pass,
    /// `RAVANA_QUIET_SLOTS`, a slot it begins to hold something for then
    /// read again.
    slots: bool,
}

impl PassSwitches {
    /// The switches as chosen now, for the thread asking.
    fn chosen() -> Self {
        Self {
            keep: Checked {
                on: keep::keeps(),
                checks: keep::checks(),
            },
            region: Checked {
                on: crate::memory::table::by_region(),
                checks: crate::memory::table::checks_by_region(),
            },
            events: Checked {
                on: by_events(),
                checks: events_checked(),
            },
            quiet: Checked {
                on: quiet::on(),
                checks: quiet::checks(),
            },
            slots: quiet::slots_on(),
        }
    }

    /// Whether the pass keeps ranges.
    const fn keeps(self) -> bool {
        self.keep.on
    }
}

/// What a buffer pass found: each copy's span the slots' ranges asked
/// join into, to be asked of a list, the buffer objects' copies kept
/// apart, whose objects a list notes under an open write lock as asking a
/// range of them would, and the buffer objects of the class behind them.
#[derive(Debug, Default)]
pub struct Asked {
    /// The spans, each a copy with the lowest title address asked and the
    /// highest end.
    pub spans: Vec<(Arc<TitleCopy>, u64, u64)>,
    /// The buffer objects' copies kept apart, fed on the card.
    pub fed: Vec<Arc<TitleCopy>>,
    /// The buffer objects of the class behind them, once each; filled only
    /// for a pass run as a job.
    pub objects: Vec<Arc<crate::memory::uploaded::Object>>,
}

/// The looks of a pass this many slots or more are spread over the helpers
/// free to help, for a pass running as a job.
const SPREAD_LOOKS: usize = 1024;

/// The slots a range of looks spread over the helpers holds.
const LOOKS_A_RANGE: usize = 256;

/// The record words of slot `slot` of `heap`, `g` above `i`; 0 for none.
fn record_of(heap: &DescriptorHeap, slot: u32) -> u64 {
    heap.handle(slot)
        .and_then(|handle| unsafe { record::read(handle, VIEW_TAG) })
        .map_or(0, |(i, g)| u64::from(g) << 32 | u64::from(i))
}

/// What the buffer pass finds of slot `slot` of `heap` on `host`, its
/// record words `record` read before, kept ranges found again for `again`,
/// with what its `looks` read as the pass began: its view, decoded from
/// the record words when ranges are kept or read from the slot otherwise,
/// with the words it was read from, the title memory it reads, what its
/// slot shows, kept by what asking a list for it does while slots are
/// kept so, with the whole range beside for the check, and what finding it
/// rested on, the memory table's answers read before, when its range may
/// be kept.
fn seen_of(
    host: &Host,
    heap: &DescriptorHeap,
    (slot, record, again): (u32, u64, Again),
    looks: Looks,
) -> Seen {
    let (view, record) = if looks.keeps {
        let view = if record == 0 {
            None
        } else {
            keep::view_of(record)
        };
        (view, record)
    } else {
        let read = heap
            .handle(slot)
            .and_then(|handle| unsafe { record::read(handle, VIEW_TAG) });
        let view = read.and_then(|(i, g)| crate::descriptor::table::decode(i, g));
        (
            view,
            read.map_or(0, |(i, g)| u64::from(g) << 32 | u64::from(i)),
        )
    };
    let memory = view.as_ref().and_then(buffer_memory);
    let rests = memory.and_then(|memory| keep::rests_of(memory, looks.answers));
    let shown = view.as_ref().and_then(|view| shown_range(host, view));
    let settled = shown.as_ref().is_some_and(|(_, settled)| *settled);
    let looked = rests
        .zip(memory)
        .filter(|_| looks.keeps && record != 0 && settled)
        .map(|(rests, memory)| keep::Looked {
            record,
            rests,
            memory,
        });
    let range = shown.map(|(range, _)| range);
    let full = range.as_ref().filter(|_| looks.checks).cloned();
    Seen {
        slot,
        record,
        looked,
        again,
        memory,
        shown: Shown::of(range, looks.quiet),
        full,
    }
}

/// The slots of `todo` found as [`seen_of`] finds them, over the heap
/// object at `object`, which a pass running as a job holds, on its thread
/// and the helpers free to help it, 256 slots a range, in `todo`'s order.
fn seen_spread(
    host: &'static Host,
    object: usize,
    todo: Vec<(u32, u64, Again)>,
    looks: Looks,
) -> Vec<Seen> {
    let count = todo.len();
    let todo = Arc::new(todo);
    let found: Arc<Vec<Mutex<Vec<Seen>>>> = Arc::new(
        (0..count.div_ceil(LOOKS_A_RANGE))
            .map(|_| Mutex::new(Vec::new()))
            .collect(),
    );
    let (looking, filling) = (Arc::clone(&todo), Arc::clone(&found));
    crate::memory::wide::spread(count, LOOKS_A_RANGE, move |range| {
        let heap = unsafe { crate::descriptor::heap::held(object) };
        let at = range.start / LOOKS_A_RANGE;
        let seen: Vec<Seen> = looking
            .get(range)
            .unwrap_or_default()
            .iter()
            .map(|&item| seen_of(host, heap, item, looks))
            .collect();
        if let Some(cell) = filling.get(at) {
            *cell.lock().unwrap_or_else(PoisonError::into_inner) = seen;
        }
    });
    found
        .iter()
        .flat_map(|cell| std::mem::take(&mut *cell.lock().unwrap_or_else(PoisonError::into_inner)))
        .collect()
}

/// The slots the buffer pass over the heap keeping `state` looks at in its
/// `turn`, sorted, and of them those only the check of the events adds,
/// sorted: by events, as `events` says, the slots made since the last pass
/// and those the memory table's moves since name, every buffer slot at a
/// whole turn, and a sixteenth in turn when the moves since are not all
/// known, a move everywhere among them, with the check a sixteenth in turn
/// beside them; else those made and those of its turn.
/// The moves are taken before anything is looked at, so one during the
/// pass names its slots at the next.
fn chosen_slots(state: &HeapState, turn: Turn, events: Checked) -> (Vec<u32>, Vec<u32>) {
    let mut look = state.changed_buffers.take_marked();
    if !events.on {
        look.extend(
            state
                .buffer_slots
                .marked_in(part_mask(turn.whole, turn.part)),
        );
        look.sort_unstable();
        look.dedup();
        return (look, Vec::new());
    }
    let heard = state.moves_heard.load(Ordering::Acquire);
    let (moved, now) = crate::memory::table::moves_since(heard);
    state.moves_heard.store(now, Ordering::Release);
    match moved {
        _ if turn.whole => look.extend(state.buffer_slots.marked_in(u64::MAX)),
        Some(moved) if moved.is_empty() => {}
        Some(moved) => {
            let named = state.placing.named_by(&moved);
            phases::named(named.len());
            look.extend(named);
        }
        None => look.extend(state.buffer_slots.marked_in(part_mask(false, turn.part))),
    }
    look.sort_unstable();
    look.dedup();
    let mut swept = Vec::new();
    if events.checks && !turn.whole {
        swept = state
            .buffer_slots
            .marked_in(part_mask(false, turn.part))
            .into_iter()
            .filter(|slot| look.binary_search(slot).is_err())
            .collect();
        look.extend(swept.iter().copied());
        look.sort_unstable();
    }
    (look, swept)
}

/// The looks of a buffer pass over `heap` on `host`, which keeps `state`,
/// in its `turn` with the `switches` read as it began: the slots chosen
/// for it, [`chosen_slots`], found, or kept, each kept by what asking a
/// list for it does while the switch says so, the ranges asked joined by
/// copy and the buffer objects' copies counted; the objects behind those
/// copies kept for the lists noting open ones, made again only when the
/// copies moved. The slots it holds something for are marked for their
/// makers, and, while slots made over quiet copies may go unnamed, each it
/// began to hold something for is named to the next pass where its record
/// changed since the look, [`quiet::named_again`], and the check of the
/// events counts no change between findings that ask nothing. With the
/// check of quiet passes, every range is kept and joined beside, and what
/// the two ask compared. The looks of 1,024 slots or more are spread over
/// the helpers free to help when the pass runs as a job, `spread` then
/// giving the host and the heap object the job holds. Its phases, and the
/// slots it looked at by what their views read, are counted for their
/// line. What it found, to be asked of a list; the objects are left to a
/// job to fill.
fn find_spans(
    host: &Host,
    (state, heap): (&HeapState, &DescriptorHeap),
    turn: Turn,
    switches: PassSwitches,
    spread: Option<(&'static Host, usize)>,
) -> Asked {
    let mut phases = phases::Phases::begin();
    let (look, swept) = chosen_slots(state, turn, switches.events);
    let looks = Looks {
        keeps: switches.keeps(),
        answers: crate::memory::table::answers(),
        quiet: switches.quiet.on,
        checks: switches.quiet.checks,
    };
    let todo = to_find(state, heap, (look, &swept), switches);
    phases.chosen(todo.len());
    let found: Vec<Seen> = match spread {
        Some((host, object)) if todo.len() >= SPREAD_LOOKS => {
            seen_spread(host, object, todo, looks)
        }
        _ => todo
            .into_iter()
            .map(|item| seen_of(host, heap, item, looks))
            .collect(),
    };
    phases.looked();
    let mut buffers = state.buffers.lock().unwrap_or_else(PoisonError::into_inner);
    if looks.checks && buffers.check.is_none() {
        let after = buffers.found.ranges != 0;
        buffers.check = Some(Box::new(quiet::Check::begun(after)));
    }
    let mut classes = [0_u64; 4];
    let mut newly = Vec::new();
    for seen in found {
        let (shown, full) = if state.buffer_slots.is_marked(seen.slot) {
            (seen.shown, seen.full)
        } else {
            (Shown::Nothing, None)
        };
        let checked = seen.again != Again::default();
        let differs = checked && !quiet::same_kept(buffers.found.shown(seen.slot), &shown);
        if seen.again.keep && differs {
            keep::differed(
                seen.slot,
                seen.record,
                seen.looked.map(|looked| looked.rests),
            );
        }
        if seen.again.region {
            crate::memory::table::region_checked(!differs, seen.memory.unwrap_or((0, 0)));
        }
        if seen.again.swept
            && differs
            && !quiet::unnamed_alike(switches.slots, buffers.found.shown(seen.slot), &shown)
        {
            phases::unheard(seen.slot);
        }
        let looked = seen.looked.filter(|_| !shown.is_nothing());
        if let Some(count) = classes.get_mut(shown.class()) {
            *count += 1;
        }
        if let Some(check) = buffers.check.as_deref_mut() {
            check.put(seen.slot, full);
        }
        match buffers.put(
            (seen.slot, seen.memory),
            (shown, looked),
            switches.events.on,
        ) {
            Some(true) => {
                state.asking.mark_one(seen.slot);
                if switches.slots {
                    newly.push((seen.slot, seen.record));
                }
            }
            Some(false) => {
                state.asking.unmark(seen.slot);
            }
            None => {}
        }
    }
    phases.noted(classes);
    let asked = buffers.asking(
        looks.keeps,
        &mut state
            .open_objects
            .lock()
            .unwrap_or_else(PoisonError::into_inner),
    );
    let unplaced = std::mem::take(&mut buffers.unplaced);
    drop(buffers);
    quiet::named_again(state, &newly, |slot| record_of(heap, slot));
    state.placing.hand(unplaced);
    phases.joined();
    asked
}

/// The slots of `look` the buffer pass over `heap` finds the ranges of
/// again, each with its record words, read once so the view found is the
/// one they name, and why a kept one is found again: with ranges kept, as
/// `switches` say, a slot still marked whose record is the one its range
/// was found from, still naming a view, and whose lookup's rest stands
/// ([`keep::standing`]) keeps it, counted, the first of every
/// [`keep::CHECKED_ONE_IN`] kept found again for the keep's check and,
/// with that check of answers, every one kept by its regions alone; every
/// slot otherwise. A slot of `swept`, sorted, which only the check of the
/// events looks at, is found again whatever it rests on.
fn to_find(
    state: &HeapState,
    heap: &DescriptorHeap,
    (look, swept): (Vec<u32>, &[u32]),
    switches: PassSwitches,
) -> Vec<(u32, u64, Again)> {
    let swept_now = |slot: u32| swept.binary_search(&slot).is_ok();
    if !switches.keeps() {
        return look
            .into_iter()
            .map(|slot| {
                let again = Again {
                    swept: swept_now(slot),
                    ..Again::default()
                };
                (slot, 0, again)
            })
            .collect();
    }
    keep::speak_once();
    let checks = switches.keep.checks;
    let buffers = state.buffers.lock().unwrap_or_else(PoisonError::into_inner);
    let mut todo = Vec::with_capacity(look.len());
    let (mut kept, mut found) = (0, 0);
    for slot in look {
        let record = record_of(heap, slot);
        let standing = buffers
            .found
            .looked(slot)
            .filter(|looked| looked.record == record)
            .map_or(Kept::Moved, |looked| {
                keep::standing(looked, switches.region.on)
            });
        let stands = record != 0
            && standing != Kept::Moved
            && state.buffer_slots.is_marked(slot)
            && keep::names_view(record);
        if !stands {
            found += 1;
            let again = Again {
                swept: swept_now(slot),
                ..Again::default()
            };
            todo.push((slot, record, again));
            continue;
        }
        kept += 1;
        let by_region = standing == Kept::ByRegion;
        if by_region {
            crate::memory::table::region_used();
        }
        let again = Again {
            keep: checks && kept % keep::CHECKED_ONE_IN == 1,
            region: by_region && switches.region.checks,
            swept: swept_now(slot),
        };
        if again != Again::default() {
            todo.push((slot, record, again));
        }
    }
    drop(buffers);
    keep::count(keep::KEPT, kept);
    keep::count(keep::FOUND, found);
    todo
}

/// The ranges of `ranges` joined by copy, from the lowest address to the
/// highest end, cut to the copy's end.
fn spans_of<'a>(ranges: impl Iterator<Item = &'a Range>) -> Vec<Range> {
    let mut spans: HashMap<u64, Range> = HashMap::new();
    for (copy, address, bytes) in ranges {
        let (start, length) = copy.range();
        let end = address.saturating_add(*bytes).min(start + length);
        let span = spans
            .entry(copy.serial())
            .or_insert_with(|| (Arc::clone(copy), *address, end));
        span.1 = span.1.min(*address);
        span.2 = span.2.max(end);
    }
    spans.into_values().collect()
}

/// Slot `slot` of the title view heap `heap` was made null to free room
/// on the card, its copy let go: queued again as the title wrote it, due
/// 64 frames on, so the pass makes it again from the title's record once
/// it is due and the card has room. A table's read of it makes it at
/// once, as any slot showing nothing.
pub fn nulled(heap: &DescriptorHeap, slot: u32) {
    if let Some(state) = state_of(heap) {
        let frame = crate::frames_begun();
        state
            .backlog
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .write(slot, frame, frame + HOLD_BACK, false);
    }
}

/// A draw made slot `slot` of the title view heap `heap` through a table,
/// or read it when `read`, spec 05 3.16.
pub fn table_slot(heap: &DescriptorHeap, slot: u32, read: bool) {
    if let Some(state) = state_of(heap) {
        state.stamps.table(
            (slot, crate::frames_begun(), read),
            state.queue(),
            Switches::chosen(),
        );
    }
}

/// [`table_slot`] with the slot's way out of the pick backlog held in
/// `batch`, a batch of the backlog of `heap`, applied with the table's
/// others under one lock.
pub fn table_slot_held(heap: &DescriptorHeap, slot: u32, read: bool, batch: &mut Batch<'_>) {
    if let Some(state) = state_of(heap) {
        state.stamps.table_held(
            (slot, crate::frames_begun(), read),
            (&state.shadow, batch),
            Switches::chosen(),
        );
    }
}

/// A table's making of slots `slots` of the title view heap `heap`, or its
/// reads of them when `read`, as [`table_slot`] and [`table_slot_held`] note
/// each, the ways out of the pick backlog held in `batch` when there is one:
/// the heap's pass state, the frame and the switches are read once for the
/// table. With `keep`, the slots stay in the backlog, as their draws read
/// other views of their records and do not make them.
pub fn table_slots(
    heap: &DescriptorHeap,
    slots: impl Iterator<Item = u32>,
    (read, keep): (bool, bool),
    batch: Option<&mut Batch<'_>>,
) {
    #[cfg(test)]
    let slots = noted_tested(slots, (read, keep));
    let Some(state) = state_of(heap) else {
        return;
    };
    let frame = crate::frames_begun();
    let chosen = Switches::chosen();
    let switches = Switches {
        kept: chosen.kept || keep,
        ..chosen
    };
    match batch {
        Some(batch) => {
            for slot in slots {
                state
                    .stamps
                    .table_held((slot, frame, read), (&state.shadow, batch), switches);
            }
        }
        None => {
            for slot in slots {
                state
                    .stamps
                    .table((slot, frame, read), state.queue(), switches);
            }
        }
    }
}

/// The slots a [`table_slots`] call noted on a test thread, with whether
/// they were read and kept.
#[cfg(test)]
pub(crate) type SlotsNoted = (Vec<u32>, bool, bool);

#[cfg(test)]
thread_local! {
    /// The slots each [`table_slots`] call on this test thread noted, in
    /// order, where the test keeps them.
    pub(crate) static SLOTS_NOTED_TESTED: std::cell::RefCell<Option<Vec<SlotsNoted>>> =
        const { std::cell::RefCell::new(None) };
}

/// The slots a [`table_slots`] call notes on a test thread: as given, or
/// taken whole where the thread keeps them.
#[cfg(test)]
#[derive(Debug)]
enum NotedTested<I> {
    /// As given.
    Given(I),
    /// Taken whole.
    Kept(std::vec::IntoIter<u32>),
}

#[cfg(test)]
impl<I: Iterator<Item = u32>> Iterator for NotedTested<I> {
    type Item = u32;

    /// The next slot.
    fn next(&mut self) -> Option<u32> {
        match self {
            Self::Given(slots) => slots.next(),
            Self::Kept(slots) => slots.next(),
        }
    }
}

/// `slots`, noted with `read` and `keep` where this test thread keeps the
/// slots [`table_slots`] notes, in their order; else as given.
#[cfg(test)]
fn noted_tested<I: Iterator<Item = u32>>(slots: I, (read, keep): (bool, bool)) -> NotedTested<I> {
    if SLOTS_NOTED_TESTED.with_borrow(Option::is_none) {
        return NotedTested::Given(slots);
    }
    let slots: Vec<u32> = slots.collect();
    SLOTS_NOTED_TESTED.with_borrow_mut(|noted| {
        if let Some(noted) = noted {
            noted.push((slots.clone(), read, keep));
        }
    });
    NotedTested::Kept(slots.into_iter())
}

/// A batch of changes to the pick backlog of a heap, kept by a list for
/// its binds' table reads, with the heap's pass state it reaches, which it
/// keeps alive beside it, so the heap may go before the list lets the
/// batch go: the batch is applied, and goes, before the state.
#[derive(Debug)]
pub struct HeldBatch {
    /// The changes held, applied when it goes.
    batch: Batch<'static>,
    /// The pass state whose backlog the batch reaches.
    state: Arc<HeapState>,
}

impl HeldBatch {
    /// Whether it is a batch for `heap`'s pass state now.
    pub fn is_for(&self, heap: &DescriptorHeap) -> bool {
        heap.passes_made()
            .is_some_and(|state| Arc::ptr_eq(state, &self.state))
    }

    /// The batch, to hold changes in.
    pub fn batch(&mut self) -> &mut Batch<'static> {
        &mut self.batch
    }
}

/// A batch of changes to the pick backlog of the title view heap `heap`,
/// for a list's binds' table reads, the heap's pass state made when it
/// has none; none for a heap of another kind.
pub fn backlog_batch(heap: &DescriptorHeap) -> Option<HeldBatch> {
    state_of(heap)?;
    let state = Arc::clone(heap.passes_made()?);
    let backlog: &'static Mutex<Backlog> = unsafe { &*std::ptr::from_ref(&state.backlog) };
    Some(HeldBatch {
        batch: Batch::new(backlog),
        state,
    })
}

/// Notes on `list` the buffer objects the buffer slots of `heap` show whose
/// write lock is open now, when a write lock opened on an object since the
/// list last looked: what a program picking buffers by index reads under
/// an open lock goes up ahead of the list's submission, though the buffer
/// pass looks at the heap's slots once a frame. One load of a counter
/// when nothing opened.
pub fn note_open_objects(list: &mut HostList, heap: &DescriptorHeap) {
    if !list.opened_moved() {
        return;
    }
    let Some(state) = state_of(heap) else {
        return;
    };
    let open: Vec<Arc<crate::memory::uploaded::Object>> = state
        .open_objects
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .filter(|object| object.in_class() && object.lock_open())
        .cloned()
        .collect();
    for object in open {
        list.note_open_use(object);
    }
}

/// Makes slot `slot` of the title view heap `heap` in `pc` on `host` from
/// its record as the pass would, for programs that pick it by index, when
/// a draw read it through a table made afresh, which took it out of the
/// backlog, and it shows a texture the pass brings up to date: for a copy
/// made within the last second, or one whose first upload is on its way,
/// that is not on the card yet the slot keeps what it showed until it is,
/// as [`standin::holding`] says, the draw's list bringing the copy up in
/// its own submission. The slot's pick backlog change goes through the
/// list's `batch` when there is one.
pub fn mirror_tabled(
    host: &Host,
    (pc, heap): (&PcHeap, &DescriptorHeap),
    slot: u32,
    batch: Option<&mut Batch<'_>>,
) {
    let view = heap
        .handle(slot)
        .and_then(|handle| unsafe { view_at(handle) });
    if shows_texture(view.as_ref()) {
        standin::holding(true, || {
            rebuild_slot_with(host, pc, heap, (slot, true), batch);
        });
    }
}

/// What a texture pass may spend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
    /// Its time.
    pub milliseconds: u32,
    /// The bytes of the textures it asks uploads of.
    pub bytes: u64,
    /// Whether it runs for a bake.
    pub bake: bool,
    /// Whether it is the frame's own pass, whose bytes count what every
    /// pass of the frame asked; another's count only its own.
    pub frame: bool,
}

/// The slots a pass for a bake made, to be shown once the bake's own list
/// has run, and the copies kept until then; the pass shows every slot it
/// makes at once for now, so nothing waits here.
#[derive(Debug, Default)]
pub struct Publish {
    /// The title heap and slot of each.
    pub slots: Vec<(usize, u32)>,
    /// The copies kept.
    pub kept: Vec<Arc<PcTexture>>,
}

impl Publish {
    /// Shows the slots made and lets the copies go.
    pub fn show(&mut self, _host: &Host) {
        self.slots.clear();
        self.kept.clear();
    }
}

/// What a texture pass did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Served {
    /// Whether it ran.
    pub ran: bool,
    /// Whether it served every due slot.
    pub complete: bool,
    /// The bytes of the textures it asked uploads of.
    pub bytes: u64,
}

/// The due slots of the heap that keeps `state` in `frame`, at most 4,096,
/// 65,536 while `baking`: the memory notices taken into its backlog first,
/// spec 05 3.19, then with `room` the slots held back for room made due,
/// then its scan in the backlog's order.
fn due_slots(state: &HeapState, frame: u64, baking: bool, room: bool) -> Vec<Due> {
    let most = if baking { MOST_DUE_BAKING } else { MOST_DUE };
    let noticed = notices::take(&state.footprints(), &state.stamps, frame, baking);
    let scan = {
        let mut backlog = state.backlog.lock().unwrap_or_else(PoisonError::into_inner);
        notices::queue(&mut backlog, &noticed, frame);
        if room && state.shadow.any_held() {
            backlog.room(frame);
        }
        backlog.scan(frame)
    };
    serve(scan, most)
}

/// What becomes of the due `slot` of `pc`, the PC side of the title heap at
/// `heap`, in `frame` while the memory of the placed texture its `view`
/// shows is away, spec 05 3.21: looked at again 4 frames on, its print
/// kept, until its wait has passed, then made null on `host` and done.
/// None while the memory is there, a book view showing it or Windows
/// having it, which ends its wait, or for another view.
fn away_verdict(
    host: &Host,
    pc: &PcHeap,
    heap: usize,
    slot: &Due,
    view: Option<&TitleView>,
    frame: u64,
) -> Option<Verdict> {
    let address = view.and_then(placed_at)?;
    if ravana_watch::hooks::mapped(address, 1) {
        away::back(heap, slot.slot);
        return None;
    }
    let key = pc.built_key(slot.slot);
    if away::gone(heap, slot.slot, key, Instant::now()) {
        null_slot(host, pc, slot.slot, view, key);
        return Some(Verdict::Finished);
    }
    Some(Verdict::Fingerprinted {
        due: frame + AWAY_LOOK,
        print: slot.print.unwrap_or_default(),
    })
}

/// Whether the title texture at `resource` has its copy already.
///
/// # Safety
///
/// `resource` is a live object.
unsafe fn has_copy(resource: usize) -> bool {
    unsafe { copies::copy_of(resource, Ask::Peek) }.is_some()
}

/// The verdict on a slot made for a draw in `frame`, whose `print` says how
/// often it was looked at: looked at again at 4, 12, 40, 120 and 400
/// frames, then done.
fn looked(print: Option<Print>, frame: u64) -> Verdict {
    let looks = print.map_or(0, |print| print.looks);
    usize::try_from(looks)
        .ok()
        .and_then(|looks| LOOKS.get(looks))
        .map_or(Verdict::Finished, |&wait| Verdict::Fingerprinted {
            due: frame + wait,
            print: Print {
                digest: 1,
                looks: looks + 1,
                uploaded: frame,
                ..Print::default()
            },
        })
}

/// The texture pass over the title view heap at `heap` on `list`, spec 06
/// 3.20 at its plainest: the due slots in the backlog's order, at most
/// 4,096, 65,536 for a bake, each made for a draw, its texture's upload
/// asked of the list and decided at submission, while `budget`'s time and
/// bytes last; outside a bake the upload of a copy that holds a picture
/// is asked only when the write log and the digest of its memory say it
/// changed, `copies::ask_upload_ahead`, its bytes then counted. A bake's time is its own; another's shares the frame's 8 ms
/// with the frame's other passes, twice that over a 12 GiB card line with
/// room while the PC is not short of memory. Its bytes count on top of what
/// the frame's passes asked, the frame pass's being the frame's whole, and
/// are held to the prefetch limit unless for a bake or with the staging
/// window's bytes set by hand. A slot is looked at again at 4, 12, 40, 120
/// and 400 frames, then done; a slot showing no texture now is done at
/// once. The memory notices are taken into the backlog first, spec 05 3.19.
/// A slot of a placed texture whose memory is away is looked at again 4
/// frames on, its print kept, until spec 05 3.21's wait has passed, and is
/// then made null and done, its footprint kept so memory mapped there again
/// makes it due. A slot of a view the texture events serve is done at
/// once, its texture theirs. The pass alone asks for room, as the reference's does:
/// while the card has none, a slot whose texture has its copy is still
/// refreshed, the others are made with their copies in the PC's memory
/// while it has room and is not short of memory, else, with
/// `RAVANA_SHOWN_ALWAYS=1`, made with copies small, from the levels that
/// fit 256 KiB, 512 a pass with the rest left due, their bytes counted as
/// the small copies', and else held back, 4,000 frames over the
/// milliseconds since the last pass, from 16 to 256, the pass stopping
/// after 1,024 of them; slots held back are due at once when the card has
/// room again, and the room is looked at again every 32 MiB asked for. A slot
/// with room is made only while the PC's free commit admits a pass, and the
/// pass stops once an upload buffer was refused, as making the slot may
/// have found. A bake's uploads go in the list's own submission whatever
/// the staging window has spent, so the bake reads the textures it draws
/// from. The backlog's write counter is noted as the pass begins, so
/// [`has_news`] tells only of slots written since. Nothing for no view
/// heap or no PC heap.
///
/// # Safety
///
/// `heap` is 0 or a live title descriptor heap.
pub unsafe fn texture_pass(
    host: &Host,
    list: &mut HostList,
    heap: usize,
    budget: Budget,
    _publish: Option<&mut Publish>,
) -> Served {
    let Some((pc, title, state)) = (unsafe { pass_heaps(heap) }) else {
        return Served::default();
    };
    state
        .passed
        .store(state.shadow.counter(), Ordering::Release);
    let frame = crate::frames_begun();
    let baking = budget.bake || BAKING.load(Ordering::Relaxed);
    let (spent, nanos) = spent_in(frame);
    let hold = hold_back(since_last_pass());
    let mut rooms = room_at_start();
    let due = due_slots(state, frame, baking, rooms.0);
    let (budget, catching_up) = catch_up(budget, due.len(), baking);
    let most_bytes = pass_bytes(budget, spent);
    let began = Instant::now();
    let span = pass_span(
        u64::from(budget.milliseconds),
        (baking, catching_up),
        nanos,
        rooms.0 || rooms.1,
    );
    let deadline = began + span;
    let mut served = Served {
        ran: true,
        complete: true,
        bytes: 0,
    };
    let mut told = Vec::with_capacity(due.len());
    let mut made = Vec::with_capacity(due.len());
    let mut refusals = 0;
    let mut smalls = 0;
    let shown = crate::resource::room::shown_always();
    let mut next_look = ROOM_EVERY;
    let (held_back, most_refused) = refusal_rule();
    for slot in &due {
        if SPENT_BYTES.load(Ordering::Relaxed) >= most_bytes
            || Instant::now() >= deadline
            || refusals >= most_refused
        {
            served.complete = false;
            break;
        }
        if served.bytes >= next_look {
            rooms = self::rooms();
            next_look = served.bytes + ROOM_EVERY;
        }
        let view = title
            .handle(slot.slot)
            .and_then(|handle| unsafe { view_at(handle) });
        let Some(resource) = view
            .as_ref()
            .filter(|view| shows_texture(Some(*view)) && !registry_takes(view))
            .and_then(texture_object)
        else {
            told.push((slot.slot, slot.write, Verdict::Finished));
            continue;
        };
        if let Some(verdict) = away_verdict(host, &pc, heap, slot, view.as_ref(), frame) {
            told.push((slot.slot, slot.write, verdict));
            continue;
        }
        let copied = !rooms.0 && unsafe { has_copy(resource) };
        let Some(admitted) = admission(rooms, copied, REUPLOAD_WHEN_FULL.on(), shown) else {
            refusals += 1;
            if held_back {
                told.push((slot.slot, slot.write, Verdict::NoRoom { due: frame + hold }));
            }
            continue;
        };
        let small = admitted == Admitted::Small;
        let making = Instant::now();
        if (small && smalls >= SMALL_PER_PASS)
            || !make_admitted(
                host,
                (&pc, title),
                slot.slot,
                (baking, admitted == Admitted::Pc),
            )
        {
            served.complete = false;
            break;
        }
        smalls += usize::from(small);
        let bytes = unsafe { upload_bytes(host, list, view.as_ref(), resource, (baking, small)) };
        served.bytes += bytes;
        SPENT_BYTES.fetch_add(bytes, Ordering::Relaxed);
        count_made(bytes, small, making.elapsed());
        made.push((slot.slot, slot.write));
        told.push((slot.slot, slot.write, looked(slot.print, frame)));
    }
    state
        .backlog
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .tell_served(&told, &made, frame);
    count_time(began, baking);
    served
}

mod by_memory;
mod job;
mod keep;
mod phases;
mod quiet;

pub use job::Coming;
pub use quiet::BufferMark;

#[cfg(test)]
pub(crate) use job::TESTED as JOB_TESTED;
#[cfg(test)]
pub(crate) use keep::{TESTED as KEEP_TESTED, counted as kept_counted};
#[cfg(test)]
pub(crate) use phases::events_counted;
#[cfg(test)]
pub(crate) use phases::taken as phases_taken;
#[cfg(test)]
pub(crate) use quiet::{TESTED as QUIET_TESTED, differed_here as quiet_differed};

/// The slots of the title view heap `heap` named to its buffer pass since
/// it last looked, and those the pass holds a range or a buffer object's
/// copy for, both left as they are, for the tests.
#[cfg(test)]
pub(crate) fn buffer_marks(heap: &DescriptorHeap) -> (Vec<u32>, Vec<u32>) {
    state_of(heap).map_or_else(Default::default, |state| {
        (
            state.changed_buffers.marked(|_| true),
            state.asking.marked(|_| true),
        )
    })
}

#[cfg(test)]
mod tests;

/// Whether texture events or the registry serve `view`, a placed view of a
/// texture, so the texture pass takes its slot as done: the events' slices
/// take every such view while on; the registry those with an entry, made
/// again after the drain that copies their texture.
fn registry_takes(view: &TitleView) -> bool {
    match view {
        TitleView::Placed {
            unordered: false,
            resource,
            view,
        } if crate::resource::events::placing::takes(resource, view) => true,
        _ => crate::resource::events::takes(view),
    }
}
