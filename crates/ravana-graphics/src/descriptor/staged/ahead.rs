//! Views of the game's per-draw memory made at its own calls,
//! `RAVANA_VIEWS_AHEAD`, on unless 0. The game views each draw's own memory
//! anew with a placed buffer view, about 9,500 a frame in the busy streets,
//! at addresses that come round too seldom for a staged view to be found
//! again, so the threads applying its list calls made each at the bind that
//! first named it. With the switch on, the game's own thread makes them
//! where it holds the records already: at its bind of a table its runtime
//! has just filled, the note of that fill heard
//! (`crate::descriptor::fills`), each placed buffer record of the table
//! whose card slot does not show it has its staged view made in the staged
//! region of the heap holding the table; and at its write of a placed
//! buffer view into such a heap past the slots its card side mirrors,
//! which a bind names by record too. The record is the view's key as at a
//! bind, so the bind finds the view standing; a record whose view stands
//! already is left as it is. A view written into a heap with no staged
//! region is left to the bind and counted, so a run tells where the game
//! writes its views. With `RAVANA_VIEWS_APART` the game's thread hands the
//! bind or the write to a thread of Ravana's own that makes them instead
//! (`apart`). One bind or write in 16 of each thread is timed. While
//! programs read buffers through their records (`crate::draw::records`), a
//! record whose kind word says it reads by address has no staged view
//! made: no list names a view of it, and it is counted as left to records.

use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use ravana_core::switches::{Flag, Rule};

use super::{AHEAD_ELSEWHERE, Ahead, Region, count};

pub(crate) mod apart;
use crate::descriptor::heap::{self, DescriptorHeap};
use crate::descriptor::pc::PcHeap;
use crate::descriptor::record::{self, Named, VIEW_TAG};
use crate::descriptor::view::{Shown, TitleView};

/// Whether views of placed buffers are made at the game's calls:
/// `RAVANA_VIEWS_AHEAD`, on unless 0.
static AHEAD: Flag = Flag::new("RAVANA_VIEWS_AHEAD", Rule::OnUnlessZero);

/// The most entries of a table looked at for views to make.
const MOST_ENTRIES: u32 = 64;

/// One in how many of a thread's binds and writes that make views is
/// timed.
const TIMED_ONE_IN: u64 = 16;

/// Since the staged views' last line: the nanoseconds the game's threads
/// spent making views at their binds and writes, from those timed.
static NANOS: AtomicU64 = AtomicU64::new(0);

/// The timed binds and writes a thread holds the time of before adding it
/// to the staged views' total and to what can hold a frame.
const LOOKS_BATCH: u32 = 8;

thread_local! {
    /// The binds and writes this thread made views at, for the one in
    /// sixteen it times.
    static LOOKS: Cell<u64> = const { Cell::new(0) };

    /// This thread's time making views not yet added to the totals: its
    /// nanoseconds, the timed looks among it, and the nanoseconds under a
    /// whole microsecond what can hold a frame has not been given.
    static SPENT: Cell<(u64, u32, u64)> = const { Cell::new((0, 0, 0)) };
}

#[cfg(test)]
thread_local! {
    /// What the tests take [`on`] to say on their thread.
    pub(crate) static TESTED: Cell<bool> = const { Cell::new(false) };
}

/// Whether views of placed buffers are made at the game's calls:
/// `RAVANA_VIEWS_AHEAD`, on unless 0, while tables are read through lists,
/// which alone name staged views. In tests, the test thread decides.
pub fn on() -> bool {
    #[cfg(test)]
    {
        TESTED.get()
    }
    #[cfg(not(test))]
    {
        AHEAD.on() && super::lists_on()
    }
}

/// The switch as set, whatever a test thread says, for benches that call
/// as the game does.
#[cfg(test)]
pub(crate) fn switched() -> bool {
    AHEAD.on()
}

/// Whether `view` is a placed shader view of a buffer.
fn placed_buffer(view: &TitleView) -> bool {
    matches!(view.shown(), Shown::PlacedRaw | Shown::PlacedTyped)
}

/// The frame and the memory table's answers now, which a view made now is
/// noted at.
fn moments() -> (u64, u64) {
    (crate::queue::presents(), crate::memory::table::answers())
}

/// Whether the record of `view`, written by the game now, has its staged
/// view made at the write: a placed shader view of a buffer, with the
/// switch on.
pub fn wanted(view: &TitleView) -> bool {
    on() && placed_buffer(view)
}

/// Whether a placed buffer view whose slot's kind word is `kind` is left
/// to records rather than made ahead: one read by address while programs
/// read buffers through their records, counted.
pub fn left_to_records(kind: Option<u32>) -> bool {
    let left =
        kind == Some(ravana_programs::emit::binding::BY_ADDRESS) && crate::draw::records::on();
    if left {
        crate::draw::records::left_to_records();
    }
    left
}

/// Whether this thread times the bind or write it makes views at now: one
/// in sixteen.
fn timed_now() -> bool {
    LOOKS.with(|looks| {
        let turn = looks.get().wrapping_add(1);
        looks.set(turn);
        turn % TIMED_ONE_IN == 0
    })
}

/// Runs `look`, the views made at a bind or a write, timing one in sixteen
/// of this thread's, the time counted sixteen times for the staged views'
/// line and as what can hold a frame, in nanoseconds, a thread's held and
/// added at every [`LOOKS_BATCH`]th timed look.
fn timed(look: impl FnOnce()) {
    if !timed_now() {
        look();
        return;
    }
    let began = Instant::now();
    look();
    let nanos = u64::try_from(began.elapsed().as_nanos()).unwrap_or(u64::MAX) * TIMED_ONE_IN;
    SPENT.with(|spent| {
        let (held, looks, under) = spent.get();
        let (held, looks) = (held + nanos, looks + 1);
        if looks < LOOKS_BATCH {
            spent.set((held, looks, under));
            return;
        }
        NANOS.fetch_add(held, Ordering::Relaxed);
        let all = held + under;
        ravana_core::held::add(ravana_core::held::Held::ViewsAhead, all / 1000);
        spent.set((0, 0, all % 1000));
    });
}

