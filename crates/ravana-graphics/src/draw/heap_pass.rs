//! What the heap passes keep for each title view heap, spec 05 3.13 steps
//! 1 and 2, 3.16 and 3.17, and spec 06 3.20's texture pass at its
//! plainest. Each slot made, as the title writes it or a draw or pass
//! makes it, changes the pick backlog: a slot showing a texture is queued
//! for the pass, any other taken out; tables' reads stamp their slots and
//! take them out, as their draws bring their textures up to date. The
//! texture pass takes the due slots in the backlog's order and makes each
//! for a draw, its texture's copy made and an upload asked of the list,
//! decided at submission, within its time and bytes; it looks again at
//! 4, 12, 40, 120 and 400 frames for memory the title fills later, and is
//! done after the last look. `RAVANA_QUEUE_HOST_TEXTURES=0` queues only
//! textures the title fills itself.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Rule};

use super::backlog::{Backlog, Print, Shadow, Verdict, serve};
use super::stamps::{Stamps, Switches};
use crate::descriptor::VIEWS;
use crate::descriptor::heap::{DescriptorHeap, heap_of};
use crate::descriptor::pc::rebuild_slot;
use crate::descriptor::view::TitleView;
use crate::descriptor::write::view_at;
use crate::host::Host;
use crate::list::host::HostList;
use crate::object::Object;
use crate::resource::copies::{
    self, DEPTH_STENCIL, PcTexture, RENDER_TARGET, UNORDERED, host_flags,
};
use crate::resource::formats::footprint;
use crate::resource::objects::{buffer_memory_at, description_at};
use crate::resource::placed::placed_texture;

/// Queues textures the card writes too: `RAVANA_QUEUE_HOST_TEXTURES`, on
/// unless 0.
static QUEUE_HOST_TEXTURES: Flag = Flag::new("RAVANA_QUEUE_HOST_TEXTURES", Rule::OnUnlessZero);

/// Whether a bake is running, which takes more due slots.
static BAKING: AtomicBool = AtomicBool::new(false);

/// The frames after a look the next is due, in turn; the last look ends
/// the slot's watch.
const LOOKS: [u64; 5] = [4, 12, 40, 120, 400];

/// The due slots a pass takes at most.
const MOST_DUE: usize = 4096;

/// The due slots a pass takes at most while a bake runs.
const MOST_DUE_BAKING: usize = 65_536;

/// What the passes keep for one title view heap.
#[derive(Debug)]
pub struct HeapState {
    /// Its pick backlog.
    pub backlog: Mutex<Backlog>,
    /// What the backlog tells without its lock.
    pub shadow: Arc<Shadow>,
    /// Its table stamps.
    pub stamps: Stamps,
}

impl HeapState {
    /// The state of a heap of `slots` slots, its backlog empty.
    fn new(slots: u32) -> Self {
        let shadow = Arc::new(Shadow::new(slots));
        Self {
            backlog: Mutex::new(Backlog::new(Arc::clone(&shadow))),
            shadow,
            stamps: Stamps::new(slots),
        }
    }

    /// The backlog and its shadow.
    fn queue(&self) -> (&Mutex<Backlog>, &Shadow) {
        (&self.backlog, &self.shadow)
    }
}

/// The state of each title view heap, by the handle of its first slot.
static STATES: LazyLock<Mutex<HashMap<usize, Arc<HeapState>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// The state of the title view heap `heap`, made at its first asking;
/// none for a sampler heap.
pub fn state_of(heap: &DescriptorHeap) -> Option<Arc<HeapState>> {
    if heap.kind() != VIEWS {
        return None;
    }
    let mut states = STATES.lock().unwrap_or_else(PoisonError::into_inner);
    let state = states
        .entry(heap.start())
        .or_insert_with(|| Arc::new(HeapState::new(heap.count())));
    Some(Arc::clone(state))
}

/// Forgets the state of `heap`, as the title lets it go.
pub fn forget_heap(heap: &DescriptorHeap) {
    STATES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&heap.start());
}

