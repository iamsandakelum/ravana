//! How a pipeline's pixel shader hands each render target's colour over,
//! as the console's driver picks it from the target's format. The game's
//! pipeline pack, the pipelines that driver built for the game, shows it
//! exporting 16-bit floats, each rounded toward zero, for every format of
//! 16 bits a channel or fewer that is neither normalized to 16 bits nor
//! an integer one: 16-bit and smaller floats, the shared-exponent format,
//! 8-bit and 10-bit normalized formats, sRGB among them. A float target
//! holds the same either way, the PC also cutting a 32-bit value toward
//! zero and holding one past the largest at it; an 8-bit or 10-bit
//! normalized target takes the console's cut half rounded to its nearest
//! step, one step below the PC's own rounding of the 32-bit value wherever
//! the cut crosses the midpoint between two steps, about one value in
//! twenty in the upper half of an 8-bit target's range and one in four of
//! a 10-bit one's. 16-bit normalized and 16-bit or smaller integer targets
//! take halves of kinds of their own there, conversions the translation
//! does not make, and keep four 32-bit values here, as 32-bit targets do.
//! `RAVANA_COLOUR_EXPORTS=0` hands four 32-bit values to every target, as
//! before.

use ravana_core::switches::{Flag, Rule};
use ravana_programs::native::{ColourExport, ColourExports};

use super::state::GraphicsState;

/// Whether targets the console hands 16-bit floats to take them here:
/// on unless `RAVANA_COLOUR_EXPORTS=0`.
static COLOUR_EXPORTS: Flag = Flag::new("RAVANA_COLOUR_EXPORTS", Rule::OnUnlessZero);

/// The PC formats the console's driver hands 16-bit floats to: RGBA16,
/// RG16 and R16 floats; R11G11B10 floats; the shared-exponent R9G9B9E5;
/// R10G10B10A2, RGBA8 and its sRGB and signed forms, RG8, R8 and A8
/// normalized; B5G6R5, B5G5R5A1, BGRA8, BGRX8 and their sRGB forms, and
/// B4G4R4A4.
const HALF_FLOATS: [u32; 21] = [
    10, 24, 26, 28, 29, 31, 34, 49, 51, 54, 61, 63, 65, 67, 85, 86, 87, 88, 91, 93, 115,
];

/// The form a render target of PC format `format` takes.
pub fn form_of(format: u32) -> ColourExport {
    if HALF_FLOATS.contains(&format) {
        ColourExport::Float16
    } else {
        ColourExport::Full32
    }
}

/// The forms of `state`'s render targets, by place, each from its format;
/// those past its count, and all of them with `RAVANA_COLOUR_EXPORTS=0`,
/// four 32-bit values.
pub fn of(state: &GraphicsState) -> ColourExports {
    if !COLOUR_EXPORTS.on() {
        return ColourExports::default();
    }
    forms_of(&state.targets, state.target_count)
}

/// The forms of the first `count` of the render targets of PC formats
/// `targets`, by place; four 32-bit values past them.
fn forms_of(targets: &[u32; 8], count: u32) -> ColourExports {
    let count = usize::try_from(count.min(8)).unwrap_or(8);
    let mut exports = ColourExports::default();
    for (slot, &format) in exports.0.iter_mut().zip(targets).take(count) {
        *slot = form_of(format);
    }
    exports
}

#[cfg(test)]
mod tests;
