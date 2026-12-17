//! Views made once per record into the staged region of a shader-visible
//! view heap, for the tables read through lists, `RAVANA_TABLE_LISTS`: a
//! list names an entry's staged slot where a table made afresh had a view
//! made per entry per call in the list's scratch slots. A record's view is
//! made the first time a list asks for it, into a free slot of the region,
//! under its shard's lock so it is made once, and found by its record by
//! every list after while what it shows stands, as views kept per record
//! stand: until its copy of title memory answers no more for its memory,
//! its texture's copy is taken out of its slot or its registry texture
//! leaves, an event makes its record's slot again or null, or no list asked
//! for it for eight frames, two for a view made at the game's write of its
//! record with `RAVANA_STAGED_AHEAD_IDLE`, on unless 0, as such a view
//! shows a draw's own memory and its draw asks for it once: with
//! `RAVANA_STAGED_SWEEPS`, on unless 0, a
//! thread of its own ends such views within four frames more, looking at a
//! share of each region's index every frame, where the meter ended them once
//! a second, so a busy frame's views no longer fill the region for a second
//! and leave the views asked for after no slot. A view found again is found
//! with no lock: a front of places, each the address of one standing view
//! picked by a hash of its record, is read with one atomic load, and only a
//! miss takes the record's shard. With `RAVANA_STAGED_BY_REGION`, on unless
//! 0, a view of title memory or constants stands while no move of the memory
//! table's answers came over its own memory; without it, any move of the
//! answers ends it. With `RAVANA_STAGED_STOOD`, on unless 0, such a view
//! found standing by its regions keeps the answers it stood at, and a find
//! at those answers takes it as standing with no look at its regions,
//! which for a view of a large buffer are hundreds. With
//! `RAVANA_STAGED_MIRRORED`, on unless 0, a list also
//! names a record's staged view for a slot the card's heap mirrors when
//! that slot's card view was made from another record, so the draw does
//! not make the slot again. With `RAVANA_STAGED_READY=1`, off by default, a list
//! readies a record whose staged view its front holds from what the view
//! kept, the view its record names and what it shows, rather than decode
//! the record and look the texture's copy up again. With
//! `RAVANA_STAGED_SEEN`, on unless 0, a list readies a staged slot it named
//! from the view made into it, which the slot shows while the list is
//! live, and only once while what keeps it ready stands, as
//! `crate::draw::seen` keeps it. A view that stands no
//! more leaves the index and the front first and then waits, its slot and what it shows with it,
//! until every list that may have named it has ended: a list is live from
//! its first ask,
//! with a serial of a count that only grows, until the card has run it or it
//! is reset, and an ended view waits for every live list whose serial is at
//! or below the count when it ended. A list made live later cannot find it.
//! So a slot a live list named shows the same view until the list ends, with
//! nothing held per list. A full region, or a view that cannot be kept
//! (one held back, levels in waiting), is the caller's to make in a slot of
//! its own. With `RAVANA_TABLE_LISTS_CHECK=1` one table list in 16 a list
//! makes has its staged views checked against views made afresh. With
//! `RAVANA_VIEWS_AHEAD`, on unless 0, the view of a placed buffer the game
//! writes into a heap with a region is made at the write, on the game's
//! thread, and found standing at the bind ([`ahead`]). A line a second
//! counts the views made, found, ended, checked and waiting, the views
//! made by kind, the views found standing no more by reason, the views
//! ended by reason, and the views made at the game's write.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::hash::BuildHasherDefault;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use ravana_core::switches::{Flag, Number, Rule};

use super::pc::Held;
use super::view::TitleView;

/// Whether descriptor tables read at places programs name outright are read
/// through lists: `RAVANA_TABLE_LISTS`, on unless 0.
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "tests read tables through lists only as each test says"
    )
)]
static TABLE_LISTS: Flag = Flag::new("RAVANA_TABLE_LISTS", Rule::OnUnlessZero);

/// Whether one table list in 16 a list makes is checked:
/// `RAVANA_TABLE_LISTS_CHECK=1`.
#[cfg_attr(
    test,
    expect(dead_code, reason = "tests check lists only as each test says")
)]
static LISTS_CHECK: Flag = Flag::new("RAVANA_TABLE_LISTS_CHECK", Rule::OnlyIfOne);

/// One table list made in this many is checked.
#[cfg(not(test))]
const CHECKED_ONE_IN: u32 = 16;

#[cfg(not(test))]
thread_local! {
    /// This thread's table lists made since its last check.
    static MADE_HERE: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Whether a staged view of title memory or constants stands while no move
/// of the memory table's answers came over its own memory:
/// `RAVANA_STAGED_BY_REGION`, on unless 0.
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "tests stand views by region only as each test says"
    )
)]
static BY_REGION: Flag = Flag::new("RAVANA_STAGED_BY_REGION", Rule::OnUnlessZero);

/// Whether a staged view found standing by its regions keeps the answers it
/// stood at, so a find at those answers looks at no region:
/// `RAVANA_STAGED_STOOD`, on unless 0.
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "tests keep the answers views stood at only as each test says"
    )
)]
static STOOD: Flag = Flag::new("RAVANA_STAGED_STOOD", Rule::OnUnlessZero);

/// Whether a list names a record's staged view for a mirrored slot whose
/// card view was made from another record: `RAVANA_STAGED_MIRRORED`, on
/// unless 0.
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "tests stage views for mirrored slots only as each test says"
    )
)]
static MIRRORED: Flag = Flag::new("RAVANA_STAGED_MIRRORED", Rule::OnUnlessZero);

/// Whether a list readies a record whose staged view the front holds from
/// what that view kept: `RAVANA_STAGED_READY`, only with 1.
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "tests ready records from staged views only as each test says"
    )
)]
static READY: Flag = Flag::new("RAVANA_STAGED_READY", Rule::OnlyIfOne);

/// The slots a view heap's staged region takes of its scratch slots:
/// `RAVANA_STAGED_SLOTS`.
static STAGED_SLOTS: Number = Number::new("RAVANA_STAGED_SLOTS");

/// The least slots the ring lists take scratch slots of keeps past a
/// staged region.
const LEAST_RING: u32 = 1 << 15;

