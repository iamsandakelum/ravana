//! The card side of the title's shader-visible descriptor heaps, spec 05
//! 3.11, 3.12, 3.14 and 3.25 at their plainest: a PC heap made the first
//! time anything asks a title heap for it, the title's slots mirrored one
//! for one and scratch slots past them, on a capped card just below the
//! null slot whatever the title heap, every slot null at first. A slot
//! the title writes is made from its record, built in this thread's
//! staging slot and copied in; scratch slots are taken in runs by the
//! lists that bind views of their own and given back once the card has
//! run those lists, [`super::scratch`]. With
//! `RAVANA_BUFFER_VIEWS_FOR_DRAWS=1` a view of buffer memory made not for
//! a draw, as the title writes it or a round follows it, looks nothing up:
//! no copy of title memory is found or made, nor its window on the card,
//! and the slot shows the null of its kind until a draw that reads it
//! makes it, as spec 05 3.12 leaves such views. A sampler record in a
//! slot of a view heap shows the null view on every card, unless
//! `RAVANA_NULL_SAMPLER_VIEWS=0`:
//! D3D12 makes no sampler in a view heap's slot, and AMD's driver faulted
//! later on one made there. A null unordered view takes the channel class
//! of the title's view, and a null buffer's is raw unless the title's view
//! is typed, unless `RAVANA_NULL_VIEW_KINDS=0`. A view heap's scratch ends
//! where the region of image handles begins, at one place in every view
//! heap of the card (`super::handles`); the region shows the handles' views
//! of the process's registry where the heap is its host's, else nulls, and
//! the nulls of every kind past it. A handle's view is made as a mirrored
//! slot's is, `make_for_handle`, and made again with the slots showing
//! the same copy (`super::image_handles`).

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use ravana_core::switches::{Flag, Number, Rule};
use ravana_programs::emit::binding::{events_slot, report_slot};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BUFFER_SRV, D3D12_BUFFER_SRV_FLAG_NONE, D3D12_BUFFER_SRV_FLAG_RAW,
    D3D12_COMPARISON_FUNC_NEVER, D3D12_CONSTANT_BUFFER_VIEW_DESC, D3D12_CPU_DESCRIPTOR_HANDLE,
    D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING, D3D12_DESCRIPTOR_HEAP_DESC,
    D3D12_DESCRIPTOR_HEAP_FLAG_NONE, D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
    D3D12_DESCRIPTOR_HEAP_TYPE, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
    D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER, D3D12_FILTER_MIN_MAG_MIP_POINT, D3D12_SAMPLER_DESC,
    D3D12_SHADER_RESOURCE_VIEW_DESC, D3D12_SHADER_RESOURCE_VIEW_DESC_0, D3D12_SRV_DIMENSION_BUFFER,
    D3D12_SRV_DIMENSION_TEXTURE2D, D3D12_TEX2D_SRV, D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
    D3D12_UNORDERED_ACCESS_VIEW_DESC, ID3D12DescriptorHeap, ID3D12Device, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R32_TYPELESS, DXGI_FORMAT_R32_UINT,
};

use super::VIEWS;
use super::heap::DescriptorHeap;
use super::record::{self, VIEW_TAG};
use super::sampler::{pc_sampler, point_mips};
use super::scratch::{Patience, Scratch};
use super::standin;
use super::table;
use super::view::TitleView;
use super::write::view_at;
use crate::host::Host;
use crate::list::host::HostList;
use crate::memory::factory::{self, Buffer, Kind};
use crate::object::Object;
use crate::resource::copies::{self, Ask};
use crate::resource::formats::{
    ResourceDescription, element, family, linear, pc_format, read_format, typeless,
};
use crate::resource::levels;
use crate::resource::objects::buffer_memory_at;
use crate::resource::objects::description_at;
use crate::resource::placed::placed_texture;
use crate::resource::targets::Shape;
use crate::resource::tokens;

/// The view limit at or above which a card is not capped: the views a
/// capped card's heap holds, as translated programs are told.
const UNCAPPED: u32 = ravana_programs::emit::binding::CAPPED_HEAP;

/// The least scratch a view heap keeps, as translated programs are told.
const LEAST_SCRATCH: u32 = ravana_programs::emit::binding::LEAST_SCRATCH;

/// The most scratch an uncapped card's view heap keeps unless asked
/// otherwise.
const UNCAPPED_SCRATCH: u32 = 1 << 20;

/// The slots twins start at: half a twinned heap.
const TWIN_BASE: u32 = 1 << 21;

/// Slots of the processor-only heap nulls are spread from.
const NULL_BLOCK: u32 = 65_536;

/// The largest constant view a slot makes: what a shader can index.
const MOST_CONSTANT: u32 = 65_536;

/// Scratch slots `RAVANA_DYNAMIC_SLOTS` asks for.
static DYNAMIC_SLOTS: Number = Number::new("RAVANA_DYNAMIC_SLOTS");

/// Whether views of buffer memory are made only for the draws and passes
/// that read them: `RAVANA_BUFFER_VIEWS_FOR_DRAWS`, only with 1.
static BUFFER_VIEWS_FOR_DRAWS: Flag = Flag::new("RAVANA_BUFFER_VIEWS_FOR_DRAWS", Rule::OnlyIfOne);

/// Whether a sampler record in a view heap's slot shows the null view:
/// `RAVANA_NULL_SAMPLER_VIEWS`, on unless `0`.
static NULL_SAMPLER_VIEWS: Flag = Flag::new("RAVANA_NULL_SAMPLER_VIEWS", Rule::OnUnlessZero);

/// Whether a null unordered view takes the channel class of the title's
/// view and a null buffer's is raw unless the title's view is typed:
/// `RAVANA_NULL_VIEW_KINDS`, on unless `0`, which makes every null
/// unordered view of 32-bit unsigned words as before.
static NULL_VIEW_KINDS: Flag = Flag::new("RAVANA_NULL_VIEW_KINDS", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// Whether a test on this thread leaves views of buffer memory to the
    /// draws whatever the switch says.
    pub(crate) static TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

thread_local! {
    /// This thread's staging slots: a processor-only heap of one view
    /// slot, and one of one sampler slot, made at first use.
    static STAGING: RefCell<Option<[ID3D12DescriptorHeap; 2]>> = const { RefCell::new(None) };

    /// Whether the slots this thread makes now are readied by the list it
    /// records, which asks their copies' uploads in its own submission.
    static READIED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether the slots this thread makes now are readied by the list it
/// records, as [`readied_by_list`] has them.
pub fn readied() -> bool {
    READIED.get()
}

/// Runs `work` with the slots it makes readied by the list this thread
/// records, which asks their copies' uploads in its own submission, a
/// draw's or a bake's: a slot of a view the texture events serve shows its
/// copy at once, as every list from that submission on reads it filled.
pub fn readied_by_list<T>(work: impl FnOnce() -> T) -> T {
    let before = READIED.replace(true);
    let done = work();
    READIED.set(before);
    done
}

/// How a PC view heap is laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sizing {
    /// Slots of the PC heap.
    pub slots: u32,
    /// Slots kept for scratch, from `ring` on.
    pub scratch: u32,
    /// The title's slots mirrored one for one.
    pub mirrored: u32,
    /// Whether the title's heap was cut to fit.
    pub cut: bool,
    /// The first scratch slot: on a capped card always the one past the
    /// view of nothing that ends the title slots translated programs are
    /// told of, so no title slot below it is ever scratch, elsewhere the
    /// one past the mirrored slots.
    pub ring: u32,
}

impl Sizing {
    /// The layout with its last scratch slot, on a capped card the one
    /// below the null slot, kept for the raw view the programs' reports
    /// land in.
    #[must_use]
    pub const fn keeping_report(self) -> Self {
        Self {
            scratch: self.scratch.saturating_sub(1),
            ..self
        }
    }

    /// The layout with its scratch ending short of the slot two below the
    /// null slot `null`, kept for the raw view the programs' events land
    /// in, and of the slot past it, on a capped card or not.
    #[must_use]
    pub fn keeping_events(self, null: u32) -> Self {
        Self {
            scratch: self
                .scratch
                .min(null.saturating_sub(2).saturating_sub(self.ring)),
            ..self
        }
    }

    /// The layout with its scratch ending short of the region of image
    /// handles `handles`, where there is one; a scratch ending below it
    /// kept whole.
    #[must_use]
    pub fn keeping_handles(self, handles: Option<super::handles::Layout>) -> Self {
        let Some(handles) = handles else {
            return self;
        };
        Self {
            scratch: self.scratch.min(handles.base.saturating_sub(self.ring)),
            ..self
        }
    }
}

/// The layout of a PC view heap for a title heap of `count` slots, with
/// the null slot at `null` (none without a card), twins or not, and
/// `asked` scratch slots if `RAVANA_DYNAMIC_SLOTS` gives some: a capped
/// card keeps 262,144 slots unless asked, between 262,144 and half its
/// views, just below its null slot, the first a view of nothing that ends
/// the title slots and the rest scratch, and mirrors what is left of the
/// title's below them, the slots between a smaller title heap and them
/// null; an uncapped one keeps what the title leaves up to 2^20, at least
/// 262,144, right past the mirrored slots; twins make the heap 2^22 slots.
pub fn view_sizing(count: u32, null: Option<u32>, twins: bool, asked: Option<u32>) -> Sizing {
    let Some(null) = null else {
        let scratch = asked.unwrap_or(UNCAPPED_SCRATCH).max(LEAST_SCRATCH);
        return Sizing {
            slots: count.saturating_add(scratch),
            scratch,
            mirrored: count,
            cut: false,
            ring: count,
        };
    };
    let capped = null < UNCAPPED;
    let kept = if capped {
        ravana_programs::emit::binding::capped_scratch(null, asked)
    } else {
        null.saturating_sub(count)
            .min(asked.unwrap_or(UNCAPPED_SCRATCH))
            .max(LEAST_SCRATCH)
    };
    let fits = count.saturating_add(kept) <= null;
    let mirrored = if fits {
        count
    } else {
        null.saturating_sub(kept)
    };
    let ending = u32::from(capped && kept > 0);
    Sizing {
        slots: if twins { 2 * TWIN_BASE } else { null + 1 },
        scratch: kept - ending,
        mirrored,
        cut: !fits,
        ring: if capped {
            null.saturating_sub(kept) + ending
        } else {
            mirrored
        },
    }
}

/// A title heap's PC side.
#[derive(Debug)]
pub struct PcHeap {
    /// The host heap.
    heap: ID3D12DescriptorHeap,
    /// Its kind on the host.
    kind: D3D12_DESCRIPTOR_HEAP_TYPE,
    /// Its first slot's processor handle.
    cpu_start: usize,
    /// Its first slot's card handle.
    gpu_start: u64,
    /// Bytes between its slots.
    increment: u32,
    /// How it is laid out.
    sizing: Sizing,
    /// Per mirrored slot, the record it was last made from; 0 for none.
    built: Box<[AtomicU64]>,
    /// Its scratch slots.
    scratch: Scratch,
    /// The scratch slots work recorded ahead of the title's submission
    /// leaves free for the work the submission line waits for.
    reserve: u32,
    /// The staged region of its first scratch slots, where tables are read
    /// through lists, `RAVANA_TABLE_LISTS`: views made once per record.
    staged: Option<Arc<super::staged::Region>>,
    /// The first slot of the ring lists take scratch slots of, past the
    /// staged region, and the ring's slots.
    ring: (u32, u32),
    /// A view heap's stride table, spec 05 3.14.7 and 3.27: a dword per
    /// slot in upload memory shaders read, as many as [`stride_bytes`]
    /// gives, cleared as it is made; none for samplers or when the host gave
    /// no memory.
    strides: Option<Buffer>,
    /// The words the stride table holds, a dword per slot in the PC's own
    /// memory, so a word is read here rather than from memory the
    /// processor writes past its caches, and one the table holds already is
    /// not written again, `RAVANA_STRIDES_KEPT`, on unless 0.
    stride_words: Box<[AtomicU32]>,
    /// What each slot's view keeps alive while the slot names it, spec 05
    /// 2.8, in shards by slot.
    held: Box<[Mutex<HeldBySlot>]>,
    /// The gates of its slots, in shards by slot: a thread making a slot,
    /// or making it null, holds the slot's gate, so no other thread's view,
    /// stride word or held copy comes between its own.
    gates: Box<[Mutex<()>]>,
    /// Scratch slots among those `held` keeps something for: none while
    /// every list keeps what its scratch slots show itself, so slots given
    /// back are let go of with no look at `held`.
    scratch_holds: AtomicU64,
    /// Per slot of a view heap, with `RAVANA_NULL_READS=1`, why it shows
    /// the null view, 0 while it shows a view, as [`crate::draw::null_reads`]
    /// names the reasons; never written until a making says otherwise. None
    /// without the switch.
    nulls: Option<Box<[AtomicU8]>>,
    /// Where the region of image handles and its nulls lie in a view heap;
    /// none for a sampler heap or with `RAVANA_HANDLE_SLOTS=0`.
    handles: Option<super::handles::Layout>,
}

/// What a shard of a heap's slots keeps alive, by slot, hashed through
/// `Spread` of the lists: the mirrored slots', as a list keeps what its
/// own scratch slots show.
type HeldBySlot = HashMap<u32, Held, std::hash::BuildHasherDefault<crate::list::host::Spread>>;

/// The shards a heap's held copies and gates are kept in: a slot's is its
/// number past the last whole 512, so neighbouring slots, which the list
/// threads, the round's helpers and the title's copies make together, wait
/// on none of one another's gates.
const HELD_SHARDS: u32 = 512;

/// The shard of slot `slot`'s gate and held copy.
fn shard(slot: u32) -> usize {
    usize::try_from(slot % HELD_SHARDS).unwrap_or(0)
}

/// The card memory the PC heaps alive take, their slots by their slots'
/// bytes.
static HEAP_BYTES: AtomicU64 = AtomicU64::new(0);

/// The card memory the PC heaps alive take, for Ravana's panels.
pub fn heap_bytes() -> u64 {
    HEAP_BYTES.load(Ordering::Relaxed)
}

/// The card memory a heap of `slots` slots `increment` bytes apart takes.
fn heap_size(slots: u32, increment: u32) -> u64 {
    u64::from(slots) * u64::from(increment)
}

impl Drop for PcHeap {
    /// Takes its region of image handles out of those the registry sends
    /// views to, and its slots out of the heaps' bytes.
    fn drop(&mut self) {
        if let Some(handles) = self.handles {
            super::handles::detach(self.cpu(handles.base).ptr);
        }
        HEAP_BYTES.fetch_sub(
            heap_size(self.sizing.slots, self.increment),
            Ordering::Relaxed,
        );
    }
}

/// A view made in a staging slot, with the copy it shows, which its slot
/// keeps alive; none for a sampler.
#[derive(Debug)]
pub(super) struct Shows {
    /// The copy the view shows.
    pub(super) held: Option<Held>,
}

/// What a PC slot's view keeps alive while the slot names it.
#[derive(Debug, Clone)]
pub enum Held {
    /// A title texture's copy.
    Texture(Arc<copies::PcTexture>),
    /// A copy of title memory.
    Memory(Arc<crate::memory::copy::Copy>),
    /// A host texture of the registry of placed textures.
    Registry(Arc<crate::resource::events::hosted::Hosted>),
}

impl Held {
    /// Whether nothing but this holds what it keeps alive.
    fn alone(&self) -> bool {
        match self {
            Self::Texture(texture) => Arc::strong_count(texture) == 1,
            Self::Memory(memory) => Arc::strong_count(memory) == 1,
            Self::Registry(hosted) => Arc::strong_count(hosted) == 1,
        }
    }
}

impl PcHeap {
    /// The host heap.
    pub fn heap(&self) -> &ID3D12DescriptorHeap {
        &self.heap
    }

    /// Its first slot's card handle.
    pub fn gpu_start(&self) -> u64 {
        self.gpu_start
    }

    /// Its first slot's processor handle.
    pub fn cpu_start(&self) -> usize {
        self.cpu_start
    }

    /// Bytes between its slots.
    pub fn increment(&self) -> u32 {
        self.increment
    }

    /// How it is laid out.
    pub fn sizing(&self) -> Sizing {
        self.sizing
    }

    /// Where its region of image handles and their nulls lie; none for a
    /// sampler heap or with `RAVANA_HANDLE_SLOTS=0`.
    pub fn handles(&self) -> Option<super::handles::Layout> {
        self.handles
    }

    /// Whether mirrored slot `slot` shows a view made from a record.
    pub fn shows(&self, slot: u32) -> bool {
        self.built
            .get(usize::try_from(slot).unwrap_or(usize::MAX))
            .is_some_and(|key| key.load(Ordering::Acquire) != 0)
    }

    /// The card handle of `slot`.
    pub fn gpu(&self, slot: u32) -> u64 {
        self.gpu_start + u64::from(slot) * u64::from(self.increment)
    }

    /// The processor handle of `slot`.
    pub fn cpu(&self, slot: u32) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        let offset = u64::from(slot) * u64::from(self.increment);
        D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: self.cpu_start + usize::try_from(offset).unwrap_or(0),
        }
    }

    /// Takes `count` scratch slots in a row, spec 05 3.25.1 and 3.25.4
    /// widened: the first of them as a slot of the heap, from its first
    /// scratch slot. Work recorded ahead of the title's submission leaves
    /// the reserve free. Where no such run is free, the take waits, for as
    /// long as `RAVANA_SCRATCH_WAIT` lets, while room can come back without
    /// it: lists on the card holding enough slots, the submission line at
    /// work, unless this is the line's own thread, and, for work ahead,
    /// work the line waits for being applied; never on the threads that
    /// give slots back. Work ahead takes reserve slots when nothing more can
    /// come. None when no run is free by then, told at counts of refusals
    /// that are powers of two with the slots taken, those lists on the card
    /// hold and the reserve, and noted for the call it drops. A list that
    /// takes them holds them until the card has run it.
    pub fn take(&self, count: u32) -> Option<u32> {
        let ahead = crate::list::thin::applying_ahead();
        let serving = crate::queue::line::serves_here();
        let most = if crate::list::flights::lands_here() {
            Duration::ZERO
        } else {
            super::scratch::wait_most()
        };
        let coming = || {
            (!serving && crate::queue::jobs::line_busy())
                || (ahead && crate::list::thin::due_applying())
        };
        let patience = Patience {
            most,
            leave: if ahead { self.reserve } else { 0 },
            coming: &coming,
        };
        let taken = self.scratch.take_waiting(count, patience);
        super::scratch::note_take(taken.is_none());
        if taken.is_none() {
            static REFUSED: AtomicU64 = AtomicU64::new(0);
            let refused = REFUSED.fetch_add(1, Ordering::Relaxed) + 1;
            if refused.is_power_of_two() {
                let (in_use, on_the_card) = self.scratch.held();
                tracing::warn!(target: "d3d12", count, refused, in_use, on_the_card, reserve = self.reserve, slots = self.sizing.scratch, "no free scratch descriptor slots, and none came back in time: a table is not made");
            }
        }
        taken.map(|first| self.ring.0 + first)
    }

    /// Takes `count` scratch slots in a row as [`PcHeap::take`] does, work
    /// recorded ahead of the title's submission leaving the reserve free,
    /// waiting for none and saying nothing when none are free.
    pub fn take_quietly(&self, count: u32) -> Option<u32> {
        let leave = if crate::list::thin::applying_ahead() {
            self.reserve
        } else {
            0
        };
        self.scratch
            .take_leaving(count, leave)
            .map(|first| self.ring.0 + first)
    }

    /// Counts `count` scratch slots a list took as held by it on the card,
    /// its submission sent, until they are given back.
    pub fn fly(&self, count: u32) {
        self.scratch.fly(count);
    }

    /// Its scratch slots taken now, and those of them lists sent to the
    /// card hold.
    pub fn scratch_held(&self) -> (u32, u32) {
        self.scratch.held()
    }

    /// The card address of its stride table, for the binder's root views
    /// `t252` and `t255` of space 1; none for a sampler heap.
    pub fn strides(&self) -> Option<u64> {
        self.strides.as_ref().map(|buffer| buffer.gpu)
    }

    /// Its stride table's buffer, for views of it; none for a sampler heap.
    pub const fn strides_buffer(&self) -> Option<&Buffer> {
        self.strides.as_ref()
    }

    /// Puts `word` into its stride table at `slot`, as the slot's view
    /// gives it ([`stride_word`]), unless with `RAVANA_STRIDES_KEPT` the
    /// table holds it already; nothing past the table or without one. A
    /// slot's word is written under its gate, or by the list owning the
    /// scratch slot, so no two writes of one slot cross.
    pub fn set_stride(&self, slot: u32, word: u32) {
        let Some(buffer) = &self.strides else {
            return;
        };
        if slot >= self.sizing.slots || buffer.cpu == 0 {
            return;
        }
        let place = usize::try_from(slot).unwrap_or(0);
        if let Some(kept) = self.stride_words.get(place)
            && kept.swap(word, Ordering::Relaxed) == word
            && strides_kept()
        {
            return;
        }
        let at = buffer.cpu + place * 4;
        unsafe { std::ptr::with_exposed_provenance_mut::<u32>(at).write_volatile(word) };
    }

    /// The word its stride table holds at `slot`, read from the words kept
    /// beside it with `RAVANA_STRIDES_KEPT`; 0 past the table or without
    /// one.
    pub fn stride(&self, slot: u32) -> u32 {
        let Some(buffer) = &self.strides else {
            return 0;
        };
        if slot >= self.sizing.slots || buffer.cpu == 0 {
            return 0;
        }
        let place = usize::try_from(slot).unwrap_or(0);
        if strides_kept()
            && let Some(kept) = self.stride_words.get(place)
        {
            return kept.load(Ordering::Relaxed);
        }
        let at = buffer.cpu + place * 4;
        unsafe { std::ptr::with_exposed_provenance::<u32>(at).read_volatile() }
    }

    /// Whether `slot` is one of the scratch slots lists take, the ring past
    /// the staged region.
    pub fn is_scratch(&self, slot: u32) -> bool {
        slot.checked_sub(self.ring.0)
            .is_some_and(|within| within < self.ring.1)
    }

    /// Its staged region, where tables are read through lists.
    pub fn staged(&self) -> Option<&super::staged::Region> {
        self.staged.as_deref()
    }

    /// Keeps `held` alive for as long as slot `slot` names it, letting go
    /// of what the slot held before, spec 05 3.12 step 7.6, on the
    /// releasing thread when nothing else holds it, as a submission in the
    /// air may read it still; nothing kept for none. A list keeps what its
    /// own scratch slots show itself ([`HostList::keep_shown`]); one held
    /// here is counted, so the slots' give-back lets it go.
    pub fn hold(&self, slot: u32, held: Option<Held>) {
        let Some(map) = self.held.get(shard(slot)) else {
            return;
        };
        let adding = held.is_some();
        let before = {
            let mut map = map.lock().unwrap_or_else(PoisonError::into_inner);
            match held {
                Some(held) => map.insert(slot, held),
                None => map.remove(&slot),
            }
        };
        if self.is_scratch(slot) {
            match (adding, before.is_some()) {
                (true, false) => {
                    self.scratch_holds.fetch_add(1, Ordering::AcqRel);
                }
                (false, true) => {
                    self.scratch_holds.fetch_sub(1, Ordering::AcqRel);
                }
                _ => {}
            }
        }
        if let Some(before) = before.filter(Held::alone) {
            crate::resource::release::elsewhere(before);
        }
    }

    /// The gate of slot `slot`, held while the slot is made or made null;
    /// its view, stride word and held copy are seen whole under it. A holder
    /// makes no slot and makes none null until it lets go.
    pub fn gate(&self, slot: u32) -> Option<MutexGuard<'_, ()>> {
        self.gates
            .get(shard(slot))
            .map(|gate| gate.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// What slot `slot` keeps alive, when it keeps anything.
    pub fn held(&self, slot: u32) -> Option<Held> {
        let map = self.held.get(shard(slot))?;
        map.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&slot)
            .cloned()
    }

    /// The texture's copy slot `slot` keeps alive, when it keeps one.
    pub fn held_texture(&self, slot: u32) -> Option<Arc<copies::PcTexture>> {
        let map = self.held.get(shard(slot))?;
        let map = map.lock().unwrap_or_else(PoisonError::into_inner);
        match map.get(&slot)? {
            Held::Texture(copy) => Some(Arc::clone(copy)),
            Held::Memory(_) | Held::Registry(_) => None,
        }
    }

    /// Notes why slot `slot` shows the null view, 0 once it shows a view,
    /// with `RAVANA_NULL_READS=1`; nothing without it.
    pub fn note_null(&self, slot: u32, why: u8) {
        if let Some(place) = self
            .nulls
            .as_ref()
            .and_then(|nulls| nulls.get(usize::try_from(slot).ok()?))
        {
            place.store(why, Ordering::Relaxed);
        }
    }

    /// Why slot `slot` shows the null view, 0 while it shows a view or
    /// without `RAVANA_NULL_READS=1`.
    pub fn null_why(&self, slot: u32) -> u8 {
        self.nulls
            .as_ref()
            .and_then(|nulls| nulls.get(usize::try_from(slot).ok()?))
            .map_or(0, |place| place.load(Ordering::Relaxed))
    }

    /// Whether slot `slot` keeps something alive.
    pub fn holds(&self, slot: u32) -> bool {
        self.held.get(shard(slot)).is_some_and(|map| {
            map.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .contains_key(&slot)
        })
    }

    /// The record mirrored slot `slot` was last made from; 0 when none was,
    /// or past the mirrored slots.
    pub fn built_key(&self, slot: u32) -> u64 {
        self.built
            .get(usize::try_from(slot).unwrap_or(usize::MAX))
            .map_or(0, |built| built.load(Ordering::Acquire))
    }

    /// Takes every mirrored slot as made from no record, so each is made
    /// again from its record the next time a list readies it.
    fn forget_built(&self) {
        for built in &self.built {
            built.store(0, Ordering::Release);
        }
    }

    /// The slots whose views hold a texture's copy `picked` picks.
    pub fn holding(&self, picked: impl Fn(&Arc<copies::PcTexture>) -> bool) -> Vec<u32> {
        let mut slots = Vec::new();
        for map in &self.held {
            let map = map.lock().unwrap_or_else(PoisonError::into_inner);
            slots.extend(map.iter().filter_map(|(&slot, held)| match held {
                Held::Texture(copy) if picked(copy) => Some(slot),
                _ => None,
            }));
        }
        slots
    }

    /// The slots whose views show a host texture of the registry `picked`
    /// picks.
    pub fn holding_registry(
        &self,
        picked: impl Fn(&Arc<crate::resource::events::hosted::Hosted>) -> bool,
    ) -> Vec<u32> {
        let mut slots = Vec::new();
        for map in &self.held {
            let map = map.lock().unwrap_or_else(PoisonError::into_inner);
            slots.extend(map.iter().filter_map(|(&slot, held)| match held {
                Held::Registry(hosted) if picked(hosted) => Some(slot),
                _ => None,
            }));
        }
        slots
    }

    /// The slots whose views hold a copy of title memory `picked` picks.
    pub fn holding_memory(
        &self,
        picked: impl Fn(&Arc<crate::memory::copy::Copy>) -> bool,
    ) -> Vec<u32> {
        let mut slots = Vec::new();
        for map in &self.held {
            let map = map.lock().unwrap_or_else(PoisonError::into_inner);
            slots.extend(map.iter().filter_map(|(&slot, held)| match held {
                Held::Memory(copy) if picked(copy) => Some(slot),
                _ => None,
            }));
        }
        slots
    }

    /// Gives back `count` scratch slots from heap slot `first`, as a list
    /// that took them does once it has run; slots before the scratch are
    /// left alone.
    pub fn give_back(&self, first: u32, count: u32) {
        self.give_back_runs(&[(first, count)], 0);
    }

    /// Gives back each run of scratch slots of `runs`, its first heap slot
    /// and its count, in one step under one lock of the ring, `flew` of
    /// their slots held by lists sent to the card: what a list's views in
    /// them show its list keeps, so nothing is looked up slot by slot,
    /// unless something was held here for a scratch slot, which is let go
    /// of first. Runs before the scratch are left alone.
    pub fn give_back_runs(&self, runs: &[(u32, u32)], flew: u32) {
        if self.scratch_holds.load(Ordering::Acquire) > 0 {
            for &(first, count) in runs {
                for slot in
                    (first..first.saturating_add(count)).filter(|&slot| self.is_scratch(slot))
                {
                    self.hold(slot, None);
                }
            }
        }
        let ring = self.ring.0;
        let within = runs
            .iter()
            .filter_map(|&(first, count)| Some((first.checked_sub(ring)?, count)));
        self.scratch.give_back_runs(within, flew);
    }
}

