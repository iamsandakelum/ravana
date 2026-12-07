//! The forms a pipeline's render targets take from their formats, as the
//! console's pipelines show them: 16-bit floats for floats of 16 bits or
//! fewer, R11G11B10 among them, and for 8-bit and 10-bit normalized
//! formats; four 32-bit values for 32-bit formats, 16-bit normalized and
//! integer ones, and targets past the pipeline's count.

use ravana_programs::native::ColourExport;

use super::{form_of, forms_of};

/// RGBA16, RG16 and R16 floats, R11G11B10, RGBA8 and its sRGB form,
/// R10G10B10A2 and BGRA8 take 16-bit floats.
#[test]
fn small_formats_take_halves() {
    for format in [10, 34, 54, 26, 28, 29, 24, 87, 61] {
        assert_eq!(form_of(format), ColourExport::Float16, "{format}");
    }
}

/// RGBA32, R32 and RG32 floats, 32-bit integers, 16-bit normalized and
/// 16-bit and 8-bit integer formats, and no format keep four 32-bit
/// values.
#[test]
fn other_formats_keep_full_values() {
    for format in [2, 41, 16, 42, 3, 11, 56, 57, 62, 30, 0] {
        assert_eq!(form_of(format), ColourExport::Full32, "{format}");
    }
}

/// A pipeline of an RGBA16 float target and an R32 float one gives those
/// places 16-bit floats and four 32-bit values; a target past the count it
/// draws into keeps four 32-bit values whatever its format.
#[test]
fn forms_follow_the_targets_drawn_into() {
    let targets = [10, 41, 28, 0, 0, 0, 0, 0];
    let made = forms_of(&targets, 2);
    assert_eq!(made.0[0], ColourExport::Float16);
    assert_eq!(made.0[1], ColourExport::Full32);
    assert_eq!(made.0[2], ColourExport::Full32);
    assert_eq!(forms_of(&targets, 3).0[2], ColourExport::Float16);
}