#[cfg(test)]
thread_local! {
    /// What the tests take [`lists_on`] to say on their thread.
    pub(crate) static TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Whether the tests take every table list made on their thread to be
    /// checked.
    pub(crate) static CHECK_TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// What the tests take [`by_region`] to say on their thread.
    pub(crate) static BY_REGION_TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// What the tests take [`stood_kept`] to say on their thread.
    pub(crate) static STOOD_TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    /// What the tests take [`mirrored`] to say on their thread.
    pub(crate) static MIRRORED_TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Whether the tests on this thread look views up through the front.
    pub(crate) static FRONT_TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    /// What the tests take [`ready_kept`] to say on their thread.
    pub(crate) static READY_TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    /// What the tests take [`sweeps_on`] to say on their thread.
    pub(crate) static SWEEPS_TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether views are looked up through a region's front first: always, but
/// in tests as the test thread says, so a bench can time both ways.
fn front_on() -> bool {
    #[cfg(test)]
    {
        FRONT_TESTED.get()
    }
    #[cfg(not(test))]
    {
        true
    }
}

/// Whether descriptor tables read at places programs name outright are read
/// through lists: `RAVANA_TABLE_LISTS`, on unless 0; in tests only as the
/// test on the thread says.
pub fn lists_on() -> bool {
    #[cfg(test)]
    {
        TESTED.get()
    }
    #[cfg(not(test))]
    {
        TABLE_LISTS.on()
    }
}

/// Whether the table list this thread just made is to be checked: with
/// `RAVANA_TABLE_LISTS_CHECK=1` the first of every 16 it makes; in tests
/// every one, while the test on the thread says.
pub fn check_due() -> bool {
    #[cfg(test)]
    {
        CHECK_TESTED.get()
    }
    #[cfg(not(test))]
    {
        LISTS_CHECK.on()
            && MADE_HERE.with(|made| {
                let turn = made.get();
                made.set(turn.wrapping_add(1));
                turn % CHECKED_ONE_IN == 0
            })
    }
}

/// Counts a staged view checked, and found to differ from its view made
/// afresh when `differs`.
pub fn checked(differs: bool) {
    count(CHECKED);
    if differs {
        count(DIFFERED);
    }
}

/// The slots a view heap of `scratch` scratch slots gives its staged region
/// where tables are read through lists: `RAVANA_STAGED_SLOTS` where it gives
/// a number, else half of them, the ring keeping at least 32,768 either way;
/// none with lists off.
pub fn slots_for(scratch: u32) -> u32 {
    if !lists_on() {
        return 0;
    }
    STAGED_SLOTS
        .get()
        .and_then(|asked| u32::try_from(asked).ok())
        .unwrap_or(scratch / 2)
        .min(scratch.saturating_sub(LEAST_RING))
}

/// Whether a staged view of title memory or constants stands while no move
/// of the memory table's answers came over its own memory:
/// `RAVANA_STAGED_BY_REGION`, on unless 0. In tests, the test thread
/// decides.
pub fn by_region() -> bool {
    #[cfg(test)]
    {
        BY_REGION_TESTED.get()
    }
    #[cfg(not(test))]
    {
        BY_REGION.on()
    }
}

/// Whether a staged view found standing by its regions keeps the answers it
/// stood at: `RAVANA_STAGED_STOOD`, on unless 0. In tests, the test thread
/// decides.
pub fn stood_kept() -> bool {
    #[cfg(test)]
    {
        STOOD_TESTED.get()
    }
    #[cfg(not(test))]
    {
        STOOD.on()
    }
}

/// Whether a list names a record's staged view for a mirrored slot whose
/// card view was made from another record: `RAVANA_STAGED_MIRRORED`, on
/// unless 0. In tests, the test thread decides.
pub fn mirrored() -> bool {
    #[cfg(test)]
    {
        MIRRORED_TESTED.get()
    }
    #[cfg(not(test))]
    {
        MIRRORED.on()
    }
}

/// Whether a list readies a record whose staged view the front holds from
/// what that view kept: `RAVANA_STAGED_READY`, only with 1. In tests, the
/// test thread decides.
pub fn ready_kept() -> bool {
    #[cfg(test)]
    {
        READY_TESTED.get()
    }
    #[cfg(not(test))]
    {
        READY.on()
    }
}

/// Counts a staged view a list named for a mirrored slot whose card view
/// was made from another record.
pub fn named_for_mirrored() {
    count(FOR_MIRRORED);
}

/// Whether a staged view showing `held`, known to stand at the table's
/// answers `made_at`, those it was made at or with `RAVANA_STAGED_STOOD`
/// the latest it was found standing at (none for a view of anything but
/// title memory or constants), over the title memory `span` (address and
/// bytes, none for 0 bytes), stands with the answers at `answers`. What it
/// shows must still be there, and its copy of title memory must still
/// answer for its memory: the answers are the ones it is known to stand
/// at, or, with [`by_region`], no move came over its own memory since. A
/// view that stands no more is counted by why.
pub fn stands(held: Option<&Held>, made_at: Option<u64>, answers: u64, span: (u64, u64)) -> bool {
    let Some(why) = stale_reason(held, made_at, answers, span) else {
        return true;
    };
    count(why);
    false
}

/// Why a staged view showing `held`, known to stand at the table's answers
/// `made_at`, over the title memory `span`, stands no more with the answers
/// at `answers`, as [`stands`] judges it, by the count of the reason; none
/// while it stands.
fn stale_reason(
    held: Option<&Held>,
    made_at: Option<u64>,
    answers: u64,
    span: (u64, u64),
) -> Option<usize> {
    if super::kept::gone_from(held) {
        return Some(STALE_GONE);
    }
    let made_at = made_at?;
    let (start, bytes) = span;
    let stood = made_at == answers
        || (by_region()
            && bytes != 0
            && crate::memory::table::answers_over(start, bytes) <= made_at);
    (!stood).then_some(STALE_ANSWERS)
}

/// The shards of a region's index, by record.
const SHARDS: usize = 64;

/// The places of a region's front, a power of two: four for each view a
/// busy frame makes and keeps standing eight frames, so few standing views
/// share a place and find each other's gone.
const FRONT: usize = 1 << 18;

/// A shard of a region's index: its views by record, hashed through
/// [`crate::list::host::Spread`].
type Shard = Mutex<HashMap<u64, Arc<Entry>, BuildHasherDefault<crate::list::host::Spread>>>;

/// Notes a use at `frame` in `used`, written only when it is another
/// frame's, so a view's word is written once a frame.
fn touch(used: &AtomicU64, frame: u64) {
    if used.load(Ordering::Relaxed) != frame {
        used.store(frame, Ordering::Relaxed);
    }
}

/// The frames a staged view no list asked for stands before it ends.
const IDLE_FRAMES: u64 = 8;

/// The frames a staged view made at the game's write of its record stands
/// once no list asked for it, with `RAVANA_STAGED_AHEAD_IDLE`.
const AHEAD_IDLE_FRAMES: u64 = 2;

/// Whether a staged view made at the game's write of its record ends once
/// no list asked for it in two frames: `RAVANA_STAGED_AHEAD_IDLE`, on unless
/// 0.
static AHEAD_IDLE: Flag = Flag::new("RAVANA_STAGED_AHEAD_IDLE", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// What [`ahead_idle`] returns on this test thread.
    pub(crate) static AHEAD_IDLE_TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether a staged view made at the game's write of its record ends once
/// no list asked for it in two frames, `RAVANA_STAGED_AHEAD_IDLE`, on unless
/// 0; in tests as the test thread says.
fn ahead_idle() -> bool {
    #[cfg(test)]
    {
        AHEAD_IDLE_TESTED.get()
    }
    #[cfg(not(test))]
    {
        AHEAD_IDLE.on()
    }
}

/// The switch as set, whatever a test thread says, for benches that sweep
/// as the game does.
#[cfg(test)]
pub(crate) fn ahead_idle_switched() -> bool {
    AHEAD_IDLE.on()
}

/// The frames a staged view no list asked for stands before it ends: two
/// for one made at the game's write with `RAVANA_STAGED_AHEAD_IDLE` (the
/// switch's value `short`), eight for any other.
const fn idle_frames(made_ahead: bool, short: bool) -> u64 {
    if made_ahead && short {
        AHEAD_IDLE_FRAMES
    } else {
        IDLE_FRAMES
    }
}

/// Whether a thread of its own ends the idle staged views every frame, a
/// share of each region's index at a time: `RAVANA_STAGED_SWEEPS`, on unless
/// 0; else the meter ends them once a second.
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "tests sweep staged views every frame only as each test says"
    )
)]
static SWEEPS: Flag = Flag::new("RAVANA_STAGED_SWEEPS", Rule::OnUnlessZero);

/// The frames in which the sweeping thread looks at every shard of a
/// region's index once.
const SWEEP_FRAMES: u64 = 4;

/// How long the sweeping thread rests between its looks at the frame count.
const SWEEP_REST: std::time::Duration = std::time::Duration::from_millis(2);

/// Whether the sweeping thread could not start, so the meter ends idle
/// views once a second as before.
static SWEEPS_FAILED: AtomicBool = AtomicBool::new(false);

/// Whether a thread of its own ends the idle staged views every frame:
/// `RAVANA_STAGED_SWEEPS`, on unless 0. In tests, the test thread decides.
fn sweeps_on() -> bool {
    #[cfg(test)]
    {
        SWEEPS_TESTED.get()
    }
    #[cfg(not(test))]
    {
        SWEEPS.on()
    }
}

/// Whether the sweeping thread ends the idle staged views: the switch on
/// and the thread started.
fn sweeping() -> bool {
    sweeps_on() && !SWEEPS_FAILED.load(Ordering::Relaxed)
}

