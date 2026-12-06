//! What a panel holds, before it is drawn: lines on a grid of character
//! columns, each a line of text, the title band, a thin rule between
//! sections, the head line whose first piece is in large letters, a graph
//! of bars, a history strip, or a thin bar of coloured parts with a mark;
//! and whether the panel has a frame, with Ravana's accent along its top.
//! Colour carries meaning only: labels are quiet, values plain, and the
//! accent, green, amber and red say what a figure means, as Ravana's
//! console views do.

/// A colour, red, green and blue.
pub(super) type Colour = [u8; 3];

/// The panel's ground.
pub(super) const GROUND: Colour = [13, 16, 22];

/// The title band's ground.
pub(super) const BAND: Colour = [22, 27, 37];

/// The frame and the rules between sections.
pub(super) const FRAME: Colour = [50, 58, 74];

/// Labels and quiet text.
pub(super) const QUIET: Colour = [136, 144, 158];

/// Values.
pub(super) const PLAIN: Colour = [228, 231, 238];

/// Ravana's accent: the title and the frame rate.
pub(super) const ACCENT: Colour = [84, 204, 228];

/// Well: a figure as it should be, frames generation adds.
pub(super) const DONE: Colour = [108, 204, 134];

/// A figure near its line: memory short, a long frame.
pub(super) const WARNING: Colour = [236, 184, 88];

/// A figure past its line: memory over its budget.
pub(super) const FAILED: Colour = [240, 100, 100];

/// A bar's track.
pub(super) const TRACK: Colour = [34, 40, 54];

/// The mark across a bar.
pub(super) const MARK: Colour = [236, 238, 244];

/// What a line is, which sets its height and what is drawn across it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Kind {
    /// A line of text.
    Text,
    /// The title band: its pieces on a lighter ground across the panel.
    Title,
    /// A thin rule across, between sections; no pieces.
    Rule,
    /// The head line: its first piece in large letters, each taking two
    /// columns, the others standing on its baseline.
    Head,
    /// Bars, oldest first, the newest at the right: each one's height, 255
    /// the line's, and its colour. The line is two lines high.
    Graph(Vec<(u8, Colour)>),
    /// A history strip a line high: its pieces at the left, then `values`,
    /// oldest first and the newest at the right, as a filled line in
    /// `colour`, 255 the strip's height, from the column `from`.
    Strip {
        /// The values.
        values: Vec<u8>,
        /// The colour.
        colour: Colour,
        /// The column the values start at.
        from: u16,
    },
    /// A thin bar across the panel: its parts from the left, each's length
    /// in 65,535ths of the bar and its colour, over a dim track, and a mark
    /// across at a place on the same scale; `thick` sets its height, from 1
    /// for the thinnest.
    Bar {
        /// The parts.
        parts: Vec<(u16, Colour)>,
        /// The mark's place.
        mark: Option<u16>,
        /// How thick it is.
        thick: u8,
    },
}

/// Text at a column of the grid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Piece {
    /// The column it starts at.
    pub column: u16,
    /// The text, printable ASCII and the font's marks; past the panel's
    /// edge it is cut.
    pub text: String,
    /// Its colour.
    pub colour: Colour,
}

/// A line of the panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Line {
    /// What it is.
    pub kind: Kind,
    /// Its text.
    pub pieces: Vec<Piece>,
}

/// A panel: lines on a grid `columns` characters wide.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Panel {
    /// Its width in characters.
    pub columns: u16,
    /// Its lines, top down.
    pub lines: Vec<Line>,
    /// Whether it has a frame, with the accent along its top.
    pub framed: bool,
}

/// A piece of `text` at `column` in `colour`.
pub(super) fn piece(column: u16, text: &str, colour: Colour) -> Piece {
    Piece {
        column,
        text: text.to_owned(),
        colour,
    }
}

impl Panel {
    /// An empty panel `columns` characters wide, framed or not.
    pub(super) const fn new(columns: u16, framed: bool) -> Self {
        Self {
            columns,
            lines: Vec::new(),
            framed,
        }
    }

    /// The column where `text` starts to end at the right edge.
    pub(super) fn right(&self, text: &str) -> u16 {
        let length = u16::try_from(text.chars().count()).unwrap_or(u16::MAX);
        self.columns.saturating_sub(length)
    }

    /// Adds a line of `kind` holding `pieces`.
    pub(super) fn push(&mut self, kind: Kind, pieces: Vec<Piece>) {
        self.lines.push(Line { kind, pieces });
    }

    /// Adds a line of `label`, quiet, at the left and `value` in `colour`
    /// at the right.
    pub(super) fn row(&mut self, label: &str, value: &str, colour: Colour) {
        let pieces = vec![
            piece(0, label, QUIET),
            piece(self.right(value), value, colour),
        ];
        self.push(Kind::Text, pieces);
    }

    /// Adds a line of text in `colour` alone, from the left.
    pub(super) fn note(&mut self, text: &str, colour: Colour) {
        self.push(Kind::Text, vec![piece(0, text, colour)]);
    }

    /// Adds a line with a mark in `swatch` at the left, then `label` plain,
    /// and `value` plain at the right.
    pub(super) fn swatch(&mut self, swatch: Colour, label: &str, value: &str) {
        let pieces = vec![
            piece(0, "●", swatch),
            piece(2, label, PLAIN),
            piece(self.right(value), value, PLAIN),
        ];
        self.push(Kind::Text, pieces);
    }

    /// Adds a thin rule.
    pub(super) fn rule(&mut self) {
        self.push(Kind::Rule, Vec::new());
    }

    /// Adds a thin bar of `parts` with `mark`, `thick` thick.
    pub(super) fn bar(&mut self, parts: Vec<(u16, Colour)>, mark: Option<u16>, thick: u8) {
        self.push(Kind::Bar { parts, mark, thick }, Vec::new());
    }
}
