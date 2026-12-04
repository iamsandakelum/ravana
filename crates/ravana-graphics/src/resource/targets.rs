//! Render-target and depth views of the title textures' copies, spec 05
//! 3.9 with spec 03's rings: a view is made in the next slot of a ring of
//! 1,024 descriptors in a heap the card does not see, and lives until the
//! command naming it is recorded, as a list reads target views when they
//! are bound or cleared.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_DEPTH_STENCIL_VIEW_DESC, D3D12_DESCRIPTOR_HEAP_DESC,
    D3D12_DESCRIPTOR_HEAP_FLAG_NONE, D3D12_DESCRIPTOR_HEAP_TYPE, D3D12_DESCRIPTOR_HEAP_TYPE_DSV,
    D3D12_DESCRIPTOR_HEAP_TYPE_RTV, D3D12_RENDER_TARGET_VIEW_DESC, ID3D12DescriptorHeap,
    ID3D12Resource,
};

use super::copies::{self, Ask, PcTexture};
use super::formats::{family, pc_format, typeless};
use super::objects::description_at;
use crate::descriptor::pc::view_format;
use crate::descriptor::record::DEPTH_TAG;
use crate::descriptor::write::TargetRecord;
use crate::host::Host;

/// Descriptors in each ring.
pub const RING: u32 = 1024;

/// The render-target state.
pub const RENDER_TARGET: u32 = 0x4;

/// The depth-write state.
pub const DEPTH_WRITE: u32 = 0x10;

/// The depth-read state.
pub const DEPTH_READ: u32 = 0x20;

/// A render target's view dimension for a 2D texture.
const TARGET_2D: u32 = 4;

/// A depth view's dimension for a 2D texture.
const DEPTH_2D: u32 = 3;

/// Whether a target view refused for its format was said.
static REFUSED_SAID: AtomicBool = AtomicBool::new(false);

/// A target view made for a list.
#[derive(Debug, Clone)]
pub struct Target {
    /// The copy it shows, which the list keeps while it may name the
    /// view; none for a null view.
    pub copy: Option<Arc<PcTexture>>,
    /// The state the copy is wanted in while the view is bound or
    /// cleared: render target, depth write or depth read.
    pub state: u32,
    /// The view's processor handle in its ring.
    pub at: D3D12_CPU_DESCRIPTOR_HANDLE,
}

/// One ring: its heap, the processor handle of its first slot, the bytes
/// between slots and the counter the next slot is taken by.
#[derive(Debug)]
struct Ring {
    /// The heap, held while its slots are handed out.
    _heap: ID3D12DescriptorHeap,
    /// The first slot's processor handle.
    start: usize,
    /// Bytes between slots.
    step: u32,
    /// Slots taken so far.
    next: AtomicU32,
}

unsafe impl Send for Ring {}

unsafe impl Sync for Ring {}

impl Ring {
    /// A ring of `kind` on `host`'s device; none when the card refuses it.
    fn make(host: &Host, kind: D3D12_DESCRIPTOR_HEAP_TYPE) -> Option<Self> {
        let device = host.device();
        let description = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: kind,
            NumDescriptors: RING,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
            NodeMask: 0,
        };
        let heap =
            unsafe { device.CreateDescriptorHeap::<ID3D12DescriptorHeap>(&raw const description) }
                .ok()?;
        let start = unsafe { heap.GetCPUDescriptorHandleForHeapStart() }.ptr;
        let step = unsafe { device.GetDescriptorHandleIncrementSize(kind) };
        Some(Self {
            _heap: heap,
            start,
            step,
            next: AtomicU32::new(0),
        })
    }

    /// The next slot's processor handle.
    fn take(&self) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        let slot = self.next.fetch_add(1, Ordering::Relaxed) % RING;
        let offset = usize::try_from(u64::from(slot) * u64::from(self.step)).unwrap_or(0);
        D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: self.start + offset,
        }
    }

    /// Whether `at` is one of the ring's slots.
    fn holds(&self, at: D3D12_CPU_DESCRIPTOR_HANDLE) -> bool {
        let length = usize::try_from(u64::from(RING) * u64::from(self.step)).unwrap_or(0);
        at.ptr >= self.start
            && at.ptr < self.start + length
            && (at.ptr - self.start).is_multiple_of(usize::try_from(self.step).unwrap_or(1).max(1))
    }
}

/// The two rings, render targets then depth, made at first use; none
/// when the card refused either.
fn rings(host: &Host) -> Option<&'static [Ring; 2]> {
    static RINGS: OnceLock<Option<[Ring; 2]>> = OnceLock::new();
    RINGS
        .get_or_init(|| {
            Some([
                Ring::make(host, D3D12_DESCRIPTOR_HEAP_TYPE_RTV)?,
                Ring::make(host, D3D12_DESCRIPTOR_HEAP_TYPE_DSV)?,
            ])
        })
        .as_ref()
}

