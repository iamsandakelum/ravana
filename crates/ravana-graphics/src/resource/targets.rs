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
use crate::descriptor::fit::cut;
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

/// Whether a target view refused for its copy's flags or shape was said.
static UNFIT_SAID: AtomicBool = AtomicBool::new(false);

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

/// The shape a target view must fit: the copy's dimension as the host
/// numbers resources, its samples, slices and levels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shape {
    /// 2 for 1D, 3 for 2D, 4 for 3D.
    pub dimension: u32,
    /// Samples a texel.
    pub samples: u32,
    /// Array slices, or a 3D texture's depth.
    pub slices: u32,
    /// Mip levels.
    pub levels: u32,
}

impl Shape {
    /// The shape of `texture`.
    pub fn of(texture: &ID3D12Resource) -> Self {
        let description = unsafe { texture.GetDesc() };
        Self {
            dimension: description.Dimension.0.cast_unsigned(),
            samples: description.SampleDesc.Count,
            slices: u32::from(description.DepthOrArraySize),
            levels: u32::from(description.MipLevels),
        }
    }
}

/// The kinds of target view, as both rings' views number them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A 1D texture.
    Line,
    /// A 1D array.
    Lines,
    /// A 2D texture.
    Plane,
    /// A 2D array.
    Planes,
    /// A multisampled 2D texture.
    Sampled,
    /// A multisampled 2D array.
    SampledArray,
    /// A 3D texture, for colour views alone.
    Volume,
}

impl Kind {
    /// The kind a colour view's dimension `number` names, or a depth
    /// view's for `depth`.
    const fn of(number: u32, depth: bool) -> Option<Self> {
        Some(match (number, depth) {
            (2, false) | (1, true) => Self::Line,
            (3, false) | (2, true) => Self::Lines,
            (4, false) | (3, true) => Self::Plane,
            (5, false) | (4, true) => Self::Planes,
            (6, false) | (5, true) => Self::Sampled,
            (7, false) | (6, true) => Self::SampledArray,
            (8, false) => Self::Volume,
            _ => return None,
        })
    }

    /// The kind's dimension number in a colour view, or a depth view
    /// for `depth`.
    const fn number(self, depth: bool) -> u32 {
        let colour = match self {
            Self::Line => 2,
            Self::Lines => 3,
            Self::Plane => 4,
            Self::Planes => 5,
            Self::Sampled => 6,
            Self::SampledArray => 7,
            Self::Volume => 8,
        };
        if depth { colour - 1 } else { colour }
    }

    /// The host's dimension of the resources the kind views.
    const fn resource(self) -> u32 {
        match self {
            Self::Line | Self::Lines => 2,
            Self::Volume => 4,
            Self::Plane | Self::Planes | Self::Sampled | Self::SampledArray => 3,
        }
    }

    /// Whether the kind views multisampled textures.
    const fn sampled(self) -> bool {
        matches!(self, Self::Sampled | Self::SampledArray)
    }
}

/// The target view `words` made to fit a copy of `shape`, spec 05 3.9 at
/// its plainest, as the host refuses a view that does not and removes the
/// device for it: none where its kind is not of the copy's dimension and
/// samples, or its level or first slice is past the copy's; a single view
/// of an array taken as the array's first slice, slices cut to those
/// there are, a colour view's plane the first, and a depth view's
/// read-only stencil dropped for a format without stencil.
pub fn fit(words: [u32; 6], shape: Shape, depth: bool) -> Option<[u32; 6]> {
    let mut words = words;
    let mut kind = Kind::of(words[1], depth)?;
    if kind.resource() != shape.dimension || kind.sampled() != (shape.samples > 1) {
        return None;
    }
    let at = if depth { 3 } else { 2 };
    if shape.slices > 1 && kind == Kind::Plane {
        kind = Kind::Planes;
        words[at + 1] = 0;
        words[at + 2] = 1;
        if !depth {
            words[at + 3] = 0;
        }
    } else if shape.slices > 1 && kind == Kind::Sampled {
        kind = Kind::SampledArray;
        words[at] = 0;
        words[at + 1] = 1;
    }
    if !kind.sampled() && words[at] >= shape.levels.max(1) {
        return None;
    }
    match kind {
        Kind::Lines | Kind::Planes => {
            words[at + 2] = cut(words[at + 1], words[at + 2], shape.slices)?;
        }
        Kind::SampledArray => words[at + 1] = cut(words[at], words[at + 1], shape.slices)?,
        Kind::Volume => {
            let deep = shape.slices.checked_shr(words[at]).unwrap_or(0).max(1);
            words[at + 2] = cut(words[at + 1], words[at + 2], deep)?;
        }
        Kind::Line | Kind::Plane | Kind::Sampled => {}
    }
    match kind {
        Kind::Plane if !depth => words[at + 1] = 0,
        Kind::Planes if !depth => words[at + 3] = 0,
        _ => {}
    }
    if depth {
        words[2] &= if matches!(words[0], 20 | 45) { 3 } else { 1 };
    }
    words[1] = kind.number(depth);
    Some(words)
}

