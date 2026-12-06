//! What a panel holds before it is drawn, in the one look Ravana's panels
//! share: a near-black box inside a thin edge, a strip running from pink to
//! blue along its top, and lines of one monospace face in capitals at three
//! sizes. A row has its label in light grey at the left and its value in
//! white at the right, its units and second figures dim; thin rules part
//! the sections; a history strip is a filled area beside a short
//! underlined label; a stacked bar carries the names of its parts inside
//! them. Colour carries meaning only: the frame rate is cyan, nothing
//! dropped green, the card's memory near or over its budget red, the PC's
//! memory running low amber, and the strips and bars each part's own.

/// A colour, red, green and blue.
pub(super) type Colour = [u8; 3];

/// The panel's ground.
pub(super) const GROUND: Colour = [0x15, 0x15, 0x1F];

/// The edge round the panel and the rules between sections.
pub(super) const EDGE: Colour = [0x2B, 0x2B, 0x3B];

/// The strip along the panel's top runs from the first to the second.
pub(super) const STRIP: [Colour; 2] = [[0xE8, 0x60, 0x9F], [0x5F, 0x9B, 0xFF]];

/// Labels.
pub(super) const LABEL: Colour = [0xB9, 0xB9, 0xC9];

/// Values.
pub(super) const VALUE: Colour = [0xFF, 0xFF, 0xFF];

/// Units, second figures and the machine's lines.
pub(super) const DIM: Colour = [0x78, 0x78, 0x8C];

/// The frame rate.
pub(super) const CYAN: Colour = [0x4F, 0xD6, 0xE8];

/// A figure as it should be: nothing dropped, frames generated.
pub(super) const GREEN: Colour = [0x3D, 0xDC, 0x97];

/// A figure past its line: the card's memory near or over its budget.
pub(super) const RED: Colour = [0xFF, 0x5C, 0x6C];

/// A figure near its line: the PC's memory running low, draws dropped.
pub(super) const AMBER: Colour = [0xFF, 0xB3, 0x47];

/// The processors' history.
pub(super) const PINK: Colour = [0xFF, 0x6F, 0xB1];

/// The empty part of strips and bars.
pub(super) const TRACK: Colour = [0x20, 0x20, 0x2E];

/// The sizes letters are drawn at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Size {
    /// The counter's.
    Large,
    /// The rows'.
    Plain,
    /// The machine's lines, a row that matters less, and the names in bars.
    Small,
}

/// Text in a colour.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Span {
    /// The text, in capitals, printable ASCII and the font's marks.
    pub text: String,
    /// Its colour.
    pub colour: Colour,
}

/// `text` in `colour`.
pub(super) fn span(text: &str, colour: Colour) -> Span {
    Span {
        text: text.to_owned(),
        colour,
    }
}

/// A value: `main` in `colour`, then `rest`, its units or second figures,
/// dim; `rest` left out when empty.
pub(super) fn value(main: &str, colour: Colour, rest: &str) -> Vec<Span> {
    let mut spans = vec![span(main, colour)];
    if !rest.is_empty() {
        spans.push(span(rest, DIM));
    }
    spans
}

/// A part of a stacked bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Part {
    /// Its length in 65,535ths of the bar.
    pub share: u16,
    /// Its colour.
    pub colour: Colour,
    /// Its name, drawn inside it where it fits.
    pub name: &'static str,
}

/// A line of a panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Line {
    /// Text at `size`: `left` from the left edge and `right` ending at the
    /// right edge.
    Text {
        /// The letters' size.
        size: Size,
        /// What starts at the left.
        left: Vec<Span>,
        /// What ends at the right.
        right: Vec<Span>,
    },
    /// A thin rule across, between sections.
    Rule,
    /// A history strip: `label` underlined in `colour` at the left, then
    /// `values`, oldest first and the newest at the right, as an area
    /// filled in `colour`, 255 the strip's height.
    Strip {
        /// The label.
        label: String,
        /// The values.
        values: Vec<u8>,
        /// The colour.
        colour: Colour,
    },
    /// A stacked bar across the panel: its parts from the left over the
    /// empty track.
    Bar(Vec<Part>),
}

/// A panel: its lines top down, at least `columns` letters of `size` wide.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Panel {
    /// Its least width, in letters.
    pub columns: u16,
    /// The size its width is counted in.
    pub size: Size,
    /// Its lines, top down.
    pub lines: Vec<Line>,
}

impl Panel {
    /// An empty panel at least `columns` letters of `size` wide.
    pub(super) const fn new(columns: u16, size: Size) -> Self {
        Self {
            columns,
            size,
            lines: Vec::new(),
        }
    }

    /// Adds a line of `label` in the labels' colour at the left and `value`
    /// at the right, at `size`.
    pub(super) fn row_at(&mut self, size: Size, label: &str, value: Vec<Span>) {
        self.lines.push(Line::Text {
            size,
            left: vec![span(label, LABEL)],
            right: value,
        });
    }

    /// Adds a row of `label` and `value` at the rows' size.
    pub(super) fn row(&mut self, label: &str, value: Vec<Span>) {
        self.row_at(Size::Plain, label, value);
    }

    /// Adds a line of `text` in `colour` from the left, at `size`.
    pub(super) fn note(&mut self, size: Size, text: &str, colour: Colour) {
        self.lines.push(Line::Text {
            size,
            left: vec![span(text, colour)],
            right: Vec::new(),
        });
    }

    /// Adds a thin rule.
    pub(super) fn rule(&mut self) {
        self.lines.push(Line::Rule);
    }

    /// Adds a history strip of `values` in `colour`, labelled `label`.
    pub(super) fn strip(&mut self, label: &str, values: Vec<u8>, colour: Colour) {
        self.lines.push(Line::Strip {
            label: label.to_owned(),
            values,
            colour,
        });
    }

    /// Adds a stacked bar of `parts`.
    pub(super) fn bar(&mut self, parts: Vec<Part>) {
        self.lines.push(Line::Bar(parts));
    }
}
