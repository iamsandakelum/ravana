//! How a pixel program hands its render targets' colours to the colour
//! block for the pipeline it runs in. The console's driver picks each
//! target's form from the target's format when it builds a pipeline and
//! patches the program's export for it, from a table of ten forms the
//! program carries for each export: its 32-bit forms for 32-bit formats,
//! halves for formats of 16 bits a channel or fewer, a float's halves
//! rounded toward zero. The pipeline names the forms by its targets'
//! places; the program numbers its exports over the targets it writes, so
//! its n-th export writes the n-th target its signature writes, by row.

use super::console_signature::{ConsoleElement, elements};
use crate::container::{Container, Tag};
use crate::dxil::signature::Semantic;
use crate::native::ColourExports;

/// The rows of the render targets `outputs` write, in order.
fn target_rows(outputs: &[ConsoleElement]) -> Vec<u32> {
    let mut rows: Vec<u32> = outputs
        .iter()
        .filter(|console| console.element.semantic == Semantic::Target)
        .filter_map(|console| console.element.start.map(|(row, _)| row))
        .collect();
    rows.sort_unstable();
    rows.dedup();
    rows
}

/// The form `exports` gives the target in `row`; four 32-bit values past
/// the eight.
fn at_row(exports: ColourExports, row: u32) -> crate::native::ColourExport {
    usize::try_from(row)
        .ok()
        .and_then(|row| exports.0.get(row))
        .copied()
        .unwrap_or_default()
}

/// The form of each export of a pixel program whose outputs are `outputs`,
/// from `exports`, the forms by target: its n-th export takes the form of
/// the n-th target it writes, by row.
pub(crate) fn by_export(outputs: &[ConsoleElement], exports: ColourExports) -> ColourExports {
    let mut made = ColourExports::default();
    for (slot, row) in made.0.iter_mut().zip(target_rows(outputs)) {
        *slot = at_row(exports, row);
    }
    made
}

/// The forms `exports` gives the targets the pixel program in the
/// container `data` writes, by its output signature, every other target's
/// four 32-bit values: the forms a translation of it tells apart. Where
/// the container or its signature does not read, `exports` as given.
pub fn written(data: &[u8], exports: ColourExports) -> ColourExports {
    if exports.full() {
        return exports;
    }
    written_in(written_rows(data).as_deref(), exports)
}

/// The rows of the render targets the pixel program in the container
/// `data` writes, by its output signature; none where the container or its
/// signature does not read.
pub fn written_rows(data: &[u8]) -> Option<Vec<u32>> {
    let container = Container::parse(data).ok()?;
    let outputs = elements(container.part(Tag::OSG1)).ok()?;
    Some(target_rows(&outputs))
}

/// [`written`] for a container whose signature writes the targets in
/// `rows`, worked out once by [`written_rows`]: `exports` as given where
/// it gives every target four 32-bit values or `rows` is none.
pub fn written_in(rows: Option<&[u32]>, exports: ColourExports) -> ColourExports {
    if exports.full() {
        return exports;
    }
    let Some(rows) = rows else {
        return exports;
    };
    let mut kept = ColourExports::default();
    for &row in rows {
        if let Some(slot) = usize::try_from(row)
            .ok()
            .and_then(|row| kept.0.get_mut(row))
        {
            *slot = at_row(exports, row);
        }
    }
    kept
}

#[cfg(test)]
mod tests;
