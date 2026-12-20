//! The quad sample mask's pixel stage for pipelines without one and the
//! position row it reads: the row is read from a vertex program's output
//! signature; the stage validates, reads the position in the row it is
//! made for and the quad-mask word as its one user word, or with its row
//! hidden the host's zero word too; and on WARP and the card it makes a
//! pipeline after a vertex program writing its position in that row,
//! hidden or not, where the host refuses it for another row.

use ravana_d3d::{Gpu, GraphicsProgram, RootParameter as Root};

use super::{mask_stage, position_row};
use crate::container::{Container, Tag};
use crate::dxil::container::Kind;
use crate::dxil::signature::{Component, Element, Interpolation, Semantic};
use crate::dxil::tests::signed;
use crate::emit::binding::{HostWord, WordKind};
use crate::emit::console_signature::elements;
use crate::emit::feeder::feeding;

/// A float input `name` of two columns at `row`.
fn input(name: &str, row: u32) -> Element {
    Element {
        name: name.to_owned(),
        index: 0,
        semantic: Semantic::Arbitrary,
        component: Component::F32,
        interpolation: Interpolation::Linear,
        rows: 1,
        columns: 2,
        start: Some((row, 0)),
        used: 0b11,
    }
}

/// A vertex program writing two coordinates in rows 0 and 1 gives its
/// position the next row, 2, which the row is read as; what is no
/// container gives none.
#[test]
fn reads_the_row_a_vertex_program_writes_its_position_in() {
    let fed = feeding(&[input("TEXCOORD", 0), input("COLOR", 1)]);
    assert_eq!(position_row(&fed.container), Some(2));
    assert_eq!(position_row(b"not a container"), None);
}

/// The stage for row 1 validates, reads its position there and nothing
/// else, and takes the quad-mask word as user word 0.
#[test]
fn the_stage_reads_its_position_and_the_mask() {
    let stage = mask_stage(1, false);
    assert_eq!(stage.kind, Kind::Pixel);
    let container = &stage.finished.container;
    assert_eq!(&signed(container), container);
    let parsed = Container::parse(container).unwrap();
    let inputs = elements(parsed.part(Tag::ISG1)).unwrap();
    assert_eq!(inputs.len(), 1);
    assert_eq!(inputs[0].element.semantic, Semantic::Position);
    assert_eq!(inputs[0].element.start, Some((1, 0)));
    assert_eq!(elements(parsed.part(Tag::OSG1)).unwrap().len(), 0);
    assert_eq!(stage.user_words.len(), 1);
    assert_eq!(stage.user_words[0].index, 0);
    assert_eq!(stage.user_words[0].kind, WordKind::Host(HostWord::QuadMask));
    assert!(stage.finished.user_dwords >= 1);
}

/// The stage made to hide its mask's row validates and reads the mask as
/// user word 0 and the host's zero word as user word 1.
#[test]
fn the_hidden_stage_reads_the_zero_word_too() {
    let stage = mask_stage(1, true);
    let container = &stage.finished.container;
    assert_eq!(&signed(container), container);
    assert_eq!(stage.user_words.len(), 2);
    assert_eq!(stage.user_words[0].index, 0);
    assert_eq!(stage.user_words[0].kind, WordKind::Host(HostWord::QuadMask));
    assert_eq!(stage.user_words[1].index, 1);
    assert_eq!(stage.user_words[1].kind, WordKind::Host(HostWord::Zero));
    assert!(stage.finished.user_dwords >= 2);
    assert_ne!(mask_stage(1, false).finished.container, *container);
}

/// On WARP and the card, a vertex program writing its position in row 1
/// makes a pipeline with the stage for row 1, hidden or not, and none with
/// the stage for row 0.
#[test]
fn the_stage_links_in_the_position_row_alone() {
    let fed = feeding(&[input("TEXCOORD", 0)]);
    assert_eq!(position_row(&fed.container), Some(1));
    let parameters = [Root::Constants {
        register: 0,
        count: 4,
    }];
    let mut ran = false;
    for gpu in [Gpu::warp(), Gpu::new()].into_iter().flatten() {
        let built = |row: u32, hide: bool| {
            let stage = mask_stage(row, hide);
            GraphicsProgram::vertex_sampled(
                &gpu,
                [&fed.container, &stage.finished.container],
                &[],
                &parameters,
                &[],
                false,
            )
        };
        for hide in [false, true] {
            let linked = built(1, hide);
            assert!(linked.is_ok(), "{:?}", linked.err());
            assert!(built(0, hide).is_err());
        }
        ran = true;
    }
    assert!(ran);
}