/// Scratch slots `RAVANA_DYNAMIC_SLOTS` asks for, when it gives a number.
fn dynamic_slots() -> Option<u32> {
    DYNAMIC_SLOTS
        .get()
        .and_then(|value| u32::try_from(value).ok())
}

/// The slots a PC view heap on a card of view limit `limit` shows of a
/// title heap too large to show whole beside its scratch, as
/// [`view_sizing`] lays one out and translated programs are told: a title
/// slot at or past it reads the null slot.
pub fn title_slots(limit: crate::views::ViewLimit) -> u32 {
    ravana_programs::emit::binding::title_slots(limit.null_slot(), dynamic_slots())
}

/// The first title slot whose reads translated programs report on a card
/// of view limit `limit`, with `RAVANA_PAST_READS=1`: the reads of title
/// slots a heap keeping the spec's scratch would not show, the slots past
/// those kept among them; 0 for none, the switch off or the card uncapped.
pub fn report_from(limit: crate::views::ViewLimit) -> u32 {
    if !crate::draw::past_title::reads_reported() {
        return 0;
    }
    ravana_programs::emit::binding::report_from(limit.null_slot(), dynamic_slots())
}

/// The layout of a PC view heap for a title heap of `count` slots on a
/// card of view limit `limit`, as [`view_sizing`] lays it out with the
/// scratch slots `RAVANA_DYNAMIC_SLOTS` asks for, its scratch ending short
/// of the slot below the null slot where programs report their reads,
/// `reported`, of the slot two below it where they report their events,
/// `events`, and of the region of image handles `handles`.
fn kept_sizing(
    count: u32,
    limit: crate::views::ViewLimit,
    [reported, events]: [bool; 2],
    handles: Option<super::handles::Layout>,
) -> Sizing {
    let null = limit.null_slot();
    let laid = view_sizing(count, Some(null), limit.twins, dynamic_slots());
    let laid = if reported {
        laid.keeping_report()
    } else {
        laid
    };
    let laid = if events {
        laid.keeping_events(null)
    } else {
        laid
    };
    laid.keeping_handles(handles)
}

/// Makes on `host` the raw views translated programs report into, in the
/// view heap whose first slot's processor handle and bytes a slot are
/// `start` and whose null slot is `null`: that of their reads in the slot
/// below the null slot where `reads`, and that of their events in the slot
/// two below it where `events`.
fn report_views(host: &Host, start: (usize, u32), null: u32, [reads, events]: [bool; 2]) {
    let (cpu_start, increment) = start;
    let handle = |slot: u32| D3D12_CPU_DESCRIPTOR_HANDLE {
        ptr: cpu_start + usize::try_from(u64::from(slot) * u64::from(increment)).unwrap_or(0),
    };
    if reads {
        crate::draw::past_title::report_view(host, handle(report_slot(null)));
    }
    if events {
        crate::draw::shader_events::events_view(host, handle(events_slot(null)));
    }
}

/// The PC heap of a title heap of `kind` (views or samplers) and `count`
/// slots on `host`, every slot null, spec 05 3.11.2 and 3.11.3; none,
/// warned of, when the host refuses it. A title view heap larger than the
/// card mirrors is cut, warned of. Where programs report their reads, the
/// view heap's last scratch slot holds the view the reports land in, and
/// where they report their events, the slot two below its null slot holds
/// the view the events land in. A view heap's region of image handles
/// takes the views of the process's registry where `host` is the
/// process's, and holds the nulls of every kind past it either way.
pub fn make_heap(host: &Host, kind: u32, count: u32) -> Option<PcHeap> {
    let views = kind == VIEWS;
    let limit = host.views();
    let reported = views && report_from(limit) != 0;
    let events = views && crate::draw::shader_events::on();
    let handles = if views {
        super::handles::layout_for(limit)
    } else {
        None
    };
    let sizing = if views {
        kept_sizing(count, limit, [reported, events], handles)
    } else {
        Sizing {
            slots: count.max(1),
            scratch: 0,
            mirrored: count,
            cut: false,
            ring: count,
        }
    };
    if sizing.cut {
        tracing::warn!(target: "d3d12", count, mirrored = sizing.mirrored, "a title view heap is larger than the card's: views past its mirrored slots read a null");
    }
    let host_kind = if views {
        D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV
    } else {
        D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER
    };
    let device = host.device();
    let description = D3D12_DESCRIPTOR_HEAP_DESC {
        Type: host_kind,
        NumDescriptors: sizing.slots,
        Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
        NodeMask: 0,
    };
    let made =
        unsafe { device.CreateDescriptorHeap::<ID3D12DescriptorHeap>(&raw const description) };
    let heap = match made {
        Ok(heap) => heap,
        Err(error) => {
            tracing::warn!(target: "d3d12", %error, slots = sizing.slots, "no PC descriptor heap: draws bind the fallback heaps");
            return None;
        }
    };
    let increment = unsafe { device.GetDescriptorHandleIncrementSize(host_kind) };
    let cpu_start = unsafe { heap.GetCPUDescriptorHandleForHeapStart() }.ptr;
    let gpu_start = unsafe { heap.GetGPUDescriptorHandleForHeapStart() }.ptr;
    let twins = if views { limit.twin_base() } else { 0 };
    fill_nulls(device, host_kind, cpu_start, increment, sizing.slots, twins)?;
    report_views(
        host,
        (cpu_start, increment),
        limit.null_slot(),
        [reported, events],
    );
    if let Some(layout) = handles {
        handle_region(host, layout, (cpu_start, increment));
    }
    HEAP_BYTES.fetch_add(heap_size(sizing.slots, increment), Ordering::Relaxed);
    let built = (0..sizing.mirrored).map(|_| AtomicU64::new(0)).collect();
    let staged_slots = if views {
        super::staged::slots_for(sizing.scratch)
    } else {
        0
    };
    let ring = (
        sizing.ring + staged_slots,
        sizing.scratch.saturating_sub(staged_slots),
    );
    let staged = (staged_slots > 0).then(|| {
        let region = Arc::new(super::staged::Region::new(sizing.ring, staged_slots));
        super::staged::register(&region);
        region
    });
    let reserve = super::scratch::reserve_for(ring.1);
    let (strides, stride_words) = stride_table(host, views, sizing.slots);
    Some(PcHeap {
        heap,
        kind: host_kind,
        cpu_start,
        gpu_start,
        increment,
        sizing,
        built,
        scratch: Scratch::new(ring.1, reserve),
        reserve,
        staged,
        ring,
        strides,
        stride_words,
        held: (0..HELD_SHARDS)
            .map(|_| Mutex::new(HeldBySlot::default()))
            .collect(),
        gates: (0..HELD_SHARDS).map(|_| Mutex::new(())).collect(),
        scratch_holds: AtomicU64::new(0),
        nulls: null_reasons(views, sizing.slots),
        handles,
    })
}

/// Fills the region of image handles `layout` of the view heap whose first
/// slot's processor handle and bytes a slot are `start`, made by `host`:
/// with the views of the process's registry and its nulls where it takes
/// them, else with the nulls of every kind made in their places, the
/// handles showing the plain null the heap was filled with.
fn handle_region(host: &Host, layout: super::handles::Layout, (start, increment): (usize, u32)) {
    let at = |slot: u32| D3D12_CPU_DESCRIPTOR_HANDLE {
        ptr: start + usize::try_from(u64::from(slot) * u64::from(increment)).unwrap_or(0),
    };
    if super::handles::attach(host, layout, at(layout.base).ptr) {
        return;
    }
    for null in super::handles::Null::all() {
        make_null(host.device(), at(layout.null_slot(null)), null);
    }
}

/// Makes at `at` the null of kind `null`, so a shader reads zeros and its
/// writes are dropped.
pub(crate) fn make_null(
    device: &ID3D12Device,
    at: D3D12_CPU_DESCRIPTOR_HANDLE,
    null: super::handles::Null,
) {
    let words = null.description();
    if null.unordered {
        let description: D3D12_UNORDERED_ACCESS_VIEW_DESC = unsafe { std::mem::transmute(words) };
        unsafe { device.CreateUnorderedAccessView(None, None, Some(&raw const description), at) };
    } else {
        let description: D3D12_SHADER_RESOURCE_VIEW_DESC = unsafe { std::mem::transmute(words) };
        unsafe { device.CreateShaderResourceView(None, Some(&raw const description), at) };
    }
}

/// Lets go of `held`, which no list can read any more: on the releasing
/// thread where nothing else holds what it keeps alive, else here, which
/// only counts it down.
pub(crate) fn let_go(held: Held) {
    if held.alone() {
        crate::resource::release::elsewhere(held);
    }
}

/// The reasons a view heap's `slots` show the null view, each never
/// written until a making says otherwise, with `RAVANA_NULL_READS=1`;
/// none for a sampler heap or without the switch.
fn null_reasons(views: bool, slots: u32) -> Option<Box<[AtomicU8]>> {
    (views && crate::draw::null_reads::on()).then(|| {
        (0..slots)
            .map(|_| AtomicU8::new(crate::draw::null_reads::UNWRITTEN))
            .collect()
    })
}

/// The bytes of the stride table of a view heap of `slots` slots: a word
/// for every slot, and for every index the translated programs may read
/// through the table, which they clamp below 2^21 whatever the heap, so
/// a read past a capped heap's slots stays inside the table rather than
/// past its end, where the card's root views check nothing.
pub(crate) fn stride_bytes(slots: u32) -> u64 {
    u64::from(slots.max(ravana_programs::emit::binding::STRIDES_DWORDS)) * 4
}

/// A view heap's stride table for `slots` slots on `host`, cleared, with
/// the words kept beside it; none for a sampler heap, `views` false.
fn stride_table(host: &Host, views: bool, slots: u32) -> (Option<Buffer>, Box<[AtomicU32]>) {
    if !views {
        return (None, Box::default());
    }
    let table = factory::make(host, Kind::Upload, stride_bytes(slots)).inspect(cleared);
    (table, (0..slots).map(|_| AtomicU32::new(0)).collect())
}

/// Whether the stride table's words are kept beside it, read there and
/// not written again when the table holds them: `RAVANA_STRIDES_KEPT`, on
/// unless 0.
static STRIDES_KEPT: Flag = Flag::new("RAVANA_STRIDES_KEPT", Rule::OnUnlessZero);

/// Whether the stride table's words are kept beside it.
fn strides_kept() -> bool {
    STRIDES_KEPT.on()
}

