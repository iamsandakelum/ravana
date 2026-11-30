//! Clears of unordered-access views. A texture view's T# names its group
//! of PC views: the clear takes the group's view in the shader-visible
//! heap and the same view made again in a CPU heap of Ravana's, as the PC
//! wants both. A buffer view's V# names title memory: the clear takes a
//! view of the arena buffer holding it, made in slots of each heap used in
//! turn.

use std::ffi::c_void;
use std::ops::Range;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BUFFER_UAV, D3D12_BUFFER_UAV_FLAG_NONE, D3D12_BUFFER_UAV_FLAG_RAW,
    D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
    D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, D3D12_GPU_DESCRIPTOR_HANDLE,
    D3D12_UAV_DIMENSION_BUFFER, D3D12_UNORDERED_ACCESS_VIEW_DESC,
    D3D12_UNORDERED_ACCESS_VIEW_DESC_0, ID3D12DescriptorHeap, ID3D12Device, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_R32_TYPELESS};

use super::Recorder;
use super::draw::{COMPUTE, GRAPHICS, read_all};
use crate::pool::Kind;

/// Slots of the CPU heap clears make their views in.
const CPU_SLOTS: u32 = 1024;

/// Shader-visible slots buffer clears make their views in: enough that
/// the GPU has long finished with a slot before it comes round again.
const BUFFER_SLOTS: u32 = 4096;

/// The most rectangles a clear takes.
const MOST_RECTANGLES: usize = 1024;

/// Clears recorded, and those dropped, since the last count.
static CLEARS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// What a clear writes: four unsigned integers, or four floats.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Values {
    /// `ClearUnorderedAccessViewUint`'s.
    Uint([u32; 4]),
    /// `ClearUnorderedAccessViewFloat`'s.
    Float([f32; 4]),
}

/// A view to clear: its shader-visible handle, its description and the PC
/// resource it views.
type Cleared = (
    D3D12_GPU_DESCRIPTOR_HANDLE,
    D3D12_UNORDERED_ACCESS_VIEW_DESC,
    ID3D12Resource,
);

/// The CPU heap clears make their views in, its slots used in turn.
#[derive(Debug)]
struct CpuViews {
    /// The device.
    device: ID3D12Device,
    /// The heap, held so its handles stay valid.
    _heap: ID3D12DescriptorHeap,
    /// Its first slot.
    start: usize,
    /// Bytes between slots.
    stride: usize,
    /// The next slot.
    next: AtomicU32,
}

impl CpuViews {
    /// Makes the unordered-access view `desc` of `resource` in the next
    /// slot; its handle.
    fn make(
        &self,
        resource: &ID3D12Resource,
        desc: &D3D12_UNORDERED_ACCESS_VIEW_DESC,
    ) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        let slot = self.next.fetch_add(1, Ordering::Relaxed) % CPU_SLOTS;
        let handle = D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: self.start + usize::try_from(slot).unwrap_or(0) * self.stride,
        };
        unsafe {
            self.device.CreateUnorderedAccessView(
                resource,
                None,
                Some(std::ptr::from_ref(desc)),
                handle,
            );
        }
        handle
    }
}

/// The CPU heap clears make their views in, made the first time.
fn cpu_views() -> Option<&'static CpuViews> {
    static VIEWS: OnceLock<Option<CpuViews>> = OnceLock::new();
    VIEWS
        .get_or_init(|| {
            let device = crate::host::host()?.device().clone();
            let desc = D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                NumDescriptors: CPU_SLOTS,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
                NodeMask: 0,
            };
            let heap: ID3D12DescriptorHeap =
                unsafe { device.CreateDescriptorHeap(&raw const desc) }.ok()?;
            let stride = unsafe {
                device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
            };
            Some(CpuViews {
                start: unsafe { heap.GetCPUDescriptorHandleForHeapStart() }.ptr,
                stride: usize::try_from(stride).ok()?,
                device,
                _heap: heap,
                next: AtomicU32::new(0),
            })
        })
        .as_ref()
}

/// The next of the shader-visible slots buffer clears use, reserved the
/// first time.
fn buffer_slot() -> Option<u32> {
    static SLOTS: OnceLock<Option<Range<u32>>> = OnceLock::new();
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let slots = SLOTS
        .get_or_init(|| crate::views::reserve(BUFFER_SLOTS))
        .as_ref()?;
    Some(slots.start + NEXT.fetch_add(1, Ordering::Relaxed) % BUFFER_SLOTS)
}

