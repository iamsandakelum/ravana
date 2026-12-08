//! Textures the title places in its memory and views, made at its events,
//! as the reference makes them. The title changes such a texture only at
//! an event of its own: a view of it written with device slot 0x230, a
//! rewrite of that view with another first level, or the release of its
//! memory; and it keeps the memory a view names as it is from the view's
//! write until then. So each placed view the title writes is an event,
//! queued in order inside the title's call and served at the next pass
//! ahead of draws, never inside the call: the texture's copy is made
//! holding the levels the view shows, from its first, its upload asked,
//! ahead of the lists where it may and in the list's own submission for
//! a bake, and the slot written made again; a copy not filled by it is
//! asked again at the passes after until it is. Until the upload has filled
//! the copy, the slot keeps what it showed when the title wrote it, its
//! old picture or nothing, never a stand-in, as a list sent before may read
//! it by index (`crate::descriptor::pc`'s events wait), and it is made again
//! before the first submission after; a bake's slots, whose uploads go in
//! the bake's own submission, show their copies at once. A view of the same
//! description and first level as the last at its address fills the copy
//! again from memory; one of another first level or description makes its
//! copy as held levels make a view's. The slot is no longer the texture
//! pass's, which takes it as done and looks at its texture no more, so a
//! texture programs pick by index shows as soon as its upload lands rather
//! than once the pass reaches it. On unless `RAVANA_TEXTURE_EVENTS=0`.
//!
//! The reference's host textures for such views are being brought in
//! beside this: [`shape`] works out the levels a view's host texture holds
//! and where their bytes lie, with the card's answer for block-compressed
//! top levels of no whole block, and [`registry`] keeps the entries by
//! address with the ranges they meet; [`placing`] takes the game's placed
//! views as its events in shadow, [`hosted`] describes their host
//! textures and [`reads`] reads and detiles their bytes on a texture
//! thread. Nothing serves views from them yet.

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Instant;

use ravana_core::switches::{Flag, Rule};

use super::copies::{self, Ask, PcTexture};
use crate::descriptor::pc::{readied_by_list, rebuild_slot};
use crate::descriptor::standin;
use crate::descriptor::view::TitleView;
use crate::host::Host;
use crate::list::host::HostList;

pub mod hosted;
pub mod kept;
pub mod placing;
pub mod reads;
pub mod registry;
pub mod shape;

pub use registry::{Kind, kind_of};

/// Whether placed views are served at their events:
/// `RAVANA_TEXTURE_EVENTS`, on unless 0.
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "tests serve placed views at their events only where a test has them"
    )
)]
static EVENTS: Flag = Flag::new("RAVANA_TEXTURE_EVENTS", Rule::OnUnlessZero);

/// A buffer's dimension in a resource description's first word.
const BUFFER: u32 = 1;

/// A 2D view's dimension in a view description's second word.
const TEXTURE_2D_VIEW: u32 = 4;

/// A placed view the title wrote, waiting for the next pass.
#[derive(Debug, Clone, Copy)]
struct Event {
    /// The address the view names.
    address: u64,
    /// The resource description the view gives, as the title wrote it.
    resource: [u32; 14],
    /// The first level it shows.
    first: u32,
    /// The title slot it was written into.
    handle: usize,
    /// How it found the registry.
    kind: Kind,
}

/// By start address, the description key and first level of the last
/// event there.
static REGISTRY: Mutex<BTreeMap<u64, ([u32; 14], u32)>> = Mutex::new(BTreeMap::new());

/// The events waiting for a pass, in their order.
static QUEUE: Mutex<VecDeque<Event>> = Mutex::new(VecDeque::new());

/// Copies of events not filled yet, with their title textures, whose
/// uploads are asked again at the passes after until they are, as the
/// texture pass asked again for memory not all there.
static UNFILLED: Mutex<Vec<(usize, Weak<PcTexture>)>> = Mutex::new(Vec::new());

