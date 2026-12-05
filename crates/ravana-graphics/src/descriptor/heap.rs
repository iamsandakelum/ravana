//! The title's descriptor heaps. A heap's slots lie at the title's
//! placement address when it gives one of the heap's exact size, else in
//! zeroed memory of Ravana's own, 64-byte aligned. Shader-visible heaps of
//! views or samplers are in a registry the writers of descriptors look
//! them up in; their card side is made the first time something asks for
//! it, slots written before then waiting for it in the heap's pending
//! list and slots written after made on the card at once. What the title
//! writes into a placed one as bytes, with no call, rounds follow at each
//! submission (`round`).

use std::alloc::Layout;
use std::ffi::c_void;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, RwLock};

use windows::Win32::Graphics::Direct3D12::{
    ID3D12DescriptorHeap, ID3D12DeviceChild, ID3D12Object, ID3D12Pageable,
};
use windows::core::{GUID, Interface};

use super::pc::{self, PcHeap};
use super::round::Seen;
use super::{SAMPLERS, VIEWS, increment};
use crate::object::{
    self, Answers, E_INVALIDARG, E_OUTOFMEMORY, Kind, Object, Table, unwritten_slots,
};

/// The alignment of a heap's own memory.
const ALIGNMENT: usize = 64;

/// The flag of a shader-visible heap.
const SHADER_VISIBLE: u32 = 1;

/// The shader-visible heaps of views or samplers: start, end and the heap
/// object.
static REGISTRY: RwLock<Vec<(usize, usize, usize)>> = RwLock::new(Vec::new());

/// Slots written before the heap's card side exists, each once.
#[derive(Debug, Default)]
pub struct Pending {
    /// The slots, in the order first written.
    slots: Vec<u32>,
    /// A bit per slot: whether it is in `slots`.
    marked: Vec<u64>,
}

impl Pending {
    /// Notes `slot`, once.
    fn note(&mut self, slot: u32) {
        let word = usize::try_from(slot / 64).unwrap_or(usize::MAX);
        if self.marked.len() <= word {
            self.marked.resize(word + 1, 0);
        }
        let bit = 1_u64 << (slot % 64);
        if let Some(marks) = self.marked.get_mut(word)
            && *marks & bit == 0
        {
            *marks |= bit;
            self.slots.push(slot);
        }
    }
}

/// A title descriptor heap.
#[repr(C)]
#[derive(Debug)]
pub struct DescriptorHeap {
    /// The title's description: kind, count, flags, node mask.
    description: [u32; 4],
    /// The address of slot 0.
    start: usize,
    /// Its own memory's layout, when it is not placed.
    own: Option<Layout>,
    /// Whether it is a shader-visible heap of views or samplers.
    visible: bool,
    /// Slots written before its card side exists.
    pending: Mutex<Pending>,
    /// Its card side once asked for: the PC heap, or none when the host
    /// refused it.
    card: OnceLock<Option<Arc<PcHeap>>>,
    /// What rounds keep of it.
    seen: Mutex<Seen>,
}

impl Answers for DescriptorHeap {
    const KIND: Kind = Kind::DescriptorHeap;
    const IDS: &'static [GUID] = &[
        ID3D12DescriptorHeap::IID,
        ID3D12Pageable::IID,
        ID3D12DeviceChild::IID,
        ID3D12Object::IID,
    ];
}

impl DescriptorHeap {
    /// Its kind: views, samplers, render targets or depth.
    pub const fn kind(&self) -> u32 {
        self.description[0]
    }

    /// The bytes between its slots.
    pub const fn increment(&self) -> u32 {
        increment(self.description[0])
    }

    /// Its slots.
    pub const fn count(&self) -> u32 {
        self.description[1]
    }

    /// The address of slot 0.
    pub const fn start(&self) -> usize {
        self.start
    }

