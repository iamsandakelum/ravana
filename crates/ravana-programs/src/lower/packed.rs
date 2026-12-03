//! Rows of 16-bit inputs and outputs. The console gives every 16-bit
//! element whole dwords. A row alone holds a channel in the low half of
//! each dword; a parameter packing two rows a dword leads with the first
//! element of its first row, then the first element of its second, and an
//! element sharing a register behind another follows in the first
//! parameter, by row and column, with whole dwords left. Each half of a
//! parameter's four dwords comes from one column of one row, or from none.

use crate::dxil::signature::Semantic;
use crate::emit::console_signature::{ConsoleElement, ConsoleSignatures};
use crate::native::{Output, PixelInput, StageIo};

/// The halves of a parameter's four dwords.
const HALVES: usize = 8;

/// The dwords of a parameter.
const DWORDS: u8 = 4;

/// The row and column each half of a parameter comes from.
type Halves = [Option<(u8, u8)>; HALVES];

/// A stage's 16-bit rows: a pixel program's inputs, or the per-vertex
/// outputs of a vertex or mesh program.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct HalfRows {
    /// Each 16-bit row with where its parameter's halves come from.
    rows: Vec<(u8, Halves)>,
}

impl HalfRows {
    /// Whether row `row` is in 16 bits.
    pub(super) fn holds(&self, row: u8) -> bool {
        self.rows.iter().any(|&(first, _)| first == row)
    }

    /// The row and column half `half` of the parameter that 16-bit row
    /// `row` leads comes from; none for padding and a row not in 16 bits.
    pub(super) fn source(&self, row: u8, half: u8) -> Option<(u8, u8)> {
        self.rows
            .iter()
            .find(|&&(first, _)| first == row)
            .and_then(|(_, halves)| halves.get(usize::from(half)).copied().flatten())
    }
}

/// An element placed in a parameter's dwords.
#[derive(Debug, Clone, Copy)]
struct Placed {
    /// Its row.
    row: u8,
    /// Its first column.
    column: u8,
    /// Its columns.
    columns: u8,
    /// Its first dword.
    dword: u8,
}

impl Placed {
    /// The dwords it takes, two columns a dword.
    const fn dwords(self) -> u8 {
        self.columns.div_ceil(2)
    }
}

/// The 16-bit rows of stage `io` with signatures `signatures`: a pixel
/// program's 16-bit inputs, each packing one paired with its given second
/// row or, where the stage data leaves that out, the next free 16-bit row;
/// a vertex or mesh program's 16-bit per-vertex outputs, each packing one
/// paired with the next free 16-bit row.
pub(super) fn half_rows(io: &StageIo, signatures: &ConsoleSignatures) -> HalfRows {
    match io {
        StageIo::Pixel { inputs, .. } => {
            let alone = inputs
                .iter()
                .filter(|input| input.half && !input.packed)
                .map(|input| input.row);
            rows_of(
                alone,
                &input_pairs(inputs, &signatures.inputs),
                &signatures.inputs,
            )
        }
        StageIo::Vertex(vertex) => output_rows(&vertex.outputs, &signatures.outputs),
        StageIo::Mesh(mesh) => output_rows(&mesh.outputs, &signatures.outputs),
        _ => HalfRows::default(),
    }
}

/// The 16-bit rows of a vertex or mesh program's per-vertex `outputs`
/// over the output signature `elements`.
fn output_rows(outputs: &[Output], elements: &[ConsoleElement]) -> HalfRows {
    let vertex = || {
        outputs
            .iter()
            .filter(|output| output.half && !output.per_primitive())
    };
    let alone = vertex()
        .filter(|output| !output.packed)
        .map(|output| output.row);
    let mut packing: Vec<u8> = vertex()
        .filter(|output| output.packed)
        .map(|output| output.row)
        .collect();
    packing.sort_unstable();
    let named: Vec<u8> = vertex().map(|output| output.row).collect();
    let mut free = free_rows(elements, &named);
    let pairs: Vec<(u8, Option<u8>)> = packing
        .into_iter()
        .map(|row| (row, take_after(&mut free, row)))
        .collect();
    rows_of(alone, &pairs, elements)
}

/// Each packing 16-bit input of `inputs` with its partner over the input
/// signature `elements`: its given second row, else the next free 16-bit
/// row after it, none where there is none. Rows an input names or gives as
/// a second row are not free; given rows go first, and the rest take
/// theirs in row order.
fn input_pairs(inputs: &[PixelInput], elements: &[ConsoleElement]) -> Vec<(u8, Option<u8>)> {
    let packing = || inputs.iter().filter(|input| input.half && input.packed);
    let given = |input: &&PixelInput| input.second_row != input.row;
    let named: Vec<u8> = inputs
        .iter()
        .map(|input| input.row)
        .chain(packing().filter(given).map(|input| input.second_row))
        .collect();
    let mut free = free_rows(elements, &named);
    let mut pairs: Vec<(u8, Option<u8>)> = packing()
        .filter(given)
        .map(|input| (input.row, Some(input.second_row)))
        .collect();
    let mut rest: Vec<u8> = packing()
        .filter(|input| !given(input))
        .map(|input| input.row)
        .collect();
    rest.sort_unstable();
    for row in rest {
        pairs.push((row, take_after(&mut free, row)));
    }
    pairs
}

