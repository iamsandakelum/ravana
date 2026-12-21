//! The uses of Ravana's own of laid copies, counted.

use super::{Own, name_of, words};

/// Each use is said by its name with its nonzero counts, the title's own
/// as the title, and none at all as a dash.
#[test]
fn counts_are_said_by_use() {
    assert_eq!(words(&[]), "-");
    assert_eq!(name_of(None), "the title");
    assert_eq!(name_of(Some(Own::Upscale)), "upscaler");
    assert_eq!(
        words(&[
            ("upscaler", [2, 0, 1, 0, 0]),
            ("the title", [0, 0, 0, 3, 0])
        ]),
        "upscaler: led in 2, told 1; the title: disagreed 3"
    );
    assert_eq!(
        words(&[("the title", [0, 0, 0, 0, 30])]),
        "the title: led to stated 30"
    );
}