/// The nanoseconds the game's threads spent making views at their binds
/// and writes since the last ask, from those timed.
pub(super) fn take_nanos() -> u64 {
    NANOS.swap(0, Ordering::Relaxed)
}

/// After the game wrote the record of a view [`wanted`] says is made at
/// the write at `handle`: the card side of the heap holding it follows the
/// write, and in the same look at the heaps the view's staged view is made
/// in the heap's staged region where the handle lies past the slots its
/// card side mirrors, or handed to the views' own thread to make
/// (`apart`), or the write is counted as left to the bind where that
/// heap has no staged region. A mirrored slot is made from the record as
/// the card side follows, and named in place.
pub fn written(handle: usize) {
    let placed = heap::follow_then(handle, |heap, slot| {
        let pc = heap.card_made()?;
        let region = pc.staged()?;
        if slot >= pc.sizing().mirrored {
            timed(|| {
                if !apart::hand(apart::Call::Written(handle)) {
                    made(heap, (pc, region), slot, moments());
                }
            });
        }
        Some(())
    })
    .flatten();
    if placed.is_none() {
        count(AHEAD_ELSEWHERE);
    }
}

/// The staged view of the placed buffer view written at `handle`, where
/// the handle still lies past the slots its heap's card side mirrors in a
/// heap with a staged region, made on the views' own thread
/// ([`apart`]).
fn made_past(handle: usize) {
    let _ = heap::holding(handle, |heap, slot| {
        let pc = heap.card_made()?;
        let region = pc.staged()?;
        (slot >= pc.sizing().mirrored).then(|| made(heap, (pc, region), slot, moments()))
    });
}

/// At the game's bind of the table at `first`, which its runtime has just
/// filled with the layout at `layout`: with the switch on, the staged view
/// of each placed buffer record of the table made now in the staged region
/// of the heap holding it, or by the views' own thread once handed the bind
/// (`apart`), but for one in a slot the card side mirrors and shows that
/// record in, which lists name in place, and one left to records
/// ([`left_to_records`]); 64 entries at most.
pub fn table_bound(first: u64, layout: u64) {
    if on() {
        timed(|| {
            if !apart::hand(apart::Call::Bound(first, layout)) {
                bound(first, layout);
            }
        });
    }
}

/// [`table_bound`] with the switch on.
fn bound(first: u64, layout: u64) {
    let (Some(count), Ok(start)) = (
        crate::descriptor::fills::slots(layout),
        usize::try_from(first),
    ) else {
        return;
    };
    let _ = heap::holding(start, |heap, slot| {
        let pc = heap.card_made()?;
        let region = pc.staged()?;
        let moments = moments();
        let mirrored = pc.sizing().mirrored;
        for title_slot in slot..slot.saturating_add(count.min(MOST_ENTRIES)) {
            let Some(handle) = heap.handle(title_slot) else {
                break;
            };
            let Some((i, g)) = (unsafe { record::read(handle, VIEW_TAG) }) else {
                continue;
            };
            let key = u64::from(g) << 32 | u64::from(i);
            let in_place =
                title_slot < mirrored && (!super::mirrored() || pc.built_key(title_slot) == key);
            if matches!(record::named(i, g), Named::Placed { .. })
                && !in_place
                && !left_to_records(Some(unsafe { kind_at(handle) }))
            {
                made(heap, (pc, region), title_slot, moments);
            }
        }
        Some(())
    });
}

/// The kind word of the view slot at `handle`.
///
/// # Safety
///
/// `handle` is a view slot: 32 readable bytes.
unsafe fn kind_at(handle: usize) -> u32 {
    let at = std::ptr::with_exposed_provenance::<u32>(handle + record::KIND_DWORD * 4);
    unsafe { at.read_unaligned() }
}

/// The staged view of the record in title slot `title_slot` of `heap`, a
/// placed buffer view, made in `region` of `pc` at `moments` where none
/// stands, and kept only where the slot still holds that record once it
/// is made, as the game may write the slot again meanwhile when the views'
/// own thread makes it: what came of it.
fn made(
    heap: &DescriptorHeap,
    (pc, region): (&PcHeap, &Region),
    title_slot: u32,
    moments: (u64, u64),
) -> Ahead {
    let (Some(host), Some(handle)) = (crate::host::host(), heap.handle(title_slot)) else {
        return Ahead::Unmade;
    };
    let Some((i, g)) = (unsafe { record::read(handle, VIEW_TAG) }) else {
        return Ahead::Unmade;
    };
    let key = u64::from(g) << 32 | u64::from(i);
    region.make_ahead(key, moments, |slot| {
        let view = crate::descriptor::table::decode(i, g).filter(placed_buffer)?;
        let (kept, shown) =
            crate::descriptor::pc::make_slot_staged(host, pc, heap, (title_slot, slot));
        let still = unsafe { record::read(handle, VIEW_TAG) } == Some((i, g));
        let span = crate::descriptor::pc::memory_span(Some(&view));
        still.then_some((shown, kept, span, Some(view)))
    })
}

#[cfg(test)]
mod tests {
    /// A thread times one bind or write in sixteen: of its first 32, the
    /// 16th and the 32nd.
    #[test]
    fn one_look_in_sixteen_is_timed() {
        let timed = std::thread::spawn(|| (1..=32).filter(|_| super::timed_now()).count())
            .join()
            .unwrap();
        assert_eq!(timed, 2);
    }
}