/// Whether `at` is a slot of the render-target ring, or of the depth ring
/// for `depth`.
pub fn in_ring(host: &Host, at: D3D12_CPU_DESCRIPTOR_HANDLE, depth: bool) -> bool {
    rings(host).is_some_and(|rings| rings[usize::from(depth)].holds(at))
}

/// The depth format of `format`'s family, for a depth view of a typeless
/// copy or one read through shaders; another format is its own.
pub const fn depth_format(format: u32) -> u32 {
    match family(format) {
        19 => 20,
        39 => 40,
        44 => 45,
        53 => 55,
        _ => format,
    }
}

/// `format` as a target view takes it: a depth view the depth format of
/// its family; none where it is typeless.
pub const fn viewable(format: u32, depth: bool) -> Option<u32> {
    let format = if depth { depth_format(format) } else { format };
    if typeless(format) { None } else { Some(format) }
}

/// The PC format of a target view of a copy in `copy` for the title's
/// `asked` format: as [`view_format`] gives it, a typed copy keeping its
/// own where `asked` is of another family, as a stand-in's copy does, a
/// depth view asking nothing taking its copy's family, then
/// [`viewable`]; none where a typeless copy is asked for another family
/// or a colour view of one for nothing.
pub fn target_format(copy: u32, asked: u32, depth: bool) -> Option<u32> {
    let asked = if asked == 0 && depth { copy } else { asked };
    let format = match view_format(copy, asked) {
        Some(format) => format,
        None if !typeless(copy) => copy,
        None => return None,
    };
    viewable(format, depth)
}

/// The state a depth view with `flags` of `format` wants: depth read
/// where its read-only flags cover every plane the format has, two for
/// the depth formats with stencil and one for the others; depth write
/// else.
pub const fn depth_state(format: u32, flags: u32) -> u32 {
    let planes = if matches!(format, 20 | 45) { 3 } else { 1 };
    if flags & planes == planes {
        DEPTH_READ
    } else {
        DEPTH_WRITE
    }
}

/// A render-target or depth view, by the record's tag, of the title
/// texture the target `record` names, on its copy (made now), with the
/// title's description and its format the PC's, or a 2D view of the
/// title texture's format when the title gave none; for a resource with
/// no copy, a null view of the description when it names a format and a
/// dimension. None for anything else, a format no view of the copy takes
/// (said once), or rings the card refused.
///
/// # Safety
///
/// `record` was read from a target slot: its resource is 0, a live
/// object, or memory that is no object of Ravana's.
pub unsafe fn target_view(host: &Host, record: &TargetRecord) -> Option<Target> {
    let depth = record.tag == DEPTH_TAG;
    let resource = usize::try_from(record.resource).unwrap_or(0);
    let copy = unsafe { copies::copy_of(resource, Ask::Make) }.map(|(copy, _)| copy);
    let described = record.described != 0;
    let mut words = if described {
        record.words
    } else {
        [0, if depth { DEPTH_2D } else { TARGET_2D }, 0, 0, 0, 0]
    };
    let format = match &copy {
        Some(copy) => {
            let asked = if words[0] != 0 {
                words[0]
            } else {
                unsafe { description_at(resource) }.map_or(0, |title| title.format)
            };
            target_format(copy.format(), asked, depth)
        }
        None if described && words[0] != 0 && words[1] != 0 => viewable(pc_format(words[0]), depth),
        None => return None,
    };
    let Some(format) = format else {
        if !REFUSED_SAID.swap(true, Ordering::Relaxed) {
            tracing::warn!(target: "d3d12", asked = words[0], copy = copy.as_ref().map_or(0, |copy| copy.format()), depth, "a target view of a format its copy cannot show is left out");
        }
        return None;
    };
    words[0] = format;
    let rings = rings(host)?;
    let texture: Option<&ID3D12Resource> = copy.as_ref().map(|copy| copy.texture());
    let device = host.device();
    let (at, state) = if depth {
        let view: D3D12_DEPTH_STENCIL_VIEW_DESC = unsafe { std::mem::transmute(words) };
        let at = rings[1].take();
        unsafe { device.CreateDepthStencilView(texture, Some(&raw const view), at) };
        (at, depth_state(format, words[2]))
    } else {
        let view: D3D12_RENDER_TARGET_VIEW_DESC = unsafe { std::mem::transmute(words) };
        let at = rings[0].take();
        unsafe { device.CreateRenderTargetView(texture, Some(&raw const view), at) };
        (at, RENDER_TARGET)
    };
    Some(Target { copy, state, at })
}
