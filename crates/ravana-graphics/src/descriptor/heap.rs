//! The title's descriptor heaps. A heap's slots lie at the title's
//! placement address when it gives one of the heap's exact size, else in
//! zeroed memory of Ravana's own, 64-byte aligned. Shader-visible heaps of
//! views or samplers are in a registry the writers of descriptors look
//! them up in; their card side is made the first time something asks for
//! it, slots written before then waiting for it in the heap's pending
//! list and slots written after made on the card at once. What the title
//! writes into a placed one as bytes, with no call, rounds follow at each
//! submission (`round`), as they follow its descriptor copies when copies
//! are left to them (`copy`): a copy into a placed heap is then the
//! round's from the write log, and one into a heap in Ravana's own memory
//! is marked for the round in a bit of its slot, with no lock. A view heap
//! carries what the heap passes keep of it, made once, so a slot made or a
//! table read reaches its heap's state with no lock of every heap's. The
//! registry is kept whole in 16 shards, each behind a lock on lines of
//! memory of its own, a thread reading only its own shard and a change
//! made in all of them (`RAVANA_HEAP_REGISTRY_SHARDED`), so the game's
//! threads writing descriptors at once never meet on the lock's line. A
//! shader-visible view heap carries its image on the card, made with it
//! (`super::heap_image`); the slots of a heap of views that goes name no
//! image handle from then on (`super::image_handles`).

use std::alloc::Layout;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, RwLock, RwLockReadGuard};

use ravana_core::switches::{Flag, Rule};

use windows::Win32::Graphics::Direct3D12::{
    ID3D12DescriptorHeap, ID3D12DeviceChild, ID3D12Object, ID3D12Pageable,
};
use windows::core::{GUID, Interface};

use super::heap_image::{self, Image, Writer};
use super::pc::{self, PcHeap};
use super::round::Seen;
use super::{SAMPLERS, VIEWS, increment};
use crate::draw::heap_pass::HeapState;
use crate::host::Host;
use crate::object::{
    self, Answers, E_INVALIDARG, E_OUTOFMEMORY, Kind, Object, Table, unwritten_slots,
};

/// The alignment of a heap's own memory.
const ALIGNMENT: usize = 64;

/// The flag of a shader-visible heap.
const SHADER_VISIBLE: u32 = 1;

/// The shader-visible heaps of views or samplers: start, end and the heap
/// object, whole in every shard.
static REGISTRY: Registry = Registry::new();

/// The registry's shards.
const SHARDS: usize = 16;

/// Whether each thread reads a shard of the registry of its own:
/// `RAVANA_HEAP_REGISTRY_SHARDED`, on unless 0.
static SHARDED: Flag = Flag::new("RAVANA_HEAP_REGISTRY_SHARDED", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// What [`sharded`] says on this test thread; as the switch says where
    /// none.
    pub(crate) static SHARDED_TESTED: std::cell::Cell<Option<bool>> =
        const { std::cell::Cell::new(None) };
}

/// Whether this thread reads a shard of its own, `RAVANA_HEAP_REGISTRY_SHARDED`;
/// in tests the test thread's word first.
fn sharded() -> bool {
    #[cfg(test)]
    if let Some(tested) = SHARDED_TESTED.get() {
        return tested;
    }
    SHARDED.on()
}

/// The shard the next thread to read the registry takes.
static NEXT_SHARD: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    /// The shard this thread reads, once it read one.
    static MY_SHARD: std::cell::Cell<usize> = const { std::cell::Cell::new(usize::MAX) };
}

/// The registered heaps: start, end and the heap object.
type Registered = Vec<(usize, usize, usize)>;

/// One shard of the registry, on lines of memory of its own.
#[derive(Debug)]
#[repr(align(128))]
struct Shard(RwLock<Registered>);

/// The registry, whole in each of its shards.
#[derive(Debug)]
struct Registry {
    /// The shards.
    shards: [Shard; SHARDS],
}

impl Registry {
    /// No heap in any shard.
    const fn new() -> Self {
        Self {
            shards: [const { Shard(RwLock::new(Vec::new())) }; SHARDS],
        }
    }

