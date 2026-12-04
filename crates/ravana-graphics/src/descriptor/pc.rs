//! The card side of the title's shader-visible descriptor heaps, spec 05
//! 3.11, 3.12, 3.14 and 3.25 at their plainest: a PC heap made the first
//! time anything asks a title heap for it, the title's slots mirrored one
//! for one and scratch slots after them, every slot null at first. A slot
//! the title writes is made from its record, built in this thread's
//! staging slot and copied in; scratch slots are taken in runs by the
//! lists that bind views of their own and given back once those lists
//! have run.

use std::cell::RefCell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use ravana_core::switches::Number;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BUFFER_SRV, D3D12_BUFFER_SRV_FLAG_RAW, D3D12_COMPARISON_FUNC_NEVER,
    D3D12_CONSTANT_BUFFER_VIEW_DESC, D3D12_CPU_DESCRIPTOR_HANDLE,
    D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING, D3D12_DESCRIPTOR_HEAP_DESC,
    D3D12_DESCRIPTOR_HEAP_FLAG_NONE, D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
    D3D12_DESCRIPTOR_HEAP_TYPE, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
    D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER, D3D12_FILTER_MIN_MAG_MIP_POINT, D3D12_SAMPLER_DESC,
    D3D12_SHADER_RESOURCE_VIEW_DESC, D3D12_SHADER_RESOURCE_VIEW_DESC_0, D3D12_SRV_DIMENSION_BUFFER,
    D3D12_SRV_DIMENSION_TEXTURE2D, D3D12_TEX2D_SRV, D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
    D3D12_UNORDERED_ACCESS_VIEW_DESC, ID3D12DescriptorHeap, ID3D12Device,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R32_TYPELESS,
};

use super::VIEWS;
use super::heap::DescriptorHeap;
use super::record::{self, VIEW_TAG};
use super::sampler::pc_sampler;
use super::view::TitleView;
use super::write::view_at;
use crate::host::Host;
use crate::list::host::HostList;
use crate::resource::copies::{self, Ask};
use crate::resource::formats::{family, pc_format};
use crate::resource::objects::buffer_memory_at;

/// The view limit at or above which a card is not capped.
const UNCAPPED: u32 = 1_000_000;

/// The least scratch a view heap keeps.
const LEAST_SCRATCH: u32 = 262_144;

/// The scratch a capped card's view heap keeps unless asked otherwise.
const CAPPED_SCRATCH: u32 = 393_216;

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

thread_local! {
    /// This thread's staging slots: a processor-only heap of one view
    /// slot, and one of one sampler slot, made at first use.
    static STAGING: RefCell<Option<[ID3D12DescriptorHeap; 2]>> = const { RefCell::new(None) };
}

/// How a PC view heap is laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sizing {
    /// Slots of the PC heap.
    pub slots: u32,
    /// Slots kept for scratch, after the mirrored ones.
    pub scratch: u32,
    /// The title's slots mirrored one for one.
    pub mirrored: u32,
    /// Whether the title's heap was cut to fit.
    pub cut: bool,
}

/// The layout of a PC view heap for a title heap of `count` slots, with
/// the null slot at `null` (none without a card), twins or not, and
/// `asked` scratch slots if `RAVANA_DYNAMIC_SLOTS` gives some: a capped
/// card keeps 393,216 scratch slots unless asked, between 262,144 and half
/// its views, and mirrors what is left below its null slot; an uncapped
/// one keeps what the title leaves up to 2^20, at least 262,144; twins
/// make the heap 2^22 slots.
pub fn view_sizing(count: u32, null: Option<u32>, twins: bool, asked: Option<u32>) -> Sizing {
    let Some(null) = null else {
        let scratch = asked.unwrap_or(UNCAPPED_SCRATCH).max(LEAST_SCRATCH);
        return Sizing {
            slots: count.saturating_add(scratch),
            scratch,
            mirrored: count,
            cut: false,
        };
    };
    let scratch = if null < UNCAPPED {
        let most = (null / 2).max(LEAST_SCRATCH);
        (asked.unwrap_or(CAPPED_SCRATCH).clamp(LEAST_SCRATCH, most) & !1).min(null)
    } else {
        null.saturating_sub(count)
            .min(asked.unwrap_or(UNCAPPED_SCRATCH))
            .max(LEAST_SCRATCH)
    };
    let fits = count.saturating_add(scratch) <= null;
    Sizing {
        slots: if twins { 2 * TWIN_BASE } else { null + 1 },
        scratch,
        mirrored: if fits {
            count
        } else {
            null.saturating_sub(scratch)
        },
        cut: !fits,
    }
}