/// What a region's maker made of a record: what its view shows, whether it
/// may be kept (made whole, none held back and no levels in waiting), the
/// title memory it reads as address and bytes, 0 bytes for none, and the
/// view the record names, as decoded to make it; none for a constant view.
pub type Made = (Option<Held>, bool, (u64, u64), Option<TitleView>);

/// What came of a view made ahead of any list's ask, [`Region::make_ahead`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ahead {
    /// It was made, and stands for the first list to ask.
    Made,
    /// A view of the record stood already.
    Standing,
    /// None was made: no slot was free, or none could be made or kept.
    Unmade,
}

/// A staged view: its record, its slot, what it shows, the card address a
/// constant view reads, for a view of title memory or a constant view the
/// table's answers it was made at, the latest it was found standing at and
/// the title memory it reads, the view its record names, and the frame a
/// list last asked for it. Read through a region's front with no lock, so
/// nothing in it changes but its last use and the answers it stood at.
#[derive(Debug)]
struct Entry {
    /// Its record.
    key: u64,
    /// Its slot, a slot of the heap.
    slot: u32,
    /// The card address a constant view reads, 0 for any other view.
    at: u64,
    /// What it shows.
    held: Option<Held>,
    /// The table's answers it was made at, none for a view of anything but
    /// title memory or constants.
    answers: Option<u64>,
    /// The latest table's answers it was found standing at, no move having
    /// come over its memory since it was made: those it was made at at
    /// first.
    stood: AtomicU64,
    /// The title memory it reads, as address and bytes, 0 bytes for none.
    span: (u64, u64),
    /// The view its record names, as decoded to make it; none for a
    /// constant view.
    view: Option<TitleView>,
    /// The frame a list last asked for it in.
    used: AtomicU64,
    /// Whether it was made at the game's write of its record and no list
    /// found it yet.
    ahead: AtomicBool,
    /// Whether it was made at the game's write of its record.
    made_ahead: bool,
}

impl Entry {
    /// Counts it found by a list for the first time where it was made at
    /// the game's write of its record.
    fn found_ahead(&self) {
        if self.ahead.load(Ordering::Relaxed) && self.ahead.swap(false, Ordering::Relaxed) {
            count(FOUND_AHEAD);
        }
    }

    /// The table's answers it is known to stand at, none for a view of
    /// anything but title memory or constants: with `RAVANA_STAGED_STOOD`
    /// the latest it was found standing at, else those it was made at. No
    /// move came over its memory between the two, so a move over it after
    /// either is a move after the one it was made at.
    fn answers_at(&self) -> Option<u64> {
        let made = self.answers?;
        Some(if stood_kept() {
            made.max(self.stood.load(Ordering::Acquire))
        } else {
            made
        })
    }

    /// Notes that it was found standing with the table's answers at
    /// `answers`, read before it was judged, with `RAVANA_STAGED_STOOD`:
    /// every move up to them was seen against its regions then.
    fn stood_at(&self, answers: u64) {
        if self.answers.is_some() && stood_kept() && self.stood.load(Ordering::Relaxed) < answers {
            self.stood.fetch_max(answers, Ordering::Release);
        }
    }
}

/// A staged view a list found in its region's front to ready its record
/// from: the view the record names and what it shows, read where they lie
/// with no count taken, as [`Region::take`] reads a view there, and the
/// title memory it reads. They stay while the list that found them is
/// live, as a view leaves the front before it waits for every list live
/// when it ended.
#[derive(Debug, Clone, Copy)]
pub struct Kept {
    /// The view its record names.
    view: std::ptr::NonNull<TitleView>,
    /// What it shows; none for nothing.
    held: Option<std::ptr::NonNull<Held>>,
    /// The title memory it reads, as address and bytes, 0 bytes for none.
    span: (u64, u64),
}

impl Kept {
    /// The view its record names and what it shows.
    ///
    /// # Safety
    ///
    /// The list that found it is live still, as it is all through readying
    /// a table: only its reset, or the card having run it, ends it.
    pub unsafe fn parts<'a>(self) -> (&'a TitleView, Option<&'a Held>) {
        let view = unsafe { self.view.as_ref() };
        let held = self.held.map(|held| unsafe { held.as_ref() });
        (view, held)
    }

    /// The title memory it reads, as address and bytes, 0 bytes for none.
    pub fn span(self) -> (u64, u64) {
        self.span
    }
}

/// The view made into a staged slot a list named while live, read where it
/// lies with no count taken, as [`Region::named`] finds it: it stays while
/// the list stays live.
#[derive(Debug, Clone, Copy)]
pub struct Named {
    /// The view.
    entry: std::ptr::NonNull<Entry>,
}

/// What the view made into a staged slot is: whether it is a constant view,
/// the view its record names (none for a constant view), what it shows,
/// and the title memory it reads, as address and bytes, 0 bytes for none.
pub type NamedParts<'a> = (bool, Option<&'a TitleView>, Option<&'a Held>, (u64, u64));

impl Named {
    /// What the view is.
    ///
    /// # Safety
    ///
    /// The list that named the slot is live still, as it is all through
    /// readying a table: only its reset, or the card having run it, ends
    /// it.
    pub unsafe fn parts<'a>(self) -> NamedParts<'a> {
        let entry = unsafe { self.entry.as_ref() };
        (
            entry.at != 0,
            entry.view.as_ref(),
            entry.held.as_ref(),
            entry.span,
        )
    }

    /// Whether what the view shows went: a texture's copy taken out or a
    /// registry texture that left, for which a find would take the view as
    /// standing no more.
    ///
    /// # Safety
    ///
    /// As for [`Named::parts`]: the list that named the slot is live still.
    pub unsafe fn gone(self) -> bool {
        super::kept::gone_from(unsafe { self.entry.as_ref() }.held.as_ref())
    }

    /// The record the view was made from and the card address a constant
    /// view reads, 0 for any other view: two views alike in both show the
    /// same.
    ///
    /// # Safety
    ///
    /// As for [`Named::parts`]: the list that named the slot is live still.
    pub unsafe fn made_from(self) -> (u64, u64) {
        let entry = unsafe { self.entry.as_ref() };
        (entry.key, entry.at)
    }
}

/// Why staged views end, for the line's counts.
#[derive(Debug, Clone, Copy)]
enum End {
    /// Found standing no more.
    Stale,
    /// Made by two lists at once, the one not kept.
    Raced,
    /// An event made its record's slot again or null.
    Event,
    /// What it showed gave way.
    Holding,
    /// No list asked for it for eight frames.
    Idle,
    /// Made at the game's write of its record, no list asked for it for two
    /// frames, `RAVANA_STAGED_AHEAD_IDLE`.
    AheadIdle,
}

impl End {
    /// Whether views end for this reason on the list threads, which count
    /// often enough to fill their batches: found stale and raced. The idle
    /// sweep runs where the meter speaks, on its own thread or the present
    /// thread, and events on the game's threads, so those ends are counted
    /// at once.
    const fn batched(self) -> bool {
        matches!(self, Self::Stale | Self::Raced)
    }

    /// Whether a view ended for this reason may have shown something else
    /// from then on, which [`changes`] counts: one found standing no more,
    /// one an event met and one whose holding gave way, not an idle one or
    /// one raced, which a list that named it still finds right.
    const fn changed(self) -> bool {
        matches!(self, Self::Stale | Self::Event | Self::Holding)
    }

    /// Where [`COUNTS`] counts views ended for this reason.
    const fn counted(self) -> usize {
        match self {
            Self::Stale => STALE,
            Self::Raced => ENDED_RACED,
            Self::Event => ENDED_EVENT,
            Self::Holding => ENDED_HOLDING,
            Self::Idle => ENDED_IDLE,
            Self::AheadIdle => ENDED_AHEAD_IDLE,
        }
    }
}

/// A region's free slots: those given back, the last first, and the first
/// never handed out.
#[derive(Debug, Default)]
struct Free {
    /// Slots given back.
    given: Vec<u32>,
    /// The first slot, from the region's first, never handed out.
    next: u32,
}