    /// The shard this thread reads, held for reading: its own with the
    /// switch on, taken in turn at its first read, else the first.
    fn read(&self) -> RwLockReadGuard<'_, Registered> {
        let at = if sharded() {
            MY_SHARD.with(|mine| {
                if mine.get() == usize::MAX {
                    mine.set(NEXT_SHARD.fetch_add(1, Ordering::Relaxed) % SHARDS);
                }
                mine.get()
            })
        } else {
            0
        };
        self.shards
            .get(at)
            .map_or(&self.shards[0], |shard| shard)
            .0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Every shard changed by `change`, one after another, each held for
    /// writing while it changes: once done, no reader holds the registry
    /// as it was.
    fn change(&self, change: impl Fn(&mut Registered)) {
        for shard in &self.shards {
            change(&mut shard.0.write().unwrap_or_else(PoisonError::into_inner));
        }
    }
}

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

/// Slots of a heap, a bit each, marked, unmarked, looked at and taken
/// with no lock: the slots copied into a heap in Ravana's own memory while
/// copies are left to the rounds, which take them, and a view heap's slots
/// showing buffer views, with those made since the buffer pass looked.
#[derive(Debug, Default)]
pub struct Marked {
    /// A bit per slot.
    bits: Box<[AtomicU64]>,
    /// Whether a bit may be set: set after a mark sets one, cleared before
    /// the bits are taken, so a mark the taking misses leaves it set.
    any: AtomicBool,
}

impl Marked {
    /// Room for `count` slots rounded up to a whole 64, none in.
    pub fn new(count: u32) -> Self {
        Self {
            bits: (0..count.div_ceil(64)).map(|_| AtomicU64::new(0)).collect(),
            any: AtomicBool::new(false),
        }
    }

    /// The word holding slot `slot`'s bit, and the bit; none past the
    /// room.
    fn bit(&self, slot: u32) -> Option<(&AtomicU64, u64)> {
        let word = self.bits.get(usize::try_from(slot / 64).ok()?)?;
        Some((word, 1 << (slot % 64)))
    }

    /// Marks slot `slot`, nothing past the room.
    pub fn mark_one(&self, slot: u32) {
        self.mark(slot, slot.saturating_add(1));
    }

    /// Unmarks slot `slot`: whether it was marked. A slot not marked costs
    /// one load; whoever marks and unmarks one slot does it under that
    /// slot's own gate, so the load sees the last.
    pub fn unmark(&self, slot: u32) -> bool {
        let Some((word, bit)) = self.bit(slot) else {
            return false;
        };
        word.load(Ordering::Acquire) & bit != 0 && word.fetch_and(!bit, Ordering::AcqRel) & bit != 0
    }

    /// Whether slot `slot` is marked.
    pub fn is_marked(&self, slot: u32) -> bool {
        self.bit(slot)
            .is_some_and(|(word, bit)| word.load(Ordering::Acquire) & bit != 0)
    }

    /// The marked slots `which` keeps, in order, all left marked.
    pub fn marked(&self, which: impl Fn(u32) -> bool) -> Vec<u32> {
        let mut slots = Vec::new();
        for (word, bits) in (0_u32..).zip(self.bits.iter()) {
            let mut left = bits.load(Ordering::Acquire);
            while left != 0 {
                let slot = word * 64 + left.trailing_zeros();
                left &= left - 1;
                if which(slot) {
                    slots.push(slot);
                }
            }
        }
        slots
    }

    /// The marked slots whose places in their word `mask` holds, in order,
    /// all left marked: one step a word, a test for none of the slots.
    pub fn marked_in(&self, mask: u64) -> Vec<u32> {
        let mut slots = Vec::new();
        for (word, bits) in (0_u32..).zip(self.bits.iter()) {
            let mut left = bits.load(Ordering::Acquire) & mask;
            while left != 0 {
                slots.push(word * 64 + left.trailing_zeros());
                left &= left - 1;
            }
        }
        slots
    }