/// Clears the stride table `table`, mapped, as upload memory placed in a
/// kept heap holds what the memory last held, so its words and those kept
/// beside it start alike.
fn cleared(table: &Buffer) {
    let Ok(bytes) = usize::try_from(table.size) else {
        return;
    };
    if table.cpu != 0 {
        unsafe { std::ptr::with_exposed_provenance_mut::<u8>(table.cpu).write_bytes(0, bytes) };
    }
}

/// The integer formats of buffer views shaders read with their bits as
/// they are: the 32-, 16- and 8-bit unsigned ones.
const UNSIGNED_FORMATS: [u32; 11] = [3, 7, 12, 17, 25, 30, 36, 42, 50, 57, 62];

/// The signed integer formats.
const SIGNED_FORMATS: [u32; 10] = [4, 8, 14, 18, 32, 38, 43, 52, 59, 64];

/// The stride word of a constant buffer's slot where constant buffers'
/// slots are marked ([`constants_marked`]): bit 30 alone, which no buffer
/// view's word holds without bit 31, its stride bits 0 as an unmarked
/// constant buffer's are.
pub const CONSTANT_MARK: u32 = 1 << 30;

/// Whether constant buffers' slots are marked in the stride table, so a
/// program reading buffers only from buffer slots tells them from those of
/// textures, samplers and nothing: on an AMD card, unless
/// `RAVANA_AMD_BUFFER_SLOTS` is `0`. Read once.
pub fn constants_marked() -> bool {
    static MARKED: OnceLock<bool> = OnceLock::new();
    *MARKED.get_or_init(|| {
        crate::host::amd_card() && std::env::var("RAVANA_AMD_BUFFER_SLOTS").as_deref() != Ok("0")
    })
}

/// The stride table's word for `view`: [`stride_word`]'s, or
/// [`CONSTANT_MARK`] for a constant buffer's where `marked`.
pub fn slot_word(view: Option<&TitleView>, marked: bool) -> u32 {
    match view {
        Some(TitleView::Constant { .. }) if marked => CONSTANT_MARK,
        _ => stride_word(view),
    }
}

/// The stride table's word for the view `view`, spec 05 3.14.7: for a
/// buffer view, the bytes of an element (the title's stride, 1 for raw
/// dwords, else its format's, 0 when unknown), with bit 31 for a typed
/// view of an integer format and bit 30 too for a signed one; 0 for any
/// other view.
pub fn stride_word(view: Option<&TitleView>) -> u32 {
    let (words, unordered) = match view {
        Some(TitleView::Resource {
            description: Some(words),
            ..
        }) => (*words, false),
        Some(TitleView::Unordered {
            description: Some(words),
            ..
        }) => (*words, true),
        Some(TitleView::Placed {
            unordered,
            resource,
            view,
        }) if resource[0] == 1 => {
            let mut words = [0_u32; 10];
            words.copy_from_slice(&view[..10]);
            (words, *unordered)
        }
        _ => return 0,
    };
    if words[1] != 1 {
        return 0;
    }
    let buffer = BufferView::of(&words, unordered);
    if buffer.stride != 0 {
        return buffer.stride & 0x3FFF_FFFF;
    }
    if buffer.raw {
        return 1;
    }
    let bytes = u32::try_from(buffer.element()).unwrap_or(0) & 0x3FFF_FFFF;
    if UNSIGNED_FORMATS.contains(&buffer.format) {
        bytes | 1 << 31
    } else if SIGNED_FORMATS.contains(&buffer.format) {
        bytes | 1 << 31 | 1 << 30
    } else {
        bytes
    }
}

/// Fills `slots` slots of `kind` from processor handle `start`, `step`
/// bytes apart, with nulls: one null made in the first slot of a
/// processor-only heap of at most 65,536 slots, doubled by copies until
/// the block is full, the block copied over the heap a piece at a time.
/// View heaps get the null 2D texture view, sampler heaps the plain
/// sampler; with `twins` above 0 the slots from it on get the null raw
/// buffer view.
fn fill_nulls(
    device: &ID3D12Device,
    kind: D3D12_DESCRIPTOR_HEAP_TYPE,
    start: usize,
    step: u32,
    slots: u32,
    twins: u32,
) -> Option<()> {
    let block = slots.clamp(1, NULL_BLOCK);
    let description = D3D12_DESCRIPTOR_HEAP_DESC {
        Type: kind,
        NumDescriptors: block,
        Flags: D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
        NodeMask: 0,
    };
    let staging =
        unsafe { device.CreateDescriptorHeap::<ID3D12DescriptorHeap>(&raw const description) }
            .ok()?;
    let first = unsafe { staging.GetCPUDescriptorHandleForHeapStart() };
    let handle = |base: usize, slot: u32| D3D12_CPU_DESCRIPTOR_HANDLE {
        ptr: base + usize::try_from(u64::from(slot) * u64::from(step)).unwrap_or(0),
    };
    let spread = || {
        let mut filled = 1;
        while filled < block {
            let count = filled.min(block - filled);
            unsafe { device.CopyDescriptorsSimple(count, handle(first.ptr, filled), first, kind) };
            filled += count;
        }
    };
    let cover = |from: u32, to: u32| {
        let mut at = from;
        while at < to {
            let count = block.min(to - at);
            unsafe { device.CopyDescriptorsSimple(count, handle(start, at), first, kind) };
            at += count;
        }
    };
    if kind == D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER {
        plain_sampler(device, first);
    } else {
        null_texture_view(device, first);
    }
    spread();
    let views_end = if twins > 0 { twins.min(slots) } else { slots };
    cover(0, views_end);
    if views_end < slots {
        null_raw_view(device, first);
        spread();
        cover(views_end, slots);
    }
    Some(())
}

/// Makes at `at` the null 2D texture view: R8G8B8A8, one level, no
/// texture, so a shader reads zeros.
fn null_texture_view(device: &ID3D12Device, at: D3D12_CPU_DESCRIPTOR_HANDLE) {
    let description = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_SRV {
                MostDetailedMip: 0,
                MipLevels: 1,
                PlaneSlice: 0,
                ResourceMinLODClamp: 0.0,
            },
        },
    };
    unsafe { device.CreateShaderResourceView(None, Some(&raw const description), at) };
}

/// Makes at `at` the null raw buffer view: one element of nothing.
fn null_raw_view(device: &ID3D12Device, at: D3D12_CPU_DESCRIPTOR_HANDLE) {
    let description = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT_R32_TYPELESS,
        ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_SRV {
                FirstElement: 0,
                NumElements: 1,
                StructureByteStride: 0,
                Flags: D3D12_BUFFER_SRV_FLAG_RAW,
            },
        },
    };
    unsafe { device.CreateShaderResourceView(None, Some(&raw const description), at) };
}

/// Makes at `at` the plain sampler: point filtering, clamped, no
/// comparison, every level.
fn plain_sampler(device: &ID3D12Device, at: D3D12_CPU_DESCRIPTOR_HANDLE) {
    let description = D3D12_SAMPLER_DESC {
        Filter: D3D12_FILTER_MIN_MAG_MIP_POINT,
        AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        MipLODBias: 0.0,
        MaxAnisotropy: 1,
        ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
        BorderColor: [0.0; 4],
        MinLOD: 0.0,
        MaxLOD: f32::MAX,
    };
    unsafe { device.CreateSampler(&raw const description, at) };
}

/// This thread's staging slot for descriptors of `kind`, made at first
/// use; none when the host refuses the heap.
fn staging_slot(
    device: &ID3D12Device,
    kind: D3D12_DESCRIPTOR_HEAP_TYPE,
) -> Option<D3D12_CPU_DESCRIPTOR_HANDLE> {
    STAGING.with_borrow_mut(|staging| {
        if staging.is_none() {
            let one = |kind| {
                let description = D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: kind,
                    NumDescriptors: 1,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
                    NodeMask: 0,
                };
                unsafe {
                    device.CreateDescriptorHeap::<ID3D12DescriptorHeap>(&raw const description)
                }
                .ok()
            };
            *staging = Some([
                one(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)?,
                one(D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER)?,
            ]);
        }
        let heaps = staging.as_ref()?;
        let heap = if kind == D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER {
            &heaps[1]
        } else {
            &heaps[0]
        };
        Some(unsafe { heap.GetCPUDescriptorHandleForHeapStart() })
    })
}

/// Makes PC slot `slot` of `pc` from the record in slot `slot` of the
/// title heap `heap`, spec 05 3.12 at its plainest: the view built in this
/// thread's staging slot and copied in, or the null of its kind when the
/// record names nothing the card can show. A texture view makes the
/// texture's copy only `for_draw`; otherwise a texture with no copy yet
/// shows the null until a draw asks for the slot, or goes on showing the
/// texture it showed where [`super::kin::keeps`] says so, the slot then
/// known to show that view. A slot past the mirrored
/// ones is left, and one already made from the same record is left as it
/// is, unless it showed a copy taken out for a grown one, which is made
/// again at its next asking. The slot is noted among the heap's first, its
/// placed texture's span and first level with them, before its view or
/// any copy is made, as the reference notes a slot as the title writes
/// it, so a copy made for it starts at the level it views. A slot whose
/// view was held back for a copy not on the card yet keeps what it showed
/// and is held until it is,
/// [`standin::hold`]; one whose token has no texture for it yet waits for
/// the token, as one made not for a draw waits for its texture's copy. The
/// slot's gate
/// is held from a second look at what it was made from to the store of
/// the record it is made from now, so a thread that waited there while
/// another made the same record leaves the slot as that one made it.
pub fn rebuild_slot(host: &Host, pc: &PcHeap, heap: &DescriptorHeap, slot: u32, for_draw: bool) {
    rebuild_slot_with(host, pc, heap, (slot, for_draw), None);
}

/// [`rebuild_slot`] with the pick backlog's change held in `batch` when
/// there is one, to be applied with a table's others. A buffer view made
/// over a fed copy with no object is named to the heap buffer pass only
/// where the pass holds something it asks for the slot, as
/// [`crate::draw::heap_pass::BufferMark`] says; any other making names a
/// buffer slot as before.
pub fn rebuild_slot_with(
    host: &Host,
    pc: &PcHeap,
    heap: &DescriptorHeap,
    (slot, for_draw): (u32, bool),
    batch: Option<&mut crate::draw::backlog::Batch<'_>>,
) {
    let Some(built) = pc.built.get(usize::try_from(slot).unwrap_or(usize::MAX)) else {
        return;
    };
    let Some(handle) = heap.handle(slot) else {
        return;
    };
    let key = unsafe { record::read(handle, VIEW_TAG) }
        .map_or(0, |(i, g)| u64::from(g) << 32 | u64::from(i));
    if key != 0 && built.load(Ordering::Acquire) == key {
        return;
    }
    let gate = pc.gate(slot);
    if key != 0 && built.load(Ordering::Acquire) == key {
        return;
    }
    levels::take_interim();
    standin::take_noted();
    let shown = built.load(Ordering::Acquire);
    let old = (shown != 0)
        .then(|| {
            let (i, g) = (
                u32::try_from(shown & u64::from(u32::MAX)).ok()?,
                u32::try_from(shown >> 32).ok()?,
            );
            table::decode(i, g)
        })
        .flatten();
    let view = unsafe { view_at(handle) };
    let noted =
        crate::draw::heap_pass::slot_made_with(heap, (slot, view.as_ref(), for_draw), batch);
    let mut quiet = false;
    let slot_now = make_slot_in(
        host,
        pc,
        heap,
        (slot, slot),
        (for_draw, old.as_ref()),
        |held| {
            quiet = shows_quiet(held.as_ref());
            pc.hold(slot, held);
        },
    );
    let made = slot_now == Slot::Made;
    if let Some(mark) = noted.mark {
        mark.made(made && quiet);
    }
    let interim = levels::take_interim();
    let held_back = standin::take_noted().and_then(|copy| copy.upgrade());
    if !made
        && let Some(view) = &view
        && (!for_draw || is_token_view(view))
    {
        super::waits::note_view(view, handle);
    }
    let now = match slot_now {
        Slot::Made if !interim => key,
        Slot::Kept => shown,
        _ => 0,
    };
    built.store(now, Ordering::Release);
    if let Some(copy) = held_back.filter(|_| !made) {
        standin::hold(handle, &copy);
    }
    drop(gate);
    for stale in noted.stale {
        let key = pc.built_key(stale);
        let shown = heap
            .handle(stale)
            .and_then(|handle| unsafe { view_at(handle) });
        null_slot(host, pc, stale, shown.as_ref(), key);
    }
}

/// Whether `held`, what a view made keeps alive, is a copy of title memory
/// no refresh brings up and no open write lock names: a fed copy that is
/// no buffer object's, so the heap buffer pass asks nothing for the slot
/// showing it.
fn shows_quiet(held: Option<&Held>) -> bool {
    matches!(held, Some(Held::Memory(copy)) if copy.is_fed() && !copy.has_object())
}

/// Makes again from their records, for draws, the PC slots of every
/// visible title heap whose views hold a texture's copy `picked` picks,
/// spec 07 3.5: as the copies held levels replaced give way to filled ones
/// with more levels, each such slot's record is taken as never built. The
/// image handles whose views hold one are made again too, a repoint.
pub fn remake_holding(host: &Host, picked: impl Fn(&Arc<copies::PcTexture>) -> bool) {
    views_moved();
    super::kept::forget_holding(|held| matches!(held, Held::Texture(copy) if picked(copy)));
    super::heap::each_visible(|title| {
        let Some(pc) = title.card_side() else {
            return;
        };
        for slot in pc.holding(&picked) {
            remake_slot(host, &pc, title, slot, true);
        }
    });
    super::image_handles::remake_showing(
        host,
        |held| matches!(held, Held::Texture(copy) if picked(copy)),
    );
}

/// Makes the slot `slot` of `heap`, whose PC side is `pc`, again from its
/// record whatever it was made from, for draws when `for_draw`, its record
/// taken as never built: a slot whose copy gave way, or a bake's source
/// made again for a copy holding exactly the levels its view asks.
pub fn remake_slot(host: &Host, pc: &PcHeap, heap: &DescriptorHeap, slot: u32, for_draw: bool) {
    views_moved();
    if let Some(built) = pc.built.get(usize::try_from(slot).unwrap_or(usize::MAX)) {
        super::kept::forget(built.swap(0, Ordering::AcqRel));
    }
    rebuild_slot(host, pc, heap, slot, for_draw);
}

/// Makes again from their records, for draws, the PC slots of every
/// visible title heap whose views hold a copy of title memory `picked`
/// picks, each slot's record taken as never built: a buffer object's copy
/// that left its class, whose memory another copy answers for from then on.
/// The buffer handles whose views hold one are made again too, a repoint.
pub fn remake_holding_memory(
    host: &Host,
    picked: impl Fn(&Arc<crate::memory::copy::Copy>) -> bool,
) {
    views_moved();
    super::kept::forget_holding(|held| matches!(held, Held::Memory(copy) if picked(copy)));
    super::buffer_handles::remake_showing(
        host,
        |held| matches!(held, Held::Memory(copy) if picked(copy)),
    );
    super::heap::each_visible(|title| {
        let Some(pc) = title.card_side() else {
            return;
        };
        for slot in pc.holding_memory(&picked) {
            if let Some(built) = pc.built.get(usize::try_from(slot).unwrap_or(usize::MAX)) {
                built.store(0, Ordering::Release);
            }
            rebuild_slot(host, &pc, title, slot, true);
        }
    });
}

/// Makes slot `slot` of `pc` the null of the kind of `view`, the view its
/// title slot holds, its record and what it held let go, as a slot the
/// heap pass found stale or away is made, spec 05 3.18, under the slot's
/// gate: nothing when the slot was made since from another record than
/// the one whose built key `key` was when it was found so.
pub fn null_slot(host: &Host, pc: &PcHeap, slot: u32, view: Option<&TitleView>, key: u64) {
    let device = host.device();
    let Some(staging) = staging_slot(device, pc.kind) else {
        return;
    };
    null_of(device, staging, view);
    views_moved();
    super::kept::forget(key);
    let _gate = pc.gate(slot);
    if pc.built_key(slot) != key {
        return;
    }
    unsafe { device.CopyDescriptorsSimple(1, pc.cpu(slot), staging, pc.kind) };
    if let Some(built) = pc.built.get(usize::try_from(slot).unwrap_or(usize::MAX)) {
        built.store(0, Ordering::Release);
    }
    pc.set_stride(slot, 0);
    pc.hold(slot, None);
    pc.note_null(slot, crate::draw::null_reads::STALE);
}

/// What a view made into a PC slot keeps alive goes where its slot's
/// owner keeps it: a scratch slot's to the list that took the slot, which
/// keeps it until it is reset, given back here; any other slot's to the
/// heap, as [`PcHeap::hold`] keeps it, none given back.
fn kept_by_owner(pc: &PcHeap, pc_slot: u32, held: Option<Held>) -> Option<Held> {
    if pc.is_scratch(pc_slot) {
        return held;
    }
    pc.hold(pc_slot, held);
    None
}

/// Makes the view in title slot `title_slot` of `heap` into PC slot
/// `pc_slot` of `pc`, spec 05 3.12 and 3.13 at their plainest: built in
/// this thread's staging slot and copied in, or the null of its kind when
/// the record names nothing the card can show, and the slot's stride word
/// written, under the slot's gate. A texture view makes the texture's
/// copy only `for_draw`. Whether a view was made, and what a scratch
/// slot's view keeps alive, for the list that took the slot to keep
/// ([`HostList::keep_shown`]); any other slot's the heap keeps.
pub fn make_slot_at(
    host: &Host,
    pc: &PcHeap,
    heap: &DescriptorHeap,
    title_slot: u32,
    pc_slot: u32,
    for_draw: bool,
) -> (bool, Option<Held>) {
    let _gate = pc.gate(pc_slot);
    standin::take_noted();
    let mut shown = None;
    let made = |shown: &mut Option<Held>| {
        make_slot_in(
            host,
            pc,
            heap,
            (title_slot, pc_slot),
            (for_draw, None),
            |held| *shown = kept_by_owner(pc, pc_slot, held),
        )
    };
    let slot = if pc.is_scratch(pc_slot) {
        standin::own(|| made(&mut shown))
    } else {
        made(&mut shown)
    };
    (slot == Slot::Made, shown)
}

/// What [`make_slot_kept`] made of a scratch slot: what its view keeps
/// alive, for the list that took the slot to keep, and, when it was made
/// whole, none held back and no levels in waiting, its stride word for
/// the kept table's entry, none for a view the kept table cannot stand
/// for.
#[derive(Debug)]
pub struct KeptSlot {
    /// What the view keeps alive.
    pub shown: Option<Held>,
    /// The stride word, when the kept table may stand for the view.
    pub whole: Option<u32>,
}

/// [`make_slot_at`] for a table made afresh kept across lists: the view
/// also copied to `kept`, a slot of the heap of kept tables, with what it
/// keeps alive and, made whole, its stride word for the kept table's
/// entry.
pub fn make_slot_kept(
    host: &Host,
    pc: &PcHeap,
    heap: &DescriptorHeap,
    (title_slot, pc_slot): (u32, u32),
    kept: D3D12_CPU_DESCRIPTOR_HANDLE,
) -> KeptSlot {
    let _gate = pc.gate(pc_slot);
    levels::take_interim();
    standin::take_noted();
    let mut shown = None;
    let made = standin::own(|| {
        make_slot_in(
            host,
            pc,
            heap,
            (title_slot, pc_slot),
            (true, None),
            |held| shown = kept_by_owner(pc, pc_slot, held),
        )
    }) == Slot::Made;
    let interim = levels::take_interim();
    let standing = standin::take_noted();
    let device = host.device();
    let Some(staging) = staging_slot(device, pc.kind) else {
        return KeptSlot { shown, whole: None };
    };
    unsafe { device.CopyDescriptorsSimple(1, kept, staging, pc.kind) };
    let whole = (made && !interim && standing.is_none()).then(|| pc.stride(pc_slot));
    KeptSlot { shown, whole }
}

