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
//! writes its views.

use ravana_core::switches::{Flag, Rule};

use super::{AHEAD_ELSEWHERE, Ahead, Region, count};
use crate::descriptor::heap::{self, DescriptorHeap};
use crate::descriptor::pc::PcHeap;
use crate::descriptor::record::{self, Named, VIEW_TAG};
use crate::descriptor::view::{Shown, TitleView};

/// Whether views of placed buffers are made at the game's calls:
/// `RAVANA_VIEWS_AHEAD`, on unless 0.
static AHEAD: Flag = Flag::new("RAVANA_VIEWS_AHEAD", Rule::OnUnlessZero);

/// The most entries of a table looked at for views to make.
const MOST_ENTRIES: u32 = 64;

#[cfg(test)]
thread_local! {
    /// What the tests take [`on`] to say on their thread.
    pub(crate) static TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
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

/// After the game wrote the record of a view [`wanted`] says is made at
/// the write at `handle`: the card side of the heap holding it follows the
/// write, and in the same look at the heaps the view's staged view is made
/// in the heap's staged region where the handle lies past the slots its
/// card side mirrors, or the write is counted as left to the bind where
/// that heap has no staged region. A mirrored slot is made from the record
/// as the card side follows, and named in place.
pub fn written(handle: usize) {
    let placed = heap::follow_then(handle, |heap, slot| {
        let pc = heap.card_made()?;
        let region = pc.staged()?;
        if slot >= pc.sizing().mirrored {
            made(heap, (pc, region), slot, moments());
        }
        Some(())
    })
    .flatten();
    if placed.is_none() {
        count(AHEAD_ELSEWHERE);
    }
}

/// At the game's bind of the table at `first`, which its runtime has just
/// filled with the layout at `layout`: with the switch on, the staged view
/// of each placed buffer record of the table made now in the staged region
/// of the heap holding it, but for one in a slot the card side mirrors and
/// shows that record in, which lists name in place; [`MOST_ENTRIES`]
/// entries at most.
pub fn table_bound(first: u64, layout: u64) {
    if !on() {
        return;
    }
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
            if matches!(record::named(i, g), Named::Placed { .. }) && !in_place {
                made(heap, (pc, region), title_slot, moments);
            }
        }
        Some(())
    });
}

/// The staged view of the record in title slot `title_slot` of `heap`, a
/// placed buffer view, made in `region` of `pc` at `moments` where none
/// stands: what came of it.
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
        let span = crate::descriptor::pc::memory_span(Some(&view));
        Some((shown, kept, span, Some(view)))
    })
}