/// A region's slots: those free, and for each the view made into it, put
/// as the view is made and taken away as the slot goes back, so a list
/// that named the slot while live reads there the view the slot shows.
#[derive(Debug)]
struct Slots {
    /// The region's first slot, a slot of the heap.
    first: u32,
    /// The free slots.
    free: Mutex<Free>,
    /// The view made into each slot, from the first; null for none.
    views: Box<[AtomicPtr<Entry>]>,
}

impl Slots {
    /// The place of the view made into heap slot `slot`; none for a slot
    /// outside the region.
    fn view_of(&self, slot: u32) -> Option<&AtomicPtr<Entry>> {
        let within = usize::try_from(slot.checked_sub(self.first)?).ok()?;
        self.views.get(within)
    }

    /// Notes `entry` as the view made into its slot.
    fn name(&self, entry: &Arc<Entry>) {
        if let Some(place) = self.view_of(entry.slot) {
            place.store(Arc::as_ptr(entry).cast_mut(), Ordering::Release);
        }
    }

    /// Gives the slot of `entry` back, the view taken away from it first.
    fn give_back(&self, entry: &Entry) {
        if let Some(place) = self.view_of(entry.slot) {
            let _ = place.compare_exchange(
                std::ptr::from_ref(entry).cast_mut(),
                std::ptr::null_mut(),
                Ordering::AcqRel,
                Ordering::Acquire,
            );
        }
        locked(&self.free).given.push(entry.slot);
    }
}

/// A view that ended, waiting for the lists that may have named it or read
/// it through the front: the view, whose slot goes back to its region's
/// free slots when this is dropped, and what it showed with the view.
#[derive(Debug)]
struct Ended {
    /// The view.
    entry: Arc<Entry>,
    /// Its region's slots.
    slots: Arc<Slots>,
}

impl Drop for Ended {
    /// Gives the view's slot back to its region; what it showed goes with
    /// the view.
    fn drop(&mut self) {
        self.slots.give_back(&self.entry);
        WAITING.fetch_sub(1, Ordering::Relaxed);
    }
}

/// The views of every region that ended and wait for lists now.
static WAITING: AtomicU64 = AtomicU64::new(0);

/// A region's order of lists: the last serial given, the serials of the
/// live lists, and the views that ended, each with the serial given last
/// when it ended, in that order. The serial is given and the stamp read
/// under its lock, so whichever of a list made live and a view ending took
/// it first, the other sees what it did.
#[derive(Debug, Default)]
pub struct Order {
    /// The last serial given, 0 for none.
    serial: u64,
    /// The serials of the live lists.
    live: BTreeSet<u64>,
    /// The views that ended, with their stamps.
    ended: VecDeque<(u64, Ended)>,
}

impl Order {
    /// The ended views no live list may have named: those stamped below
    /// every live list's serial, taken out to be dropped outside the lock.
    fn ready(&mut self) -> Vec<Ended> {
        let oldest = self.live.first().copied().unwrap_or(u64::MAX);
        let mut ready = Vec::new();
        while self.ended.front().is_some_and(|&(stamp, _)| stamp < oldest) {
            if let Some((_, ended)) = self.ended.pop_front() {
                ready.push(ended);
            }
        }
        ready
    }
}

/// `mutex` locked, its poison ignored.
fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How many kinds of count the line takes.
const KINDS: usize = 30;

/// Views made, found, ended, found standing no more, checked and found by a
/// check to differ, since the line, by [`MADE`], [`FOUND`], [`ENDED`],
/// [`STALE`], [`CHECKED`] and [`DIFFERED`]; then the views found standing
/// no more by reason, the views ended by reason, and the views made by
/// kind.
static COUNTS: [AtomicU64; KINDS] = [const { AtomicU64::new(0) }; KINDS];

thread_local! {
    /// This thread's counts not yet added to [`COUNTS`].
    static HELD: crate::output::tally::Held<KINDS> = const { crate::output::tally::Held::new() };
}

/// What the staged views did since the last ask, for benches: views made,
/// found, made at the game's calls, found by a list for the first time
/// after being made so, the game's calls whose view stood already, its
/// writes into no heap with a staged region, its binds and writes handed
/// to the views' own thread, the views asked for that found no free slot,
/// the views named for mirrored slots whose card views showed other
/// records, and the slots lists named again for records they had found the
/// slots of.
#[cfg(test)]
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Told {
    /// Views made.
    pub(crate) made: u64,
    /// Views found.
    pub(crate) found: u64,
    /// Views made at the game's calls.
    pub(crate) made_ahead: u64,
    /// Views made at the game's calls found by a list for the first time.
    pub(crate) found_ahead: u64,
    /// The game's calls whose view stood already.
    pub(crate) ahead_standing: u64,
    /// The game's writes into no heap with a staged region.
    pub(crate) ahead_elsewhere: u64,
    /// The game's binds and writes handed to the views' own thread.
    pub(crate) handed: u64,
    /// Views asked for that found no free slot.
    pub(crate) refused: u64,
    /// Staged views lists named for mirrored slots whose card views were
    /// made from other records.
    pub(crate) for_mirrored: u64,
    /// Staged slots lists named again for records they had found the slots
    /// of.
    pub(crate) named_again: u64,
}

/// What the staged views did since the last ask, counted from zero again,
/// for benches; what a thread holds back in its batch not yet among it.
#[cfg(test)]
pub(crate) fn take_told() -> Told {
    let counts = COUNTS
        .each_ref()
        .map(|counted| counted.swap(0, Ordering::Relaxed));
    Told {
        made: counts[MADE],
        found: counts[FOUND],
        made_ahead: counts[MADE_AHEAD],
        found_ahead: counts[FOUND_AHEAD],
        ahead_standing: counts[AHEAD_STANDING],
        ahead_elsewhere: counts[AHEAD_ELSEWHERE],
        handed: counts[APART_HANDED],
        refused: counts[REFUSED],
        for_mirrored: counts[FOR_MIRRORED],
        named_again: counts[NAMED_AGAIN],
    }
}

/// Where [`COUNTS`] counts views made at the game's write of their record,
/// `RAVANA_VIEWS_AHEAD`.
const MADE_AHEAD: usize = 22;

/// Where [`COUNTS`] counts views made at the game's write found by a list
/// for the first time.
const FOUND_AHEAD: usize = 23;

/// Where [`COUNTS`] counts the game's writes of records whose view stood
/// already.
const AHEAD_STANDING: usize = 24;

/// Where [`COUNTS`] counts the game's writes of views of placed buffers
/// into no heap with a staged region, left to the bind.
const AHEAD_ELSEWHERE: usize = 25;

/// Where [`COUNTS`] counts the game's binds and writes handed to the views'
/// own thread, `RAVANA_VIEWS_APART`.
const APART_HANDED: usize = 26;

/// Where [`COUNTS`] counts the game's binds and writes its queue for the
/// views' own thread was too full to take, left to the lists.
const APART_DROPPED: usize = 27;

/// Where [`COUNTS`] counts the staged slots a list named again for a record
/// it had found the slot of, with no look at its region,
/// `RAVANA_RECORD_SLOTS`.
const NAMED_AGAIN: usize = 28;

/// Where [`COUNTS`] counts views made at the game's write ended after two
/// frames no list asked for them, `RAVANA_STAGED_AHEAD_IDLE`.
const ENDED_AHEAD_IDLE: usize = 29;

/// Counts a staged slot a list named again for a record it had found the
/// slot of, `RAVANA_RECORD_SLOTS`.
pub fn named_again() {
    count(NAMED_AGAIN);
}

/// Where [`COUNTS`] counts views made.
const MADE: usize = 0;

/// Where [`COUNTS`] counts views found.
const FOUND: usize = 1;

/// Where [`COUNTS`] counts views ended.
const ENDED: usize = 2;

/// Where [`COUNTS`] counts views found standing no more.
const STALE: usize = 3;