/// The scratch slots of a PC heap: which are taken, a cursor where the
/// next search starts, the free count and the shortest run refused since
/// slots were last given back.
#[derive(Debug)]
pub(crate) struct Ring {
    /// A flag per scratch slot.
    taken: Vec<bool>,
    /// Where the next search starts.
    cursor: u32,
    /// Free slots.
    free: u32,
    /// The shortest run refused since slots were last given back.
    refused: u32,
}

impl Ring {
    /// A ring of `count` free slots.
    pub(crate) fn new(count: u32) -> Self {
        Self {
            taken: vec![false; usize::try_from(count).unwrap_or(0)],
            cursor: 0,
            free: count,
            refused: u32::MAX,
        }
    }

    /// The first of `count` free slots in a row, the cursor's side first,
    /// never wrapping round the ring's end; none when there is no such
    /// run, which a run at least as long as one refused since the last
    /// give-back is told without a search.
    pub(crate) fn take(&mut self, count: u32) -> Option<u32> {
        let length = u32::try_from(self.taken.len()).ok()?;
        if count == 0 || count > length || count > self.free || count >= self.refused {
            return None;
        }
        let found = self
            .search(self.cursor, length, count)
            .or_else(|| self.search(0, (self.cursor + count - 1).min(length), count));
        let Some(first) = found else {
            self.refused = self.refused.min(count);
            return None;
        };
        for slot in first..first + count {
            if let Some(flag) = self
                .taken
                .get_mut(usize::try_from(slot).unwrap_or(usize::MAX))
            {
                *flag = true;
            }
        }
        self.free -= count;
        self.cursor = (first + count) % length;
        Some(first)
    }

    /// The first run of `count` free slots starting in `[from, to)` and
    /// lying wholly before the ring's end.
    fn search(&self, from: u32, to: u32, count: u32) -> Option<u32> {
        let length = u32::try_from(self.taken.len()).ok()?;
        let mut start = from;
        while start < to && start + count <= length {
            let blocked = (start..start + count)
                .rev()
                .find(|&slot| self.taken[usize::try_from(slot).unwrap_or(0)]);
            match blocked {
                None => return Some(start),
                Some(slot) => start = slot + 1,
            }
        }
        None
    }

