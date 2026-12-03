//! The tests of 16-bit rows' layouts. A row alone must hold a column in
//! the low half of each dword; a packing parameter must lead with the
//! first element of its first row and of its partner's, and the elements
//! sharing their registers must follow, by row and column, in the first
//! parameter with dwords left. Partners must be the given second rows,
//! else the next free 16-bit rows in row order.

use super::packed::{HalfRows, half_rows};
use crate::dxil::signature::{Component, Element, Interpolation, Semantic};
use crate::emit::console_signature::{ConsoleElement, ConsoleSignatures};
use crate::native::{Output, PixelInput, StageIo, Usage, Vertex};

/// A 16-bit float element at row `row`, from column `column`, of
/// `columns` columns.
fn half(row: u32, column: u8, columns: u8) -> ConsoleElement {
    ConsoleElement {
        element: Element {
            name: "TEXCOORD".to_owned(),
            index: row,
            semantic: Semantic::Arbitrary,
            component: Component::F32,
            interpolation: Interpolation::Undefined,
            rows: 1,
            columns,
            start: Some((row, column)),
            used: 0,
        },
        half: true,
    }
}

/// A pixel program's 16-bit input at row `row`, packing two rows with
/// `second_row` where `packed`.
const fn input(row: u8, packed: bool, second_row: u8) -> PixelInput {
    PixelInput {
        usage: Usage::Generic,
        row,
        mask: 0xF,
        attribute: row,
        flat: false,
        half: true,
        packed,
        second_row,
    }
}

/// The 16-bit rows of a pixel program reading `inputs` of `elements`.
fn pixel_rows(inputs: Vec<PixelInput>, elements: Vec<ConsoleElement>) -> HalfRows {
    let io = StageIo::Pixel {
        inputs,
        input_address: 0,
        shader_control: 0,
        patches: Vec::new(),
    };
    let signatures = ConsoleSignatures {
        inputs: elements,
        ..ConsoleSignatures::default()
    };
    half_rows(&io, &signatures)
}

/// The rows and columns of the eight halves of the parameter `row` leads.
fn halves(rows: &HalfRows, row: u8) -> Vec<Option<(u8, u8)>> {
    (0..8).map(|half| rows.source(row, half)).collect()
}

/// A row alone holds a column in the low half of each dword, and nothing
/// in the high ones.
#[test]
fn a_row_alone_holds_low_halves() {
    let rows = pixel_rows(vec![input(1, false, 1)], vec![half(1, 0, 4)]);
    assert!(rows.holds(1));
    assert!(!rows.holds(2));
    assert_eq!(
        halves(&rows, 1),
        [
            Some((1, 0)),
            None,
            Some((1, 1)),
            None,
            Some((1, 2)),
            None,
            Some((1, 3)),
            None
        ]
    );
}

/// A packing parameter leads with its first row's first element and its
/// partner's, a three-column element leaving its last high half empty;
/// the elements behind them follow by row and column in the first
/// parameter with dwords left, the second parameter taking what the first
/// has no room for. The second row given and the one left out agree.
#[test]
fn packing_parameters_place_elements_behind_others_after_them() {
    let elements = vec![
        half(1, 0, 2),
        half(1, 2, 2),
        half(2, 0, 4),
        half(3, 0, 3),
        half(3, 3, 1),
    ];
    for second in [1, 2] {
        let rows = pixel_rows(
            vec![input(1, true, second), input(3, true, 3)],
            elements.clone(),
        );
        assert_eq!(
            halves(&rows, 1),
            [
                Some((1, 0)),
                Some((1, 1)),
                Some((2, 0)),
                Some((2, 1)),
                Some((2, 2)),
                Some((2, 3)),
                Some((1, 2)),
                Some((1, 3))
            ]
        );
        assert_eq!(
            halves(&rows, 3),
            [
                Some((3, 0)),
                Some((3, 1)),
                Some((3, 2)),
                None,
                Some((3, 3)),
                None,
                None,
                None
            ]
        );
    }
}

/// A vertex program's packing outputs take the next free 16-bit rows
/// after them in row order, rows an output names not free.
#[test]
fn packing_outputs_take_the_next_free_rows() {
    let output = |row: u8, parameter: u8| Output {
        usage: Usage::Generic,
        row,
        parameter,
        half: true,
        packed: true,
    };
    let io = StageIo::Vertex(Vertex {
        inputs: Vec::new(),
        outputs: vec![output(2, 0), output(1, 1)],
        user_sgprs: 0,
        fetch: false,
        vgpr_components: 0,
        clip_control: 0,
    });
    let signatures = ConsoleSignatures {
        outputs: (1..=4).map(|row| half(row, 0, 2)).collect(),
        ..ConsoleSignatures::default()
    };
    let rows = half_rows(&io, &signatures);
    assert_eq!(rows.source(1, 2), Some((3, 0)));
    assert_eq!(rows.source(2, 3), Some((4, 1)));
}