/// [`make_slot_at`] for a record's staged view, into slot `pc_slot` of the
/// staged region: whether it may be kept, made whole, none held back and
/// no levels in waiting, and what its view keeps alive, for the region to
/// keep.
pub fn make_slot_staged(
    host: &Host,
    pc: &PcHeap,
    heap: &DescriptorHeap,
    (title_slot, pc_slot): (u32, u32),
) -> (bool, Option<Held>) {
    let _gate = pc.gate(pc_slot);
    levels::take_interim();
    standin::take_noted();
    let mut shown = None;
    let made = standin::own(|| {
        make_slot_in(
            host,
            pc,
            heap,
            (title_slot, pc_slot),
            (true, None),
            |held| shown = held,
        )
    }) == Slot::Made;
    let interim = levels::take_interim();
    let standing = standin::take_noted();
    (made && !interim && standing.is_none(), shown)
}

/// Moved whenever an event makes slots again or null, as what a record's
/// view shows may have changed with them.
static VIEWS_MOVED: AtomicU64 = AtomicU64::new(0);

/// Notes that slots are made again or null by an event.
fn views_moved() {
    VIEWS_MOVED.fetch_add(1, Ordering::Release);
}

/// Takes every mirrored slot of every visible heap as made from no record,
/// so each is made again from its record at its next readying, and notes
/// the slots moved, so no view made readable before is trusted.
pub(crate) fn forget_all_built() {
    super::heap::each_visible(|title| {
        if let Some(pc) = title.card_side() {
            pc.forget_built();
        }
    });
    views_moved();
}

/// The moves of slots made again or null by events so far, read before a
/// record's view made readable since is trusted to show the same.
pub fn views_moves() -> u64 {
    VIEWS_MOVED.load(Ordering::Acquire)
}

/// Notes that slots are made again or null by an event elsewhere, as an
/// event does, for the tests and benches.
#[cfg(test)]
pub(crate) fn views_moved_elsewhere() {
    views_moved();
}

/// What [`make_slot_in`] left in a slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Slot {
    /// The view of its record.
    Made,
    /// The null of its kind, or nothing changed for want of a record.
    Null,
    /// The view it showed before.
    Kept,
}

/// [`make_slot_at`] with the gate of the PC slot held: the very copy the
/// view was made over, or none for a null, handed to `keep` as the slot is
/// written, to be kept alive while the slot names it. A view that cannot
/// be made yet, not `for_draw`, leaves a slot showing `before` as it is
/// where [`super::kin::keeps`] says so, spec 05 3.12, `keep` not called,
/// as it is not when nothing is written. A slot of the title heap's own
/// whose view the texture events serve, or whose view was held back for a
/// copy not on the card yet ([`standin::holds_back`]), keeps what it
/// shows, any texture a shader reads alike or nothing, while that view's
/// copy cannot be shown yet ([`events_wait`]); one that showed a view no
/// shader reads alike shows the null until then. A slot the title heap
/// mirrors, `pc_slot` its own, of a token whose texture is not ahead of
/// its readers yet, showing nothing alike before, or another texture than
/// the token's where the game gave the slot to a new one
/// ([`keeps_streamed`]), shows the token's newest texture rather than
/// nothing or the other's picture, [`newest_for_blank`]. One so left
/// showing nothing, or made null for a texture with no copy or a token
/// with no texture at all, is noted blank until a making shows something
/// there, [`standin::blank`].
fn make_slot_in(
    host: &Host,
    pc: &PcHeap,
    heap: &DescriptorHeap,
    (title_slot, pc_slot): (u32, u32),
    (for_draw, before): (bool, Option<&TitleView>),
    keep: impl FnOnce(Option<Held>),
) -> Slot {
    let Some(handle) = heap.handle(title_slot) else {
        return Slot::Null;
    };
    let device = host.device();
    let Some(staging) = staging_slot(device, pc.kind) else {
        return Slot::Null;
    };
    let view = unsafe { view_at(handle) };
    let key = if pc.kind == D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER {
        0
    } else {
        unsafe { record::read(handle, VIEW_TAG) }
            .map_or(0, |(i, g)| u64::from(g) << 32 | u64::from(i))
    };
    let shows = view
        .as_ref()
        .filter(|view| !sampler_in_views(pc.kind, view))
        .and_then(|view| {
            super::kept::make(host, staging, key, |at| make_view(host, at, view, for_draw))
        });
    let waits = !pc.is_scratch(pc_slot)
        && (standin::noted()
            || view
                .as_ref()
                .is_some_and(|new| events_wait(shows.as_ref(), new, handle)));
    if waits
        && before.is_none_or(|old| {
            view.as_ref()
                .is_some_and(|new| super::kin::kin(old, new) != super::kin::Kin::Unlike)
        })
    {
        note_blank(
            (pc_slot == title_slot, handle),
            !pc.holds(pc_slot),
            view.as_ref(),
        );
        if !pc.holds(pc_slot) {
            pc.note_null(pc_slot, crate::draw::null_reads::HELD);
        }
        return Slot::Kept;
    }
    let shows = if waits { None } else { shows };
    let made = shows.is_some();
    if let (Some(old), Some(new)) = (before, view.as_ref()) {
        let kept = if !made && registry_waits_for(new) {
            registry_keeps(old, new)
        } else {
            ((!made && !for_draw)
                || held_for(shows.as_ref(), old, new, handle)
                || token_waits(shows.as_ref(), new))
                && super::kin::keeps(old, new)
                && keeps_streamed(old, new)
        };
        if kept {
            note_blank((pc_slot == title_slot, handle), false, None);
            return Slot::Kept;
        }
    }
    let shows = if made {
        shows
    } else {
        newest_for_blank(
            host,
            staging,
            (pc_slot == title_slot, waits),
            view.as_ref(),
            for_draw,
        )
    };
    let made = shows.is_some();
    if !made {
        if pc.kind == D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER {
            plain_sampler(device, staging);
        } else {
            null_of(device, staging, view.as_ref());
        }
    }
    note_blank(
        (pc_slot == title_slot, handle),
        !made && pc.kind != D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER,
        view.as_ref()
            .filter(|new| waits || wants_texture(new, for_draw)),
    );
    unsafe { device.CopyDescriptorsSimple(1, pc.cpu(pc_slot), staging, pc.kind) };
    if pc.kind != D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER {
        pc.set_stride(
            pc_slot,
            if made {
                slot_word(view.as_ref(), constants_marked())
            } else {
                0
            },
        );
        pc.note_null(
            pc_slot,
            crate::draw::null_reads::why(made, view.is_some(), waits),
        );
    }
    keep(shows.and_then(|shows| shows.held));
    if made { Slot::Made } else { Slot::Null }
}

/// Whether a slot at title handle `handle` showing `old`, rewritten with
/// `new`, whose view now `shows`, keeps showing `old`, as the reference
/// holds a slot: holds on, both views of the same placed texture, at the
/// same address with the same description, never another texture that
/// took the slot, however alike, as a slot held on another texture of the
/// same description shows that texture, a normal map on a face, for as
/// long as the new one waits; and the copy `new` shows one the title fills
/// that is not on the card yet, so the slot is held until it is, the hold
/// noted. The draw that rewrote the slot still asks the new copy's
/// upload from its record.
fn held_for(shows: Option<&Shows>, old: &TitleView, new: &TitleView, handle: usize) -> bool {
    let Some(Shows {
        held: Some(Held::Texture(copy)),
    }) = shows
    else {
        return false;
    };
    if !holds_for(copy) || super::kin::kin(old, new) != super::kin::Kin::Same {
        return false;
    }
    standin::hold(handle, copy);
    true
}

/// Whether a view of the same texture made over `copy` waits for it, as
/// [`held_for`] holds a slot: holds on, a copy the title fills, held on
/// the card by nothing and not on it yet.
pub(super) fn holds_for(copy: &copies::PcTexture) -> bool {
    let filled_by_title =
        copy.flags() & (copies::RENDER_TARGET | copies::DEPTH_STENCIL | copies::UNORDERED) == 0;
    standin::holds() && filled_by_title && !copy.card_held() && !copies::on_card(copy)
}

/// Whether the slot at title handle `handle`, made from `new`, a view the
/// texture events serve, waits for its texture's copy: holds on, no list
/// readying the slot and no bake making it, and the view not made for want
/// of a copy, or made of a copy not on the card yet, whose hold is noted so
/// the slot is made again once it is. Such a slot keeps what it showed, its
/// old picture or nothing, as a list sent before may read it by index while
/// the copy's upload is still on its way.
fn events_wait(shows: Option<&Shows>, new: &TitleView, handle: usize) -> bool {
    if READIED.get()
        || copies::baking()
        || !standin::holds()
        || !crate::resource::events::takes(new)
    {
        return false;
    }
    match shows {
        None => uncopied(new),
        Some(Shows {
            held: Some(Held::Texture(copy)),
        }) if !copies::on_card(copy) => {
            standin::hold(handle, copy);
            true
        }
        Some(_) => false,
    }
}

/// The copy an image handle's view of `view`, made as `shows`, waits for, as
/// [`events_wait`] has a slot wait: a view the texture events serve, holds
/// on, no list readying it and no bake making it, made over a copy not on
/// the card yet; none for any other.
fn events_copy(shows: Option<&Shows>, view: &TitleView) -> Option<Arc<copies::PcTexture>> {
    if READIED.get()
        || copies::baking()
        || !standin::holds()
        || !crate::resource::events::takes(view)
    {
        return None;
    }
    match shows {
        Some(Shows {
            held: Some(Held::Texture(copy)),
        }) if !copies::on_card(copy) => Some(Arc::clone(copy)),
        _ => None,
    }
}

/// What making the view of an image handle came to.
#[derive(Debug)]
pub(super) enum Making {
    /// Made in the staging slot, with what it keeps alive.
    Made(Option<Held>),
    /// Made over a copy not on the card for every list that may read it,
    /// which it waits for, as [`standin::holds_back`] and the texture
    /// events hold a slot: the view made is not to be shown.
    Waits(Arc<copies::PcTexture>),
    /// Not made: no copy of its texture yet, not for a draw, a token with
    /// no texture ahead of its readers, or a view the card cannot take.
    Unmade,
}

/// This thread's processor-only view slot on `device`, made at first use,
/// where an image handle's view is made before the registry copies it;
/// none where the device refuses it.
pub(super) fn staging_view(device: &ID3D12Device) -> Option<D3D12_CPU_DESCRIPTOR_HANDLE> {
    staging_slot(device, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
}

/// Makes the view of `view` for an image handle into `at` on `host`, as a
/// slot the title heap mirrors is made, its texture's copy made only
/// `for_draw`: shown where it may be, held back where its copy is not on
/// the card for the lists that may read it, or not made; counted in none
/// of the slots' counts.
pub(super) fn make_for_handle(
    host: &Host,
    at: D3D12_CPU_DESCRIPTOR_HANDLE,
    view: &TitleView,
    for_draw: bool,
) -> Making {
    levels::take_interim();
    standin::take_noted();
    let shows = standin::quietly(|| make_view(host, at, view, for_draw));
    levels::take_interim();
    if let Some(copy) = standin::take_noted().and_then(|noted| noted.upgrade()) {
        return Making::Waits(copy);
    }
    if let Some(copy) = events_copy(shows.as_ref(), view) {
        return Making::Waits(copy);
    }
    shows.map_or(Making::Unmade, |shows| Making::Made(shows.held))
}

/// Notes the slot at title handle `handle` blank after its making when it
/// is one the title heap mirrors, `mirrored`, left showing nothing,
/// `nothing`, for want of the texture `wanted` names, a token's apart;
/// else no longer blank, [`standin::blank`] and [`standin::settled`].
fn note_blank((mirrored, handle): (bool, usize), nothing: bool, wanted: Option<&TitleView>) {
    if !mirrored {
        return;
    }
    match wanted.filter(|_| nothing) {
        Some(view) => standin::blank(handle, is_token_view(view)),
        None => standin::settled(handle),
    }
}

/// What a slot the title heap mirrors, `mirrored`, shows of `view`, a
/// token's view whose token has no texture ahead of its readers yet, the
/// slot showing nothing alike before, or another texture than the token's,
/// and not waiting for a copy, `waits`: the token's newest texture, made
/// into `at` on `host` as a draw's own slot is, its copies queued for or
/// sent by the drain ahead of every list sent from now on, as no list sent
/// before the title wrote the slot names it, rather than nothing; none for
/// any other view or slot.
fn newest_for_blank(
    host: &Host,
    at: D3D12_CPU_DESCRIPTOR_HANDLE,
    (mirrored, waits): (bool, bool),
    view: Option<&TitleView>,
    for_draw: bool,
) -> Option<Shows> {
    let view = view.filter(|view| mirrored && !waits && is_token_view(view))?;
    levels::take_interim();
    standin::own(|| make_view(host, at, view, for_draw))
}

/// Whether `view`, made null, leaves its slot showing nothing for want of
/// a texture: a token's view whose token has none for the slot yet, or,
/// when not made `for_draw`, as the title writes it, a shader view of a
/// texture no copy is made of yet.
fn wants_texture(view: &TitleView, for_draw: bool) -> bool {
    if is_token_view(view) {
        return true;
    }
    if for_draw {
        return false;
    }
    match view {
        TitleView::Placed {
            unordered: false, ..
        } => uncopied(view),
        &TitleView::Resource { resource, .. } if resource != 0 => {
            unsafe { description_at(resource) }
                .is_some_and(|description| description.dimension != 1)
                && unsafe { copies::copy_of(resource, Ask::Peek) }.is_none()
        }
        _ => false,
    }
}

/// Whether the placed view `view` names a texture with no copy yet.
fn uncopied(view: &TitleView) -> bool {
    let TitleView::Placed { resource, view, .. } = view else {
        return false;
    };
    placed_texture(placed_address(view), resource)
        .is_some_and(|object| unsafe { copies::copy_of(object, Ask::Peek) }.is_none())
}

/// Whether `new`, a view of a token's texture, `shows` nothing, the token
/// having no texture its slot may show yet: a slot keeps what it showed
/// where the two views read as one another, as a held slot does, and is
/// made again once the token's texture is ahead of its readers.
fn token_waits(shows: Option<&Shows>, new: &TitleView) -> bool {
    shows.is_none() && is_token_view(new)
}

/// Whether a slot showing `old`, rewritten with `new` and alike enough to
/// keep showing it, keeps it as far as streamed textures go: always for a
/// view that is no token's; for a token's only where `old` is a view of the
/// same streamed texture at another residency, as
/// [`tokens::Layer::same_texture`] says, while `RAVANA_KEEP_SAME_TEXTURE`
/// is on. The game's pool of single views hands the slot it freed last to
/// the next texture it makes, often one of the same description, and that
/// one is shown at once rather than the other's picture; such a slot is
/// counted, [`standin::note_other`], whether it is kept or not.
fn keeps_streamed(old: &TitleView, new: &TitleView) -> bool {
    if same_streamed(old, new) != Some(false) {
        return true;
    }
    standin::note_other();
    !super::kin::same_texture_only()
}

/// Whether `old` shows the streamed texture `new`, a view of a token's
/// texture, names: a view of a token of the same texture, as
/// [`tokens::Layer::same_texture`] says; none for a `new` that is no
/// token's view.
fn same_streamed(old: &TitleView, new: &TitleView) -> Option<bool> {
    let (TitleView::Placed { view: written, .. }, true) = (new, is_token_view(new)) else {
        return None;
    };
    Some(match old {
        TitleView::Placed { view: shown, .. } if is_token_view(old) => {
            tokens::layer().same_texture(placed_address(shown), placed_address(written))
        }
        _ => false,
    })
}

/// Whether a view showing `old` may go on showing it for `new` as far as
/// streamed textures go, as [`keeps_streamed`] says, nothing counted.
pub(super) fn streamed_alike(old: &TitleView, new: &TitleView) -> bool {
    same_streamed(old, new).is_none_or(|same| same || !super::kin::same_texture_only())
}

/// Whether `view` is a shader view of a token's texture.
pub(super) fn is_token_view(view: &TitleView) -> bool {
    matches!(view, TitleView::Placed { unordered: false, resource, view }
        if resource[0] != 1 && tokens::is_token(placed_address(view)))
}

/// The title address and bytes of the constant view recorded at the
/// title handle `handle`; none for no record or another view.
///
/// # Safety
///
/// `handle` is 0 or a descriptor slot.
pub unsafe fn constant_view(handle: usize) -> Option<(u64, u32)> {
    match unsafe { view_at(handle) }? {
        TitleView::Constant { address, size } => Some((address, size)),
        _ => None,
    }
}

/// The title address the view recorded at the title handle `handle`
/// reads from, spec 05 3.26.4: a constant view's address, a buffer view's
/// first byte, its buffer's start and its first element's bytes, a placed
/// buffer view's address, and an acceleration structure's from its words
/// 4 and 5; none for other views or no record.
///
/// # Safety
///
/// `handle` is 0 or a descriptor slot.
pub unsafe fn view_address(handle: usize) -> Option<u64> {
    let (resource, words, unordered) = match unsafe { view_at(handle) }? {
        TitleView::Constant { address, .. } => return Some(address),
        TitleView::Placed { resource, view, .. } if resource[0] == 1 => {
            return Some(placed_address(&view));
        }
        TitleView::Resource {
            description: Some(words),
            ..
        } if words[1] == ACCELERATION_STRUCTURE => {
            return Some(u64::from(words[5]) << 32 | u64::from(words[4]));
        }
        TitleView::Resource {
            resource,
            description: Some(words),
        } => (resource, words, false),
        TitleView::Unordered {
            resource,
            description: Some(words),
            ..
        } => (resource, words, true),
        _ => return None,
    };
    if words[1] != 1 {
        return None;
    }
    let (address, _) = unsafe { buffer_memory_at(resource) }?;
    let view = BufferView::of(&words, unordered);
    address.checked_add(view.first.checked_mul(view.element())?)
}

/// The view dimension of an acceleration structure.
const ACCELERATION_STRUCTURE: u32 = 11;

/// The one-descriptor heaps bound where a title heap is missing or has no
/// PC heap, spec 03 and spec 05 3.26.2 step 2.
#[derive(Debug)]
struct Fallback([ID3D12DescriptorHeap; 2]);

unsafe impl Send for Fallback {}

unsafe impl Sync for Fallback {}

/// The fallback heaps, views then samplers: a shader-visible view heap
/// holding a null buffer view of 32-bit unsigned words and a sampler heap
/// holding the point, clamped sampler; made at first use, none when the
/// host refuses either.
pub fn fallback_heaps(host: &Host) -> Option<&'static [ID3D12DescriptorHeap; 2]> {
    static FALLBACK: OnceLock<Option<Fallback>> = OnceLock::new();
    FALLBACK
        .get_or_init(|| {
            let device = host.device();
            let heap = |kind| {
                let description = D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: kind,
                    NumDescriptors: 1,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                };
                unsafe {
                    device.CreateDescriptorHeap::<ID3D12DescriptorHeap>(&raw const description)
                }
                .ok()
            };
            let views = heap(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)?;
            let samplers = heap(D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER)?;
            let null = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_R32_UINT,
                ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Buffer: D3D12_BUFFER_SRV {
                        FirstElement: 0,
                        NumElements: 1,
                        StructureByteStride: 0,
                        Flags: D3D12_BUFFER_SRV_FLAG_NONE,
                    },
                },
            };
            let at = unsafe { views.GetCPUDescriptorHandleForHeapStart() };
            unsafe { device.CreateShaderResourceView(None, Some(&raw const null), at) };
            plain_sampler(device, unsafe {
                samplers.GetCPUDescriptorHandleForHeapStart()
            });
            Some(Fallback([views, samplers]))
        })
        .as_ref()
        .map(|fallback| &fallback.0)
}