/// Where [`COUNTS`] counts views checked.
const CHECKED: usize = 4;

/// Where [`COUNTS`] counts views a check found to differ.
const DIFFERED: usize = 5;

/// Where [`COUNTS`] counts views found standing no more because their
/// texture's copy or registry texture left.
const STALE_GONE: usize = 6;

/// Where [`COUNTS`] counts views found standing no more because the memory
/// table's answers moved.
const STALE_ANSWERS: usize = 7;

/// Where [`COUNTS`] counts constant views found standing no more because
/// their constants lie at another card address now.
const STALE_MOVED: usize = 8;

/// Where [`COUNTS`] counts views ended by an event on their record.
const ENDED_EVENT: usize = 9;

/// Where [`COUNTS`] counts views ended because what they showed gave way.
const ENDED_HOLDING: usize = 10;

/// Where [`COUNTS`] counts views ended after eight frames no list asked
/// for them.
const ENDED_IDLE: usize = 11;

/// Where [`COUNTS`] counts views ended because another list made the same
/// record at once.
const ENDED_RACED: usize = 12;

/// Where [`COUNTS`] counts constant views made.
const MADE_CONSTANT: usize = 13;

/// Where [`COUNTS`] counts views of title memory made.
const MADE_MEMORY: usize = 14;

/// Where [`COUNTS`] counts views of textures made, registry textures among
/// them.
const MADE_TEXTURE: usize = 15;

/// Where [`COUNTS`] counts views made that show nothing kept.
const MADE_OTHER: usize = 16;

/// Where [`COUNTS`] counts staged views lists named for mirrored slots
/// whose card views were made from other records.
const FOR_MIRRORED: usize = 17;

/// Where [`COUNTS`] counts records lists readied from their staged views.
const READIED: usize = 18;

/// Where [`COUNTS`] counts staged slots lists readied from the views made
/// into them, `RAVANA_STAGED_SEEN`.
const FROM_SLOTS: usize = 19;

/// Where [`COUNTS`] counts staged slots a list found readied whose
/// readying again asked something new, `RAVANA_STAGED_SEEN_CHECK`.
const SLOTS_DIFFERED: usize = 20;

/// Where [`COUNTS`] counts views a list asked for that found no free slot
/// to be made into, every slot of the region standing or waiting.
const REFUSED: usize = 21;

/// Counts a staged slot a list readied from the view made into it.
pub fn readied_from_slot() {
    count(FROM_SLOTS);
}

/// Counts a staged slot a list found readied whose readying again asked
/// something new.
pub fn slot_differed() {
    count_now(SLOTS_DIFFERED);
}

/// Whether the line was given to the meter.
static SPEAKING: AtomicBool = AtomicBool::new(false);

/// Counts one at `which` of [`COUNTS`], held on this thread a while, the
/// line given to the meter at the first.
fn count(which: usize) {
    speaking();
    crate::output::tally::add(&HELD, &COUNTS, which);
}

/// Counts one at `which` of [`COUNTS`] at once, for a thread that counts too
/// seldom to fill a batch, the line given to the meter at the first.
fn count_now(which: usize) {
    speaking();
    if let Some(total) = COUNTS.get(which) {
        total.fetch_add(1, Ordering::Relaxed);
    }
}

/// Gives the line to the meter, the first time.
fn speaking() {
    if !SPEAKING.load(Ordering::Relaxed) && !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
}

/// The views of every region ended so far because what they show changed or
/// may have: found standing no more, ended by an event on their record, or
/// as what they held gave way; the idle and raced ones are not counted, as
/// a list that named either still finds it right.
static CHANGED: AtomicU64 = AtomicU64::new(0);

/// The views of every region ended so far because what they show changed or
/// may have, read with the ends before it: a list that read the count before
/// it took a view and finds it unmoved now knows no such view ended since,
/// as a view ends only after it left the index and the front.
pub fn changes() -> u64 {
    CHANGED.load(Ordering::Acquire)
}

/// Whether `held`, what a staged view shows, is a texture's copy or a
/// registry texture, which can go with no move of the memory table's answers
/// and no end counted by [`changes`].
fn shows_texture(held: Option<&Held>) -> bool {
    matches!(held, Some(Held::Texture(_) | Held::Registry(_)))
}

/// Where [`COUNTS`] counts a view made: by its card address `at` for a
/// constant view, else by what it shows, `held`.
fn made_kind(at: u64, held: Option<&Held>) -> usize {
    if at != 0 {
        return MADE_CONSTANT;
    }
    match held {
        Some(Held::Memory(_)) => MADE_MEMORY,
        Some(Held::Texture(_) | Held::Registry(_)) => MADE_TEXTURE,
        None => MADE_OTHER,
    }
}

/// A list's places in the orders of the regions it asked: in each, its
/// serial. A list is made live in a region's order before it first asks the
/// region for a view, and ends in all of them once the card has run it, or
/// when it is reset or dropped.
#[derive(Debug, Default)]
pub struct Live {
    /// Each order it is live in, with its serial there.
    places: Vec<(Arc<Mutex<Order>>, u64)>,
}

impl Live {
    /// Its serial in `order`, given now if it is not live there: the next of
    /// the count, its place among the live lists taken under the same lock.
    fn begin(&mut self, order: &Arc<Mutex<Order>>) -> u64 {
        if let Some(&(_, serial)) = self
            .places
            .iter()
            .find(|(known, _)| Arc::ptr_eq(known, order))
        {
            return serial;
        }
        let serial = {
            let mut order = locked(order);
            order.serial += 1;
            let serial = order.serial;
            order.live.insert(serial);
            serial
        };
        self.places.push((Arc::clone(order), serial));
        serial
    }

    /// Whether it is live in any order.
    pub fn is_live(&self) -> bool {
        !self.places.is_empty()
    }

    /// Whether it is live in `order`.
    fn live_in(&self, order: &Arc<Mutex<Order>>) -> bool {
        self.places
            .iter()
            .any(|(known, _)| Arc::ptr_eq(known, order))
    }

    /// It is live no more: the views that ended and waited only for it are
    /// given back.
    pub fn end(&mut self) {
        for (order, serial) in self.places.drain(..) {
            let ready = {
                let mut order = locked(&order);
                order.live.remove(&serial);
                order.ready()
            };
            drop(ready);
        }
    }
}

impl Drop for Live {
    /// Ends it.
    fn drop(&mut self) {
        self.end();
    }
}

/// The staged region of a view heap: its first slot and its slots, the
/// index of its views by record in shards, the front its standing views are
/// found through with no lock, its slots free and made with the view made
/// into each, its order of lists, and its number among the regions.
#[derive(Debug)]
pub struct Region {
    /// Its first slot, a slot of the heap.
    first: u32,
    /// Its slots.
    count: u32,
    /// Its views by record, in shards by record.
    shards: Box<[Shard]>,
    /// For each place, the address of a view in the index whose record
    /// hashes there, or null: put under the record's shard, cleared before
    /// the view waits for the lists, so a list that reads it after it began
    /// reads a view that waits for it.
    front: Box<[AtomicPtr<Entry>]>,
    /// Its slots, free and made.
    slots: Arc<Slots>,
    /// Its order of lists.
    order: Arc<Mutex<Order>>,
    /// Its number among the regions ever made, none shared.
    id: u64,
    /// The shards of its index looked at for idle views so far, the next
    /// in turn the count's place among them.
    turn: AtomicU64,
}

/// The regions made so far.
static REGIONS_MADE: AtomicU64 = AtomicU64::new(0);

impl Region {
    /// A region of `count` slots from heap slot `first`, all free.
    pub fn new(first: u32, count: u32) -> Self {
        Self {
            first,
            count,
            shards: (0..SHARDS)
                .map(|_| Mutex::new(HashMap::default()))
                .collect(),
            front: (0..FRONT)
                .map(|_| AtomicPtr::new(std::ptr::null_mut()))
                .collect(),
            slots: Arc::new(Slots {
                first,
                free: Mutex::new(Free::default()),
                views: (0..count)
                    .map(|_| AtomicPtr::new(std::ptr::null_mut()))
                    .collect(),
            }),
            order: Arc::new(Mutex::new(Order::default())),
            id: REGIONS_MADE.fetch_add(1, Ordering::Relaxed) + 1,
            turn: AtomicU64::new(0),
        }
    }

