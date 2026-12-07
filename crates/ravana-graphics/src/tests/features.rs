//! Spec 08 cases 8.10 and 8.45 and the device's feature answers: feature
//! levels, blocks of the wrong size, and features it does not answer.

use std::ffi::c_void;

use crate::features::{NO_LEVEL, check};
use crate::object::{E_INVALIDARG, E_NOTIMPL, S_OK};

/// The feature-level block as the title lays it out.
#[repr(C)]
struct Levels {
    /// How many levels are asked.
    count: u32,
    /// The levels asked.
    asked: *const u32,
    /// The answer.
    answer: u32,
}

/// Asks for the highest of `asked` with a block of `size` bytes: the
/// result and the answer.
fn levels(asked: &[u32], size: u32) -> (i32, u32) {
    let mut block = Levels {
        count: u32::try_from(asked.len()).unwrap(),
        asked: asked.as_ptr(),
        answer: 0,
    };
    let result = unsafe {
        check(
            std::ptr::null_mut(),
            2,
            (&raw mut block).cast::<c_void>(),
            size,
        )
    };
    (result, block.answer)
}

/// Asks feature `feature` with the words `words`, as many bytes as they
/// take: the result.
fn ask(feature: u32, words: &mut [u32]) -> i32 {
    let size = u32::try_from(words.len() * 4).unwrap();
    unsafe {
        check(
            std::ptr::null_mut(),
            feature,
            words.as_mut_ptr().cast(),
            size,
        )
    }
}

/// Case 8.10: the highest level asked that is at most `12_2` is the answer;
/// a block of the wrong size is invalid, as is one without levels; asking
/// for levels above `12_2` alone finds none.
#[test]
fn feature_levels() {
    assert_eq!(
        levels(&[0xA000, 0xC000, 0xC200, 0xD100], 24),
        (S_OK, 0xC200)
    );
    assert_eq!(levels(&[0xB100, 0xA000], 24), (S_OK, 0xB100));
    assert_eq!(levels(&[0xC000], 16).0, E_INVALIDARG);
    assert_eq!(levels(&[0xD100], 24).0, NO_LEVEL);
    let mut empty = Levels {
        count: 2,
        asked: std::ptr::null(),
        answer: 0,
    };
    let result = unsafe {
        check(
            std::ptr::null_mut(),
            2,
            (&raw mut empty).cast::<c_void>(),
            24,
        )
    };
    assert_eq!(result, E_INVALIDARG);
}

/// Case 8.45: a feature the device does not answer is refused as not
/// written, even with no data, before any size is looked at; a feature it
/// answers needs its own size and data.
#[test]
fn unknown_features_are_not_answered() {
    for feature in [28, 41, 1000] {
        let result = unsafe { check(std::ptr::null_mut(), feature, std::ptr::null_mut(), 0) };
        assert_eq!(result, E_NOTIMPL);
    }
    let mut short = [0_u32; 15];
    assert_eq!(ask(0, &mut short), E_INVALIDARG);
    let no_data = unsafe { check(std::ptr::null_mut(), 0, std::ptr::null_mut(), 64) };
    assert_eq!(no_data, E_INVALIDARG);
}

/// The options, the architecture, format support and multisampling are
/// answered as the console's graphics answer them.
#[test]
fn the_answered_features() {
    let mut options = [0_u32; 16];
    assert_eq!(ask(0, &mut options), S_OK);
    assert_eq!(
        (options[2], options[9], options[11], options[15]),
        (2, 40, 0, 2)
    );
    let mut architecture = [0_u32, 9, 9, 9];
    assert_eq!(ask(1, &mut architecture), S_OK);
    assert_eq!(architecture, [0, 0, 1, 1]);
    let mut second_node = [1_u32, 0, 0, 0];
    assert_eq!(ask(1, &mut second_node), E_INVALIDARG);
    let mut formats = [28_u32, 0, 0];
    assert_eq!(ask(3, &mut formats), S_OK);
    assert_eq!(formats, [28, 0x7FFF_FFFF, 0xFFFF]);
    let mut samples = [28_u32, 4, 0, 7];
    assert_eq!(ask(4, &mut samples), S_OK);
    assert_eq!(samples[3], 1);
    samples[1] = 6;
    assert_eq!(ask(4, &mut samples), S_OK);
    assert_eq!(samples[3], 0);
}

/// The features a graphics library on the console asks about its device,
/// answered as the console's graphics answer them: shader model 6.6 at
/// most, what is asked when lower; waves of 32 to 64 lanes with wave
/// operations, 64 lanes for each compute unit of the console's graphics,
/// 64-bit integer operations; native 16-bit operations; tiled resources of
/// tier 3 for shader views and ray tracing tier 1.1. Each block of another
/// size is invalid.
#[test]
fn the_shader_wave_and_ray_features() {
    let mut model = [0x66_u32];
    assert_eq!(ask(7, &mut model), S_OK);
    assert_eq!(model, [0x66]);
    let mut newer = [0x68_u32];
    assert_eq!(ask(7, &mut newer), S_OK);
    assert_eq!(newer, [0x66]);
    let mut older = [0x62_u32];
    assert_eq!(ask(7, &mut older), S_OK);
    assert_eq!(older, [0x62]);
    let mut waves = [0_u32; 6];
    assert_eq!(ask(8, &mut waves), S_OK);
    let units = match crate::console() {
        ravana_core::Console::SeriesX => 52,
        ravana_core::Console::SeriesS => 20,
    };
    assert_eq!(waves, [1, 32, 64, units * 64, 1, 1]);
    let mut sixteen = [9_u32; 3];
    assert_eq!(ask(23, &mut sixteen), S_OK);
    assert_eq!(sixteen[2], 1);
    let mut rays = [0_u32; 3];
    assert_eq!(ask(27, &mut rays), S_OK);
    assert_eq!(rays, [1, 0, 11]);
    for (feature, words) in [(7, 2), (8, 5), (23, 4), (27, 2)] {
        let mut wrong = vec![0_u32; words];
        assert_eq!(ask(feature, &mut wrong), E_INVALIDARG, "feature {feature}");
    }
}
