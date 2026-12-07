//! `CheckFeatureSupport`, answered as the console's RDNA 2 graphics answer
//! it: the options, the architecture, feature levels, format support,
//! multisampling, the shader model, the wave and 64-bit integer options,
//! the 16-bit options, and the tiling and ray-tracing options, each block's
//! size checked before anything is read; any other feature is not
//! answered.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};

use ravana_core::console::Console;

use crate::object::{E_INVALIDARG, E_NOTIMPL, S_OK};

/// `D3D12_FEATURE_SHADER_MODEL`.
const SHADER_MODEL: u32 = 7;

/// `D3D12_FEATURE_D3D12_OPTIONS1`: wave operations and 64-bit integers.
const OPTIONS_1: u32 = 8;

/// `D3D12_FEATURE_D3D12_OPTIONS4`: 16-bit operations among others.
const OPTIONS_4: u32 = 23;

/// `D3D12_FEATURE_D3D12_OPTIONS5`: tiling and ray tracing among others.
const OPTIONS_5: u32 = 27;

/// Shader model 6.6, the highest answered.
const HIGHEST_MODEL: u32 = 0x66;

/// The lanes a compute unit of the console's graphics runs at once.
const LANES_PER_UNIT: u32 = 64;

/// `D3D12_FEATURE_D3D12_OPTIONS4`: textures of several samples on 64 KiB,
/// no sharing of resources across processes, native 16-bit operations.
const OPTIONS4: [u32; 3] = [1, 0, 1];

/// `D3D12_FEATURE_D3D12_OPTIONS5`: tiled resources of tier 3 for shader
/// views alone, no render passes of a tier, ray tracing tier 1.1.
const OPTIONS5: [u32; 3] = [1, 0, 11];

/// `D3D12_FEATURE_D3D12_OPTIONS1` on `console`: wave operations, waves of
/// 32 to 64 lanes, the lanes of all its compute units, compute states for
/// more resources, 64-bit integer operations.
const fn options1(console: Console) -> [u32; 6] {
    let units = match console {
        Console::SeriesX => 52,
        Console::SeriesS => 20,
    };
    [1, 32, 64, units * LANES_PER_UNIT, 1, 1]
}

/// `D3D12_FEATURE_D3D12_OPTIONS` in the console's layout, which has one
/// field more than the PC's, at index 11: double-precision operations,
/// logic operations, 16-bit minimum precision, tiled resources tier 3,
/// resource binding tier 3, stencil reference from pixel programs, typed
/// loads of more formats, ordered views, conservative rasterization tier
/// 3, 40 address bits per resource, no 64 KiB standard swizzle, the
/// console's own field, no sharing across nodes, no row-major textures
/// across adapters, view and target index from any stage, resource heap
/// tier 2.
const OPTIONS: [u32; 16] = [1, 1, 2, 3, 3, 1, 1, 1, 3, 40, 0, 0, 0, 0, 1, 2];

/// Feature level `12_2`, the highest answered.
const HIGHEST_LEVEL: u32 = 0xC200;

/// No feature level asked for is supported.
pub const NO_LEVEL: i32 = 0x887A_0004_u32.cast_signed();

/// The features not answered that were warned of, those numbered below 64.
static WARNED: AtomicU64 = AtomicU64::new(0);

/// The feature-level block: how many levels are asked, where they are,
/// and the answer.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct Levels {
    /// How many levels are asked.
    count: u32,
    /// The levels asked.
    asked: *const u32,
    /// The highest supported.
    answer: u32,
}

/// The size of the block feature `feature` takes, for those answered.
const fn block(feature: u32) -> Option<usize> {
    match feature {
        0 => Some(64),
        1 | 4 => Some(16),
        2 => Some(size_of::<Levels>()),
        3 | OPTIONS_4 | OPTIONS_5 => Some(12),
        SHADER_MODEL => Some(4),
        OPTIONS_1 => Some(24),
        _ => None,
    }
}

/// `CheckFeatureSupport(feature, data, size)`.
///
/// # Safety
///
/// `data` is null or `size` bytes of the title's block.
pub unsafe extern "system" fn check(
    _device: *mut c_void,
    feature: u32,
    data: *mut c_void,
    size: u32,
) -> i32 {
    let Some(expected) = block(feature) else {
        warn_once(feature);
        return E_NOTIMPL;
    };
    if data.is_null() || usize::try_from(size).ok() != Some(expected) {
        return E_INVALIDARG;
    }
    if feature == 2 {
        return unsafe { levels(data.cast::<Levels>()) };
    }
    let words = unsafe { std::slice::from_raw_parts_mut(data.cast::<u32>(), expected / 4) };
    match feature {
        0 => words.copy_from_slice(&OPTIONS),
        1 if words[0] != 0 => return E_INVALIDARG,
        1 => words[1..].copy_from_slice(&[0, 1, 1]),
        3 => {
            words[1] = 0x7FFF_FFFF;
            words[2] = 0xFFFF;
        }
        SHADER_MODEL => words[0] = words[0].min(HIGHEST_MODEL),
        OPTIONS_1 => words.copy_from_slice(&options1(crate::console())),
        OPTIONS_4 => words.copy_from_slice(&OPTIONS4),
        OPTIONS_5 => words.copy_from_slice(&OPTIONS5),
        _ => words[3] = u32::from(matches!(words[1], 1 | 2 | 4 | 8)),
    }
    S_OK
}

/// Answers the feature-level block at `block` with the highest level asked
/// that is at most `12_2`.
///
/// # Safety
///
/// `block` is the title's block; its pointer is null or names `count`
/// levels.
unsafe fn levels(block: *mut Levels) -> i32 {
    let mut levels = unsafe { block.read_unaligned() };
    if levels.asked.is_null() {
        return E_INVALIDARG;
    }
    let count = usize::try_from(levels.count).unwrap_or(0);
    let asked = unsafe { std::slice::from_raw_parts(levels.asked, count) };
    let Some(&best) = asked.iter().filter(|&&level| level <= HIGHEST_LEVEL).max() else {
        return NO_LEVEL;
    };
    levels.answer = best;
    unsafe { block.write_unaligned(levels) };
    S_OK
}

/// Warns that `feature` is not answered, once for each feature numbered
/// below 64 and every time for others.
fn warn_once(feature: u32) {
    let bit = 1_u64.checked_shl(feature).unwrap_or(0);
    if bit != 0 && WARNED.fetch_or(bit, Ordering::Relaxed) & bit != 0 {
        return;
    }
    tracing::warn!(target: "d3d12", feature, "the title asked the device for a feature it does not answer");
}