    /// The slot at `handle`, when it lies in the heap.
    pub fn slot(&self, handle: usize) -> Option<u32> {
        let step = usize::try_from(self.increment())
            .ok()
            .filter(|&step| step > 0)?;
        let slot = u32::try_from(handle.checked_sub(self.start)? / step).ok()?;
        (slot < self.count()).then_some(slot)
    }

    /// The handle of `slot`, when the heap has it.
    pub fn handle(&self, slot: u32) -> Option<usize> {
        if slot >= self.count() {
            return None;
        }
        let offset = usize::try_from(u64::from(slot) * u64::from(self.increment())).ok()?;
        self.start.checked_add(offset)
    }

    /// Whether it lies at the title's placement address.
    pub const fn placed(&self) -> bool {
        self.own.is_none()
    }

    /// Its card side when it was made, without making it.
    pub fn made_card_side(&self) -> Option<Arc<PcHeap>> {
        self.card.get().cloned().flatten()
    }

    /// What rounds keep of it, locked.
    pub fn seen(&self) -> MutexGuard<'_, Seen> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The slots written before its card side exists, in order.
    pub fn pending(&self) -> Vec<u32> {
        self.pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .slots
            .clone()
    }

    /// Makes the card side follow slots `first` on, `count` of them at
    /// most to the heap's end: made on the card at once when the heap has
    /// its card side, else noted as waiting for it, the card side looked
    /// for again under the lock its making drains the waiting slots under,
    /// so no slot is noted after that drain.
    fn wait(&self, first: u32, count: u32) {
        let end = first.saturating_add(count).min(self.count());
        let made = |card: &Arc<PcHeap>| {
            if let Some(host) = crate::host::host() {
                for slot in first..end {
                    pc::rebuild_slot(host, card, self, slot, false);
                }
            }
        };
        if let Some(Some(card)) = self.card.get() {
            made(card);
            return;
        }
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(Some(card)) = self.card.get() {
            drop(pending);
            made(card);
            return;
        }
        for slot in first..end {
            pending.note(slot);
        }
    }

    /// Its card side, spec 05 3.11: made the first time it is asked for, a
    /// shader-visible heap of views or samplers on a card, the slots
    /// written before then made on it at once, under the lock that slots
    /// waiting for it are noted under; none for other heaps, without a
    /// card, or when the card refused it.
    pub fn card_side(&self) -> Option<Arc<PcHeap>> {
        if !self.visible {
            return None;
        }
        if let Some(made) = self.card.get() {
            return made.clone();
        }
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        self.card
            .get_or_init(|| {
                let host = crate::host::host()?;
                let made = Arc::new(pc::make_heap(host, self.kind(), self.count())?);
                for slot in std::mem::take(&mut *pending).slots {
                    pc::rebuild_slot(host, &made, self, slot, false);
                }
                Some(made)
            })
            .clone()
    }
}

impl Drop for DescriptorHeap {
    /// Forgets its pass state, before its memory can hold another heap,
    /// takes it out of the registry and gives its own memory back.
    fn drop(&mut self) {
        crate::draw::heap_pass::forget_heap(self);
        if self.visible {
            let object = Object::<Self>::address_of(self);
            REGISTRY
                .write()
                .unwrap_or_else(PoisonError::into_inner)
                .retain(|&(_, _, heap)| heap != object);
        }
        if let Some(layout) = self.own {
            let memory = std::ptr::with_exposed_provenance_mut(self.start);
            unsafe { std::alloc::dealloc(memory, layout) };
        }
    }
}

/// `GetDesc`, which returns a structure: the room for it comes first and
/// the heap second; the description written through `out` when it is not
/// null, and `out` given back.
///
/// # Safety
///
/// `out` is null or room for four words; `this` is a live heap.
unsafe extern "system" fn description(first: *mut c_void, second: *mut c_void) -> *mut c_void {
    let (out, this) =
        object::room_and_object(first, second, &[&TABLE], "ID3D12DescriptorHeap::GetDesc");
    let heap = unsafe { Object::<DescriptorHeap>::state(this) };
    if !out.is_null() {
        unsafe { out.cast::<[u32; 4]>().write_unaligned(heap.description) };
    }
    out
}