/// A target view of the whole of a copy of `shape` in `format`: its first
/// level and every slice, of the kind its shape takes; none for a depth
/// view of a 3D copy.
pub fn whole(format: u32, shape: Shape, depth: bool) -> Option<[u32; 6]> {
    let kind = match (shape.dimension, shape.samples > 1, shape.slices > 1) {
        (2, false, false) => Kind::Line,
        (2, false, true) => Kind::Lines,
        (3, false, false) => Kind::Plane,
        (3, false, true) => Kind::Planes,
        (3, true, false) => Kind::Sampled,
        (3, true, true) => Kind::SampledArray,
        (4, false, _) if !depth => Kind::Volume,
        _ => return None,
    };
    let mut words = [format, kind.number(depth), 0, 0, 0, 0];
    let at = if depth { 3 } else { 2 };
    match kind {
        Kind::Lines | Kind::Planes => words[at + 2] = shape.slices,
        Kind::SampledArray => words[at + 1] = shape.slices,
        Kind::Volume => words[at + 2] = u32::MAX,
        Kind::Line | Kind::Plane | Kind::Sampled => {}
    }
    Some(words)
}

/// A render target view of the whole first level of `copy`, made in the
/// render-target ring of `host`'s device for a clear of Ravana's own: of
/// the copy's format, or for a typeless copy of the first typed format of
/// its family. None where the copy is no render target or no view of its
/// shape can be made.
pub(crate) fn whole_view(host: &Host, copy: &PcTexture) -> Option<D3D12_CPU_DESCRIPTOR_HANDLE> {
    if copy.flags() & copies::RENDER_TARGET == 0 {
        return None;
    }
    let own = copy.format();
    let format = if typeless(own) {
        (own + 1..own + 8).find(|&format| family(format) == family(own) && !typeless(format))?
    } else {
        own
    };
    let words = whole(format, Shape::of(copy.texture()), false)?;
    let rings = rings(host)?;
    let view: D3D12_RENDER_TARGET_VIEW_DESC = unsafe { std::mem::transmute(words) };
    let at = rings[0].take();
    unsafe {
        host.device()
            .CreateRenderTargetView(copy.texture(), Some(&raw const view), at);
    };
    Some(at)
}

/// A render-target or depth view, by the record's tag, of the title
/// texture the target `record` names, on its copy (made now), with the
/// title's description fitted to the copy and its format the PC's, or a
/// view of the whole copy in the title texture's format when the title
/// gave none; for a resource with no copy, a null view of the description
/// when it names a format and a dimension. None for anything else, a
/// format no view of the copy takes, a copy made without targets of the
/// kind, or a description that cannot fit it (each said once), or rings
/// the card refused.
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
    if let Some(copy) = &copy {
        let kind = if depth {
            copies::DEPTH_STENCIL
        } else {
            copies::RENDER_TARGET
        };
        let shape = Shape::of(copy.texture());
        let fitted = if copy.flags() & kind == 0 {
            None
        } else if described {
            fit(words, shape, depth)
        } else {
            whole(format, shape, depth)
        };
        let Some(fitted) = fitted else {
            if !UNFIT_SAID.swap(true, Ordering::Relaxed) {
                tracing::warn!(target: "d3d12", dimension = words[1], flags = copy.flags(), ?shape, depth, "a target view that does not fit its copy is left out");
            }
            return None;
        };
        words = fitted;
    }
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
