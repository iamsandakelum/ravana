//! What a panel holds before it is drawn, in the one look Ravana's panels
//! share: a warm near-black box inside a thin edge, a strip running from
//! gold through ember to maroon along its top, and lines of one monospace
//! face in capitals at three sizes. A row has its label in light grey at
//! the left and its value in white at the right, its units and second
//! figures dim; a section opens under its title, a thin rule running on
//! from it; a history strip is a filled area across the panel under a short
//! underlined label; a stacked bar carries the names of its parts inside
//! them. The colours are Ravana's own, gold and sapphire on the warm
//! ground, and carry meaning only: the frame rate and the sections' titles
//! in gold, frame generation's rate in sapphire, a figure near its line in
//! ember and past it in crimson, and the strips and bars each part's own.

/// A colour, red, green and blue.
pub(super) type Colour = [u8; 3];

/// The panel's ground, a warm near-black.
pub(super) const GROUND: Colour = [0x13, 0x10, 0x0D];

/// The edge round the panel and the rules between sections.
pub(super) const EDGE: Colour = [0x3B, 0x2F, 0x24];

/// The empty part of strips and bars.
pub(super) const TRACK: Colour = [0x24, 0x1D, 0x17];

/// Labels, a warm light grey.
pub(super) const LABEL: Colour = [0xD2, 0xC7, 0xB8];

/// Values, a warm white.
pub(super) const VALUE: Colour = [0xFB, 0xF7, 0xF0];

/// Units, second figures and the machine's lines.
pub(super) const DIM: Colour = [0x8C, 0x80, 0x72];

/// Gold: the frame rate and the sections' titles.
pub(super) const GOLD: Colour = [0xFF, 0xC2, 0x3D];

/// Sapphire: the rate frame generation shows.
pub(super) const SAPPHIRE: Colour = [0x6E, 0x9B, 0xFF];

/// Ember: a figure near its line, the PC's memory running low, draws
/// dropped.
pub(super) const EMBER: Colour = [0xFF, 0x8A, 0x3D];

/// Crimson: a figure past its line, the card's memory near or over its
/// budget.
pub(super) const CRIMSON: Colour = [0xF0, 0x47, 0x5C];

/// Sand: a series of its own in the strips and bars.
pub(super) const SAND: Colour = [0xE0, 0xC9, 0x9A];

/// Maroon: a series of its own, and the strip's far end.
pub(super) const MAROON: Colour = [0x9E, 0x1B, 0x42];

/// The strip along the panel's top runs through these, left to right.
pub(super) const STRIP: [Colour; 3] = [GOLD, EMBER, MAROON];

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

/// How much room a panel leaves inside its edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Padding {
    /// Room all round, for the panels of many lines.
    Roomy,
    /// Thin above and below, for the counter's one line.
    Slim,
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
    /// A section's title in gold, small, and a thin rule running on from it
    /// to the right edge.
    Heading(String),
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

/// A panel: its lines top down, at least `columns` letters of `size` wide,
/// with `padding` inside its edge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Panel {
    /// Its least width, in letters.
    pub columns: u16,
    /// The size its width is counted in.
    pub size: Size,
    /// The room inside its edge.
    pub padding: Padding,
    /// Its lines, top down.
    pub lines: Vec<Line>,
}

impl Panel {
    /// An empty panel at least `columns` letters of `size` wide, with room
    /// all round.
    pub(super) const fn new(columns: u16, size: Size) -> Self {
        Self {
            columns,
            size,
            padding: Padding::Roomy,
            lines: Vec::new(),
        }
    }

    /// An empty panel at least `columns` letters of `size` wide, thin above
    /// and below.
    pub(super) const fn slim(columns: u16, size: Size) -> Self {
        Self {
            columns,
            size,
            padding: Padding::Slim,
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
        self.line(size, vec![span(text, colour)]);
    }

    /// Adds a line of `spans` from the left, at `size`.
    pub(super) fn line(&mut self, size: Size, spans: Vec<Span>) {
        self.lines.push(Line::Text {
            size,
            left: spans,
            right: Vec::new(),
        });
    }

    /// Adds a section's title, `title`, with a rule running on from it.
    pub(super) fn heading(&mut self, title: &str) {
        self.lines.push(Line::Heading(title.to_owned()));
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
