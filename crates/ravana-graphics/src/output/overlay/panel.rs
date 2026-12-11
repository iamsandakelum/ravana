//! What a panel holds before it is drawn, in the one look Ravana's panels
//! share: a warm near-black box inside a thin edge, a strip running from
//! gold through ember to maroon along its top, and lines of one monospace
//! face in capitals, all as large as the rows. A row has its label in
//! light grey at the left and its value in white at the right, its units
//! and second figures quieter; a section opens under its gold title, a thin
//! rule running on from it; a history strip is a filled area across the
//! panel under a short underlined label; a stacked bar carries the names of
//! its parts inside them; a row of tabs stands over a rule, the open tab
//! framed and joined to what lies under it; a meter fills from its left in
//! the strip's colours, its figure after it; the foot carries Ravana's name
//! and, where it has room, where Ravana is made. The colours are Ravana's own,
//! gold and sapphire on the warm ground, and carry meaning only: the frame
//! rate and the sections' titles in gold, frame generation's rate in
//! sapphire, a figure near its line in ember and past it in crimson, and
//! the strips and bars each part's own.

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

/// Units and second figures, a quieter warm grey that still reads clearly
/// on the ground.
pub(super) const DIM: Colour = [0xAD, 0xA1, 0x91];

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

/// Text in a colour.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Span {
    /// The text, printable ASCII and the font's marks, drawn in capitals
    /// unless `exact`.
    pub text: String,
    /// Its colour.
    pub colour: Colour,
    /// Whether its letters keep their case, as text the player typed does.
    pub exact: bool,
}

/// `text` in `colour`, in capitals.
pub(super) fn span(text: &str, colour: Colour) -> Span {
    Span {
        text: text.to_owned(),
        colour,
        exact: false,
    }
}

/// `text` in `colour`, its letters keeping their case.
pub(super) fn typed(text: &str, colour: Colour) -> Span {
    Span {
        exact: true,
        ..span(text, colour)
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

/// What a piece of a row of tabs is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TabKind {
    /// A key cap: its letters in a small box of their own.
    Cap,
    /// The open tab: framed on its top and sides, a shade lighter than the
    /// ground, and open into what lies under it.
    Open,
    /// Another tab: its letters on the ground over the rule.
    Shut,
    /// A mark that more tabs lie past the cut end.
    Mark,
}

/// A piece of a row of tabs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Tab {
    /// Where it starts, in letters from the left margin.
    pub at: u32,
    /// Its letters in their colour.
    pub span: Span,
    /// What it is.
    pub kind: TabKind,
}

impl Tab {
    /// The letters it takes: a mark its own, a tab or a key cap a letter of
    /// room on either side too.
    pub(super) fn width(&self) -> u32 {
        let letters = u32::try_from(self.span.text.chars().count()).unwrap_or(u32::MAX);
        match self.kind {
            TabKind::Mark => letters,
            TabKind::Cap | TabKind::Open | TabKind::Shut => letters.saturating_add(2),
        }
    }
}

/// A line of a panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Line {
    /// Text: `left` from the left edge and `right` ending at the right
    /// edge.
    Text {
        /// What starts at the left.
        left: Vec<Span>,
        /// What ends at the right.
        right: Vec<Span>,
    },
    /// A section's title in gold, as large as a row, and a thin rule
    /// running on from it to the right edge.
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
    /// A row of tabs over a rule across the panel, the rule broken under
    /// the open tab, which opens into what lies under it.
    Tabs(Vec<Tab>),
    /// A meter as tall as a row's capitals across the panel, filled from
    /// its left in the colours of the strip along the panel's top to
    /// `reached` thousandths of its length over the empty track, and
    /// `right` ending at the right edge, a letter after it.
    Meter {
        /// How far it is filled, in thousandths.
        reached: u16,
        /// What ends at the right, its figure.
        right: Vec<Span>,
    },
    /// The foot: `left` from the left edge and, where the line has room
    /// for both [`CREDIT_GAP`] letters apart, `credit` ending at the right
    /// edge; the credit never widens the panel and goes before anything
    /// else when the panel is narrow.
    Foot {
        /// What starts at the left, Ravana's name.
        left: Vec<Span>,
        /// What ends at the right where it fits.
        credit: Vec<Span>,
    },
}

/// The fewest letters between the foot's left and its credit.
pub(super) const CREDIT_GAP: u32 = 2;

/// Where Ravana is made, as the foot credits it: the heart in crimson,
/// the words dim.
pub(super) fn credit() -> Vec<Span> {
    vec![
        span("MADE WITH ", DIM),
        span("♥", CRIMSON),
        span(" IN SRI LANKA", DIM),
    ]
}