/// The CPU and GPU start, alike: the address of slot 0, in a register.
///
/// # Safety
///
/// `this` is a live heap.
unsafe extern "system" fn start(this: *mut c_void) -> usize {
    unsafe { Object::<DescriptorHeap>::state(this) }.start
}

/// The heaps' table.
pub(crate) static TABLE: Table = Table({
    let mut slots = object::table(
        unwritten_slots!(Kind::DescriptorHeap),
        object::query::<DescriptorHeap> as *const (),
        object::release::<DescriptorHeap> as *const (),
    );
    slots[7] = object::get_device::<DescriptorHeap> as *const ();
    slots[8] = description as *const ();
    slots[9] = start as *const ();
    slots[10] = start as *const ();
    slots
});

/// The placement address and size a newer title puts after the
/// description, zeros when they cannot be read.
///
/// # Safety
///
/// `description` points at a description.
unsafe fn placement(description: *const [u32; 4]) -> (u64, u64) {
    let after = description.addr() + 16;
    let read = |at: usize| ravana_sys::probe::read_u64(at).unwrap_or(0);
    (read(after), read(after + 8))
}

/// `CreateDescriptorHeap(description, iid, out)`, device slot 0x70: a
/// heap of the description's kind and count, at least one slot; placed at
/// the title's address when it gives a placement of exactly the heap's
/// size; invalid for no description, an unknown kind or a placement that
/// runs past the end of memory.
///
/// # Safety
///
/// `description` is null or a description; `iid` is null or an id; `out`
/// is null or room for a pointer.
pub unsafe extern "system" fn create(
    _device: *mut c_void,
    description: *const [u32; 4],
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    if description.is_null() {
        return E_INVALIDARG;
    }
    let words = unsafe { description.read_unaligned() };
    let step = u64::from(increment(words[0]));
    if step == 0 {
        return E_INVALIDARG;
    }
    let bytes = step * u64::from(words[1].max(1));
    let Ok(size) = usize::try_from(bytes) else {
        return E_INVALIDARG;
    };
    let (address, placed_size) = unsafe { placement(description) };
    let placed = address != 0 && placed_size == bytes;
    let (start, own) = if placed {
        let Some(start) = usize::try_from(address)
            .ok()
            .filter(|start| start.checked_add(size).is_some())
        else {
            return E_INVALIDARG;
        };
        (start, None)
    } else {
        let Ok(layout) = Layout::from_size_align(size, ALIGNMENT) else {
            return E_INVALIDARG;
        };
        let memory = unsafe { std::alloc::alloc_zeroed(layout) };
        if memory.is_null() {
            return E_OUTOFMEMORY;
        }
        (memory.expose_provenance(), Some(layout))
    };
    let visible = words[2] & SHADER_VISIBLE != 0 && matches!(words[0], VIEWS | SAMPLERS);
    let heap = DescriptorHeap {
        description: words,
        start,
        own,
        visible,
        pending: Mutex::new(Pending::default()),
        card: OnceLock::new(),
        seen: Mutex::new(Seen::default()),
    };
    let made = Object::boxed(&TABLE, heap);
    if visible {
        REGISTRY
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .push((start, start + size, made.expose_provenance()));
    }
    unsafe { object::give::<DescriptorHeap>(made, iid, out) }
}

/// Whether `[address, address + length)` meets the memory of a registered
/// heap placed in title memory, as a copy into a placed heap's records
/// does.
pub fn in_placed(address: u64, length: u64) -> bool {
    let end = address.saturating_add(length);
    let registry = REGISTRY.read().unwrap_or_else(PoisonError::into_inner);
    registry.iter().any(|&(start, past, heap)| {
        (start as u64) < end
            && address < past as u64
            && unsafe { Object::<DescriptorHeap>::state(std::ptr::with_exposed_provenance(heap)) }
                .placed()
    })
}