/// The PC heaps to bind for the title's view and sampler heaps `title`, 0
/// for none, spec 05 3.26.2 step 2: each title heap's card side, made now
/// if it has none, kept by `list` while it may run, and the fallback heap
/// of its kind where there is no title heap or no card side; none when
/// the host gives no fallback heaps.
pub fn heaps_for(
    host: &Host,
    list: &mut HostList,
    title: [usize; 2],
) -> Option<[ID3D12DescriptorHeap; 2]> {
    let [views, samplers] = fallback_heaps(host)?;
    let mut bound = [views.clone(), samplers.clone()];
    for heap in title.into_iter().filter(|&heap| heap != 0) {
        let Some(pc) = (unsafe { super::heap::heap_of(heap) }) else {
            continue;
        };
        let index = usize::from(pc.kind == D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER);
        bound[index] = pc.heap().clone();
        list.keep_heap(&pc);
    }
    Some(bound)
}

/// The PC heaps to bind for the title's view and sampler heaps `title`, as
/// [`heaps_for`] gives them, borrowed: each title heap's card side kept by
/// `list` while it may run, taken no count of where the list keeps it
/// already, and the fallback heap of its kind where there is none.
pub fn heaps_bound(
    host: &Host,
    list: &mut HostList,
    title: [usize; 2],
) -> Option<[&'static ID3D12DescriptorHeap; 2]> {
    let [views, samplers] = fallback_heaps(host)?;
    let mut bound = [views, samplers];
    for heap in title.into_iter().filter(|&heap| heap != 0) {
        let object = std::ptr::with_exposed_provenance::<c_void>(heap);
        let title: &'static DescriptorHeap = unsafe { Object::<DescriptorHeap>::state(object) };
        let Some(pc) = title.card_ref() else {
            continue;
        };
        let index = usize::from(pc.kind == D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER);
        bound[index] = pc.heap();
        list.keep_card(pc, || title.made_card_side());
    }
    Some(bound)
}

/// The states shaders read a texture's copy in: pixel and non-pixel
/// shader resource.
pub const SHADER_READ: u32 = 0x40 | 0x80;

/// The unordered-access state.
pub const UNORDERED_ACCESS: u32 = 0x8;

/// What a readied view depends on besides title memory, the memory table
/// and slots rebuilt by events. Constant and buffer views depend on nothing
/// more, but those read through a buffer object the processor writes also
/// depend on the write locks opened on it. Texture views also depend on
/// the list's texture state changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rests {
    /// Title memory only.
    Memory,
    /// Title memory read through a buffer object the processor writes, and
    /// the write locks opened on it, as a list's readied views tell it.
    Objects,
    /// The list's texture state changes too.
    Textures,
}

/// Makes the view in slot `slot` of the title heap `heap` readable by the
/// commands of `list`, spec 06 3.6.5 at its plainest: a constant view's
/// range, and the whole buffer behind a buffer view, asked to be brought
/// up to date at submission, and the copy a buffer view writes through an
/// unordered view declared written by shaders when `stores`; a
/// shader-resource view of a texture asks for the texture's upload and
/// wants its copy in the shader-read states; an unordered view of a
/// texture marks its copy written by the card and wants it in unordered
/// access. Nothing for a slot with no view, or a view of nothing. Returns
/// what the readied view depends on.
pub fn readable(
    host: &Host,
    list: &mut HostList,
    heap: &DescriptorHeap,
    slot: u32,
    stores: bool,
) -> Rests {
    let Some(handle) = heap.handle(slot) else {
        return Rests::Memory;
    };
    readable_decoded(
        host,
        list,
        (heap, slot),
        unsafe { view_at(handle) }.as_ref(),
        stores,
    )
}

/// Makes `view`, the decoded view of the record in slot `slot` of `heap`,
/// readable by the commands of `list`, as [`readable`] does. Does nothing
/// for `None`. Returns what the readied view depends on.
pub fn readable_decoded(
    host: &Host,
    list: &mut HostList,
    (heap, slot): (&DescriptorHeap, u32),
    view: Option<&TitleView>,
    stores: bool,
) -> Rests {
    match view {
        Some(&TitleView::Constant { address, size }) => {
            list.find(host, address, u64::from(size));
            Rests::Memory
        }
        Some(&TitleView::Resource {
            resource,
            description,
        }) => unsafe { read_resource(host, list, resource, description, None) },
        Some(&TitleView::Unordered {
            resource,
            description,
            ..
        }) => unsafe { read_resource(host, list, resource, description, Some(stores)) },
        Some(TitleView::Placed { resource, view, .. })
            if tokens::is_token(placed_address(view)) && resource[0] != 1 =>
        {
            read_token(list, heap, slot);
            Rests::Textures
        }
        Some(TitleView::Placed {
            unordered,
            resource,
            view,
        }) => read_placed(host, list, resource, view, unordered.then_some(stores)),
        _ => Rests::Memory,
    }
}

/// [`readable_decoded`] for a record whose staged view a list found, from
/// what that view kept: `view`, the view the record names, `held`, what it
/// shows, and `span`, the title memory it reads as address and bytes. A
/// shader-resource view of a texture whose copy is still its texture's,
/// with nothing a lookup of it would change, has that copy's upload asked
/// and the copy wanted in the state shaders read it, as
/// [`readable_decoded`] has for such a view, its use noted for the sweep
/// and the copy noted on the list as the one its readying read, with no
/// lookup of the copy under its texture's lock. A described buffer
/// view showing a copy of title memory has its own bytes asked up to date
/// in that copy, the copy its slot shows, and declared written there when
/// it is an unordered view a storing stage reads, as [`readable_decoded`]
/// has, its use noted for the sweep, with no lookup of the copy. Any other
/// view is made readable as [`readable_decoded`] makes it.
pub fn readable_kept(
    host: &Host,
    list: &mut HostList,
    (heap, slot): (&DescriptorHeap, u32),
    (view, held, span): (&TitleView, Option<&Held>, (u64, u64)),
    stores: bool,
) -> Rests {
    match (view, held) {
        (&TitleView::Resource { resource, .. }, Some(Held::Texture(copy)))
            if copies::current(copy) =>
        {
            copy.touch(crate::resource::room::now_ms(), crate::queue::presents());
            unsafe { copies::ask_upload_of(list, resource, copy) };
            let state = list.targets.read_state(copy);
            list.want(copy, state);
            list.read_copy(Arc::clone(copy));
            Rests::Textures
        }
        (
            &(TitleView::Resource {
                description: Some(words),
                ..
            }
            | TitleView::Unordered {
                description: Some(words),
                ..
            }),
            Some(Held::Memory(copy)),
        ) if span.1 != 0 && words[1] == 1 => {
            let unordered = matches!(view, TitleView::Unordered { .. });
            let (from, length) = view_bytes(span, Some(&words), unordered);
            copy.touch(crate::resource::room::now_ms(), crate::queue::presents());
            list.refresh(copy, from, length);
            if unordered && stores {
                list.declare_written(copy, from, length);
            }
            Rests::Memory
        }
        _ => readable_decoded(host, list, (heap, slot), Some(view), stores),
    }
}

/// Makes the buffer view `view` of a staged slot readable by the commands
/// of `list` from what the slot shows, `copy`, which it shows while the
/// list is live: the view's own bytes of `span`, the title memory it
/// reads, asked up to date in that copy, and declared written there when
/// it is an unordered view a storing stage reads, as [`readable_decoded`]
/// has for its record while the view stands, with no lookup and no check
/// that it stands, as the card reads the copy the slot shows whatever
/// moved since. A described resource or unordered view of a buffer and a
/// placed view of buffer memory are readied so. Returns whether the view
/// is an unordered one; none for any other view, which the caller readies
/// from its record.
pub fn readable_staged(
    list: &mut HostList,
    view: &TitleView,
    (copy, span): (&Arc<crate::memory::copy::Copy>, (u64, u64)),
    stores: bool,
) -> Option<bool> {
    let (words, unordered) = match view {
        &TitleView::Resource {
            description: Some(words),
            ..
        } => (words, false),
        &TitleView::Unordered {
            description: Some(words),
            ..
        } => (words, true),
        TitleView::Placed {
            unordered,
            resource,
            view,
        } if resource[0] == 1 => {
            let mut words = [0_u32; 10];
            words.copy_from_slice(&view[..10]);
            (words, *unordered)
        }
        _ => return None,
    };
    if span.1 == 0 || words[1] != 1 {
        return None;
    }
    let (from, length) = view_bytes(span, Some(&words), unordered);
    copy.touch(crate::resource::room::now_ms(), crate::queue::presents());
    list.refresh(copy, from, length);
    if unordered && stores {
        list.declare_written(copy, from, length);
    }
    Some(unordered)
}

/// The title memory a buffer view reads, as address and bytes: the range
/// [`readable_decoded`] asks to bring up to date for `view`. That is a
/// constant view's range, a placed buffer view's address and width, or the
/// memory of a buffer object a resource view names. 0 bytes for any other
/// view and for `None`.
pub fn memory_span(view: Option<&TitleView>) -> (u64, u64) {
    match view {
        Some(&TitleView::Constant { address, size }) => (address, u64::from(size)),
        Some(&(TitleView::Resource { resource, .. } | TitleView::Unordered { resource, .. })) => {
            unsafe { buffer_memory_at(resource) }.unwrap_or((0, 0))
        }
        Some(TitleView::Placed { resource, view, .. }) if resource[0] == 1 => (
            placed_address(view),
            u64::from(resource[4]) | u64::from(resource[5]) << 32,
        ),
        _ => (0, 0),
    }
}

/// The views a clear of the title's unordered view `view` on `list` reads,
/// as D3D12 asks for them: the view made in this thread's staging slot,
/// which the clear reads as it is recorded, and copied into scratch slot
/// `slot` of the view heap `pc`, which it may read as it runs, the list
/// keeping alive the copy it shows; beside the staging slot's handle, the
/// PC resource the view is over. The copy the view writes is made written
/// by the list first, as a dispatch storing through the view makes it: a
/// buffer's range brought up to date and declared written, a texture's
/// copy marked written and wanted in unordered access. None for a view
/// that is not an unordered one, one of a token's texture, which nothing
/// writes, or one the PC would not take.
pub fn clear_view(
    host: &Host,
    list: &mut HostList,
    view: &TitleView,
    (pc, slot): (&PcHeap, u32),
) -> Option<(D3D12_CPU_DESCRIPTOR_HANDLE, ID3D12Resource)> {
    let words = match view {
        &TitleView::Unordered {
            resource,
            description,
            ..
        } => {
            unsafe { read_resource(host, list, resource, description, Some(true)) };
            description
        }
        TitleView::Placed {
            unordered: true,
            resource,
            view: placed,
        } if resource[0] == 1 || !tokens::is_token(placed_address(placed)) => {
            read_placed(host, list, resource, placed, Some(true));
            placed.first_chunk::<10>().copied()
        }
        _ => return None,
    };
    let device = host.device();
    let staging = staging_slot(device, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)?;
    let held = make_view(host, staging, view, true)?.held?;
    let resource = match &held {
        Held::Memory(copy) => copy.shader_buffer().resource.clone(),
        Held::Texture(found) => copies::written_side(found, words.as_ref())
            .texture()
            .clone(),
        Held::Registry(_) => return None,
    };
    unsafe {
        device.CopyDescriptorsSimple(
            1,
            pc.cpu(slot),
            staging,
            D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
        );
    };
    list.keep_shown(kept_by_owner(pc, slot, Some(held)));
    Some((staging, resource))
}

/// Makes slot `slot` of the title heap `heap`, a view of a token's
/// texture, readable by the commands of `list`: the texture its card slot
/// shows wanted in the shader-read states it rests in, kept by the list
/// while it may run; nothing while it shows none.
fn read_token(list: &mut HostList, heap: &DescriptorHeap, slot: u32) {
    let shown = heap
        .made_card_side()
        .and_then(|card| card.held_texture(slot))
        .filter(|texture| texture.card_held());
    if let Some(texture) = shown {
        list.want(&texture, SHADER_READ);
    }
}

/// Makes the placed view of `resource` words over `view` readable by the
/// commands of `list`, as [`readable`] says: placed buffer memory asked
/// of its copy over the width its resource words give, the view's first
/// ten words saying which copy an unordered one writes, a texture the
/// registry serves held for the list with no upload asked, and any other
/// texture through the resource object standing for it. Returns
/// [`Rests::Memory`] for buffer memory and [`Rests::Textures`] otherwise.
fn read_placed(
    host: &Host,
    list: &mut HostList,
    resource: &[u32; 14],
    view: &[u32; 16],
    unordered: Option<bool>,
) -> Rests {
    let address = placed_address(view);
    if resource[0] == 1 {
        let width = u64::from(resource[4]) | u64::from(resource[5]) << 32;
        let mut words = [0_u32; 10];
        words.copy_from_slice(&view[..10]);
        read_buffer(host, list, (address, width), Some(words), unordered);
        return Rests::Memory;
    }
    if unordered.is_none()
        && let Some((hosted, _)) = crate::resource::events::placing::lookup(resource, view)
    {
        crate::resource::events::placing::hold_for(list, hosted);
        return Rests::Textures;
    }
    if registry_waits(unordered.is_some(), resource, view) {
        return Rests::Textures;
    }
    let Some(object) = placed_texture(address, resource) else {
        return Rests::Textures;
    };
    if unordered.is_none()
        && let Some(writer) = unsafe { crate::resource::alias::cast_writer(object, address) }
    {
        crate::resource::casts::count(crate::resource::casts::Counted::Reads);
        return unsafe { read_resource(host, list, writer, None, None) };
    }
    if unordered.is_none() && unsafe { crate::resource::alias::fill(host, list, object, address) } {
        if let Some((copy, _)) = unsafe { copies::copy_of(object, Ask::Make) } {
            list.want(&copy, SHADER_READ);
        }
        return Rests::Textures;
    }
    unsafe { read_resource(host, list, object, None, unordered) }
}

/// Makes the resource object at `resource` readable by the commands of
/// `list` through a shader-resource view, or through an unordered view
/// described by `description` that stores or not when `unordered` is
/// given, as [`readable`] says, a texture's copy noted on the list as the
/// one its readying read ([`HostList::read_copy`]). Returns
/// [`Rests::Memory`] for a buffer and [`Rests::Textures`] otherwise.
///
/// # Safety
///
/// `resource` is 0, a live object, or memory that is no object of
/// Ravana's.
unsafe fn read_resource(
    host: &Host,
    list: &mut HostList,
    resource: usize,
    description: Option<[u32; 10]>,
    unordered: Option<bool>,
) -> Rests {
    if let Some(memory) = unsafe { buffer_memory_at(resource) } {
        read_buffer(host, list, memory, description, unordered);
        return Rests::Memory;
    }
    if unordered.is_some() {
        if let Some((copy, _)) = unsafe { copies::copy_of(resource, Ask::Make) } {
            copy.mark_written();
            let written = copies::written_side(&copy, description.as_ref());
            list.want(&written, UNORDERED_ACCESS);
            list.read_copy(copy);
        }
        return Rests::Textures;
    }
    if let Some((copy, _)) = unsafe { copies::copy_of(resource, Ask::Make) } {
        unsafe { copies::ask_upload_of(list, resource, &copy) };
        let state = list.targets.read_state(&copy);
        list.want(&copy, state);
        list.read_copy(copy);
    }
    Rests::Textures
}

/// The bytes of the `width` bytes of title memory at `address` a buffer
/// view described by `description` covers, an unordered one's when
/// `unordered`: from its first element, its elements each as long as its
/// stride, a raw view's word or its format's element; the whole width for
/// a view of no buffer, of no elements or of no size, or one reaching past
/// the width.
pub(crate) fn view_bytes(
    (address, width): (u64, u64),
    description: Option<&[u32; 10]>,
    unordered: bool,
) -> (u64, u64) {
    let whole = (address, width);
    let Some(words) = description.filter(|words| words[1] == 1) else {
        return whole;
    };
    let view = BufferView::of(words, unordered);
    let element = view.element();
    let begin = view
        .first
        .checked_mul(element)
        .and_then(|offset| address.checked_add(offset));
    let bytes = u64::from(view.count).checked_mul(element);
    match (begin, bytes) {
        (Some(begin), Some(bytes))
            if bytes > 0 && begin.saturating_add(bytes) <= address.saturating_add(width) =>
        {
            (begin, bytes)
        }
        _ => whole,
    }
}

/// A copy of title memory, the first address a view covers in it and the
/// bytes it covers.
pub(crate) type CopyRange = (Arc<crate::memory::copy::Copy>, u64, u64);

/// The copy a buffer view of the `width` bytes of title memory at
/// `address`, described by `description`, reads, `unordered` or not, as
/// its slot shows it, and the bytes it covers there: from its first
/// element over its elements, in the copy holding the buffer or, where the
/// view starts on no element of that copy, an exact copy of its own bytes,
/// as [`buffer_source`] finds; the copy holding the buffer over its whole
/// width for a view of no buffer description. Beside it, whether it is
/// settled: not where a buffer view found no copy and fell back to the
/// copy holding its buffer, which a later ask may answer otherwise.
pub(crate) fn shown_copy(
    host: &Host,
    (address, width): (u64, u64),
    description: Option<&[u32; 10]>,
    unordered: bool,
) -> Option<(CopyRange, bool)> {
    let (from, length) = view_bytes((address, width), description, unordered);
    let described = description.filter(|words| words[1] == 1);
    let shown = described
        .and_then(|words| buffer_source(host, address, width, words, unordered))
        .map(|(copy, _)| copy);
    let settled = described.is_none() || shown.is_some();
    let copy = match shown {
        Some(copy) => copy,
        None => crate::memory::table::find(host, address, width)?,
    };
    Some(((copy, from, length), settled))
}

/// The copy [`shown_copy`] gives, the copy holding the bytes found through
/// `list`, which keeps it for its later binds with `RAVANA_FIND_MEMO=1`.
fn shown_copy_in(
    host: &Host,
    list: &mut HostList,
    (address, width): (u64, u64),
    description: Option<&[u32; 10]>,
    unordered: bool,
) -> Option<(Arc<crate::memory::copy::Copy>, u64, u64)> {
    let (from, length) = view_bytes((address, width), description, unordered);
    let held = list.copy_at(host, address, width)?;
    let shown = description
        .filter(|words| words[1] == 1)
        .and_then(|words| buffer_source_in(host, Arc::clone(&held), address, words, unordered))
        .map_or(held, |(copy, _)| copy);
    Some((shown, from, length))
}

/// Makes the bytes of the `width` bytes of title memory at `address` that
/// a buffer view covers readable by the commands of `list`, as
/// [`readable`] says: the view's own range, from its first element and
/// its count in its `description`, asked of the copy its slot shows, spec
/// 01 3.5, as [`shown_copy`] finds it, an exact copy of its own bytes
/// where the view starts on no element of the copy holding them; for an
/// unordered view that stores, that range declared written in that copy.
pub(crate) fn read_buffer(
    host: &Host,
    list: &mut HostList,
    (address, width): (u64, u64),
    description: Option<[u32; 10]>,
    unordered: Option<bool>,
) {
    let shown = shown_copy_in(
        host,
        list,
        (address, width),
        description.as_ref(),
        unordered.is_some(),
    );
    let Some((copy, from, length)) = shown else {
        return;
    };
    list.refresh(&copy, from, length);
    if unordered == Some(true) {
        list.declare_written(&copy, from, length);
    }
}

