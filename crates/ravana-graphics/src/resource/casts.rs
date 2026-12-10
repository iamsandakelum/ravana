//! Views of a texture the card writes in a format outside its family. The
//! title packs light as `R9G9B9E5` into `R32_UINT` textures its compute
//! programs write, and reads them through shader views it places at those
//! textures' addresses in `R9G9B9E5` (`super::alias`). Where the card allows
//! relaxed format casting, unless `RAVANA_ALIAS_CASTS=0`, the copy of such
//! a written texture is made castable to the format it is read in, and the
//! placed view becomes a view of that copy in its own format: the copy the
//! alias fill made into a texture of the view's own, over 10 MB and its
//! barriers at a draw, goes. A line a second counts the castable copies
//! made, those the card refused, the cast views made and the binds read
//! through them.

use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_FEATURE_D3D12_OPTIONS12, D3D12_FEATURE_DATA_D3D12_OPTIONS12, ID3D12Device10,
};
use windows::core::Interface;

use super::copies::{DEPTH_STENCIL, UNORDERED};
use crate::host::Host;

/// The pairs of a copy's host format the card writes and the format a view
/// placed at its address reads it in: `R32_UINT` read as `R9G9B9E5`.
const CASTS: [(u32, u32); 1] = [(42, 67)];

/// Whether written textures of a pair are made castable and their placed
/// views made views of them: `RAVANA_ALIAS_CASTS`, on unless 0.
static ALIAS_CASTS: Flag = Flag::new("RAVANA_ALIAS_CASTS", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// Whether a test on this thread casts whatever the switch says; the
    /// switch rules with none.
    pub(crate) static TESTED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// What the casts line counts, in order.
#[derive(Debug, Clone, Copy)]
pub enum Counted {
    /// Castable copies made.
    Made = 0,
    /// Castable copies the card refused, made as before.
    Refused = 1,
    /// Placed views made views of a castable copy.
    Views = 2,
    /// Binds of a placed view read from a castable copy, no fill made.
    Reads = 3,
}

/// How many kinds [`COUNTS`] counts.
const COUNTED: usize = 4;

/// What was counted since the meter last spoke.
static COUNTS: [AtomicU64; COUNTED] = [const { AtomicU64::new(0) }; COUNTED];

/// Whether the line was given to the meter.
static SPEAKING: AtomicBool = AtomicBool::new(false);

/// Counts one of `what`, the line given to the meter at the first.
pub fn count(what: Counted) {
    if !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
    COUNTS[what as usize].fetch_add(1, Ordering::Relaxed);
}

/// Whether written textures are made castable: a test's choice on its
/// thread, else `RAVANA_ALIAS_CASTS`.
fn wanted() -> bool {
    #[cfg(test)]
    if let Some(wanted) = TESTED.get() {
        return wanted;
    }
    ALIAS_CASTS.on()
}

/// Whether the card on `host` makes castable textures: the device takes
/// the newer creation calls and allows relaxed format casting, asked once
/// and said.
pub(crate) fn supported(host: &Host) -> bool {
    static SUPPORTED: OnceLock<bool> = OnceLock::new();
    *SUPPORTED.get_or_init(|| {
        let device = host.device();
        let mut data = D3D12_FEATURE_DATA_D3D12_OPTIONS12::default();
        let size = u32::try_from(size_of::<D3D12_FEATURE_DATA_D3D12_OPTIONS12>()).unwrap_or(0);
        let pointer = (&raw mut data).cast::<c_void>();
        let relaxed = unsafe { device.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS12, pointer, size) }
            .is_ok_and(|()| data.RelaxedFormatCastingSupported.as_bool());
        let newer = device.cast::<ID3D12Device10>().is_ok();
        tracing::info!(target: "d3d12", relaxed, newer, "a texture the card writes in R32_UINT, read through views placed at it in R9G9B9E5, is made castable and the views read it, where the card casts formats (RAVANA_ALIAS_CASTS)");
        relaxed && newer
    })
}

/// The format a copy of host `format` with title `flags` and `samples` is
/// made castable to on `host`: the read side of its pair where the card
/// writes it through unordered access, it holds no depth and one sample,
/// and the card casts formats; 0 otherwise.
pub fn cast_for(host: &Host, format: u32, flags: u32, samples: u32) -> u32 {
    if flags & UNORDERED == 0 || flags & DEPTH_STENCIL != 0 || samples > 1 {
        return 0;
    }
    let Some(&(_, read)) = CASTS.iter().find(|&&(written, _)| written == format) else {
        return 0;
    };
    if wanted() && supported(host) { read } else { 0 }
}

/// Tells once a meter second what casts did, when anything did: the
/// castable copies made and refused, and the cast views made and read.
fn speak(_frames: u64, _long: bool) {
    let counts: [u64; COUNTED] = std::array::from_fn(|at| COUNTS[at].swap(0, Ordering::Relaxed));
    if counts.iter().all(|&amount| amount == 0) {
        return;
    }
    tracing::info!(target: "d3d12", made = counts[Counted::Made as usize], refused = counts[Counted::Refused as usize], views = counts[Counted::Views as usize], reads = counts[Counted::Reads as usize], "written textures read through cast views in the last second (RAVANA_ALIAS_CASTS)");
}