/// The 16-bit rows of the arbitrary elements of `elements` that `named`
/// leaves out, in order.
fn free_rows(elements: &[ConsoleElement], named: &[u8]) -> Vec<u8> {
    let mut rows: Vec<u8> = elements
        .iter()
        .filter(|console| console.half && console.element.semantic == Semantic::Arbitrary)
        .filter_map(|console| console.element.start)
        .filter_map(|(row, _)| u8::try_from(row).ok())
        .filter(|row| !named.contains(row))
        .collect();
    rows.sort_unstable();
    rows.dedup();
    rows
}

/// The first row of `free` past `row`, taken from it.
fn take_after(free: &mut Vec<u8>, row: u8) -> Option<u8> {
    let place = free.iter().position(|&next| next > row)?;
    Some(free.remove(place))
}

/// The 16-bit rows `alone` and the parameters `pairs` pack over the
/// signature `elements`: a row alone holds the low half of each dword.
fn rows_of(
    alone: impl Iterator<Item = u8>,
    pairs: &[(u8, Option<u8>)],
    elements: &[ConsoleElement],
) -> HalfRows {
    let mut rows: Vec<(u8, Halves)> = alone
        .map(|row| {
            let halves = std::array::from_fn(|half| {
                (half % 2 == 0).then(|| (row, u8::try_from(half / 2).unwrap_or(u8::MAX)))
            });
            (row, halves)
        })
        .collect();
    for (row, halves) in packing(pairs, elements) {
        if !rows.iter().any(|&(first, _)| first == row) {
            rows.push((row, halves));
        }
    }
    HalfRows { rows }
}

/// Each parameter of `pairs`, a first row and its partner, with where its
/// halves come from over the signature `elements`. Where its first row has
/// elements, the lowest-column element of that row and of its partner's
/// takes the parameter's next dwords; the other elements of those rows then
/// go, by row and column, to the first parameter with enough dwords left.
fn packing(pairs: &[(u8, Option<u8>)], elements: &[ConsoleElement]) -> Vec<(u8, Halves)> {
    let mut pairs = pairs.to_vec();
    pairs.sort_unstable();
    pairs.dedup_by_key(|&mut (first, _)| first);
    let mut placed: Vec<Vec<Placed>> = vec![Vec::new(); pairs.len()];
    let mut used = vec![0_u8; pairs.len()];
    let mut aside = Vec::new();
    for ((&(first, second), placed), used) in pairs.iter().zip(&mut placed).zip(&mut used) {
        if on_row(elements, first).is_empty() {
            continue;
        }
        for row in std::iter::once(first).chain(second) {
            let mut members = on_row(elements, row).into_iter();
            let Some((column, columns)) = members.next() else {
                continue;
            };
            let lead = Placed {
                row,
                column,
                columns,
                dword: *used,
            };
            *used += lead.dwords();
            placed.push(lead);
            aside.extend(members.map(|(column, columns)| (row, column, columns)));
        }
    }
    aside.sort_unstable();
    aside.dedup();
    for (row, column, columns) in aside {
        let element = Placed {
            row,
            column,
            columns,
            dword: 0,
        };
        let Some(index) = used
            .iter()
            .position(|&taken| taken + element.dwords() <= DWORDS)
        else {
            continue;
        };
        if let (Some(placed), Some(taken)) = (placed.get_mut(index), used.get_mut(index)) {
            placed.push(Placed {
                dword: *taken,
                ..element
            });
            *taken += element.dwords();
        }
    }
    pairs
        .iter()
        .zip(placed)
        .map(|(&(first, _), placed)| (first, halves(&placed)))
        .collect()
}

/// The first column and columns of each element of `elements` at row
/// `row`, by column.
fn on_row(elements: &[ConsoleElement], row: u8) -> Vec<(u8, u8)> {
    let mut members: Vec<(u8, u8)> = elements
        .iter()
        .filter_map(|console| {
            let (first, column) = console.element.start?;
            (first == u32::from(row)).then_some((column, console.element.columns))
        })
        .collect();
    members.sort_unstable();
    members
}

/// Where each half of a parameter holding `placed` comes from: the element
/// whose dwords cover the half's, at the column the half is past its first,
/// where it has that column.
fn halves(placed: &[Placed]) -> Halves {
    std::array::from_fn(|half| {
        let half = u8::try_from(half).ok()?;
        let dword = half / 2;
        let element = placed
            .iter()
            .find(|element| (element.dword..element.dword + element.dwords()).contains(&dword))?;
        let offset = half - 2 * element.dword;
        (offset < element.columns).then_some((element.row, element.column + offset))
    })
}
