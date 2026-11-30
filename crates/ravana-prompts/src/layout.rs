//! Word and letter legends laid out on a cap: each row set in a font's
//! outlines at its cap height, centred on its ink, rows stacked about the
//! cap's middle and all of it narrowed together when a row is too wide.

use crate::legend::Row;
use crate::outline::{At, Outline};

/// One character of a font: its outlines in ems, y up from the
/// baseline, and how far the pen moves after it.
#[derive(Debug, Clone, PartialEq)]
pub struct Glyph {
    /// Its outlines.
    pub outlines: Vec<Outline>,
    /// The pen's move, in ems.
    pub advance: f64,
}

/// A font legends are set in.
pub trait Glyphs {
    /// The glyph of `character`; `None` when the font lacks it.
    fn glyph(&self, character: char) -> Option<Glyph>;
}

/// How much narrower words of three letters or more are set than the
/// font draws them, as the game's own condensed labels are.
const CONDENSED: f64 = 0.8;

/// The gap between two rows, in parts of the taller row's cap height.
const ROW_GAP: f64 = 0.32;

/// The cap height of a font in ems: the top of its `H`.
fn cap_height(glyphs: &dyn Glyphs) -> f64 {
    glyphs
        .glyph('H')
        .and_then(|glyph| {
            glyph
                .outlines
                .iter()
                .flat_map(Outline::points)
                .map(|[_, y]| y)
                .reduce(f64::max)
        })
        .filter(|&top| top > 0.0)
        .unwrap_or(0.7)
}

/// One row set in ems, `width` times as wide as the font draws it: its
/// outlines with each glyph's outer contours running clockwise once y
/// points down, and its ink's left and right.
fn set(glyphs: &dyn Glyphs, text: &str, width: f64) -> Option<(Vec<Outline>, f64, f64)> {
    let mut outlines = Vec::new();
    let mut pen = 0.0;
    for character in text.chars() {
        let glyph = glyphs.glyph(character)?;
        let flipped: Vec<Outline> = glyph
            .outlines
            .iter()
            .map(|outline| outline.map(|[x, y]| [x * width + pen, -y]))
            .collect();
        let largest = flipped
            .iter()
            .map(Outline::turning)
            .reduce(|a, b| if b.abs() > a.abs() { b } else { a })
            .unwrap_or(0.0);
        if largest < 0.0 {
            outlines.extend(flipped.iter().map(Outline::reversed));
        } else {
            outlines.extend(flipped);
        }
        pen += glyph.advance * width;
    }
    let (left, right) = outlines
        .iter()
        .flat_map(Outline::points)
        .fold((f64::MAX, f64::MIN), |(low, high), [x, _]| {
            (low.min(x), high.max(x))
        });
    (left <= right).then_some((outlines, left, right))
}

/// `rows` set in `glyphs` about `centre`, each at its cap height times
/// `scale`, all narrowed together so that no row is wider than `width`;
/// outer contours clockwise on screen, holes the other way. `None` when a
/// character has no glyph.
#[must_use]
pub fn text(
    glyphs: &dyn Glyphs,
    rows: &[Row],
    centre: At,
    scale: f64,
    width: f64,
) -> Option<Vec<Outline>> {
    let cap = cap_height(glyphs);
    let mut set_rows = Vec::with_capacity(rows.len());
    let mut fit: f64 = 1.0;
    for row in rows {
        let width_of_row = if row.text.chars().count() >= 3 {
            CONDENSED
        } else {
            1.0
        };
        let (outlines, left, right) = set(glyphs, row.text, width_of_row)?;
        let units = row.cap * scale / cap;
        let wide = (right - left) * units;
        if wide > width {
            fit = fit.min(width / wide);
        }
        set_rows.push((outlines, left, right, units));
    }
    let caps: Vec<f64> = rows.iter().map(|row| row.cap * scale * fit).collect();
    let tallest = caps.iter().copied().fold(0.0, f64::max);
    let gap = tallest * ROW_GAP;
    let count = f64::from(u32::try_from(caps.len()).ok()?);
    let total = caps.iter().sum::<f64>() + gap * (count - 1.0).max(0.0);
    let mut top = centre[1] - total / 2.0;
    let mut placed = Vec::new();
    for ((outlines, left, right, units), cap) in set_rows.into_iter().zip(caps) {
        let size = units * fit;
        let baseline = top + cap;
        let middle = f64::midpoint(left, right);
        placed.extend(outlines.iter().map(|outline| {
            outline.map(|[x, y]| [centre[0] + (x - middle) * size, baseline + y * size])
        }));
        top = baseline + gap;
    }
    Some(placed)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::{Glyph, Glyphs, text};
    use crate::legend::Row;
    use crate::outline::{Outline, bounds};

    /// A font whose every character is a square 0.7 em high with a square
    /// hole, its outer contour clockwise with y up, as TrueType has them.
    pub(crate) struct Squares;

    impl Glyphs for Squares {
        fn glyph(&self, character: char) -> Option<Glyph> {
            if character == '\u{E000}' {
                return None;
            }
            let outer = Outline::polygon(&[[0.0, 0.0], [0.0, 0.7], [0.5, 0.7], [0.5, 0.0]]);
            let hole = Outline::polygon(&[[0.1, 0.1], [0.4, 0.1], [0.4, 0.6], [0.1, 0.6]]);
            Some(Glyph {
                outlines: vec![outer, hole],
                advance: 0.6,
            })
        }
    }

    /// A letter stands at its cap height, centred, its outline clockwise
    /// on screen and its hole the other way.
    #[test]
    fn a_letter_stands_centred_at_its_height() {
        let rows = [Row {
            text: "A",
            cap: 25.5,
        }];
        let placed = text(&Squares, &rows, [32.0, 30.0], 1.0, 44.0).unwrap();
        let (low, high) = bounds(&placed).unwrap();
        assert!((high[1] - low[1] - 25.5).abs() < 1e-9);
        assert!((f64::midpoint(low[0], high[0]) - 32.0).abs() < 1e-9);
        assert!((f64::midpoint(low[1], high[1]) - 30.0).abs() < 1e-9);
        assert!(placed[0].turning() > 0.0);
        assert!(placed[1].turning() < 0.0);
    }

    /// A long word is narrowed to the width, and two rows stack about the
    /// middle; a character the font lacks gives nothing.
    #[test]
    fn words_narrow_and_rows_stack() {
        let rows = [Row {
            text: "ABCDEFGHIJ",
            cap: 17.0,
        }];
        let placed = text(&Squares, &rows, [32.0, 30.0], 1.0, 44.0).unwrap();
        let (low, high) = bounds(&placed).unwrap();
        assert!((high[0] - low[0] - 44.0).abs() < 1e-9);
        let two = [
            Row {
                text: "NUM",
                cap: 9.5,
            },
            Row {
                text: "8",
                cap: 20.0,
            },
        ];
        let placed = text(&Squares, &two, [32.0, 30.0], 1.0, 44.0).unwrap();
        let (low, high) = bounds(&placed).unwrap();
        assert!((f64::midpoint(low[1], high[1]) - 30.0).abs() < 1e-9);
        assert!(high[1] - low[1] > 29.5);
        let missing = [Row {
            text: "\u{E000}",
            cap: 20.0,
        }];
        assert!(text(&Squares, &missing, [0.0, 0.0], 1.0, 44.0).is_none());
    }
}