/// Runs `visit` over every registered heap, the registry held so none
/// goes meanwhile.
pub fn each_visible(mut visit: impl FnMut(&DescriptorHeap)) {
    let registry = REGISTRY.read().unwrap_or_else(PoisonError::into_inner);
    for &(_, _, heap) in registry.iter() {
        visit(unsafe { Object::<DescriptorHeap>::state(std::ptr::with_exposed_provenance(heap)) });
    }
}

/// The card side of the title heap object at `heap`, made at its first
/// asking, as draws ask for the heaps they bind.
///
/// # Safety
///
/// `heap` is a live title descriptor heap.
pub unsafe fn heap_of(heap: usize) -> Option<Arc<PcHeap>> {
    let object = std::ptr::with_exposed_provenance::<c_void>(heap);
    unsafe { Object::<DescriptorHeap>::state(object) }.card_side()
}

/// The PC card handle of the title table starting at `handle` (a title
/// heap's card and processor handles are one address): its slot in the
/// card side of the first registered heap holding it; none outside every
/// heap, past the mirrored slots, or without a card side.
pub fn gpu_table(handle: u64) -> Option<u64> {
    let handle = usize::try_from(handle).ok()?;
    let registry = REGISTRY.read().unwrap_or_else(PoisonError::into_inner);
    let &(_, _, heap) = registry
        .iter()
        .find(|&&(start, end, _)| (start..end).contains(&handle))?;
    let heap = unsafe { Object::<DescriptorHeap>::state(std::ptr::with_exposed_provenance(heap)) };
    let slot = heap.slot(handle)?;
    let card = heap.card_side()?;
    (slot < card.sizing().mirrored).then(|| card.gpu(slot))
}

/// Runs `visit` on the first registered heap holding `handle` and its slot
/// there, the registry held so the heap stays meanwhile; `None` outside
/// every heap.
pub fn holding<T>(handle: usize, visit: impl FnOnce(&DescriptorHeap, u32) -> T) -> Option<T> {
    let registry = REGISTRY.read().unwrap_or_else(PoisonError::into_inner);
    let &(_, _, heap) = registry
        .iter()
        .find(|&&(start, end, _)| (start..end).contains(&handle))?;
    let heap = unsafe { Object::<DescriptorHeap>::state(std::ptr::with_exposed_provenance(heap)) };
    let slot = heap.slot(handle)?;
    Some(visit(heap, slot))
}

/// Makes the card side follow a write at `handle`: in the first
/// registered heap holding it, the slot is made on the card, or waits for
/// the card side.
pub fn follow(handle: usize) {
    holding(handle, |heap, slot| heap.wait(slot, 1));
}

/// Makes the card side follow a write of `count` slots from `first`,
/// `step` bytes apart: as one range when it lies inside one registered
/// heap of that increment from a slot's start, else slot by slot.
pub fn follow_range(first: usize, count: u32, step: u32) {
    match count {
        0 => return,
        1 => return follow(first),
        _ => {}
    }
    let bytes = usize::try_from(u64::from(count) * u64::from(step)).unwrap_or(usize::MAX);
    let end = first.saturating_add(bytes);
    let registry = REGISTRY.read().unwrap_or_else(PoisonError::into_inner);
    let mut found = registry
        .iter()
        .filter(|&&(start, stop, _)| start < end && first < stop);
    if let (Some(&(start, stop, heap)), None) = (found.next(), found.next())
        && start <= first
        && end <= stop
    {
        let heap =
            unsafe { Object::<DescriptorHeap>::state(std::ptr::with_exposed_provenance(heap)) };
        if heap.increment() == step
            && let Some(slot) = heap.slot(first)
            && heap.handle(slot) == Some(first)
        {
            heap.wait(slot, count);
            return;
        }
    }
    drop(registry);
    for index in 0..count {
        let offset = usize::try_from(u64::from(index) * u64::from(step)).unwrap_or(0);
        follow(first.wrapping_add(offset));
    }
}