/// The label of a row whose left side is `left`: its text, any coloured
/// mark before it left out.
pub(super) fn label_of(left: &[Span]) -> String {
    let text: String = left.iter().map(|span| span.text.as_str()).collect();
    text.strip_prefix("● ").map_or(text.clone(), str::to_owned)
}

/// A panel: its lines top down, at least `columns` letters wide, every
/// line's letters as large as the rows'; in groups each ranked by how
/// readily it goes when the panel must be shorter, and in one column or
/// two.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Panel {
    /// Its least width, in letters.
    pub columns: u16,
    /// Its lines, top down.
    pub lines: Vec<Line>,
    /// Where each group of lines starts and its rank: a group of a higher
    /// rank goes before one of a lower when the panel must be shorter, and
    /// one of rank 0, as the lines before the first group, never does.
    pub ranks: Vec<(usize, u8)>,
    /// The line its second column starts at; 0 for one column.
    pub fold: usize,
}

impl Panel {
    /// An empty panel at least `columns` letters wide.
    pub(super) const fn new(columns: u16) -> Self {
        Self {
            columns,
            lines: Vec::new(),
            ranks: Vec::new(),
            fold: 0,
        }
    }

    /// Starts a group of lines of rank `rank`, from the next line on.
    pub(super) fn rank(&mut self, rank: u8) {
        self.ranks.push((self.lines.len(), rank));
    }

    /// The rank of the line at `index`.
    pub(super) fn rank_of(&self, index: usize) -> u8 {
        self.ranks
            .iter()
            .rev()
            .find(|&&(from, _)| from <= index)
            .map_or(0, |&(_, rank)| rank)
    }

    /// The highest rank of its lines; 0 when none can go.
    pub(super) fn least_useful(&self) -> u8 {
        (0..self.lines.len())
            .map(|index| self.rank_of(index))
            .max()
            .unwrap_or(0)
    }

    /// It without its lines of rank `rank` and above, in one column; as it
    /// is for rank 0.
    pub(super) fn without(&self, rank: u8) -> Self {
        if rank == 0 {
            return self.clone();
        }
        let mut kept = Self::new(self.columns);
        let mut last = None;
        for (index, line) in self.lines.iter().enumerate() {
            let own = self.rank_of(index);
            if own >= rank {
                continue;
            }
            if last != Some(own) {
                kept.ranks.push((kept.lines.len(), own));
                last = Some(own);
            }
            kept.lines.push(line.clone());
        }
        kept
    }

    /// It without its rows labelled as one of `labels`, its groups kept as
    /// they were, in one column.
    pub(super) fn without_rows(&self, labels: &[String]) -> Self {
        let mut kept = Self::new(self.columns);
        let mut last = None;
        for (index, line) in self.lines.iter().enumerate() {
            if let Line::Text { left, .. } = line
                && labels.contains(&label_of(left))
            {
                continue;
            }
            let own = self.rank_of(index);
            if last != Some(own) {
                kept.ranks.push((kept.lines.len(), own));
                last = Some(own);
            }
            kept.lines.push(line.clone());
        }
        kept
    }

    /// Where its groups and sections start: each group's first line and
    /// each title's, the first line left out.
    pub(super) fn starts(&self) -> Vec<usize> {
        let mut starts: Vec<usize> = self
            .lines
            .iter()
            .enumerate()
            .filter(|(_, line)| matches!(line, Line::Heading(_)))
            .map(|(index, _)| index)
            .chain(self.ranks.iter().map(|&(from, _)| from))
            .filter(|&index| index > 0 && index < self.lines.len())
            .collect();
        starts.sort_unstable();
        starts.dedup();
        starts
    }

    /// Adds a row of `label` in the labels' colour at the left and `value`
    /// at the right.
    pub(super) fn row(&mut self, label: &str, value: Vec<Span>) {
        self.lines.push(Line::Text {
            left: vec![span(label, LABEL)],
            right: value,
        });
    }

    /// Adds a line of `text` in `colour` from the left.
    pub(super) fn note(&mut self, text: &str, colour: Colour) {
        self.lines.push(Line::Text {
            left: vec![span(text, colour)],
            right: Vec::new(),
        });
    }

    /// Adds the foot: Ravana's name and version in sand at the left, and
    /// where it fits the credit at the right, [`credit`].
    pub(super) fn foot(&mut self) {
        self.lines.push(Line::Foot {
            left: vec![span(ravana_core::panel::BRAND, SAND)],
            credit: credit(),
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

    /// Adds a meter filled to `reached` thousandths, `right` after it.
    pub(super) fn meter(&mut self, reached: u16, right: Vec<Span>) {
        self.lines.push(Line::Meter { reached, right });
    }
}