/// The 32-bit unsigned format a null unordered view reads where the
/// title's view holds integers, is typeless or names no format.
const NULL_UNORDERED_FORMAT: u32 = 42;

/// The 32-bit float format a null unordered view reads where the title's
/// view holds floats or normalised values.
const NULL_FLOAT_FORMAT: u32 = 41;

/// The typeless 32-bit format of a null raw buffer's unordered view.
const NULL_RAW_FORMAT: u32 = 39;

/// The flag of a raw buffer's unordered view.
const RAW_FLAG: u32 = 1;

/// The typeless formats, whose views say nothing of floats or integers.
const TYPELESS_FORMATS: [u32; 22] = [
    1, 5, 9, 15, 19, 23, 27, 33, 39, 44, 48, 53, 60, 70, 73, 76, 79, 82, 90, 92, 94, 97,
];

/// The stencil formats, which read integers: `X32_TYPELESS_G8X24_UINT` and
/// `X24_TYPELESS_G8_UINT`.
const STENCIL_FORMATS: [u32; 2] = [22, 47];

/// Whether a view of PC `format` reads floats or normalised values, so its
/// null unordered view is a float one: any named format but the integer,
/// typeless and stencil ones.
fn float_channels(format: u32) -> bool {
    format != 0
        && !crate::pipeline::host_build::INTEGER_FORMATS.contains(&format)
        && !TYPELESS_FORMATS.contains(&format)
        && !STENCIL_FORMATS.contains(&format)
}

/// Whether the title's buffer view `description`, the PC's layout, is
/// typed: it names a format and no stride and is not raw.
fn typed_buffer(description: Option<[u32; 10]>) -> bool {
    description.is_some_and(|words| words[0] != 0 && words[5] == 0 && words[8] & RAW_FLAG == 0)
}

/// The format a null texture view reads.
const NULL_TEXTURE_FORMAT: u32 = 28;

/// Whether the resource object at `resource` with the title's view
/// `description` is a buffer: its memory says so, or the view's
/// dimension does.
fn is_buffer(resource: usize, description: Option<[u32; 10]>) -> bool {
    unsafe { buffer_memory_at(resource) }.is_some()
        || description.is_some_and(|words| words[1] == 1)
}

/// Makes at `at` the null of the kind of `view`, spec 05 3.14.9, so a
/// shader reads zeros and its writes are dropped: an unordered view's
/// null of its buffer or texture dimension, in 32-bit float words where
/// the title's view reads floats or normalised values and in 32-bit
/// unsigned words otherwise, a buffer's raw unless the title's view is
/// typed, both unless `RAVANA_NULL_VIEW_KINDS=0`; a buffer's shader view as
/// raw dwords, a texture's in 8-bit RGBA of its
/// dimension with one level and one slice, a constant view's with no
/// buffer, and the plain 2D null for anything else.
fn null_of(device: &ID3D12Device, at: D3D12_CPU_DESCRIPTOR_HANDLE, view: Option<&TitleView>) {
    let (unordered, buffer, dimension, described) = match view {
        Some(TitleView::Constant { .. }) => {
            unsafe { device.CreateConstantBufferView(None, at) };
            return;
        }
        Some(&TitleView::Resource {
            resource,
            description,
        }) => (
            false,
            is_buffer(resource, description),
            description.map_or(0, |words| words[1]),
            description,
        ),
        Some(&TitleView::Unordered {
            resource,
            description,
            ..
        }) => (
            true,
            is_buffer(resource, description),
            description.map_or(0, |words| words[1]),
            description,
        ),
        Some(TitleView::Placed {
            unordered,
            resource,
            view,
        }) => (
            *unordered,
            resource[0] == 1,
            view[1],
            <[u32; 10]>::try_from(&view[..10]).ok(),
        ),
        _ => {
            null_texture_view(device, at);
            return;
        }
    };
    let mut words = [0_u32; 10];
    words[1] = dimension;
    if unordered {
        let kinds = NULL_VIEW_KINDS.on();
        let format = described.map_or(0, |words| words[0]);
        words[0] = if kinds && float_channels(format) {
            NULL_FLOAT_FORMAT
        } else {
            NULL_UNORDERED_FORMAT
        };
        if buffer {
            words[1] = 1;
            words[4] = 1;
            if kinds && !typed_buffer(described) {
                words[0] = NULL_RAW_FORMAT;
                words[8] = RAW_FLAG;
            }
        } else {
            match dimension {
                2 | 4 => {}
                3 | 5 => words[4] = 1,
                8 => words[4] = u32::MAX,
                _ => words[1] = 4,
            }
        }
        let description: D3D12_UNORDERED_ACCESS_VIEW_DESC = unsafe { std::mem::transmute(words) };
        unsafe { device.CreateUnorderedAccessView(None, None, Some(&raw const description), at) };
    } else if buffer {
        null_raw_view(device, at);
    } else if (2..=10).contains(&dimension) {
        words[0] = NULL_TEXTURE_FORMAT;
        words[2] = IDENTITY;
        match dimension {
            6 => {}
            3 | 5 | 10 => {
                words[5] = 1;
                words[7] = 1;
            }
            _ => words[5] = 1,
        }
        let description: D3D12_SHADER_RESOURCE_VIEW_DESC = unsafe { std::mem::transmute(words) };
        unsafe { device.CreateShaderResourceView(None, Some(&raw const description), at) };
    } else {
        null_texture_view(device, at);
    }
}

/// Says once that a view of a copy in `copy` the PC would not take is
/// left null, spec 05 3.14.6 rules 1, 2 and 7: an unordered view of a
/// copy without unordered access, a shader view of one denied to shaders,
/// a view in another family than the copy's, or a typeless one. None.
fn unfit(copy: u32, asked: u32, unordered: bool) -> Option<Shows> {
    if !UNFIT_SAID.swap(true, Ordering::Relaxed) {
        tracing::warn!(target: "d3d12", copy, asked, unordered, "a view the PC would not take of a texture's copy is left null");
    }
    None
}

/// Whether views of buffer memory are made only for the draws and passes
/// that read them: `RAVANA_BUFFER_VIEWS_FOR_DRAWS`, or a test on this thread
/// that turned it on.
pub fn buffer_views_for_draws() -> bool {
    #[cfg(test)]
    if TESTED.get() {
        return true;
    }
    BUFFER_VIEWS_FOR_DRAWS.on()
}

/// Whether `view` reads buffer memory through a copy of title memory, spec
/// 05 3.12 step 7.3: a constant view, a shader or unordered view of a
/// buffer object or with a buffer's description, and a placed buffer view;
/// making one finds or makes the copy, and its window on the card.
fn reads_buffer_memory(view: &TitleView) -> bool {
    match view {
        TitleView::Constant { .. } => true,
        &TitleView::Resource {
            resource,
            description,
        }
        | &TitleView::Unordered {
            resource,
            description,
            ..
        } => is_buffer(resource, description),
        TitleView::Placed { resource, .. } => resource[0] == 1,
        TitleView::PcSampler(_) | TitleView::ConsoleSampler(_) => false,
    }
}

/// Whether `view`, the record of a slot of a heap of `kind`, is a sampler
/// in a heap of views that shows the null view instead, on every card,
/// unless `RAVANA_NULL_SAMPLER_VIEWS=0`.
fn sampler_in_views(kind: D3D12_DESCRIPTOR_HEAP_TYPE, view: &TitleView) -> bool {
    kind != D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER
        && matches!(view, TitleView::PcSampler(_) | TitleView::ConsoleSampler(_))
        && NULL_SAMPLER_VIEWS.on()
}

/// Makes the PC descriptor of `view` at `at`: what it shows when it was
/// made; none, nothing looked up, for a view of buffer memory not for a
/// draw while such views are left to the draws ([`buffer_views_for_draws`]).
fn make_view(
    host: &Host,
    at: D3D12_CPU_DESCRIPTOR_HANDLE,
    view: &TitleView,
    for_draw: bool,
) -> Option<Shows> {
    if !for_draw && buffer_views_for_draws() && reads_buffer_memory(view) {
        return None;
    }
    let device = host.device();
    match *view {
        TitleView::Constant { address, size } => make_constant_view(host, at, address, size),
        TitleView::Resource {
            resource,
            description,
        } => buffer_view(host, at, resource, description, false)
            .or_else(|| texture_view(device, at, resource, description, for_draw, false)),
        TitleView::Unordered {
            resource,
            description,
            ..
        } => buffer_view(host, at, resource, description, true)
            .or_else(|| texture_view(device, at, resource, description, for_draw, true)),
        TitleView::PcSampler(words) => {
            sampler_view(device, at, &words);
            Some(Shows { held: None })
        }
        TitleView::ConsoleSampler(words) => {
            let point = point_mips(crate::pipeline::host_build::anisotropic_point_mip(device));
            sampler_view(device, at, &pc_sampler(&words, point));
            Some(Shows { held: None })
        }
        TitleView::Placed {
            unordered,
            resource,
            view,
        } if tokens::is_token(placed_address(&view)) && resource[0] != 1 => {
            token_view(host, at, unordered, (&resource, &view))
        }
        TitleView::Placed {
            unordered,
            resource,
            view,
        } => placed_buffer_view(host, at, unordered, &resource, &view)
            .or_else(|| placed_texture_view(device, at, unordered, &resource, &view, for_draw)),
    }
}

/// A shader view of the token's texture the placed view `view` of the
/// resource words `resource` names, its address words holding the token:
/// for a slot only lists recorded from now on read, a draw's table made
/// afresh, a staged view or a kept table, over the token's newest texture,
/// its copies sent or queued for the drain ahead of those lists, made now
/// if nothing made it before; for any other slot over the newest of the
/// token's textures whose copies are ahead of every list that can read the
/// slot, one shown before the token's newest standing for it until that
/// one is so, the slot then made again; the view's words moved to it, its
/// format, or the resource's where it names none, the texture's own where
/// it names that and its own where the texture is typeless of its family.
/// None while there is no such texture: the slot keeps what it showed
/// where the views read alike, else reads nothing, and is made again once
/// the token's texture is ahead of its readers, never showing a stand-in.
/// Tokens are never written through unordered views.
fn token_view(
    host: &Host,
    at: D3D12_CPU_DESCRIPTOR_HANDLE,
    unordered: bool,
    (resource, view): (&[u32; 14], &[u32; 16]),
) -> Option<Shows> {
    if unordered {
        return None;
    }
    let device = host.device();
    let token = placed_address(view);
    let mut words = [0_u32; 10];
    words.copy_from_slice(&view[..10]);
    let layer = tokens::layer();
    let own = standin::owned();
    let showing = if own {
        layer.newest(token, host)
    } else {
        layer.readable(token, host.finished())
    };
    let texture = showing.as_ref().and_then(|showing| showing.levels.made());
    let (Some(showing), Some(texture)) = (showing.as_ref(), texture) else {
        levels::note_interim(true);
        return None;
    };
    let newest = own
        || layer
            .shown(token)
            .is_some_and(|shown| Arc::ptr_eq(&shown.levels, &showing.levels));
    if !newest {
        levels::note_interim(true);
    }
    if words.iter().all(|&word| word == 0) {
        unsafe { device.CreateShaderResourceView(texture.texture(), None, at) };
        return Some(Shows {
            held: Some(Held::Texture(Arc::clone(texture))),
        });
    }
    let asked = if words[0] == 0 { resource[8] } else { words[0] };
    let Some(format) = view_format(texture.format(), asked).map(read_format) else {
        return unfit(texture.format(), asked, false);
    };
    words[0] = format;
    let moved = tokens::moved_view(words, showing.levels.shape());
    let shape = Shape::of(texture.texture());
    let Some(words) = super::fit::fit(moved, shape, false) else {
        return misshapen(moved[1], shape, false);
    };
    let described: D3D12_SHADER_RESOURCE_VIEW_DESC = unsafe { std::mem::transmute(words) };
    unsafe { device.CreateShaderResourceView(texture.texture(), Some(&raw const described), at) };
    Some(Shows {
        held: Some(Held::Texture(Arc::clone(texture))),
    })
}

/// The title address a placed view names, its words 10 and 11.
fn placed_address(view: &[u32; 16]) -> u64 {
    u64::from(view[11]) << 32 | u64::from(view[10])
}

/// A view of a placed texture, spec 07 3.7: of the registry's host texture
/// for it where the registry serves the view, as [`registry_view`] makes
/// it; else the view's first ten words over the resource object standing
/// for the texture at its address, made as [`texture_view`] makes a view
/// of a texture object.
fn placed_texture_view(
    device: &ID3D12Device,
    at: D3D12_CPU_DESCRIPTOR_HANDLE,
    unordered: bool,
    resource: &[u32; 14],
    view: &[u32; 16],
    for_draw: bool,
) -> Option<Shows> {
    if !unordered && let Some(shows) = registry_view(device, at, resource, view) {
        return Some(shows);
    }
    if registry_waits(unordered, resource, view) {
        return None;
    }
    let object = placed_texture(placed_address(view), resource)?;
    let mut words = [0_u32; 10];
    words.copy_from_slice(&view[..10]);
    if !unordered
        && let Some(writer) =
            unsafe { crate::resource::alias::cast_writer(object, placed_address(view)) }
    {
        if words[0] == 0 {
            words[0] = unsafe { description_at(object) }.map_or(0, |placed| placed.format);
        }
        crate::resource::casts::count(crate::resource::casts::Counted::Views);
        return texture_view(device, at, writer, Some(words), for_draw, unordered);
    }
    texture_view(device, at, object, Some(words), for_draw, unordered)
}

/// Whether the shader view of `resource` over `view`, `unordered` or not,
/// is the registry's while it serves slots, its host texture not yet
/// filled ahead of every list that can read the slot: no copy is made of
/// title memory for it, as the registry's texture is the only one a slot
/// of it shows, so the slot keeps what it showed where the two views are
/// of one texture, else shows nothing, until the drain's copy is ahead of
/// its readers; a bake's slots, made for the bake's own submission, are
/// made from title memory as before.
fn registry_waits(unordered: bool, resource: &[u32; 14], view: &[u32; 16]) -> bool {
    !unordered && !copies::baking() && crate::resource::events::placing::takes(resource, view)
}

/// Whether a slot showing the title view `old` keeps showing it while the
/// registry's texture for `new` waits, as the reference holds a slot: the
/// same texture at other levels or at another residency, or at the same
/// levels placed elsewhere or made again since, as
/// [`crate::resource::events::kept`] says; a slot of another texture is
/// made at once.
fn registry_keeps(old: &TitleView, new: &TitleView) -> bool {
    let (
        TitleView::Placed {
            unordered: false,
            resource: was,
            view: shown,
        },
        TitleView::Placed {
            unordered: false,
            resource: now,
            view: asked,
        },
    ) = (old, new)
    else {
        return false;
    };
    let (_, was) = crate::resource::placed::key_of(0, was);
    let (_, now) = crate::resource::placed::key_of(0, now);
    crate::resource::events::kept::keeps(&was, shown, &now, asked)
}

/// Whether the title view `new`, of which no view could be made, waits for
/// the registry's texture, as [`registry_waits`] says.
fn registry_waits_for(new: &TitleView) -> bool {
    matches!(new, TitleView::Placed { unordered, resource, view } if registry_waits(*unordered, resource, view))
}

/// A shader view at `at` on `device` of the registry's host texture for the
/// placed view of `resource` over `view`, when the registry serves it: its
/// texture filled by a drain, the view's levels moved to the texture's, in
/// the format the view asks of the texture's family, fitted to the
/// texture's shape; none where the registry does not serve it or the view
/// does not fit, when the view is made as before.
fn registry_view(
    device: &ID3D12Device,
    at: D3D12_CPU_DESCRIPTOR_HANDLE,
    resource: &[u32; 14],
    view: &[u32; 16],
) -> Option<Shows> {
    let (hosted, mut words) = crate::resource::events::placing::lookup(resource, view)?;
    let texture = hosted.made()?.clone();
    let held = u32::try_from(hosted.desc().Format.0).unwrap_or(0);
    let asked = if words[0] == 0 { resource[8] } else { words[0] };
    let format = view_format(held, asked).map(read_format)?;
    if unreadable(format) {
        return None;
    }
    words[0] = format;
    let words = super::fit::fit(words, Shape::of(&texture), false)?;
    let described: D3D12_SHADER_RESOURCE_VIEW_DESC = unsafe { std::mem::transmute(words) };
    unsafe { device.CreateShaderResourceView(&texture, Some(&raw const described), at) };
    Some(Shows {
        held: Some(Held::Registry(hosted)),
    })
}

/// A buffer view's fields as the PC's description holds them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BufferView {
    /// Its DXGI format.
    pub format: u32,
    /// Its first element.
    pub first: u64,
    /// Its elements.
    pub count: u32,
    /// The bytes of a structure; 0 for none.
    pub stride: u32,
    /// Whether it reads raw dwords.
    pub raw: bool,
}

impl BufferView {
    /// The fields of a buffer view's description `words` in the PC's
    /// layout: a shader-resource view's union at word 4, an
    /// unordered-access view's at word 2, the flags at word 8.
    pub fn of(words: &[u32; 10], unordered: bool) -> Self {
        let union = if unordered { 2 } else { 4 };
        Self {
            format: pc_format(words[0]),
            first: u64::from(words[union]) | u64::from(words[union + 1]) << 32,
            count: words[union + 2],
            stride: words[union + 3],
            raw: words[8] & 1 != 0,
        }
    }

    /// Writes the fields into the description `words` of a buffer view,
    /// an unordered one's counter at offset 0.
    pub fn write(&self, words: &mut [u32; 10], unordered: bool) {
        let union = if unordered { 2 } else { 4 };
        words[0] = self.format;
        words[union] = u32::try_from(self.first & u64::from(u32::MAX)).unwrap_or(0);
        words[union + 1] = u32::try_from(self.first >> 32).unwrap_or(0);
        words[union + 2] = self.count;
        words[union + 3] = self.stride;
        if unordered {
            words[6] = 0;
            words[7] = 0;
        }
        words[8] = u32::from(self.raw);
    }

    /// The bytes of one of its elements: the stride, 4 for raw dwords,
    /// else its format's; 0 when unknown.
    pub fn element(&self) -> u64 {
        if self.stride != 0 {
            u64::from(self.stride)
        } else if self.raw {
            4
        } else {
            match element(self.format) {
                Some((bytes, 1)) => bytes,
                _ => 0,
            }
        }
    }
}

/// The typeless format of 32-bit words a raw view reads.
const RAW_FORMAT: u32 = 39;

/// The identity mapping of a shader-resource view's four components.
const IDENTITY: u32 = 0x1688;

/// Whether a buffer view the PC would not take was said.
static BUFFER_REFUSED_SAID: AtomicBool = AtomicBool::new(false);

