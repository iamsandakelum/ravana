//! `CheckFeatureSupport`, answered as the console's RDNA 2 GPU answers it.
//! Each data block is 32-bit words: what the game fills in is read, the
//! rest written.

use std::ffi::c_void;

use crate::object::{E_INVALIDARG, S_OK};

/// `D3D12_FEATURE_D3D12_OPTIONS` as the console reports it; its layout has
/// one field more than the PC's, at index 11.
const OPTIONS: [u32; 16] = [1, 1, 2, 3, 3, 1, 1, 1, 3, 40, 0, 0, 0, 0, 1, 2];

/// Feature level `12_2`.
const HIGHEST_FEATURE_LEVEL: u32 = 0xC200;

/// What D3D returns when no requested feature level is supported.
const UNSUPPORTED: i32 = 0x887A_0004_u32.cast_signed();

/// `CheckFeatureSupport(feature, data, size)`.
///
/// # Safety
///
/// `data` is null or `size` bytes of the game's query.
pub(crate) unsafe extern "system" fn check(
    _device: *mut c_void,
    feature: u32,
    data: *mut c_void,
    size: u32,
) -> i32 {
    let Ok(size) = usize::try_from(size) else {
        return E_INVALIDARG;
    };
    if data.is_null() || size % 4 != 0 {
        return E_INVALIDARG;
    }
    if feature == 2 {
        return unsafe { feature_levels(data, size) };
    }
    let words = unsafe { std::slice::from_raw_parts_mut(data.cast::<u32>(), size / 4) };
    let answered = answer(feature, words);
    if answered != S_OK {
        tracing::debug!(target: "d3d12", feature, size, "a feature query Ravana does not answer");
    }
    answered
}

/// Answers `feature` in `words`.
fn answer(feature: u32, words: &mut [u32]) -> i32 {
    let fixed = |words: &mut [u32], values: &[u32]| {
        if words.len() == values.len() {
            words.copy_from_slice(values);
            S_OK
        } else {
            E_INVALIDARG
        }
    };
    match (feature, words.len()) {
        (0, _) => fixed(words, &OPTIONS),
        (1, 4) if words[0] == 0 => {
            words[1..].copy_from_slice(&[0, 1, 1]);
            S_OK
        }
        (3, 3) => {
            words[1] = u32::MAX;
            words[2] = u32::MAX;
            S_OK
        }
        (4, 4) => {
            words[3] = u32::from(matches!(words[1], 1 | 2 | 4 | 8));
            S_OK
        }
        (6, _) => fixed(words, &[40, 44]),
        (7, 1) if words[0] >= 0x51 => {
            words[0] = words[0].min(0x67);
            S_OK
        }
        (8, _) => {
            let units = match crate::console() {
                ravana_core::Console::SeriesX => 52,
                ravana_core::Console::SeriesS => 20,
            };
            fixed(words, &[1, 32, 64, units * 64, 1, 1])
        }
        (12, 1) if words[0] != 0 => {
            words[0] = words[0].min(2);
            S_OK
        }
        (16, 5) if words[0] == 0 => {
            words[1..].copy_from_slice(&[0, 1, 1, 1]);
            S_OK
        }
        (18, _) => fixed(words, &[1, 2]),
        (19, _) => fixed(words, &[0x3]),
        (20, 3) => {
            words[2] = u32::from(matches!(words[1], 0 | 100));
            S_OK
        }
        (21, _) => fixed(words, &[1, 1, 0xD, 1, 1]),
        (22, _) => fixed(words, &[0]),
        _ => E_INVALIDARG,
    }
}

/// The feature level query: a count, a pointer to the levels asked for,
/// and the highest supported one out.
///
/// # Safety
///
/// `data` is `size` bytes of the query.
unsafe fn feature_levels(data: *mut c_void, size: usize) -> i32 {
    #[repr(C)]
    struct Levels {
        count: u32,
        requested: *const u32,
        highest: u32,
    }
    if size != size_of::<Levels>() {
        return E_INVALIDARG;
    }
    let mut query = unsafe { data.cast::<Levels>().read_unaligned() };
    if query.requested.is_null() {
        return E_INVALIDARG;
    }
    let count = usize::try_from(query.count).unwrap_or(0);
    let requested = unsafe { std::slice::from_raw_parts(query.requested, count) };
    match requested
        .iter()
        .copied()
        .filter(|&level| level <= HIGHEST_FEATURE_LEVEL)
        .max()
    {
        Some(level) => {
            query.highest = level;
            unsafe { data.cast::<Levels>().write_unaligned(query) };
            S_OK
        }
        None => UNSUPPORTED,
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::c_void;

    use super::check;

    /// The options block and the shader model answer as the console does.
    #[test]
    fn answers() {
        let mut options = [0_u32; 16];
        let result = unsafe {
            check(
                std::ptr::null_mut(),
                0,
                options.as_mut_ptr().cast::<c_void>(),
                64,
            )
        };
        assert_eq!(result, 0);
        assert_eq!(options[4], 3);
        let mut model = [0x69_u32];
        let result = unsafe {
            check(
                std::ptr::null_mut(),
                7,
                model.as_mut_ptr().cast::<c_void>(),
                4,
            )
        };
        assert_eq!(result, 0);
        assert_eq!(model[0], 0x67);
    }
}