/// What changed in the backlogs: their write numbers summed, which grows
/// with every slot queued or written again.
pub fn news() -> u64 {
    STATES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .values()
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
            ..
        }) => resource[0] != 1,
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

/// The texture object `view` shows: its resource, or the one standing for
/// the placed texture it views.
fn texture_object(view: &TitleView) -> Option<usize> {
    match view {
        TitleView::Resource { resource, .. } => Some(*resource),
        TitleView::Placed { resource, view, .. } => {
            placed_texture(u64::from(view[11]) << 32 | u64::from(view[10]), resource)
        }
        _ => None,
    }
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
/// 2: for a view heap the pick backlog changes as 3.17.1 says. The slots
/// it made stale, for the caller to make null once it let go of the slot;
/// none for now, as footprints are not noted yet.
pub fn slot_made(
    heap: &DescriptorHeap,
    slot: u32,
    view: Option<&TitleView>,
    seen: bool,
) -> Vec<u32> {
    if let Some(state) = state_of(heap) {
        state.stamps.change(
            (slot, shows_texture(view), seen),
            crate::frames_begun(),
            state.queue(),
            (None, Switches::chosen()),
        );
    }
    Vec::new()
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

/// What a texture pass may spend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
    /// Its time.
    pub milliseconds: u32,
    /// The bytes of the textures it asks uploads of.
    pub bytes: u64,
    /// Whether it runs for a bake.
    pub bake: bool,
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
    pub all_served: bool,
    /// The bytes of the textures it asked uploads of.
    pub bytes: u64,
}

/// The texture pass over the title view heap at `heap` on `list`, spec 06
/// 3.20 at its plainest: the due slots in the backlog's order, at most
/// 4,096, 65,536 for a bake, each made for a draw, its texture's upload
/// asked of the list and decided at submission, while `budget`'s time and
/// bytes last; looked at again at 4, 12, 40, 120 and 400 frames, then
/// done; a slot showing no texture now is done at once. Nothing for no
/// view heap or no PC heap.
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
    if heap == 0 {
        return Served::default();
    }
    let Some(pc) = (unsafe { heap_of(heap) }) else {
        return Served::default();
    };
    let object = std::ptr::with_exposed_provenance::<c_void>(heap);
    let title = unsafe { Object::<DescriptorHeap>::state(object) };
    let Some(state) = state_of(title) else {
        return Served::default();
    };
    let frame = crate::frames_begun();
    let most = if budget.bake || BAKING.load(Ordering::Relaxed) {
        MOST_DUE_BAKING
    } else {
        MOST_DUE
    };
    let scan = state
        .backlog
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .scan(frame);
    let due = serve(scan, most);
    let deadline = Instant::now() + Duration::from_millis(u64::from(budget.milliseconds));
    let mut served = Served {
        ran: true,
        all_served: true,
        bytes: 0,
    };
    let mut told = Vec::with_capacity(due.len());
    for slot in &due {
        if served.bytes >= budget.bytes || Instant::now() >= deadline {
            served.all_served = false;
            break;
        }
        let view = title
            .handle(slot.slot)
            .and_then(|handle| unsafe { view_at(handle) });
        let Some(resource) = view
            .as_ref()
            .filter(|view| shows_texture(Some(*view)))
            .and_then(texture_object)
        else {
            told.push((slot.slot, slot.write, Verdict::Finished));
            continue;
        };
        rebuild_slot(host, &pc, title, slot.slot, true);
        if unsafe { copies::ask_upload(list, resource) } {
            served.bytes += texture_bytes(resource);
        }
        let looks = slot.print.map_or(0, |print| print.looks);
        let verdict = usize::try_from(looks)
            .ok()
            .and_then(|looks| LOOKS.get(looks))
            .map_or(Verdict::Finished, |&wait| Verdict::Fingerprinted {
                due: frame + wait,
                print: Print {
                    print: 1,
                    looks: looks + 1,
                    uploaded: frame,
                    ..Print::default()
                },
            });
        told.push((slot.slot, slot.write, verdict));
    }
    state
        .backlog
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .tell_all(&told);
    served
}

#[cfg(test)]
mod tests;