/// `view` over a copy of title memory `length` bytes long in which its
/// buffer starts `offset` bytes in, spec 05 3.14.5 steps 2, 4, 5 and 7: a
/// structured view starting on 16 bytes over whole dwords made raw, else
/// its first element moved by the offset; none where the offset lies off
/// an element or the PC would not take the view.
pub fn placed_in_copy(view: BufferView, offset: u64, length: u64) -> Option<BufferView> {
    if view.format == 0 && view.stride != 0 && !view.raw {
        let start = view
            .first
            .checked_mul(u64::from(view.stride))?
            .checked_add(offset)?;
        let bytes = u64::from(view.count) * u64::from(view.stride);
        if start.is_multiple_of(16)
            && bytes.is_multiple_of(4)
            && let Ok(count) = u32::try_from(bytes / 4)
        {
            let raw = BufferView {
                format: RAW_FORMAT,
                first: start / 4,
                count,
                stride: 0,
                raw: true,
            };
            return taken(raw, length);
        }
    }
    let element = view.element();
    if element == 0 || !offset.is_multiple_of(element) {
        return None;
    }
    let moved = BufferView {
        first: view.first.checked_add(offset / element)?,
        ..view
    };
    taken(moved, length)
}

/// `view` when the PC takes it over a buffer `length` bytes long, spec 05
/// 3.14.5 step 7: raw over 32-bit typeless words with no stride from a
/// first element on 16 bytes, structured with no format and a stride of
/// at most 2,048 in whole dwords, typed in a typed format of single-texel
/// elements; never empty or past the buffer's end.
fn taken(view: BufferView, length: u64) -> Option<BufferView> {
    let element = view.element();
    let kind = if view.raw {
        view.format == RAW_FORMAT && view.stride == 0 && view.first.is_multiple_of(4)
    } else if view.stride != 0 {
        view.format == 0 && view.stride <= 2048 && view.stride.is_multiple_of(4)
    } else {
        view.format != 0 && !typeless(view.format) && element != 0
    };
    let end = view
        .first
        .checked_add(u64::from(view.count))?
        .checked_mul(element)?;
    (kind && view.count > 0 && end <= length).then_some(view)
}

/// A shader or unordered view of the buffer object at `resource` with the
/// title's `description` (ten words in the PC's layout), spec 05 3.14.5
/// at its plainest, as [`buffer_view_at`] makes it; refused for a texture,
/// an object with no description, or a view of another dimension.
fn buffer_view(
    host: &Host,
    at: D3D12_CPU_DESCRIPTOR_HANDLE,
    resource: usize,
    description: Option<[u32; 10]>,
    unordered: bool,
) -> Option<Shows> {
    let mut words = description?;
    let (address, width) = unsafe { buffer_memory_at(resource) }?;
    buffer_view_at(host, at, address, width, &mut words, unordered)
}

/// A view of placed buffer memory, spec 05 3.4 and 3.14.5: the view's
/// first ten words over `width` bytes at its address, words 10 and 11,
/// the width the resource's words 4 and 5; refused where the resource is
/// no buffer.
fn placed_buffer_view(
    host: &Host,
    at: D3D12_CPU_DESCRIPTOR_HANDLE,
    unordered: bool,
    resource: &[u32; 14],
    view: &[u32; 16],
) -> Option<Shows> {
    if resource[0] != 1 {
        return None;
    }
    let address = placed_address(view);
    let width = u64::from(resource[4]) | u64::from(resource[5]) << 32;
    let mut words = [0_u32; 10];
    words.copy_from_slice(&view[..10]);
    buffer_view_at(host, at, address, width, &mut words, unordered)
}

/// Makes at `at` the buffer view `words` of the `width` bytes of title
/// memory at `address`, spec 05 3.14.5 at its plainest: over the copy of
/// title memory holding them, its first element moved by where the
/// buffer starts in the copy, a structured view on 16 bytes made raw, and
/// a shader-resource view's components in their own places, or over an
/// exact copy of its own bytes as [`buffer_source`] finds; refused,
/// said once, where the PC would not take the view, and for a view of
/// another dimension than a buffer.
fn buffer_view_at(
    host: &Host,
    at: D3D12_CPU_DESCRIPTOR_HANDLE,
    address: u64,
    width: u64,
    words: &mut [u32; 10],
    unordered: bool,
) -> Option<Shows> {
    if words[1] != 1 {
        return None;
    }
    let Some((copy, view)) = buffer_source(host, address, width, words, unordered) else {
        if !BUFFER_REFUSED_SAID.swap(true, Ordering::Relaxed) {
            let asked = BufferView::of(words, unordered);
            tracing::warn!(target: "d3d12", format = words[0], unordered, first = asked.first, count = asked.count, stride = asked.stride, raw = asked.raw, "a buffer view the PC would not take is left null");
        }
        return None;
    };
    view.write(words, unordered);
    let buffer = &copy.shader_buffer().resource;
    let device = host.device();
    if unordered {
        let description: D3D12_UNORDERED_ACCESS_VIEW_DESC = unsafe { std::mem::transmute(*words) };
        let described = Some(&raw const description);
        unsafe { device.CreateUnorderedAccessView(buffer, None, described, at) };
    } else {
        words[2] = IDENTITY;
        let description: D3D12_SHADER_RESOURCE_VIEW_DESC = unsafe { std::mem::transmute(*words) };
        unsafe { device.CreateShaderResourceView(buffer, Some(&raw const description), at) };
    }
    Some(Shows {
        held: Some(Held::Memory(copy)),
    })
}

/// The copy a buffer view of the `width` bytes of title memory at
/// `address`, described by `words`, reads or, `unordered`, writes, and the
/// view over it, spec 05 3.14.5 and spec 01 3.5: the copy holding the
/// buffer when the view fits it there; else an exact copy of the view's
/// own bytes, the view counted from its first, which an unordered view's
/// writes reach title memory from as any copy's do; none where neither
/// fits.
pub fn buffer_source(
    host: &Host,
    address: u64,
    width: u64,
    words: &[u32; 10],
    unordered: bool,
) -> Option<(Arc<crate::memory::copy::Copy>, BufferView)> {
    let found = crate::memory::table::find(host, address, width)?;
    buffer_source_in(host, found, address, words, unordered)
}

/// The copy and view [`buffer_source`] gives for the buffer view `words`
/// of the buffer at `address`, the copy holding its bytes `copy`: the
/// view's first element counted from the start of the copy's buffer, a
/// piece of a shelf's buffer from that buffer's.
fn buffer_source_in(
    host: &Host,
    copy: Arc<crate::memory::copy::Copy>,
    address: u64,
    words: &[u32; 10],
    unordered: bool,
) -> Option<(Arc<crate::memory::copy::Copy>, BufferView)> {
    let (start, length) = copy.range();
    let at = copy.shader_buffer().at;
    let offset = address.checked_sub(start)?;
    let view = BufferView::of(words, unordered);
    if let Some(placed) = placed_in_copy(view, at + offset, at + length) {
        return Some((copy, placed));
    }
    let element = view.element();
    let begin = address.checked_add(view.first.checked_mul(element)?)?;
    let bytes = u64::from(view.count).checked_mul(element)?;
    let exact = crate::memory::exact::get_or_make(host, begin, bytes)?;
    let at = exact.shader_buffer().at;
    let placed = placed_in_copy(BufferView { first: 0, ..view }, at, at + bytes)?;
    Some((exact, placed))
}

/// The bytes a constant view of `size` views on the card: at most 64 KiB,
/// rounded up to 256, none for none.
pub const fn constant_bytes(size: u32) -> u32 {
    let bytes = if size < MOST_CONSTANT {
        size
    } else {
        MOST_CONSTANT
    };
    bytes.next_multiple_of(256)
}

/// A constant view of `size` bytes at title `address`, spec 05 3.14.2:
/// the copy holding them, its card address a multiple of 256, as many
/// bytes as [`constant_bytes`] says.
fn make_constant_view(
    host: &Host,
    at: D3D12_CPU_DESCRIPTOR_HANDLE,
    address: u64,
    size: u32,
) -> Option<Shows> {
    let bytes = constant_bytes(size);
    let copy = crate::memory::table::find(host, address, u64::from(size.max(1)))?;
    let gpu = copy.gpu_at(address)?;
    if !gpu.is_multiple_of(256) {
        return None;
    }
    let description = D3D12_CONSTANT_BUFFER_VIEW_DESC {
        BufferLocation: gpu,
        SizeInBytes: bytes,
    };
    let device = host.device();
    unsafe { device.CreateConstantBufferView(Some(&raw const description), at) };
    Some(Shows {
        held: Some(Held::Memory(copy)),
    })
}

/// A shader or unordered view of the title texture at `resource` with the
/// title's `description` (ten words in the PC's layout) or its own, spec
/// 05 3.14.3 and 3.14.4: through its copy, made only `for_draw`, with the
/// view's format the copy's own where it names that or nothing, its own
/// where the copy is typeless of its family, and refused where of another
/// family; a buffer object's views wait for a later slice. A shader view
/// of a copy not on the card yet, made where its slot waits for it, as
/// [`standin::holds_back`] says, writes nothing and is noted held back, so
/// its slot keeps what it showed; never a video plane's, whose upload goes
/// in the submission of the draw asking it.
fn texture_view(
    device: &ID3D12Device,
    at: D3D12_CPU_DESCRIPTOR_HANDLE,
    resource: usize,
    description: Option<[u32; 10]>,
    for_draw: bool,
    unordered: bool,
) -> Option<Shows> {
    let ask = if for_draw { Ask::Make } else { Ask::Peek };
    let taken = if unordered {
        None
    } else {
        unsafe { copies::want_level(resource, first_level(description)) }
    };
    let current = unsafe { copies::copy_of(resource, ask) }.map(|(copy, _)| copy);
    let found = current
        .clone()
        .or(taken)
        .or_else(|| levels::latest(resource))?;
    let (copy, kept) = if unordered {
        (copies::written_side(&found, description.as_ref()), found)
    } else {
        let shown = levels::shown(resource, &found);
        let interim = current.is_none_or(|current| !Arc::ptr_eq(&current, &shown));
        levels::note_interim(interim);
        (Arc::clone(&shown), shown)
    };
    let shows = Shows {
        held: Some(Held::Texture(kept)),
    };
    let allowed = if unordered {
        copy.flags() & copies::UNORDERED != 0
    } else {
        copy.flags() & copies::DENY_SHADER == 0
    };
    let title = unsafe { description_at(resource) };
    let asked = description.map_or(0, |words| words[0]);
    let asked = if asked == 0 {
        title.map_or(0, |title| title.format)
    } else {
        asked
    };
    let asked = if unordered && copy.depth_of().is_some() {
        copies::twin_view_format(copy.format(), asked)
    } else {
        asked
    };
    let format = if !unordered && copy.casts_to(pc_format(asked)) {
        Some(read_format(pc_format(asked)))
    } else {
        view_format(copy.format(), asked).map(|format| {
            if unordered {
                linear(read_format(format))
            } else {
                read_format(format)
            }
        })
    };
    let words = match (allowed, format) {
        (true, Some(format)) if !unreadable(format) => match description {
            Some(mut words) => {
                words[0] = format;
                Some(words)
            }
            None if !typeless(copy.format()) => None,
            None => {
                let Some(words) = title.and_then(|title| undescribed(&title, format, unordered))
                else {
                    return unfit(copy.format(), asked, unordered);
                };
                Some(words)
            }
        },
        _ => return unfit(copy.format(), asked, unordered),
    };
    let plane = title.as_ref().is_some_and(ResourceDescription::is_plane);
    if !unordered && !plane && !copy.card_held() {
        if standin::holds_back(&copy, READIED.get()) {
            standin::note(&copy);
            return Some(shows);
        }
        standin::count_shown(&copy, READIED.get());
    }
    let Some(words) = words else {
        if unordered {
            unsafe { device.CreateUnorderedAccessView(copy.texture(), None, None, at) };
        } else {
            unsafe { device.CreateShaderResourceView(copy.texture(), None, at) };
        }
        return Some(shows);
    };
    let shape = Shape::of(copy.texture());
    let words = shifted(words, copy.base(), unordered);
    let Some(words) = super::fit::fit(words, shape, unordered) else {
        return misshapen(words[1], shape, unordered);
    };
    if unordered {
        let view: D3D12_UNORDERED_ACCESS_VIEW_DESC = unsafe { std::mem::transmute(words) };
        let described = Some(&raw const view);
        unsafe { device.CreateUnorderedAccessView(copy.texture(), None, described, at) };
    } else {
        let view: D3D12_SHADER_RESOURCE_VIEW_DESC = unsafe { std::mem::transmute(words) };
        unsafe { device.CreateShaderResourceView(copy.texture(), Some(&raw const view), at) };
    }
    Some(shows)
}

/// The first level a shader view of `description` shows, spec 07 3.5: a
/// 2D view's most detailed level, at most the 15th; 0 for other views and
/// views the title gave no description of, which show the whole texture.
fn first_level(description: Option<[u32; 10]>) -> u32 {
    description
        .filter(|words| words[1] == 4)
        .map_or(0, |words| words[4].min(levels::MOST_FIRST))
}

/// `words`, a shader view of a title texture, for a copy whose level 0 is
/// the texture's level `base`: a 2D view's or 2D array view's first level
/// moved down by `base`, the levels it asks above the copy's first taken
/// from its count, and its clamp on the level of detail moved down with
/// it; unordered views and views of whole copies as they are.
pub fn shifted(mut words: [u32; 10], base: u32, unordered: bool) -> [u32; 10] {
    if base == 0 || unordered || !matches!(words[1], 4 | 5) {
        return words;
    }
    let lost = base.saturating_sub(words[4]);
    words[4] = words[4].saturating_sub(base);
    if words[5] != u32::MAX && lost > 0 {
        words[5] = words[5].saturating_sub(lost).max(1);
    }
    let clamp = if words[1] == 4 { 7 } else { 9 };
    let least = f32::from_bits(words[clamp]);
    if least > 0.0 {
        let down = f32::from(u16::try_from(base).unwrap_or(u16::MAX));
        words[clamp] = (least - down).max(0.0).to_bits();
    }
    words
}

/// Says once that a view of `dimension` that does not fit a copy of
/// `shape` is left null. None.
fn misshapen(dimension: u32, shape: Shape, unordered: bool) -> Option<Shows> {
    if !MISSHAPEN_SAID.swap(true, Ordering::Relaxed) {
        tracing::warn!(target: "d3d12", dimension, ?shape, unordered, "a view that does not fit its texture's copy is left null");
    }
    None
}

/// The format a view of a copy in `copy` may use for the title's `asked`
/// format, spec 05 3.14.6 at its plainest: the copy's own for 0 or the
/// copy's own format; `asked` where the copy is the typeless head of its
/// family; the copy's own where it is typed of that family; none for
/// another family.
pub fn view_format(copy: u32, asked: u32) -> Option<u32> {
    let asked = pc_format(asked);
    if asked == 0 {
        return (!typeless(copy)).then_some(copy);
    }
    let asked = if family(asked) == family(copy) {
        asked
    } else {
        stood_in(asked)
    };
    if asked == copy {
        return Some(copy);
    }
    if family(asked) != family(copy) {
        return None;
    }
    Some(if typeless(copy) { asked } else { copy })
}

/// The format a copy stands in with for `format`, spec 05 3.14.6 rule 6:
/// R8G8B8A8 for the two 16-bit formats, 16-bit float RGBA for R9G9B9E5;
/// any other format is its own.
const fn stood_in(format: u32) -> u32 {
    match format {
        86 | 115 => 28,
        67 => 10,
        other => other,
    }
}

/// Whether no view can read `format`: a typeless format, save the four
/// that read one plane of a depth format.
const fn unreadable(format: u32) -> bool {
    typeless(format) && !matches!(format, 21 | 22 | 46 | 47)
}

/// Whether a view refused for not fitting the PC was said.
static UNFIT_SAID: AtomicBool = AtomicBool::new(false);

/// Whether a view refused for not fitting its copy's shape was said.
static MISSHAPEN_SAID: AtomicBool = AtomicBool::new(false);

/// The description of an undescribed view of the title texture
/// `title`, in `format`: its dimension, every level from the first and
/// every slice of a shader-resource view, level 0 and every slice of an
/// unordered one; none for a texture of no dimension a view takes.
fn undescribed(title: &ResourceDescription, format: u32, unordered: bool) -> Option<[u32; 10]> {
    let slices = u32::from(title.depth_or_array.max(1));
    let multisampled = title.samples > 1;
    let dimension = match (title.dimension, slices > 1, multisampled) {
        (2, false, _) => 2,
        (2, true, _) => 3,
        (3, false, false) => 4,
        (3, true, false) => 5,
        (3, false, true) if !unordered => 6,
        (3, true, true) if !unordered => 7,
        (4, _, false) => 8,
        _ => return None,
    };
    let mut words = [0_u32; 10];
    words[0] = format;
    words[1] = dimension;
    if unordered {
        match dimension {
            3 | 5 => words[4] = slices,
            8 => words[4] = u32::MAX,
            _ => {}
        }
    } else {
        words[2] = IDENTITY;
        match dimension {
            6 => {}
            7 => words[5] = slices,
            3 | 5 => {
                words[5] = u32::MAX;
                words[7] = slices;
            }
            _ => words[5] = u32::MAX,
        }
    }
    Some(words)
}

/// Makes at `at` the sampler of the PC's description `words`.
fn sampler_view(device: &ID3D12Device, at: D3D12_CPU_DESCRIPTOR_HANDLE, words: &[u32; 13]) {
    let description: D3D12_SAMPLER_DESC = unsafe { std::mem::transmute(*words) };
    unsafe { device.CreateSampler(&raw const description, at) };
}

#[cfg(test)]
mod tests {
    use std::mem::ManuallyDrop;
    use std::sync::atomic::Ordering;

    use windows::Win32::Graphics::Direct3D12::{
        D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER,
        D3D12_SHADER_RESOURCE_VIEW_DESC, D3D12_SHADER_RESOURCE_VIEW_DESC_0,
        D3D12_SRV_DIMENSION_TEXTURE2D, D3D12_TEX2D_SRV, ID3D12Resource,
    };
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM;
    use windows::core::Interface;

    use super::{
        Held, float_channels, make_heap, make_view, null_slot, sampler_in_views, shard,
        staging_slot, typed_buffer,
    };
    use crate::descriptor::VIEWS;
    use crate::descriptor::view::TitleView;
    use crate::object::S_OK;
    use crate::resource::formats::ResourceDescription;
    use crate::resource::objects::create_at;

    /// A null unordered view reads floats where the title's view holds
    /// floats or normalised values, and unsigned words for integers,
    /// typeless views, stencil views and no format; a buffer's is raw
    /// unless the title's view names a format, no stride and no raw flag.
    #[test]
    fn null_views_match_the_titles_kind() {
        for float in [2, 10, 24, 26, 28, 41, 54, 56, 61] {
            assert!(float_channels(float), "{float}");
        }
        for not in [0, 1, 3, 39, 42, 43, 22, 47, 62] {
            assert!(!float_channels(not), "{not}");
        }
        let view = |format: u32, stride: u32, flags: u32| {
            let mut words = [0; 10];
            words[0] = format;
            words[1] = 1;
            words[5] = stride;
            words[8] = flags;
            Some(words)
        };
        assert!(typed_buffer(view(42, 0, 0)));
        assert!(!typed_buffer(view(0, 0, 0)));
        assert!(!typed_buffer(view(0, 16, 0)));
        assert!(!typed_buffer(view(39, 0, 1)));
        assert!(!typed_buffer(None));
    }

    /// On every card a sampler record in a slot of a view heap shows the
    /// null view, as D3D12 makes no sampler there; in a sampler heap it is
    /// made, and a view's record is never taken for one.
    #[test]
    fn samplers_in_view_heaps_show_the_null_view() {
        let views = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        let samplers = D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER;
        let pc = TitleView::PcSampler([0; 13]);
        let console = TitleView::ConsoleSampler([0; 27]);
        if std::env::var_os("RAVANA_NULL_SAMPLER_VIEWS").is_none() {
            assert!(sampler_in_views(views, &pc));
            assert!(sampler_in_views(views, &console));
        }
        assert!(!sampler_in_views(samplers, &pc));
        assert!(!sampler_in_views(samplers, &console));
        let constant = TitleView::Constant {
            address: 0x1_0000,
            size: 256,
        };
        assert!(!sampler_in_views(views, &constant));
    }

