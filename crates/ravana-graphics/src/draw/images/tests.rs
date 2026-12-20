//! Textures read through their records: which kind words a bind gives no
//! word for, as the translator reads them, and the tally of entries; the
//! kind words and the nulls past the handles the translator reads are the
//! ones the host writes and lays out.

use ravana_programs::emit::binding::{BY_ADDRESS, IMAGE_KIND, NO_KIND, texture_null};

use super::{Tally, names_handle};
use crate::descriptor::handles::{Class, Null};
use crate::descriptor::record::{Kind, kind_word};

/// A word naming an image handle below the region's handles is given, as
/// the program reads the handle's view; a handle past the region, a
/// buffer's word of any kind, a word naming no view and no kind word at
/// all are not, the program reading the dimension's null or its list word.
#[test]
fn gives_words_naming_a_handle_in_the_region() {
    assert!(names_handle(kind_word(Kind::Image, 0), 8));
    assert!(names_handle(kind_word(Kind::Image, 7), 8));
    assert!(!names_handle(kind_word(Kind::Image, 8), 8));
    assert!(!names_handle(kind_word(Kind::Image, 0), 0));
    for kind in [Kind::ByAddress, Kind::ByHandle, Kind::Inexact, Kind::None] {
        assert!(!names_handle(kind_word(kind, 5), 8), "{kind:?}");
    }
    assert!(!names_handle(BY_ADDRESS, 8));
    for unmarked in [0, 0x5300_0000, 0x0230_0001, u32::MAX] {
        assert!(!names_handle(unmarked, 8), "{unmarked:#x}");
    }
}

/// A tally gives and counts the entries naming a handle of its region apart
/// from those read through their words.
#[test]
fn tallies_entries_by_what_they_name() {
    let mut tally = Tally::of(4);
    let words = [
        kind_word(Kind::Image, 3),
        kind_word(Kind::Image, 4),
        kind_word(Kind::ByAddress, 0),
        kind_word(Kind::None, 0),
        0,
    ];
    let given: Vec<bool> = words.iter().map(|&word| tally.read(word)).collect();
    assert_eq!(given, [true, false, false, false, false]);
    assert_eq!((tally.named, tally.through), (1, 4));
}

/// The kind words the translator reads are those the host writes: the image
/// kind with a handle's number in its low bits, and the kind of none.
#[test]
fn shares_the_kind_words() {
    assert_eq!(IMAGE_KIND, kind_word(Kind::Image, 0));
    assert_eq!(IMAGE_KIND + 5, kind_word(Kind::Image, 5));
    assert_eq!(NO_KIND, kind_word(Kind::None, 0));
}

/// The null the translator picks past the handles for a texture of each
/// DXIL resource kind and channel class is the one the host lays out there
/// for a view for reading of D3D12's dimension of that kind: 1D, 2D, 2D
/// multisampled, 3D, cube and their arrays, a kind of no texture a 2D
/// texture's.
#[test]
fn picks_the_nulls_the_host_lays_out() {
    let dimensions = [
        (1, 2),
        (6, 3),
        (2, 4),
        (7, 5),
        (3, 6),
        (8, 7),
        (4, 8),
        (5, 9),
        (9, 10),
        (11, 4),
    ];
    for (kind, dimension) in dimensions {
        for (number, class) in [Class::Float, Class::Unsigned, Class::Signed]
            .into_iter()
            .enumerate()
        {
            let null = Null {
                unordered: false,
                dimension,
                class,
                raw: false,
            };
            let class = u32::try_from(number).unwrap();
            assert_eq!(
                texture_null(kind, class),
                null.number(),
                "kind {kind} class {class}"
            );
        }
    }
}