    /// Marks slots `[first, end)`, a word of them at a time, those past
    /// its room left out; each word is set by one atomic step after the
    /// copy's bytes, so a round that takes the slot reads them.
    pub fn mark(&self, first: u32, end: u32) {
        let mut slot = u64::from(first);
        let end = u64::from(end);
        let mut new = false;
        while slot < end {
            let word = slot / 64;
            let Some(bits) = self.bits.get(usize::try_from(word).unwrap_or(usize::MAX)) else {
                break;
            };
            let to = end.min((word + 1) * 64);
            let width = to - slot;
            let mask = if width >= 64 {
                u64::MAX
            } else {
                ((1_u64 << width) - 1) << (slot % 64)
            };
            new |= bits.fetch_or(mask, Ordering::AcqRel) & mask != mask;
            slot = to;
        }
        if new {
            self.any.store(true, Ordering::Release);
        }
    }

    /// Takes every marked slot, in order, leaving none marked; nothing to
    /// look at when no mark set a bit since the last taking.
    pub fn take_marked(&self) -> Vec<u32> {
        let mut slots = Vec::new();
        if !self.any.swap(false, Ordering::AcqRel) {
            return slots;
        }
        for (word, bits) in (0_u32..).zip(self.bits.iter()) {
            if bits.load(Ordering::Relaxed) == 0 {
                continue;
            }
            let mut taken = bits.swap(0, Ordering::AcqRel);
            while taken != 0 {
                slots.push(word * 64 + taken.trailing_zeros());
                taken &= taken - 1;
            }
        }
        slots
    }
}

/// Slots the rounds made from copies into heaps in Ravana's own memory,
/// since [`take_copied_made`] last took them.
static COPIED_MADE: AtomicU64 = AtomicU64::new(0);

