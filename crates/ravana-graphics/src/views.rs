//! The view limit, probed once, before the first program is translated
//! and before any PC view heap is made: the title makes its first
//! pipelines before its view heap, and a program keeps the limit it was
//! translated with. Raw twins where they are wanted and the card makes a
//! shader-visible view heap of 2^22 views, with 2^21 views and the twins
//! from 2^21; else 2^21 views where the card makes a heap of that many;
//! else the 1,000,000 binding tiers 1 and 2 allow, where NVIDIA's cards
//! stop. A card whose options of release 19 give the largest view heap it
//! makes is taken at its word; only one that does not say is asked by
//! making heaps of those sizes. An AMD card is held to the 1,000,000
//! views NVIDIA's take, unless `RAVANA_AMD_CAPPED_VIEWS=0`, so the
//! translations bind there as on the cards they are tested on and Ravana's
//! own programs, built for that heap, are taken. Translated programs clamp
//! every view index to the last view, the null slot: an index past a
//! heap's end hung one card and removed another's device. The region of
//! image handles ends at the slot of the programs' events, so it lies at
//! one place in every view heap of a card.

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
    D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, D3D12_FEATURE_D3D12_OPTIONS19,
    D3D12_FEATURE_DATA_D3D12_OPTIONS19, ID3D12DescriptorHeap, ID3D12Device,
};

/// Whether raw twins are wanted.
static RAW_VIEWS: Flag = Flag::new("RAVANA_RAW_VIEWS", Rule::OnUnlessZero);

/// Whether an AMD card's view heap is held to the views NVIDIA's take.
static AMD_CAPPED: Flag = Flag::new("RAVANA_AMD_CAPPED_VIEWS", Rule::OnUnlessZero);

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

    /// The slot past the region of image handles and their nulls: the one
    /// the programs' events view lies in, two below the null slot. So the
    /// region lies at one place in every view heap of the card, below the
    /// twins, and clear of the slots of the events, the reports and the
    /// null.
    pub const fn handles_end(self) -> u32 {
        ravana_programs::emit::binding::events_slot(self.null_slot())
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

/// The most views a shader-visible view heap of `device` may hold, as its
/// options of release 19 give it; none where the card does not say.
fn most_views(device: &ID3D12Device) -> Option<u32> {
    let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS19::default();
    let size = u32::try_from(size_of::<D3D12_FEATURE_DATA_D3D12_OPTIONS19>()).ok()?;
    let asked = unsafe {
        device.CheckFeatureSupport(
            D3D12_FEATURE_D3D12_OPTIONS19,
            (&raw mut options).cast(),
            size,
        )
    };
    asked
        .ok()
        .filter(|()| options.MaxViewDescriptorHeapSize > 0)
        .map(|()| options.MaxViewDescriptorHeapSize)
}

/// The limit of `device`, an AMD card's where `amd`, logged: the capped
/// heap on an AMD card unless `RAVANA_AMD_CAPPED_VIEWS=0`; else from the
/// most views its options give, else by making heaps of the sizes asked.
pub fn probe(device: &ID3D12Device, amd: bool) -> ViewLimit {
    let most = most_views(device);
    let capped = amd && AMD_CAPPED.on();
    let found = match most {
        _ if capped => limit(false, |count| count <= CAPPED),
        Some(most) => limit(RAW_VIEWS.on(), |count| count <= most),
        None => limit(RAW_VIEWS.on(), |count| makes_heap(device, count)),
    };
    tracing::info!(target: "d3d12", views = found.views, null_slot = found.null_slot(), twins = found.twins, told = most.is_some(), amd_capped = capped, "the card's view limit");
    found
}