/// The view to clear behind the writable texture view group `group` of
/// console texture `resource`.
///
/// # Safety
///
/// `resource` is null or a resource of Ravana's.
unsafe fn texture_view(resource: *mut c_void, group: u32) -> Option<Cleared> {
    let host = unsafe { crate::resource::host_texture(resource) }?;
    let key = host.group_key(group)?;
    let gpu = crate::title::title().views()?.gpu_handle(group)?;
    let desc = crate::group::unordered_access_desc(crate::group::unordered_access_view(
        &key.shape, key.format,
    ));
    Some((gpu, desc, host.written_resource().clone()))
}

/// The view to clear behind buffer V# `words`: its elements typed when
/// the V# is typed and they lie on whole elements of the arena buffer,
/// else its dwords raw, made in a shader-visible slot of its own.
fn buffer_view(words: [u32; 4]) -> Option<Cleared> {
    let (base, bytes, typed) = crate::view::extent(words)?;
    let resolved = crate::title::title().resolve_opened(base, bytes)?;
    let (format, element, flags) = match typed {
        Some((format, element)) if resolved.offset % u64::from(element) == 0 => (
            DXGI_FORMAT(format.cast_signed()),
            element,
            D3D12_BUFFER_UAV_FLAG_NONE,
        ),
        _ => (DXGI_FORMAT_R32_TYPELESS, 4, D3D12_BUFFER_UAV_FLAG_RAW),
    };
    let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: format,
        ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_UAV {
                FirstElement: resolved.offset / u64::from(element),
                NumElements: u32::try_from(bytes / u64::from(element)).ok()?,
                StructureByteStride: 0,
                CounterOffsetInBytes: 0,
                Flags: flags,
            },
        },
    };
    let slot = buffer_slot()?;
    let views = crate::title::title().views()?;
    if !views.unordered(slot, Some(resolved.buffer), &desc) {
        return None;
    }
    Some((views.gpu_handle(slot)?, desc, resolved.buffer.clone()))
}

/// Clears recorded and dropped since the last count.
pub(crate) fn counts() -> [u64; 2] {
    CLEARS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed))
}

impl Recorder {
    /// `ClearUnorderedAccessView{Uint,Float}(view, view, resource, values,
    /// count, rectangles)`: the view whose descriptor is at `cpu`, or at
    /// `gpu` without one, cleared to `values`; whether it was.
    ///
    /// # Safety
    ///
    /// `cpu` and `gpu` are 0 or readable 32-byte descriptor slots;
    /// `resource` is null or a resource of Ravana's; `rectangles` is null
    /// or points to `count` rectangles.
    pub(crate) unsafe fn clear_unordered(
        &mut self,
        [gpu, cpu]: [u64; 2],
        resource: *mut c_void,
        values: Values,
        count: u32,
        rectangles: *const RECT,
    ) -> bool {
        let rectangles = unsafe { read_all(rectangles, count, MOST_RECTANGLES) };
        let slot = if cpu == 0 { gpu } else { cpu };
        let cleared = (self.kind != Kind::Copy && slot != 0)
            .then(|| unsafe { (slot as *const [u32; 8]).read_unaligned() })
            .and_then(|words| match crate::group::named(&words) {
                Some((group, true)) => unsafe { texture_view(resource, group) },
                Some((_, false)) => None,
                None => buffer_view([words[0], words[1], words[2], words[3]]),
            })
            .and_then(|view| self.record_clear(view, values, &rectangles));
        CLEARS[usize::from(cleared.is_none())].fetch_add(1, Ordering::Relaxed);
        cleared.is_some()
    }

    /// Records the clear of `view` to `values` within `rectangles`, all of
    /// it for none; raw views take floats as their bits.
    fn record_clear(
        &mut self,
        (gpu, desc, resource): Cleared,
        values: Values,
        rectangles: &[RECT],
    ) -> Option<()> {
        let cpu = cpu_views()?.make(&resource, &desc);
        let point = if self.kind == Kind::Compute {
            COMPUTE
        } else {
            GRAPHICS
        };
        let list = self.ready_list(point).ok()?;
        let raw = desc.Format == DXGI_FORMAT_R32_TYPELESS;
        match values {
            Values::Float(floats) if !raw => unsafe {
                list.ClearUnorderedAccessViewFloat(gpu, cpu, &resource, &floats, rectangles);
            },
            Values::Float(floats) => unsafe {
                let bits = floats.map(f32::to_bits);
                list.ClearUnorderedAccessViewUint(gpu, cpu, &resource, &bits, rectangles);
            },
            Values::Uint(words) => unsafe {
                list.ClearUnorderedAccessViewUint(gpu, cpu, &resource, &words, rectangles);
            },
        }
        Some(())
    }
}