    /// Its first slot and its slots.
    pub fn span(&self) -> (u32, u32) {
        (self.first, self.count)
    }

    /// Its number among the regions ever made, none shared.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// The serial `live` has in its order, where it is live there.
    pub fn serial(&self, live: &Live) -> Option<u64> {
        live.places
            .iter()
            .find(|(known, _)| Arc::ptr_eq(known, &self.order))
            .map(|&(_, serial)| serial)
    }

    /// The view made into heap slot `slot`, for the list whose place in the
    /// order is `live`, which named the slot while live, to ready from:
    /// none where the list is not live in the order or no view is made into
    /// the slot. Read with no lock, it stays while the list stays live, as
    /// a view that ends waits for every list live then.
    pub fn named(&self, slot: u32, live: &Live) -> Option<Named> {
        if !live.live_in(&self.order) {
            return None;
        }
        let seen = self.slots.view_of(slot)?.load(Ordering::Acquire);
        std::ptr::NonNull::new(seen).map(|entry| Named { entry })
    }

    /// Whether heap slot `slot` is one of its slots.
    pub fn holds(&self, slot: u32) -> bool {
        slot.checked_sub(self.first)
            .is_some_and(|within| within < self.count)
    }

    /// The shard of record `key`.
    fn shard(&self, key: u64) -> &Shard {
        let mixed = key.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 58;
        let at = usize::try_from(mixed).unwrap_or(0) % SHARDS;
        &self.shards[at]
    }

    /// The front's place of record `key`.
    fn place(&self, key: u64) -> &AtomicPtr<Entry> {
        let mixed = key.wrapping_mul(0xBF58_476D_1CE4_E5B9) >> (64 - FRONT.trailing_zeros());
        &self.front[usize::try_from(mixed).unwrap_or(0) % FRONT]
    }