    /// A slot found stale or away is made null only while its built key is
    /// still the one it had then: one made since from another record keeps
    /// its key, and the one found lets it go.
    #[test]
    fn nulls_only_the_record_found() {
        let Some(host) = crate::host::host() else {
            return;
        };
        let Some(pc) = make_heap(host, VIEWS, 4) else {
            return;
        };
        pc.built[1].store(7, Ordering::Release);
        null_slot(host, &pc, 1, None, 9);
        assert_eq!(pc.built_key(1), 7);
        null_slot(host, &pc, 1, None, 7);
        assert_eq!(pc.built_key(1), 0);
    }

    /// Slots fall in 512 shards by their number past the last whole 512, so
    /// a thread making a slot waits on none of the gates of the 511 after it,
    /// where slots 64 apart shared one; slots 512 apart share one.
    #[test]
    fn neighbours_wait_on_other_gates() {
        let shards: std::collections::HashSet<usize> = (0..512).map(shard).collect();
        assert_eq!(shards.len(), 512);
        assert_ne!(shard(3), shard(3 + 64));
        assert_eq!(shard(3), shard(3 + 512));
        assert_eq!(shard(u32::MAX), 511);
    }

    /// On the card: the copy of a texture the card writes in `R32_UINT`,
    /// made while casts are on and the card casts formats, is castable to
    /// `R9G9B9E5`; the view of an `R9G9B9E5` texture placed at its address is
    /// a view of that copy, and a bind of the placed view reads the copy
    /// with no alias fill recorded. With casts off the placed view shows a
    /// copy of its own, which a bind fills from the writer.
    #[test]
    fn placed_views_of_castable_writers_read_the_writer() {
        use crate::list::host::HostList;
        use crate::resource::alias::{cast_writer, fills_made};
        use crate::resource::copies::{Ask, copy_of};
        let _turn = crate::tests::host::CARD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        ravana_sys::probe::install();
        let Some(host) = crate::host::host() else {
            return;
        };
        let Some(staging) = staging_slot(host.device(), D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
        else {
            return;
        };
        for (address, casts) in [(0x7734_0000_0000_u64, true), (0x7735_0000_0000, false)] {
            let casts = casts && crate::resource::casts::supported(host);
            crate::resource::casts::TESTED.set(Some(casts));
            let writer = object_at(
                address,
                &ResourceDescription {
                    dimension: 3,
                    width: 64,
                    height: 64,
                    depth_or_array: 1,
                    mips: 1,
                    format: 42,
                    samples: 1,
                    flags: 0x4,
                    ..ResourceDescription::default()
                },
            );
            let Some((written, _)) = (unsafe { copy_of(writer.expose_provenance(), Ask::Make) })
            else {
                crate::resource::casts::TESTED.set(None);
                return;
            };
            written.mark_written();
            let mut resource = [0_u32; 14];
            resource[..10].copy_from_slice(&[3, 0, 0, 0, 64, 0, 64, 1 | 1 << 16, 67, 1]);
            let placed = crate::resource::placed::placed_texture(address, &resource).unwrap();
            let mut view = [0_u32; 16];
            view[..10].copy_from_slice(&[67, 4, 0x1688, 0, 0, 1, 0, 0, 0, 0]);
            view[10] = u32::try_from(address & 0xFFFF_FFFF).unwrap();
            view[11] = u32::try_from(address >> 32).unwrap();
            let title = TitleView::Placed {
                unordered: false,
                resource,
                view,
            };
            let made = make_view(host, staging, &title, true);
            let shown = match made.and_then(|made| made.held) {
                Some(Held::Texture(copy)) => Some(copy),
                _ => None,
            };
            let before = fills_made();
            let mut list = HostList::fresh(host).unwrap();
            let _ = super::read_placed(host, &mut list, &resource, &view, None);
            let filled = fills_made() - before;
            list.recycle();
            crate::resource::casts::TESTED.set(None);
            let cast = unsafe { cast_writer(placed, address) };
            assert_eq!(written.casts_to(67), casts, "castable as casts are {casts}");
            assert_eq!(cast, casts.then_some(writer.expose_provenance()));
            let shown = shown.expect("the placed view was not made");
            assert_eq!(std::sync::Arc::ptr_eq(&shown, &written), casts);
            assert_eq!(filled, u64::from(!casts), "fills as casts are {casts}");
            drop((written, shown));
            assert_eq!(
                unsafe { crate::object::release::<crate::resource::objects::Resource>(writer) },
                0
            );
        }
    }

    /// The test program reading each texel of a 64 by 64 texture through
    /// the view at t0 as three floats, stored as their bits into u0, three
    /// words a texel, row by row.
    const READ_THREE: &str = r#"
#define SIGNATURE "DescriptorTable(SRV(t0), UAV(u0))"
Texture2D<float3> shown : register(t0);
RWBuffer<uint> read : register(u0);
[RootSignature(SIGNATURE)]
[numthreads(8, 8, 1)]
void main(uint3 at : SV_DispatchThreadID) {
    float3 texel = shown.Load(int3(at.xy, 0));
    uint first = (at.y * 64 + at.x) * 3;
    read[first] = asuint(texel.x);
    read[first + 1] = asuint(texel.y);
    read[first + 2] = asuint(texel.z);
}
"#;

    /// The word of texel `index` of the cast test, in the shared-exponent
    /// layout: three 9-bit mantissas over exponents 11 to 18.
    fn packed(index: u32) -> u32 {
        (index % 512)
            | ((index * 7 % 512) << 9)
            | ((index * 13 % 512) << 18)
            | ((11 + index % 8) << 27)
    }

    /// The three floats a shared-exponent `word` holds: each 9-bit
    /// mantissa times two to its 5-bit exponent less 24.
    fn shared_exponent(word: u32) -> [u32; 3] {
        let scale = 2_f32.powi(i32::try_from(word >> 27).unwrap_or(0) - 24);
        [word & 0x1FF, (word >> 9) & 0x1FF, (word >> 18) & 0x1FF]
            .map(|mantissa| (f32::from(u16::try_from(mantissa).unwrap_or(0)) * scale).to_bits())
    }

    /// Records on `list` the copy of `words`, 64 rows of 64, into level 0 of
    /// `texture`, an `R32_UINT` texture the list holds in copy-dest, from the
    /// upload buffer it returns, which the list keeps until it has run.
    fn upload_words(
        host: &crate::host::Host,
        list: &crate::list::host::HostList,
        texture: &ID3D12Resource,
        words: &[u32],
    ) -> crate::memory::factory::Buffer {
        use windows::Win32::Graphics::Direct3D12::{
            D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_SUBRESOURCE_FOOTPRINT,
            D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
            D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        };
        use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

        use crate::memory::factory::{Kind, make};
        let staging = make(host, Kind::Upload, 256 * 64).unwrap();
        unsafe {
            std::ptr::copy_nonoverlapping(
                words.as_ptr(),
                std::ptr::with_exposed_provenance_mut(staging.cpu),
                words.len(),
            );
        }
        let level = D3D12_TEXTURE_COPY_LOCATION {
            pResource: ManuallyDrop::new(Some(texture.clone())),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: 0,
            },
        };
        let rows = D3D12_TEXTURE_COPY_LOCATION {
            pResource: ManuallyDrop::new(Some(staging.resource.clone())),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: 0,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                        Format: DXGI_FORMAT(42),
                        Width: 64,
                        Height: 64,
                        Depth: 1,
                        RowPitch: 256,
                    },
                },
            },
        };
        unsafe {
            list.list()
                .CopyTextureRegion(&raw const level, 0, 0, 0, &raw const rows, None);
        }
        drop(ManuallyDrop::into_inner(level.pResource));
        drop(ManuallyDrop::into_inner(rows.pResource));
        staging
    }

    /// The [`READ_THREE`] program's root signature and pipeline on `host`.
    fn read_three(
        host: &crate::host::Host,
    ) -> (
        windows::Win32::Graphics::Direct3D12::ID3D12RootSignature,
        windows::Win32::Graphics::Direct3D12::ID3D12PipelineState,
    ) {
        use windows::Win32::Graphics::Direct3D12::{
            D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_SHADER_BYTECODE, ID3D12PipelineState,
            ID3D12RootSignature,
        };
        let device = host.device();
        let code = ravana_d3d::compile_hlsl(READ_THREE, "main", "cs_5_1").unwrap();
        let root: ID3D12RootSignature = unsafe { device.CreateRootSignature(0, &code) }.unwrap();
        let mut description = D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: ManuallyDrop::new(Some(root.clone())),
            CS: D3D12_SHADER_BYTECODE {
                pShaderBytecode: code.as_ptr().cast(),
                BytecodeLength: code.len(),
            },
            ..Default::default()
        };
        let made: windows::core::Result<ID3D12PipelineState> =
            unsafe { device.CreateComputePipelineState(&raw const description) };
        drop(ManuallyDrop::into_inner(std::mem::take(
            &mut description.pRootSignature,
        )));
        (root, made.unwrap())
    }

    /// A heap shaders see on `host` of two slots: the first left for the
    /// view a test makes, the second an unordered view of `out` as 64 by 64
    /// by 3 words.
    fn read_heap(
        host: &crate::host::Host,
        out: &ID3D12Resource,
    ) -> windows::Win32::Graphics::Direct3D12::ID3D12DescriptorHeap {
        use windows::Win32::Graphics::Direct3D12::{
            D3D12_BUFFER_UAV, D3D12_DESCRIPTOR_HEAP_DESC,
            D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE, D3D12_UAV_DIMENSION_BUFFER,
            D3D12_UNORDERED_ACCESS_VIEW_DESC, D3D12_UNORDERED_ACCESS_VIEW_DESC_0,
            ID3D12DescriptorHeap,
        };
        use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
        let device = host.device();
        let visible = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            NumDescriptors: 2,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
            NodeMask: 0,
        };
        let heap: ID3D12DescriptorHeap =
            unsafe { device.CreateDescriptorHeap(&raw const visible) }.unwrap();
        let first = unsafe { heap.GetCPUDescriptorHandleForHeapStart() };
        let step = unsafe {
            device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
        };
        let second = D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: first.ptr + usize::try_from(step).unwrap(),
        };
        let stored = D3D12_UNORDERED_ACCESS_VIEW_DESC {
            Format: DXGI_FORMAT(42),
            ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                Buffer: D3D12_BUFFER_UAV {
                    NumElements: 64 * 64 * 3,
                    ..Default::default()
                },
            },
        };
        unsafe {
            device.CreateUnorderedAccessView(out, None, Some(&raw const stored), second);
        }
        heap
    }

    /// Closes `list` and runs it alone on `host`, the card done with it
    /// when this returns.
    fn run_alone(host: &crate::host::Host, mut list: crate::list::host::HostList) {
        use crate::list::handoff::{Run, Side};
        assert!(list.close().is_ok());
        let run = Run {
            sides: vec![Side {
                host: list,
                uploads: Vec::new(),
            }],
            order: vec![0],
        };
        run.run(host);
    }

    /// On the card with casts: a compute program reading the view of an
    /// `R9G9B9E5` texture placed at the address of a texture the card writes
    /// in `R32_UINT`, made as a bind of the title's view makes it, reads the
    /// writer's words as their shared-exponent floats exactly, every texel,
    /// and the bind records no alias fill.
    #[test]
    fn cast_views_read_the_writers_texels_exactly() {
        use crate::list::host::HostList;
        use crate::memory::factory::{Kind, make};
        use crate::resource::alias::fills_made;
        use crate::resource::copies::{Ask, copy_of, transition};
        let _turn = crate::tests::host::CARD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        ravana_sys::probe::install();
        let Some(host) = crate::host::host() else {
            return;
        };
        if !crate::resource::casts::supported(host) {
            return;
        }
        crate::resource::casts::TESTED.set(Some(true));
        let address = 0x7738_0000_0000_u64;
        let writer = object_at(
            address,
            &ResourceDescription {
                dimension: 3,
                width: 64,
                height: 64,
                depth_or_array: 1,
                mips: 1,
                format: 42,
                samples: 1,
                flags: 0x4,
                ..ResourceDescription::default()
            },
        );
        let (written, _) = unsafe { copy_of(writer.expose_provenance(), Ask::Make) }.unwrap();
        crate::resource::casts::TESTED.set(None);
        assert!(written.casts_to(67));
        let words: Vec<u32> = (0..64 * 64).map(packed).collect();
        let mut list = HostList::fresh(host).unwrap();
        list.want(&written, 0x400);
        let staging = upload_words(host, &list, written.texture(), &words);
        written.mark_written();
        let mut resource = [0_u32; 14];
        resource[..10].copy_from_slice(&[3, 0, 0, 0, 64, 0, 64, 1 | 1 << 16, 67, 1]);
        let mut view = [0_u32; 16];
        view[..10].copy_from_slice(&[67, 4, 0x1688, 0, 0, 1, 0, 0, 0, 0]);
        view[10] = u32::try_from(address & 0xFFFF_FFFF).unwrap();
        view[11] = u32::try_from(address >> 32).unwrap();
        let before = fills_made();
        let _ = super::read_placed(host, &mut list, &resource, &view, None);
        assert_eq!(fills_made(), before, "a cast view's bind records no fill");
        let bytes = 64 * 64 * 12;
        let out = make(host, Kind::Unordered, bytes).unwrap();
        let back = make(host, Kind::ReadBack, bytes).unwrap();
        let heap = read_heap(host, &out.resource);
        let title = TitleView::Placed {
            unordered: false,
            resource,
            view,
        };
        let first = unsafe { heap.GetCPUDescriptorHandleForHeapStart() };
        let held = make_view(host, first, &title, true).and_then(|made| made.held);
        assert!(
            matches!(&held, Some(Held::Texture(copy)) if std::sync::Arc::ptr_eq(copy, &written))
        );
        let (root, pipeline) = read_three(host);
        let commands = list.list().clone();
        let table = unsafe { heap.GetGPUDescriptorHandleForHeapStart() };
        unsafe { commands.SetDescriptorHeaps(&[Some(heap.clone())]) };
        unsafe { commands.SetComputeRootSignature(&root) };
        unsafe { commands.SetPipelineState(&pipeline) };
        unsafe { commands.SetComputeRootDescriptorTable(0, table) };
        unsafe { commands.Dispatch(8, 8, 1) };
        transition(&commands, &out.resource, 0x8, 0x800);
        unsafe { commands.CopyBufferRegion(&back.resource, 0, &out.resource, 0, bytes) };
        list.hold(staging);
        run_alone(host, list);
        let read = std::ptr::with_exposed_provenance::<u32>(back.cpu);
        let landed = unsafe { std::slice::from_raw_parts(read, 64 * 64 * 3) };
        let expected: Vec<u32> = words
            .iter()
            .flat_map(|&word| shared_exponent(word))
            .collect();
        assert_eq!(landed, &expected[..]);
        drop((held, written, heap, pipeline, root, out));
        assert_eq!(
            unsafe { crate::object::release::<crate::resource::objects::Resource>(writer) },
            0
        );
    }

    /// A title object of `description` at `address`.
    fn object_at(address: u64, description: &ResourceDescription) -> *mut std::ffi::c_void {
        let mut out = std::ptr::null_mut();
        let made = unsafe {
            create_at(
                std::ptr::null_mut(),
                address,
                &raw const *description,
                0,
                std::ptr::null(),
                &ID3D12Resource::IID,
                &raw mut out,
            )
        };
        assert_eq!(made, S_OK);
        out
    }

    /// Makes the view at `at` on `host` the null of a 2D texture.
    fn blank(host: &crate::host::Host, at: D3D12_CPU_DESCRIPTOR_HANDLE) {
        let null = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture2D: D3D12_TEX2D_SRV {
                    MipLevels: 1,
                    ..Default::default()
                },
            },
        };
        unsafe {
            host.device()
                .CreateShaderResourceView(None, Some(&raw const null), at);
        }
    }

    /// The bytes of the view at `at`, on the processor.
    fn bytes(at: D3D12_CPU_DESCRIPTOR_HANDLE) -> [u8; 32] {
        unsafe { std::ptr::with_exposed_provenance::<[u8; 32]>(at.ptr).read_unaligned() }
    }

    /// On the card: a buffer's and a texture's views kept per record are
    /// the views made from their records, byte for byte, the kept one
    /// given at the second asking with what it shows; a record let go, or
    /// a view of a texture's copy that gives way, is made again, and so is
    /// a view of a copy taken out of its texture's slot. The keys are of a
    /// generation no record of the suite reaches, so the records other
    /// tests let go meanwhile take none of them.
    #[test]
    fn kept_views_are_the_views_made() {
        let _turn = crate::tests::host::CARD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        ravana_sys::probe::install();
        let Some(host) = crate::host::host() else {
            return;
        };
        let Some(staging) = staging_slot(host.device(), D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
        else {
            return;
        };
        crate::descriptor::kept::TESTED.set(true);
        let memory = vec![0_u8; 4 << 16];
        let start = (memory.as_ptr().expose_provenance() as u64).next_multiple_of(1 << 16);
        let buffer = object_at(
            start,
            &ResourceDescription {
                dimension: 1,
                width: 1 << 16,
                height: 1,
                depth_or_array: 1,
                mips: 1,
                samples: 1,
                layout: 1,
                ..ResourceDescription::default()
            },
        );
        let texture = object_at(
            start + (1 << 16),
            &ResourceDescription {
                dimension: 3,
                width: 64,
                height: 32,
                depth_or_array: 1,
                mips: 1,
                format: 28,
                samples: 1,
                ..ResourceDescription::default()
            },
        );
        let raw = [39, 1, 0x1688, 0, 0, 0, (1 << 16) / 4, 0, 1, 0];
        let views = [
            TitleView::Resource {
                resource: buffer.expose_provenance(),
                description: Some(raw),
            },
            TitleView::Resource {
                resource: texture.expose_provenance(),
                description: None,
            },
        ];
        let first = (0x7E57_u64 << 32) | 0x5101;
        for (key, view) in (first..).zip(views) {
            let direct = make_view(host, staging, &view, true);
            assert!(direct.is_some(), "{view:?} is not made");
            let expected = bytes(staging);
            let maker = |at| make_view(host, at, &view, true);
            blank(host, staging);
            let first = crate::descriptor::kept::make(host, staging, key, maker);
            assert_eq!(bytes(staging), expected);
            blank(host, staging);
            let second = crate::descriptor::kept::make(host, staging, key, |_| None);
            assert_eq!(bytes(staging), expected, "{view:?} kept differs");
            assert_eq!(
                first.as_ref().map(|shows| shows.held.is_some()),
                second.as_ref().map(|shows| shows.held.is_some())
            );
            if let Some(Held::Texture(copy)) = second.as_ref().and_then(|shows| shows.held.as_ref())
            {
                copy.take_out();
                let past = crate::descriptor::kept::make(host, staging, key, |_| None);
                assert!(past.is_none(), "{view:?} kept past its copy's taking out");
                continue;
            }
            crate::descriptor::kept::forget(key);
            assert!(crate::descriptor::kept::make(host, staging, key, |_| None).is_none());
        }
        crate::descriptor::kept::TESTED.set(false);
        assert_eq!(
            unsafe { crate::object::release::<crate::resource::objects::Resource>(buffer) },
            0
        );
        assert_eq!(
            unsafe { crate::object::release::<crate::resource::objects::Resource>(texture) },
            0
        );
        drop(memory);
    }
}
