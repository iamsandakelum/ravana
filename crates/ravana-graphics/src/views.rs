//! The view limit, probed once, before the first program is translated
//! and before any PC view heap is made: the title makes its first
//! pipelines before its view heap, and a program keeps the limit it was
//! translated with. Raw twins where they are wanted and the card makes a
//! shader-visible view heap of 2^22 views, with 2^21 views and the twins
//! from 2^21; else 2^21 views where the card makes a heap of that many;
//! else the 1,000,000 binding tiers 1 and 2 allow, where NVIDIA's cards
//! stop. Translated programs clamp every view index to the last view, the
//! null slot: an index past a heap's end hung one card and removed
//! another's device.

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
    D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, ID3D12DescriptorHeap, ID3D12Device,
};

/// Whether raw twins are wanted.
static RAW_VIEWS: Flag = Flag::new("RAVANA_RAW_VIEWS", Rule::OnUnlessZero);

/// The views of the trial heap that holds a raw twin of every view.
pub const TWINNED: u32 = 1 << 22;

/// The views of every slot the title may use, and where the twins start.
pub const WHOLE: u32 = 1 << 21;

/// The views a heap holds on cards that cap heaps.
pub const CAPPED: u32 = 1_000_000;

/// The views a PC view heap may hold, and whether raw twins are kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewLimit {
    /// The views.
    pub views: u32,
    /// Whether every view has a raw twin past them.
    pub twins: bool,
}

impl ViewLimit {
    /// The last view, which every view index is clamped to.
    pub const fn null_slot(self) -> u32 {
        self.views - 1
    }

    /// Where the raw twins start; 0 for none.
    pub const fn twin_base(self) -> u32 {
        if self.twins { WHOLE } else { 0 }
    }
}

/// The limit of a card on which `makes(n)` says whether a shader-visible
/// view heap of `n` views is made, with twins only when `twins_wanted`.
pub fn limit(twins_wanted: bool, makes: impl Fn(u32) -> bool) -> ViewLimit {
    if twins_wanted && makes(TWINNED) {
        return ViewLimit {
            views: WHOLE,
            twins: true,
        };
    }
    if makes(WHOLE) {
        return ViewLimit {
            views: WHOLE,
            twins: false,
        };
    }
    ViewLimit {
        views: CAPPED,
        twins: false,
    }
}

/// Whether `device` makes a shader-visible view heap of `count` views,
/// let go at once.
fn makes_heap(device: &ID3D12Device, count: u32) -> bool {
    let description = D3D12_DESCRIPTOR_HEAP_DESC {
        Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
        NumDescriptors: count,
        Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
        NodeMask: 0,
    };
    unsafe { device.CreateDescriptorHeap::<ID3D12DescriptorHeap>(&raw const description) }.is_ok()
}

/// The limit of `device`, logged.
pub fn probe(device: &ID3D12Device) -> ViewLimit {
    let found = limit(RAW_VIEWS.on(), |count| makes_heap(device, count));
    tracing::info!(target: "d3d12", views = found.views, null_slot = found.null_slot(), twins = found.twins, "the card's view limit");
    found
}