    /// Takes `entry`, just taken out of its shard under the shard's lock,
    /// out of its place in the front where it is there, so no look begun
    /// from now on finds it.
    fn unplace(&self, entry: &Arc<Entry>) {
        let _ = self.place(entry.key).compare_exchange(
            Arc::as_ptr(entry).cast_mut(),
            std::ptr::null_mut(),
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }

    /// A free slot, taken; none when every slot is taken or waits.
    fn take_free(&self) -> Option<u32> {
        let mut free = locked(&self.slots.free);
        if let Some(slot) = free.given.pop() {
            return Some(slot);
        }
        (free.next < self.count).then(|| {
            free.next += 1;
            self.first + free.next - 1
        })
    }

    /// The slot of the view of record `key` for the list whose place in the
    /// order is `live`, made live now if it is not, at `frame`, with the
    /// table's answers at `answers`, a constant view reading card address
    /// `at` (0 for any other view): the one that stands, where one made at
    /// that address does and what it shows stands (`stands` says so of what
    /// it holds, given the answers it is known to stand at and the title
    /// memory it reads), noted as standing at `answers`, read before; else
    /// made by `make` into a free slot and kept where it may
    /// be. Nothing is locked while `make` makes, as making a view may end
    /// others: two lists making the same record at once each name their own
    /// slot, the one not kept ending at once to wait for the list that named
    /// it. None when no slot is free, `make` makes nothing, or what it made
    /// may not be kept, its slot given back at once as no list named it. A
    /// record of 0 has none.
    ///
    /// The record's place in the front is read first, with no lock. A view
    /// read there stays readable: the list is live from before the read, a
    /// view leaves its place before it waits, and it waits for every list
    /// live when it began to.
    pub fn take(
        &self,
        key: u64,
        place: (&mut Live, u64, u64, u64),
        stands: impl Fn(Option<&Held>, Option<u64>, (u64, u64)) -> bool,
        make: impl FnOnce(u32) -> Option<Made>,
    ) -> Option<u32> {
        self.take_shown(key, place, stands, make)
            .map(|(slot, _)| slot)
    }

    /// As [`Region::take`], with whether the view in the slot shows a
    /// texture's copy or a registry texture, which may go with nothing a
    /// list's stamp of moves sees.
    pub fn take_shown(
        &self,
        key: u64,
        (live, frame, answers, at): (&mut Live, u64, u64, u64),
        stands: impl Fn(Option<&Held>, Option<u64>, (u64, u64)) -> bool,
        make: impl FnOnce(u32) -> Option<Made>,
    ) -> Option<(u32, bool)> {
        if key == 0 {
            return None;
        }
        live.begin(&self.order);
        let place = self.place(key);
        let seen = if front_on() {
            place.load(Ordering::Acquire).cast_const()
        } else {
            std::ptr::null()
        };
        let judged = match unsafe { seen.as_ref() } {
            Some(entry) if entry.key == key && entry.at == at => {
                if stands(entry.held.as_ref(), entry.answers_at(), entry.span) {
                    entry.stood_at(answers);
                    touch(&entry.used, frame);
                    count(FOUND);
                    entry.found_ahead();
                    return Some((entry.slot, shows_texture(entry.held.as_ref())));
                }
                seen
            }
            _ => std::ptr::null(),
        };
        let stale = {
            let mut shard = locked(self.shard(key));
            match shard.get(&key) {
                Some(entry) => {
                    let moved = entry.at != at;
                    let judged_here = std::ptr::eq(Arc::as_ptr(entry), judged);
                    if !moved
                        && !judged_here
                        && stands(entry.held.as_ref(), entry.answers_at(), entry.span)
                    {
                        entry.stood_at(answers);
                        touch(&entry.used, frame);
                        count(FOUND);
                        entry.found_ahead();
                        place.store(Arc::as_ptr(entry).cast_mut(), Ordering::Release);
                        return Some((entry.slot, shows_texture(entry.held.as_ref())));
                    }
                    if moved {
                        count(STALE_MOVED);
                    }
                    let removed = shard.remove(&key);
                    if let Some(removed) = &removed {
                        self.unplace(removed);
                    }
                    removed
                }
                None => None,
            }
        };
        self.end(stale, End::Stale);
        let Some(slot) = self.take_free() else {
            count(REFUSED);
            return None;
        };
        let Some((held, true, span, view)) = make(slot) else {
            locked(&self.slots.free).given.push(slot);
            return None;
        };
        let answers = (at != 0 || matches!(held, Some(Held::Memory(_)))).then_some(answers);
        let texture = shows_texture(held.as_ref());
        count(made_kind(at, held.as_ref()));
        let entry = Arc::new(Entry {
            key,
            slot,
            at,
            held,
            answers,
            stood: AtomicU64::new(answers.unwrap_or(0)),
            span,
            view,
            used: AtomicU64::new(frame),
            ahead: AtomicBool::new(false),
            made_ahead: false,
        });
        self.slots.name(&entry);
        let raced = match locked(self.shard(key)).entry(key) {
            std::collections::hash_map::Entry::Occupied(_) => Some(entry),
            std::collections::hash_map::Entry::Vacant(vacant) => {
                place.store(Arc::as_ptr(&entry).cast_mut(), Ordering::Release);
                vacant.insert(entry);
                None
            }
        };
        count(MADE);
        self.end(raced, End::Raced);
        Some((slot, texture))
    }

    /// Makes the view of record `key` ahead of any list's ask, at the game's
    /// write of the record, at `frame` with the table's answers at
    /// `answers`, `make` making it into a free slot as [`Region::take`]
    /// makes one: what came of it. A view of the record standing already is
    /// left as it is, the first list to ask judging whether it stands. The
    /// record is looked for in its shard's index under the shard's lock, not
    /// in the front, as no list's place in the order keeps a view read there
    /// from going.
    pub fn make_ahead(
        &self,
        key: u64,
        (frame, answers): (u64, u64),
        make: impl FnOnce(u32) -> Option<Made>,
    ) -> Ahead {
        if key == 0 {
            return Ahead::Unmade;
        }
        if locked(self.shard(key)).contains_key(&key) {
            count(AHEAD_STANDING);
            return Ahead::Standing;
        }
        let Some(slot) = self.take_free() else {
            count(REFUSED);
            return Ahead::Unmade;
        };
        let Some((held, true, span, view)) = make(slot) else {
            locked(&self.slots.free).given.push(slot);
            return Ahead::Unmade;
        };
        let answers = matches!(held, Some(Held::Memory(_))).then_some(answers);
        let kind = made_kind(0, held.as_ref());
        let entry = Arc::new(Entry {
            key,
            slot,
            at: 0,
            held,
            answers,
            stood: AtomicU64::new(answers.unwrap_or(0)),
            span,
            view,
            used: AtomicU64::new(frame),
            ahead: AtomicBool::new(true),
            made_ahead: true,
        });
        self.slots.name(&entry);
        let raced = match locked(self.shard(key)).entry(key) {
            std::collections::hash_map::Entry::Occupied(_) => Some(entry),
            std::collections::hash_map::Entry::Vacant(vacant) => {
                self.place(key)
                    .store(Arc::as_ptr(&entry).cast_mut(), Ordering::Release);
                vacant.insert(entry);
                None
            }
        };
        let lost = raced.is_some();
        self.end(raced, End::Raced);
        if lost {
            count(AHEAD_STANDING);
            return Ahead::Standing;
        }
        count(kind);
        count(MADE);
        count(MADE_AHEAD);
        Ahead::Made
    }

    /// Ends `entries`, which left the index and their places in the front,
    /// so no look begun from now on finds them, counted as ended for `why`,
    /// at once where the thread counts too seldom to fill a batch: stamped
    /// with the last serial given, each waits until no live list has a
    /// serial at or below the stamp, at once if none has, then gives its
    /// slot back.
    fn end(&self, entries: impl IntoIterator<Item = Arc<Entry>>, why: End) {
        let mut entries = entries.into_iter().peekable();
        if entries.peek().is_none() {
            return;
        }
        if why.changed() {
            CHANGED.fetch_add(1, Ordering::AcqRel);
        }
        let ready = {
            let mut order = locked(&self.order);
            let stamp = order.serial;
            let counted: fn(usize) = if why.batched() { count } else { count_now };
            for entry in entries {
                counted(ENDED);
                counted(why.counted());
                WAITING.fetch_add(1, Ordering::Relaxed);
                order.ended.push_back((
                    stamp,
                    Ended {
                        entry,
                        slots: Arc::clone(&self.slots),
                    },
                ));
            }
            order.ready()
        };
        drop(ready);
    }

    /// The staged view of record `key` its place in the front holds now, for
    /// the list whose place in the order is `live` to ready the record from
    /// with the table's answers at `answers`: the view the record names,
    /// what it shows and the title memory it reads, counted. None where the
    /// list is not live in the region's order, the place holds another
    /// record's view or none, the view is a constant one, what it shows
    /// stands no more as [`stands`] judges it (uncounted), or readying from
    /// staged views is off. Read with no lock, the view stays while the
    /// list stays live, as one [`Region::take`] reads there does.
    pub fn kept(&self, key: u64, live: &Live, answers: u64) -> Option<Kept> {
        if key == 0 || !ready_kept() || !front_on() || !live.live_in(&self.order) {
            return None;
        }
        let seen = self.place(key).load(Ordering::Acquire);
        let entry = unsafe { seen.cast_const().as_ref() }?;
        if entry.key != key || entry.at != 0 {
            return None;
        }
        let view = entry.view.as_ref()?;
        if stale_reason(entry.held.as_ref(), entry.answers_at(), answers, entry.span).is_some() {
            return None;
        }
        entry.stood_at(answers);
        count(READIED);
        Some(Kept {
            view: std::ptr::NonNull::from(view),
            held: entry.held.as_ref().map(std::ptr::NonNull::from),
            span: entry.span,
        })
    }

    /// The slot of the staged view of record `key` and what it shows, where
    /// one stands in the index.
    pub fn shown(&self, key: u64) -> Option<(u32, Option<Held>)> {
        locked(self.shard(key))
            .get(&key)
            .map(|entry| (entry.slot, entry.held.clone()))
    }

    /// Its views that ended and wait for lists now.
    pub fn waiting(&self) -> usize {
        locked(&self.order).ended.len()
    }

    /// Ends the view of record `key`, when one stands: as an event made its
    /// record's slot again or null.
    pub fn end_key(&self, key: u64) {
        if key == 0 {
            return;
        }
        let gone = {
            let mut shard = locked(self.shard(key));
            let gone = shard.remove(&key);
            if let Some(gone) = &gone {
                self.unplace(gone);
            }
            gone
        };
        self.end(gone, End::Event);
    }

    /// Ends every view showing what `picked` picks: a texture's copy giving
    /// way, a copy of title memory leaving its class, a host texture leaving
    /// the registry.
    pub fn end_holding(&self, picked: impl Fn(&Held) -> bool) {
        for shard in &self.shards {
            let gone: Vec<Arc<Entry>> = {
                let mut shard = locked(shard);
                let keys: Vec<u64> = shard
                    .iter()
                    .filter(|(_, entry)| entry.held.as_ref().is_some_and(&picked))
                    .map(|(&key, _)| key)
                    .collect();
                let gone: Vec<Arc<Entry>> =
                    keys.iter().filter_map(|key| shard.remove(key)).collect();
                for entry in &gone {
                    self.unplace(entry);
                }
                gone
            };
            self.end(gone, End::Holding);
        }
    }

    /// Ends the views no list asked for in the eight frames before `frame`.
    pub fn sweep_idle(&self, frame: u64) {
        for shard in &self.shards {
            self.sweep_shard(shard, frame);
        }
    }

    /// Ends the views no list asked for in the eight frames before `frame`
    /// in `shards` shards of its index, the next in turn after those looked
    /// at last, so calls in a row look at each shard in turn.
    pub fn sweep_some(&self, frame: u64, shards: usize) {
        for _ in 0..shards.min(SHARDS) {
            let turn = self.turn.fetch_add(1, Ordering::Relaxed);
            let at = usize::try_from(turn % SHARDS as u64).unwrap_or(0);
            self.sweep_shard(&self.shards[at], frame);
        }
    }

    /// Ends the views no list asked for in the eight frames before `frame`
    /// in `shard` of its index, and with `RAVANA_STAGED_AHEAD_IDLE` those
    /// made at the game's write no list asked for in the two before it,
    /// counted apart.
    fn sweep_shard(&self, shard: &Shard, frame: u64) {
        let short = ahead_idle();
        let (ahead, idle): (Vec<Arc<Entry>>, Vec<Arc<Entry>>) = {
            let mut shard = locked(shard);
            let keys: Vec<u64> = shard
                .iter()
                .filter(|(_, entry)| {
                    frame.saturating_sub(entry.used.load(Ordering::Relaxed))
                        > idle_frames(entry.made_ahead, short)
                })
                .map(|(&key, _)| key)
                .collect();
            let gone: Vec<Arc<Entry>> = keys.iter().filter_map(|key| shard.remove(key)).collect();
            for entry in &gone {
                self.unplace(entry);
            }
            gone.into_iter().partition(|entry| {
                frame.saturating_sub(entry.used.load(Ordering::Relaxed)) <= IDLE_FRAMES
            })
        };
        self.end(idle, End::Idle);
        self.end(ahead, End::AheadIdle);
    }

    /// Its views standing now.
    pub fn standing(&self) -> usize {
        self.shards.iter().map(|shard| locked(shard).len()).sum()
    }
}

/// The regions of the view heaps made with one, for the events that end
/// views and the idle sweep.
static REGIONS: Mutex<Vec<Weak<Region>>> = Mutex::new(Vec::new());

/// Notes `region` among those the events and the idle sweep reach.
pub fn register(region: &Arc<Region>) {
    {
        let mut regions = locked(&REGIONS);
        regions.retain(|known| known.strong_count() > 0);
        regions.push(Arc::downgrade(region));
    }
    if sweeps_on() {
        start_sweeping();
    }
}

/// The share of a region's index's shards the sweeping thread looks at
/// once `frames` frames passed since it last looked: as many as end a whole
/// pass of the index in [`SWEEP_FRAMES`] frames, every shard at most.
fn sweep_share(frames: u64) -> usize {
    let shards = u64::try_from(SHARDS).unwrap_or(u64::MAX);
    let share = shards
        .saturating_mul(frames)
        .div_ceil(SWEEP_FRAMES)
        .min(shards);
    usize::try_from(share).unwrap_or(SHARDS)
}

/// Starts the thread that ends idle staged views every frame, once,
/// `RAVANA_STAGED_SWEEPS`: placed as a pool's, it looks at the frame count
/// every [`SWEEP_REST`], and for each frame passed since its last look ends
/// the idle views of a share of every region's shards, as [`sweep_share`]
/// gives it, so a view no list asked for in eight frames ends within
/// [`SWEEP_FRAMES`] frames more.
fn start_sweeping() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let started = std::thread::Builder::new()
            .name("ravana-staged-sweep".to_owned())
            .spawn(|| {
                ravana_watch::place_pool();
                let mut looked = crate::queue::presents();
                loop {
                    std::thread::sleep(SWEEP_REST);
                    looked = swept(regions, looked, crate::queue::presents());
                }
            });
        if let Err(error) = started {
            tracing::warn!(target: "d3d12", %error, "the thread ending idle staged views could not start: they end once a second");
            SWEEPS_FAILED.store(true, Ordering::Relaxed);
        }
    });
}