/// The unfilled copies a pass asks again for at most.
const MOST_AGAIN: usize = 256;

/// Events so far by [`Kind`], then those served, copies whose upload was
/// asked, and slots made again.
static COUNTS: [AtomicU64; 7] = [const { AtomicU64::new(0) }; 7];

/// Where [`COUNTS`] counts served events.
const SERVED: usize = 4;

/// Where it counts uploads asked.
const ASKED: usize = 5;

/// Where it counts slots made again.
const SLOTS: usize = 6;

/// Whether the events' line was given to the meter.
static TELLING: AtomicBool = AtomicBool::new(false);

#[cfg(test)]
thread_local! {
    /// Whether a test on this thread serves placed views at their events;
    /// the other tests of a run leave them to the texture pass.
    pub(crate) static TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether placed views are served at their events: as the switch says,
/// on unless 0; in tests only where a test on this thread has them.
pub fn on() -> bool {
    #[cfg(test)]
    {
        TESTED.get()
    }
    #[cfg(not(test))]
    {
        EVENTS.on()
    }
}

/// The address a placed view's description names, its words 10 and 11.
fn address_of(view: &[u32; 16]) -> u64 {
    u64::from(view[11]) << 32 | u64::from(view[10])
}

/// Whether `view` is served at its events: with them on, a shader view of
/// a texture placed at an address, not at a token, whose levels the card
/// alone holds.
pub fn takes(view: &TitleView) -> bool {
    on() && matches!(
        view,
        TitleView::Placed { unordered: false, resource, view } if resource[0] != BUFFER
            && address_of(view) != 0
            && !super::tokens::is_token(address_of(view))
    )
}

/// The first level a view of description `view` shows: its first level for
/// a 2D view, as the held levels read it, else 0.
const fn first_of(view: &[u32; 16]) -> u32 {
    if view[1] == TEXTURE_2D_VIEW {
        if view[4] < super::levels::MOST_FIRST {
            view[4]
        } else {
            super::levels::MOST_FIRST
        }
    } else {
        0
    }
}

/// The title wrote `view` into the slot at `handle`: an event when the
/// view is served at its events, noted in the registry and queued for the
/// next pass. Nothing else is done inside the title's call.
pub fn placed(view: &TitleView, handle: usize) {
    if !takes(view) {
        return;
    }
    let TitleView::Placed { resource, view, .. } = view else {
        return;
    };
    let address = address_of(view);
    let first = first_of(view);
    let (_, key) = super::placed::key_of(address, resource);
    let kind = {
        let mut registry = REGISTRY.lock().unwrap_or_else(PoisonError::into_inner);
        let kind = kind_of(registry.get(&address).copied(), &key, first);
        registry.insert(address, (key, first));
        kind
    };
    QUEUE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push_back(Event {
            address,
            resource: *resource,
            first,
            handle,
            kind,
        });
    COUNTS[kind as usize].fetch_add(1, Ordering::Relaxed);
    if !TELLING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
}

/// Serves the events waiting, in their order, on `list` of `host`, until
/// `until` when given; all of them for a bake (`baking`), whose uploads go
/// in the list's own submission and whose slots show their copies at
/// once; the uploads of the events' copies not filled yet asked again
/// first. The events served.
pub fn drain(host: &Host, list: &mut HostList, until: Option<Instant>, baking: bool) -> usize {
    ask_again(list, baking);
    let mut served = 0;
    while until.is_none_or(|until| Instant::now() < until) {
        let Some(event) = QUEUE
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop_front()
        else {
            break;
        };
        serve(host, list, event, baking);
        served += 1;
    }
    COUNTS[SERVED].fetch_add(u64::try_from(served).unwrap_or(u64::MAX), Ordering::Relaxed);
    served
}

/// Serves `event` on `list` of `host`: the placed texture's copy made from
/// the level the view shows, filled from the writer it aliases or its
/// upload asked, a texture filled again taken as never uploaded, and the
/// slot written made again for draws, keeping what it showed until the
/// copy is filled but for a bake's, readied by the bake's own submission.
fn serve(host: &Host, list: &mut HostList, event: Event, baking: bool) {
    let Some(object) = super::placed::placed_texture(event.address, &event.resource) else {
        return;
    };
    let _ = unsafe { copies::want_level(object, event.first) };
    let Some((copy, _)) = (unsafe { copies::copy_of(object, Ask::Make) }) else {
        return;
    };
    if event.kind == Kind::Again {
        copy.refill();
    }
    let remade = crate::descriptor::heap::holding(event.handle, |heap, slot| {
        let Some(pc) = heap.card_side() else {
            return false;
        };
        if baking {
            readied_by_list(|| rebuild_slot(host, &pc, heap, slot, true));
        } else {
            rebuild_slot(host, &pc, heap, slot, true);
        }
        true
    });
    if remade == Some(true) {
        COUNTS[SLOTS].fetch_add(1, Ordering::Relaxed);
    }
    if unsafe { super::alias::fill(host, list, object, event.address) } {
        return;
    }
    if ask(list, object, &copy, baking) && !copy.filled() {
        UNFILLED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((object, Arc::downgrade(&copy)));
    }
}

/// Asks `list` for the upload of `copy`, the copy of the title texture at
/// `object`: in the list's own submission for a bake, else ahead of the
/// lists where it may, the slots naming it held on what they showed until
/// it has landed, and any stand-in the texture pass made of it waiting for
/// that landing. Whether it was asked.
fn ask(list: &mut HostList, object: usize, copy: &Arc<PcTexture>, baking: bool) -> bool {
    let asked = if baking {
        unsafe { copies::ask_upload_now(list, object) }
    } else {
        unsafe { copies::ask_upload_ahead(list, object) }
    };
    if asked {
        COUNTS[ASKED].fetch_add(1, Ordering::Relaxed);
        if !baking && super::ahead::on_way(copy) {
            standin::ahead(copy);
        }
    }
    asked
}

/// Asks `list` again for the uploads of the events' copies not filled
/// yet, 256 at most, those on their way ahead of the lists kept for later
/// and those filled, let go or no longer their textures' forgotten.
fn ask_again(list: &mut HostList, baking: bool) {
    let listed = std::mem::take(&mut *UNFILLED.lock().unwrap_or_else(PoisonError::into_inner));
    let mut kept = Vec::with_capacity(listed.len());
    let mut asked = 0;
    for (object, weak) in listed {
        let Some(copy) = weak.upgrade() else {
            continue;
        };
        if copy.filled() || !unsafe { copies::names(object, &copy) } {
            continue;
        }
        if asked < MOST_AGAIN && !super::ahead::on_way(&copy) {
            asked += 1;
            ask(list, object, &copy, baking);
        }
        kept.push((object, weak));
    }
    UNFILLED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .extend(kept);
}

/// The events waiting for a pass.
pub fn waiting() -> usize {
    QUEUE.lock().unwrap_or_else(PoisonError::into_inner).len()
}

/// Tells, on the meter's longer lines, the events since the start by how
/// they found the registry, those served, the uploads asked, the slots
/// made again, and those waiting.
fn speak(_frames: u64, long: bool) {
    if !long {
        return;
    }
    let counts = COUNTS.each_ref().map(|count| count.load(Ordering::Relaxed));
    tracing::info!(
        target: "d3d12",
        new = counts[Kind::New as usize],
        levels = counts[Kind::Levels as usize],
        other = counts[Kind::Other as usize],
        again = counts[Kind::Again as usize],
        served = counts[SERVED],
        uploads_asked = counts[ASKED],
        slots_made = counts[SLOTS],
        waiting = waiting(),
        "placed views served at the title's events since the start"
    );
}

#[cfg(test)]
mod tests;