/// The slots in each batch the rounds make copies' slots in.
const COPIED_BATCH: usize = 64;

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
    /// The slots copied into it for the rounds to make, when it is a
    /// shader-visible heap in Ravana's own memory; room for none otherwise.
    copied: Marked,
    /// What the heap passes keep of it, a view heap's, made at the first
    /// asking and reached with no lock after.
    passes: OnceLock<Arc<HeapState>>,
    /// Its bytes on the card, a shader-visible view heap's while the images
    /// are on (`super::heap_image`).
    image: Option<Arc<Image>>,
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

    /// Its image on the card, where it has one.
    pub const fn image(&self) -> Option<&Arc<Image>> {
        self.image.as_ref()
    }

    /// Its card side when it was made, without making it.
    pub fn made_card_side(&self) -> Option<Arc<PcHeap>> {
        self.card.get().cloned().flatten()
    }

    /// Its card side where made already, borrowed, none made for the ask:
    /// for the game's writes, which take no count the threads binding
    /// would meet on.
    pub fn card_made(&self) -> Option<&PcHeap> {
        self.card.get()?.as_deref()
    }

    /// Its card side, made now if it has none, as [`DescriptorHeap::card_side`]
    /// makes it, borrowed: the threads binding at once take no count of
    /// it, whose line they would meet on at every call.
    pub fn card_ref(&self) -> Option<&PcHeap> {
        if let Some(made) = self.card.get() {
            return made.as_deref();
        }
        self.card_side()?;
        self.card.get()?.as_deref()
    }

    /// What rounds keep of it, locked.
    pub fn seen(&self) -> MutexGuard<'_, Seen> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What the heap passes keep of it, made by `make` at the first asking,
    /// once, whichever threads ask together; one atomic load after.
    pub fn passes(&self, make: impl FnOnce() -> Arc<HeapState>) -> &HeapState {
        self.passes.get_or_init(make)
    }

    /// What the heap passes keep of it, when made.
    pub fn passes_made(&self) -> Option<&Arc<HeapState>> {
        self.passes.get()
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

    /// Leaves slots `first` on, `count` of them at most to the heap's end,
    /// which a descriptor copy wrote, to the round before the next
    /// submission and the draws that read them, as copies left to the
    /// rounds are (`super::copy`): noted as waiting for the card side while
    /// it is not made, under the lock its making drains them under; nothing
    /// more for a placed heap, whose written pages the write log shows the
    /// round; marked for the round in a heap in Ravana's own memory, which
    /// the write log does not watch; nothing for a heap whose card side was
    /// refused.
    fn copied(&self, first: u32, count: u32) {
        let end = first.saturating_add(count).min(self.count());
        if self.card.get().is_none() {
            let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
            if self.card.get().is_none() {
                for slot in first..end {
                    pending.note(slot);
                }
                return;
            }
        }
        if !self.placed() && matches!(self.card.get(), Some(Some(_))) {
            self.copied.mark(first, end);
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
    /// takes it out of the registry and its image out of the sends, has a
    /// heap of views' slots name no image handle, and gives its own memory
    /// back.
    fn drop(&mut self) {
        crate::draw::heap_pass::forget_heap(self);
        if self.kind() == VIEWS {
            let bytes = u64::from(self.count()) * u64::from(self.increment());
            let end = self
                .start
                .saturating_add(usize::try_from(bytes).unwrap_or(usize::MAX));
            super::image_handles::heap_gone(self.start, end);
            super::buffer_handles::heap_gone(self.start, end);
        }
        if self.visible {
            let object = Object::<Self>::address_of(self);
            REGISTRY.change(|registered| registered.retain(|&(_, _, heap)| heap != object));
        }
        if let Some(image) = &self.image {
            heap_image::forget(image);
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
    let copied = if visible && !placed {
        Marked::new(words[1])
    } else {
        Marked::default()
    };
    let image = if visible && words[0] == VIEWS {
        heap_image::made(start, words[1], placed)
    } else {
        None
    };
    let heap = DescriptorHeap {
        description: words,
        start,
        own,
        visible,
        pending: Mutex::new(Pending::default()),
        card: OnceLock::new(),
        seen: Mutex::new(Seen::default()),
        copied,
        passes: OnceLock::new(),
        image,
    };
    let made = Object::boxed(&TABLE, heap);
    if visible {
        let object = made.expose_provenance();
        REGISTRY.change(|registered| registered.push((start, start + size, object)));
    }
    unsafe { object::give::<DescriptorHeap>(made, iid, out) }
}

/// Whether `[address, address + length)` meets the memory of a registered
/// heap placed in title memory, as a copy into a placed heap's records
/// does.
pub fn in_placed(address: u64, length: u64) -> bool {
    let end = address.saturating_add(length);
    let registry = REGISTRY.read();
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
    let registry = REGISTRY.read();
    for &(_, _, heap) in registry.iter() {
        visit(unsafe { Object::<DescriptorHeap>::state(std::ptr::with_exposed_provenance(heap)) });
    }
}

/// Takes a reference to the shader-visible title heap whose state is
/// `heap`, for work that reads it after the call that named it has
/// returned: the heap object's address, to give back with [`let_go`].
pub fn hold(heap: &DescriptorHeap) -> usize {
    let object = Object::<DescriptorHeap>::address_of(heap);
    unsafe { object::add_ref(std::ptr::with_exposed_provenance_mut(object)) };
    object
}

/// Gives back the reference [`hold`] took of the heap object at `object`:
/// the heap goes now when the title let it go meanwhile.
///
/// # Safety
///
/// `object` is a heap [`hold`] took a reference to, given back once.
pub unsafe fn let_go(object: usize) {
    unsafe { object::release::<DescriptorHeap>(std::ptr::with_exposed_provenance_mut(object)) };
}

/// The state of the heap object at `object` that [`hold`] holds.
///
/// # Safety
///
/// `object` is a heap a reference is held to for at least `'a`.
pub unsafe fn held<'a>(object: usize) -> &'a DescriptorHeap {
    unsafe { Object::<DescriptorHeap>::state(std::ptr::with_exposed_provenance(object)) }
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
    let registry = REGISTRY.read();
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
    let registry = REGISTRY.read();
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

/// [`follow`] for a write at `handle`, then `visit` with the heap holding
/// it and the slot, in one look at the registry: what `visit` gives; none
/// where no registered heap holds the handle.
pub fn follow_then<T>(handle: usize, visit: impl FnOnce(&DescriptorHeap, u32) -> T) -> Option<T> {
    holding(handle, |heap, slot| {
        heap.wait(slot, 1);
        visit(heap, slot)
    })
}

/// Runs `visit` with the registered heaps a write of `count` slots from
/// `first`, `step` bytes apart, lies in, each with its first slot there and
/// the slots written: once, the registry held, when the write lies inside
/// one registered heap of that increment from a slot's start; else slot by
/// slot, each in the first registered heap holding it.
fn each_written(first: usize, count: u32, step: u32, visit: impl Fn(&DescriptorHeap, u32, u32)) {
    match count {
        0 => return,
        1 => {
            holding(first, |heap, slot| visit(heap, slot, 1));
            return;
        }
        _ => {}
    }
    let bytes = usize::try_from(u64::from(count) * u64::from(step)).unwrap_or(usize::MAX);
    let end = first.saturating_add(bytes);
    let registry = REGISTRY.read();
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
            visit(heap, slot, count);
            return;
        }
    }
    drop(registry);
    for index in 0..count {
        let offset = usize::try_from(u64::from(index) * u64::from(step)).unwrap_or(0);
        holding(first.wrapping_add(offset), |heap, slot| {
            visit(heap, slot, 1);
        });
    }
}

/// Makes the card side follow a write of `count` slots from `first`,
/// `step` bytes apart: as one range when it lies inside one registered
/// heap of that increment from a slot's start, else slot by slot.
pub fn follow_range(first: usize, count: u32, step: u32) {
    each_written(first, count, step, |heap, slot, count| {
        heap.wait(slot, count);
    });
}

/// Marks in the image of each registered heap it lies in a write of `count`
/// slots from `first`, `step` bytes apart, as `writer` made it, found as
/// [`follow_range`] finds a write; nothing in a heap with no image.
pub fn image_written(first: usize, count: u32, step: u32, writer: Writer) {
    each_written(first, count, step, |heap, slot, count| {
        if let Some(image) = heap.image() {
            image.written(slot, count, writer);
        }
    });
}

/// Leaves a descriptor copy of `count` slots from `first`, `step` bytes
/// apart, to the rounds and the draws, as the heap's `copied` says,
/// found as [`follow_range`] finds a write: the copying thread takes no
/// lock of Ravana's but the registry's shared one, and the pending list's
/// while a heap has no card side yet.
pub fn copied_range(first: usize, count: u32, step: u32) {
    each_written(first, count, step, |heap, slot, count| {
        heap.copied(slot, count);
    });
}

/// Makes on `host`'s card, not for a draw, the slots copies marked in each
/// registered heap in Ravana's own memory since the last call, in batches
/// of 64 over the threads kept for rounds and this one: the round's part
/// for copies left to it into heaps the write log does not watch, called
/// by every round. The marks of a heap whose card side was refused are let
/// go.
pub fn make_copied(host: &Host) {
    each_visible(|heap| {
        if heap.placed() {
            return;
        }
        let slots = heap.copied.take_marked();
        if slots.is_empty() {
            return;
        }
        let Some(card) = heap.made_card_side() else {
            return;
        };
        let batches: Vec<&[u32]> = slots.chunks(COPIED_BATCH).collect();
        super::helpers::each(batches.len(), &|batch| {
            for &slot in batches.get(batch).copied().unwrap_or_default() {
                pc::rebuild_slot(host, &card, heap, slot, false);
            }
        });
        COPIED_MADE.fetch_add(
            u64::try_from(slots.len()).unwrap_or(u64::MAX),
            Ordering::Relaxed,
        );
    });
}

/// The slots rounds made from copies into heaps in Ravana's own memory
/// since the last call, for the copies' line.
pub fn take_copied_made() -> u64 {
    COPIED_MADE.swap(0, Ordering::Relaxed)
}
