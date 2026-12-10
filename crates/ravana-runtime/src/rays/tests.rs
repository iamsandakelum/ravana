//! Tests of ray tracing off written into a settings block of the test's
//! own, at the known build's field offsets.

use ravana_title::hooks::{BLOCK_SIZE, RayFields};
use ravana_title::identity::KNOWN_BUILDS;

use super::{Lowered, switch_off};

/// The known build's ray tracing fields.
fn fields() -> RayFields {
    ravana_title::hooks::hooks(KNOWN_BUILDS[0].blake3)
        .unwrap()
        .settings
        .fields
}

/// A block holding the console's ray tracing settings: every quality at 3,
/// both switches on, and 0xAA in every other byte.
fn block() -> Vec<u8> {
    let fields = fields();
    let mut block = vec![0xAA_u8; BLOCK_SIZE];
    for (at, width) in fields.all() {
        if width == 4 {
            block[at..at + 4].copy_from_slice(&3_i32.to_le_bytes());
        } else {
            block[at] = 1;
        }
    }
    block
}

/// Ray tracing off sets the traced sun and local shadows' quality to 0 and
/// the distant and moving shadows off, leaving the structures', global
/// illumination's and reflections' quality and every other byte as they
/// were.
#[test]
fn off_turns_the_traced_shadows_off() {
    let fields = fields();
    let mut block = block();
    let stock = block.clone();
    let none = Lowered {
        structures: false,
        illumination: false,
        reflections: false,
    };
    let (before, after) = switch_off(&mut block, &fields, none);
    assert_eq!(before, [3, 3, 3, 3, 3, 1, 1]);
    assert_eq!(after, [0, 0, 3, 3, 3, 0, 0]);
    let touched = [
        fields.sun_shadows,
        fields.local_shadows,
        fields.distant_shadows,
        fields.moving_shadows,
    ];
    for (index, (&now, &was)) in block.iter().zip(&stock).enumerate() {
        let inside = touched.iter().any(|&at| {
            let width = if at == fields.distant_shadows || at == fields.moving_shadows {
                1
            } else {
                4
            };
            (at..at + width).contains(&index)
        });
        if !inside {
            assert_eq!(now, was, "byte {index:#x}");
        }
    }
}

/// Each quality asked is set to the game's lowest level on its own, the
/// others kept: the structures', the global illumination's and the
/// reflections', in the order of the block's fields.
#[test]
fn each_quality_is_lowered_on_its_own() {
    let fields = fields();
    let cases = [
        ((true, false, false), [0, 0, 0, 3, 3, 0, 0]),
        ((false, true, false), [0, 0, 3, 0, 3, 0, 0]),
        ((false, false, true), [0, 0, 3, 3, 0, 0, 0]),
    ];
    for ((structures, illumination, reflections), want) in cases {
        let mut block = block();
        let lowered = Lowered {
            structures,
            illumination,
            reflections,
        };
        let (_, after) = switch_off(&mut block, &fields, lowered);
        assert_eq!(after, want, "{lowered:?}");
    }
}

/// By default the structures' and reflections' quality go to the game's
/// lowest level and the global illumination keeps the game's own, whose
/// lowest places half its screen probes; a second pass changes nothing.
/// Left alone where the test's environment sets one of the switches.
#[test]
fn by_default_the_global_illumination_keeps_its_quality() {
    let switches = [
        "RAVANA_RAY_TRACING_OFF_STRUCTURES",
        "RAVANA_RAY_TRACING_OFF_GI",
        "RAVANA_RAY_TRACING_OFF_REFLECTIONS",
    ];
    if switches.iter().any(|name| std::env::var_os(name).is_some()) {
        return;
    }
    let fields = fields();
    let mut block = block();
    let lowered = Lowered::asked();
    assert_eq!(
        lowered,
        Lowered {
            structures: true,
            illumination: false,
            reflections: true,
        }
    );
    let (_, after) = switch_off(&mut block, &fields, lowered);
    assert_eq!(after, [0, 0, 0, 3, 0, 0, 0]);
    let (before, again) = switch_off(&mut block, &fields, lowered);
    assert_eq!((before, again), (after, after));
}

/// Every quality lowered gives every field off or at the lowest level.
#[test]
fn every_quality_lowered_leaves_all_at_their_lowest() {
    let fields = fields();
    let mut block = block();
    let all = Lowered {
        structures: true,
        illumination: true,
        reflections: true,
    };
    let (_, after) = switch_off(&mut block, &fields, all);
    assert_eq!(after, [0; 7]);
}
