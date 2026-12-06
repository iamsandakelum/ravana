//! Tests of ray tracing off written into a settings block of the test's
//! own, at the known build's field offsets.

use ravana_title::hooks::{BLOCK_SIZE, RayFields};
use ravana_title::identity::KNOWN_BUILDS;

use super::switch_off;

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
    let (before, after) = switch_off(&mut block, &fields, false);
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

/// The deep variant also sets the structures', global illumination's and
/// reflections' quality to the game's lowest level, and a second pass finds
/// everything already off.
#[test]
fn the_deep_variant_lowers_structures_illumination_and_reflections() {
    let fields = fields();
    let mut block = block();
    let (_, after) = switch_off(&mut block, &fields, true);
    assert_eq!(after, [0; 7]);
    let (before, again) = switch_off(&mut block, &fields, true);
    assert_eq!((before, again), ([0; 7], [0; 7]));
}