    /// Gives back `count` slots from `first`, the ones taken among them
    /// counted free again.
    pub(crate) fn give_back(&mut self, first: u32, count: u32) {
        let end = first.saturating_add(count);
        let mut freed = 0;
        for slot in first..end {
            if let Some(flag) = self
                .taken
                .get_mut(usize::try_from(slot).unwrap_or(usize::MAX))
                && *flag
            {
                *flag = false;
                freed += 1;
            }
        }
        self.free += freed;
        self.refused = u32::MAX;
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
    ring: Mutex<Ring>,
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

    /// Takes `count` scratch slots in a row, spec 05 3.25.1: the first of
    /// them as a slot of the heap, after the mirrored ones; none when no
    /// such run is free, told at counts of refusals that are powers of
    /// two. A list that takes them holds them until it has run.
    pub fn take(&self, count: u32) -> Option<u32> {
        let mut ring = self.ring.lock().unwrap_or_else(PoisonError::into_inner);
        let taken = ring.take(count);
        drop(ring);
        if taken.is_none() {
            static REFUSED: AtomicU64 = AtomicU64::new(0);
            let refused = REFUSED.fetch_add(1, Ordering::Relaxed) + 1;
            if refused.is_power_of_two() {
                tracing::warn!(target: "d3d12", count, refused, "no free scratch descriptor slots: a table is not made");
            }
        }
        taken.map(|first| self.sizing.mirrored + first)
    }

    /// Gives back `count` scratch slots from heap slot `first`, as a list
    /// that took them does once it has run; slots before the scratch are
    /// left alone.
    pub fn give_back(&self, first: u32, count: u32) {
        let Some(within) = first.checked_sub(self.sizing.mirrored) else {
            return;
        };
        self.ring
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .give_back(within, count);
    }
}

/// Scratch slots `RAVANA_DYNAMIC_SLOTS` asks for, when it gives a number.
fn dynamic_slots() -> Option<u32> {
    DYNAMIC_SLOTS
        .get()
        .and_then(|value| u32::try_from(value).ok())
}

/// The PC heap of a title heap of `kind` (views or samplers) and `count`
/// slots on `host`, every slot null, spec 05 3.11.2 and 3.11.3; none,
/// warned of, when the host refuses it. A title view heap larger than the
/// card mirrors is cut, warned of.
pub fn make_heap(host: &Host, kind: u32, count: u32) -> Option<PcHeap> {
    let views = kind == VIEWS;
    let limit = host.views();
    let sizing = if views {
        view_sizing(count, Some(limit.null_slot()), limit.twins, dynamic_slots())
    } else {
        Sizing {
            slots: count.max(1),
            scratch: 0,
            mirrored: count,
            cut: false,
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
    let built = (0..sizing.mirrored).map(|_| AtomicU64::new(0)).collect();
    Some(PcHeap {
        heap,
        kind: host_kind,
        cpu_start,
        gpu_start,
        increment,
        sizing,
        built,
        ring: Mutex::new(Ring::new(sizing.scratch)),
    })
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
/// comparison, one level.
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
        MaxLOD: 0.0,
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
/// shows the null until a draw asks for the slot. A slot past the mirrored
/// ones is left, and one already made from the same record is left as it
/// is.
pub fn rebuild_slot(host: &Host, pc: &PcHeap, heap: &DescriptorHeap, slot: u32, for_draw: bool) {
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
    let device = host.device();
    let Some(staging) = staging_slot(device, pc.kind) else {
        return;
    };
    let view = unsafe { view_at(handle) };
    let made = view
        .as_ref()
        .is_some_and(|view| make_view(host, staging, view, for_draw));
    if !made {
        if pc.kind == D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER {
            plain_sampler(device, staging);
        } else {
            null_texture_view(device, staging);
        }
    }
    unsafe { device.CopyDescriptorsSimple(1, pc.cpu(slot), staging, pc.kind) };
    built.store(if made { key } else { 0 }, Ordering::Release);
}

/// The states shaders read a texture's copy in: pixel and non-pixel
/// shader resource.
pub const SHADER_READ: u32 = 0x40 | 0x80;

/// The unordered-access state.
pub const UNORDERED_ACCESS: u32 = 0x8;

/// Makes the view in slot `slot` of the title heap `heap` readable by the
/// commands of `list`, spec 06 3.6.5 at its plainest: a constant view's
/// range, and the whole buffer behind a buffer view, asked to be brought
/// up to date at submission, and a buffer written through an unordered
/// view declared written by shaders when `stores`; a shader-resource view
/// of a texture asks for the texture's upload and wants its copy in the
/// shader-read states; an unordered view of a texture marks its copy
/// written by the card and wants it in unordered access. Nothing for a
/// slot with no view, or a view of nothing.
pub fn readable(host: &Host, list: &mut HostList, heap: &DescriptorHeap, slot: u32, stores: bool) {
    let Some(handle) = heap.handle(slot) else {
        return;
    };
    match unsafe { view_at(handle) } {
        Some(TitleView::Constant { address, size }) => {
            list.find(host, address, u64::from(size));
        }
        Some(TitleView::Resource { resource, .. }) => unsafe {
            read_resource(host, list, resource, None);
        },
        Some(TitleView::Unordered { resource, .. }) => unsafe {
            read_resource(host, list, resource, Some(stores));
        },
        _ => {}
    }
}

/// Makes the resource object at `resource` readable by the commands of
/// `list` through a shader-resource view, or through an unordered view
/// that stores or not when `unordered` is given, as [`readable`] says.
///
/// # Safety
///
/// `resource` is 0, a live object, or memory that is no object of
/// Ravana's.
unsafe fn read_resource(
    host: &Host,
    list: &mut HostList,
    resource: usize,
    unordered: Option<bool>,
) {
    if let Some((address, width)) = unsafe { buffer_memory_at(resource) } {
        let Some(copy) = crate::memory::table::find(host, address, width) else {
            return;
        };
        list.refresh(&copy, address, width);
        if unordered == Some(true) {
            crate::memory::back::declare(&copy, address, width);
        }
        return;
    }
    if unordered.is_some() {
        if let Some((copy, _)) = unsafe { copies::copy_of(resource, Ask::Make) } {
            copy.mark_written();
            list.want(&copy, UNORDERED_ACCESS);
        }
        return;
    }
    unsafe { copies::ask_upload(list, resource) };
    if let Some((copy, _)) = unsafe { copies::copy_of(resource, Ask::Make) } {
        list.want(&copy, SHADER_READ);
    }
}

/// Makes the PC descriptor of `view` at `at`: whether it was made.
fn make_view(
    host: &Host,
    at: D3D12_CPU_DESCRIPTOR_HANDLE,
    view: &TitleView,
    for_draw: bool,
) -> bool {
    let device = host.device();
    match *view {
        TitleView::Constant { address, size } => constant_view(host, at, address, size),
        TitleView::Resource {
            resource,
            description,
        } => texture_view(device, at, resource, description, for_draw, false),
        TitleView::Unordered {
            resource,
            description,
            ..
        } => texture_view(device, at, resource, description, for_draw, true),
        TitleView::PcSampler(words) => {
            sampler_view(device, at, &words);
            true
        }
        TitleView::ConsoleSampler(words) => {
            sampler_view(device, at, &pc_sampler(&words));
            true
        }
        TitleView::Placed { .. } => false,
    }
}

/// A constant view of `size` bytes at title `address`, spec 05 3.14.2:
/// the copy holding them, its card address a multiple of 256, at most 64
/// KiB rounded up to 256 bytes.
fn constant_view(host: &Host, at: D3D12_CPU_DESCRIPTOR_HANDLE, address: u64, size: u32) -> bool {
    let bytes = size.clamp(1, MOST_CONSTANT).next_multiple_of(256);
    let Some(copy) = crate::memory::table::find(host, address, u64::from(bytes)) else {
        return false;
    };
    let Some(gpu) = copy.gpu_at(address) else {
        return false;
    };
    if !gpu.is_multiple_of(256) {
        return false;
    }
    let description = D3D12_CONSTANT_BUFFER_VIEW_DESC {
        BufferLocation: gpu,
        SizeInBytes: bytes,
    };
    let device = host.device();
    unsafe { device.CreateConstantBufferView(Some(&raw const description), at) };
    true
}

/// A shader or unordered view of the title texture at `resource` with the
/// title's `description` (ten words in the PC's layout) or its own, spec
/// 05 3.14.3 and 3.14.4: through its copy, made only `for_draw`, with the
/// view's format the copy's own where it names that or nothing, its own
/// where the copy is typeless of its family, and refused where of another
/// family; a buffer object's views wait for a later slice.
fn texture_view(
    device: &ID3D12Device,
    at: D3D12_CPU_DESCRIPTOR_HANDLE,
    resource: usize,
    description: Option<[u32; 10]>,
    for_draw: bool,
    unordered: bool,
) -> bool {
    let ask = if for_draw { Ask::Make } else { Ask::Peek };
    let Some((copy, _)) = (unsafe { copies::copy_of(resource, ask) }) else {
        return false;
    };
    let Some(mut words) = description else {
        if unordered {
            unsafe { device.CreateUnorderedAccessView(copy.texture(), None, None, at) };
        } else {
            unsafe { device.CreateShaderResourceView(copy.texture(), None, at) };
        }
        return true;
    };
    let Some(format) = view_format(copy.format(), words[0]) else {
        return false;
    };
    words[0] = format;
    if unordered {
        let view: D3D12_UNORDERED_ACCESS_VIEW_DESC = unsafe { std::mem::transmute(words) };
        let described = Some(&raw const view);
        unsafe { device.CreateUnorderedAccessView(copy.texture(), None, described, at) };
    } else {
        let view: D3D12_SHADER_RESOURCE_VIEW_DESC = unsafe { std::mem::transmute(words) };
        unsafe { device.CreateShaderResourceView(copy.texture(), Some(&raw const view), at) };
    }
    true
}

/// The format a view of a copy in `copy` may use for the title's `asked`
/// format, spec 05 3.14.6 at its plainest: the copy's own for 0 or the
/// copy's own format; `asked` where the copy is the typeless head of its
/// family; the copy's own where it is typed of that family; none for
/// another family.
pub fn view_format(copy: u32, asked: u32) -> Option<u32> {
    let asked = pc_format(asked);
    if asked == 0 || asked == copy {
        return Some(copy);
    }
    if family(asked) != family(copy) {
        return None;
    }
    Some(if family(copy) == copy { asked } else { copy })
}

/// Makes at `at` the sampler of the PC's description `words`.
fn sampler_view(device: &ID3D12Device, at: D3D12_CPU_DESCRIPTOR_HANDLE, words: &[u32; 13]) {
    let description: D3D12_SAMPLER_DESC = unsafe { std::mem::transmute(*words) };
    unsafe { device.CreateSampler(&raw const description, at) };
}