/// The sweeping thread's look at the frame count, `frame`, its look before
/// at `looked`: where the count moved, the idle views of a share of the
/// index of each region `regions` gives end, as many shards as
/// [`sweep_share`] gives for the frames passed, none for a count gone back,
/// judged at `frame`; where it did not, nothing is asked. The count looked
/// at last after it.
fn swept(regions: impl FnOnce() -> Vec<Arc<Region>>, looked: u64, frame: u64) -> u64 {
    if frame == looked {
        return looked;
    }
    let share = sweep_share(frame.saturating_sub(looked));
    for region in regions() {
        region.sweep_some(frame, share);
    }
    frame
}

/// The regions alive now.
fn regions() -> Vec<Arc<Region>> {
    locked(&REGIONS).iter().filter_map(Weak::upgrade).collect()
}

/// Ends the view of record `key` in every region: an event made its
/// record's slot again or null, or the title released its entry.
pub fn end_key_everywhere(key: u64) {
    for region in regions() {
        region.end_key(key);
    }
}

/// Ends the views showing what `picked` picks in every region.
pub fn end_holding_everywhere(picked: impl Fn(&Held) -> bool) {
    for region in regions() {
        region.end_holding(&picked);
    }
}

/// The line each meter second, after the idle views of every region ended,
/// here where no thread ends them every frame:
/// staged views made, found and ended a frame, those found standing no
/// more, those waiting for lists now, and with checks on those checked and
/// found to differ in the second; then the views made by kind, the views
/// found standing no more by reason and the views ended by reason, a
/// frame, and the staged views named for mirrored slots whose card views
/// were made from other records, with the milliseconds a frame the game's
/// threads, and the views' own thread, spent making views of their binds
/// and writes. The views made, found and ended, with those ended idle and
/// those ended as the answers moved, go to Ravana's panels while one shows.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    let frame = crate::queue::presents();
    if !sweeping() {
        for region in regions() {
            region.sweep_idle(frame);
        }
    }
    let counts = COUNTS
        .each_ref()
        .map(|counted| counted.swap(0, Ordering::Relaxed));
    let frame_of = |amount: u64| amount as f64 / frames.max(1) as f64;
    let ahead_ms = frame_of(ahead::take_nanos()) / 1e6;
    let apart_ms = frame_of(ahead::apart::take_busy_nanos()) / 1e6;
    let [made, found, ended, stale, checked, differed, ..] = counts;
    crate::output::overlay::staged_second(
        frame_of(made),
        frame_of(found),
        [ended, counts[ENDED_IDLE], counts[STALE_ANSWERS]].map(frame_of),
    );
    if made + found + ended == 0 {
        return;
    }
    let per = |amount: u64| format!("{:.1}", frame_of(amount));
    let told = |names: &[(&str, usize)]| -> String {
        names
            .iter()
            .map(|&(name, which)| format!("{name} {}", per(counts[which])))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let made_by = told(&[
        ("constant", MADE_CONSTANT),
        ("memory", MADE_MEMORY),
        ("texture", MADE_TEXTURE),
        ("other", MADE_OTHER),
    ]);
    let stale_by = told(&[
        ("answers", STALE_ANSWERS),
        ("moved", STALE_MOVED),
        ("gone", STALE_GONE),
    ]);
    let ended_by = told(&[
        ("stale", STALE),
        ("idle", ENDED_IDLE),
        ("ahead_idle", ENDED_AHEAD_IDLE),
        ("event", ENDED_EVENT),
        ("holding", ENDED_HOLDING),
        ("raced", ENDED_RACED),
    ]);
    let ahead = told(&[
        ("made", MADE_AHEAD),
        ("found", FOUND_AHEAD),
        ("standing", AHEAD_STANDING),
        ("elsewhere", AHEAD_ELSEWHERE),
        ("handed", APART_HANDED),
        ("dropped", APART_DROPPED),
    ]);
    tracing::info!(target: "d3d12", made = per(made), found = per(found), ended = per(ended), stale = per(stale), waiting = WAITING.load(Ordering::Relaxed), checked, differed, made_by = %made_by, stale_by = %stale_by, ended_by = %ended_by, for_mirrored = per(counts[FOR_MIRRORED]), readied = per(counts[READIED]), from_slots = per(counts[FROM_SLOTS]), slots_differed = counts[SLOTS_DIFFERED], refused = per(counts[REFUSED]), named_again = per(counts[NAMED_AGAIN]), ahead = %ahead, ahead_ms = format_args!("{ahead_ms:.2}"), apart_ms = format_args!("{apart_ms:.2}"), views_ahead = ahead::on(), views_apart = ahead::apart::on(), by_region = by_region(), stood = stood_kept(), mirrored = mirrored(), ready = ready_kept(), seen = crate::draw::seen::on(), record_slots = crate::draw::lists::record_slots(), ahead_idle = ahead_idle(), "staged views a frame: made, found, ended, found standing no more, those waiting for lists now, and checked and differing in the second; the views made by kind, found standing no more by reason and ended by reason, those named for mirrored slots whose card views showed other records, the records readied from their staged views, the staged slots lists readied from the views made into them, those a check found readied with work left in the second, the views asked for that found no free slot, every slot of their region standing or waiting, and the slots lists named again for records they had found the slots of; and the views of placed buffers made at the game's write, those a list found, the writes whose view stood already, those into no heap with a staged region, and the binds and writes handed to the views' own thread and those its queues were too full to take, with the milliseconds the game's threads spent making them at their binds and writes, one in 16 timed, and the views' own thread spent making them (RAVANA_TABLE_LISTS, RAVANA_STAGED_BY_REGION, RAVANA_STAGED_STOOD, RAVANA_STAGED_MIRRORED, RAVANA_STAGED_READY, RAVANA_STAGED_SEEN, RAVANA_STAGED_SEEN_CHECK, RAVANA_VIEWS_AHEAD, RAVANA_VIEWS_APART, RAVANA_RECORD_SLOTS, RAVANA_STAGED_AHEAD_IDLE)");
}

pub mod ahead;

#[cfg(test)]
mod tests;
