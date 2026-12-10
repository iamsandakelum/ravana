//! A pixel program's exports take the forms of the render targets they
//! write: its n-th export the n-th target its signature writes, by row;
//! and the forms a translation tells apart are those of the targets its
//! signature writes, the same from the rows worked out once as from the
//! container.

use super::{by_export, written, written_in, written_rows};
use crate::container::Tag;
use crate::container::tests::build;
use crate::dxil::signature::{Component, Element, Interpolation, Semantic, part};
use crate::emit::console_signature::ConsoleElement;
use crate::native::{ColourExport, ColourExports};

/// Render target `index` of four floats, in its own row.
fn target(index: u32) -> Element {
    Element {
        name: String::from("SV_Target"),
        index,
        semantic: Semantic::Target,
        component: Component::F32,
        interpolation: Interpolation::Undefined,
        rows: 1,
        columns: 4,
        start: Some((index, 0)),
        used: 0,
    }
}

/// Forms by target: 16-bit floats at 0, unsigned 16-bit normalized
/// values at 1, unsigned 16-bit integers at 2, four 32-bit values past.
fn forms() -> ColourExports {
    let mut exports = ColourExports::default();
    exports.0[0] = ColourExport::Float16;
    exports.0[1] = ColourExport::Unorm16;
    exports.0[2] = ColourExport::Uint16;
    exports
}

/// A program writing targets 2 and 0, listed in that order, takes for its
/// first export target 0's form and for its second target 2's; its exports
/// past them take four 32-bit values.
#[test]
fn exports_take_the_forms_of_the_targets_they_write() {
    let outputs = [target(2), target(0)].map(|element| ConsoleElement {
        element,
        half: false,
    });
    let made = by_export(&outputs, forms());
    assert_eq!(made.0[0], ColourExport::Float16);
    assert_eq!(made.0[1], ColourExport::Uint16);
    assert!(made.0[2..].iter().all(|&form| form == ColourExport::Full32));
}

/// A container whose signature writes targets 0 and 2 keeps their forms
/// and gives target 1 four 32-bit values; bytes that are no container,
/// and forms of four 32-bit values throughout, come back as given.
#[test]
fn keeps_the_forms_of_written_targets() {
    let data = build(&[(Tag::OSG1, part(&[target(0), target(2)], false).as_slice())]);
    let kept = written(&data, forms());
    assert_eq!(kept.0[0], ColourExport::Float16);
    assert_eq!(kept.0[1], ColourExport::Full32);
    assert_eq!(kept.0[2], ColourExport::Uint16);
    assert_eq!(written(b"no container", forms()), forms());
    let full = ColourExports::default();
    assert_eq!(written(&data, full), full);
}

/// The rows a container's signature writes, worked out once, give the
/// same forms as the container itself: rows 0 and 2 for a signature
/// writing targets 0 and 2, and none for bytes that are no container,
/// whose forms come back as given.
#[test]
fn the_rows_worked_out_once_give_the_same_forms() {
    let data = build(&[(Tag::OSG1, part(&[target(2), target(0)], false).as_slice())]);
    let rows = written_rows(&data);
    assert_eq!(rows.as_deref(), Some([0_u32, 2].as_slice()));
    assert_eq!(
        written_in(rows.as_deref(), forms()),
        written(&data, forms())
    );
    assert_eq!(written_rows(b"no container"), None);
    assert_eq!(written_in(None, forms()), forms());
    let full = ColourExports::default();
    assert_eq!(written_in(rows.as_deref(), full), full);
}
