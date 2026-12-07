//! Early depth through a whole lowering: a pixel program whose console
//! tests depth before it and which stores to a view asks the host for the
//! same test only with the switch on, every emission counted by what it
//! was given; a program the console tests after, or one exporting depth,
//! is the same either way; on WARP and the card the program given the
//! early test draws and stores as any other.

use super::LowerOutput;
use super::card::gpus;
use super::options::{HostFacts, LowerSwitches};
use super::pixels::{COLUMN, WIDTH, pixel_program, pixel_signatures, pixel_words, pixels_ran};
use super::{LowerInput, lower_program};
use crate::dxil::tests::signed;
use crate::emit::console_signature::ConsoleSignatures;
use crate::emit::early_depth::{EarlyDepth, EarlyDepthCounts};
use crate::native::{self, StageIo};
use crate::prepare::prepare;

/// `native` lowered with `signatures` and the early-depth switch `on`, as
/// the validator takes it, counted in `counts` as an emission that
/// succeeded is.
fn emitted(
    native: &native::Program,
    signatures: &ConsoleSignatures,
    on: bool,
    counts: &EarlyDepthCounts,
) -> LowerOutput {
    let decision = EarlyDepth::of_program(native, &signatures.outputs, on);
    let prepared = prepare(native).unwrap();
    let switches = LowerSwitches {
        early_depth: on,
        ..LowerSwitches::default()
    };
    let output = lower_program(&LowerInput {
        program: 0,
        native,
        prepared: &prepared,
        signatures,
        host: HostFacts::default(),
        switches,
        modes: crate::lower::options::LowerModes::default(),
    })
    .unwrap();
    assert_eq!(
        signed(&output.finished.container),
        output.finished.container
    );
    decision.count(counts);
    output
}

/// A pixel program storing its column and row whose `DB_SHADER_CONTROL`
/// is `control`.
fn storing(control: u32) -> native::Program {
    let mut native = pixel_program(&pixel_words(&[], &[COLUMN]), false);
    if let StageIo::Pixel { shader_control, .. } = &mut native.io {
        *shader_control = control;
    }
    native
}

/// Spec 12 case 8.1.5: with `DB_SHADER_CONTROL` 0x1450 the program is
/// declared with the early test where the switch is on, so it differs from
/// the one made with the switch off, and each counts as given and as left
/// late for the switch; with 0x50 and 0 it is the same either way and not
/// counted; with 0x1451, which exports depth, it is the same either way and
/// counts as exporting. Every program validates, and the one given the
/// early test stores each pixel's column and row on WARP and the card.
#[test]
fn early_depth_through_a_lowering() {
    let signatures = pixel_signatures();
    let counts = EarlyDepthCounts::new();
    let given = emitted(&storing(0x1450), &signatures, true, &counts);
    let late = emitted(&storing(0x1450), &signatures, false, &counts);
    assert_ne!(given.finished.container, late.finished.container);
    assert_eq!(counts.read(), [1, 1, 0]);
    for control in [0x50, 0] {
        let counts = EarlyDepthCounts::new();
        let on = emitted(&storing(control), &signatures, true, &counts);
        let off = emitted(&storing(control), &signatures, false, &counts);
        assert_eq!(
            on.finished.container, off.finished.container,
            "{control:#x}"
        );
        assert_eq!(counts.read(), [0, 0, 0], "{control:#x}");
    }
    let counts = EarlyDepthCounts::new();
    let on = emitted(&storing(0x1451), &signatures, true, &counts);
    let off = emitted(&storing(0x1451), &signatures, false, &counts);
    assert_eq!(on.finished.container, off.finished.container);
    assert_eq!(counts.read(), [0, 0, 2]);
    for mut gpu in gpus() {
        let ran = pixels_ran(&mut gpu, &given, 1);
        for (pixel, stored) in (0..).zip(&ran) {
            let (column, row) = (pixel % WIDTH, pixel / WIDTH);
            assert_eq!(stored[..2], [column, row], "pixel {pixel}");
        }
    }
}
