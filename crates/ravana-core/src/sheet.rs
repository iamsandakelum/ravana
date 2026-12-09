//! A view printed once, in the look of the run's live panel: what a
//! command found or did, under a title, with header rows, blocks of rows
//! and a footer. A block may also be a band of facts in two columns, or
//! two panes side by side split by a divider, the rules above and below
//! them meeting it. On a console wide enough it is framed; on a narrower
//! one it takes the compact form, unframed; for scripts, logs and
//! `--plain` it is plain lines. A sheet never cuts its rows' text: it wraps
//! under its column instead.

use crate::panel::{
    self, BRAND, DIVIDER, FIELD, Glyphs, LABEL, Mark, NAME, NAME_TEXT, PLAIN, Palette, Piece,
    Surface, Tone,
};

/// The fewest columns a row's text is wrapped to beside its head; on a
/// narrower row the text goes under the head.
const TEXT_LEAST: usize = 10;

/// The fewest cells a gauge's bar is drawn with.
const BAR_LEAST: usize = 4;

/// How far text under a head that leaves no room beside it is set in.
const INDENT: usize = 2;

/// The columns a console is taken to have when it does not say.
const COLUMNS: usize = 80;

/// A line under a row's text: its pieces, and a detail quietly on their
/// right, which goes right-aligned on a line of its own when it does not
/// fit beside them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Under {
    /// Its pieces.
    pub text: Vec<Piece>,
    /// Its detail; empty for none.
    pub detail: String,
}

/// A row of a sheet.
#[derive(Debug, Clone, PartialEq)]
pub enum Row {
    /// A mark, a name and text, a bar when the row is a gauge, and lines
    /// under the text.
    Status {
        /// Its mark.
        mark: Mark,
        /// Its name: lower case, eleven columns at most.
        name: String,
        /// How full its bar is and the bar's tone, when it has one.
        bar: Option<(f64, Tone)>,
        /// Its text.
        text: Vec<Piece>,
        /// Lines under its text.
        more: Vec<Under>,
    },
    /// A mark, a field of five columns, such as a count or a clock, text,
    /// a detail on the right, and lines under the text.
    Timed {
        /// Its mark.
        mark: Mark,
        /// Its field.
        field: String,
        /// Its text.
        text: String,
        /// Its detail.
        detail: String,
        /// Lines under its text.
        more: Vec<Under>,
    },
    /// A mark, text and a detail on the right, such as a file and its
    /// size.
    Item {
        /// Its mark.
        mark: Mark,
        /// Its text.
        text: String,
        /// Its detail.
        detail: String,
    },
    /// Free pieces, for listings; a line too long for the row wraps under
    /// the text of status rows.
    Text(Vec<Piece>),
    /// Free pieces with a detail quietly on their right, such as a setting
    /// and what it comes to.
    Line(Under),
    /// A mark, a name, a cell for each worker in the graphic column, and
    /// text after it, on the columns of the status rows.
    Workers {
        /// Its mark.
        mark: Mark,
        /// Its name: lower case, eleven columns at most.
        name: String,
        /// A cell for each worker, filled or empty, in its tone.
        cells: Vec<Piece>,
        /// The most workers a row of its kind shows, which sets the size
        /// of its cells.
        span: usize,
        /// Its text.
        text: Vec<Piece>,
    },
}

impl Row {
    /// A row of workers: `mark`, `name`, a cell for each worker in
    /// `cells`, sized for `span` workers, and `text`.
    pub fn workers(
        mark: Mark,
        name: &str,
        cells: Vec<Piece>,
        span: usize,
        text: Vec<Piece>,
    ) -> Self {
        Self::Workers {
            mark,
            name: name.to_owned(),
            cells,
            span,
            text,
        }
    }

    /// A status row: `mark`, `name` and `text`.
    pub fn status(mark: Mark, name: &str, text: Vec<Piece>) -> Self {
        Self::Status {
            mark,
            name: name.to_owned(),
            bar: None,
            text,
            more: Vec::new(),
        }
    }

    /// A gauge: a status row with a bar filled to `fraction` in the tone
    /// of `mark`.
    pub fn gauge(mark: Mark, name: &str, fraction: f64, text: Vec<Piece>) -> Self {
        Self::Status {
            mark,
            name: name.to_owned(),
            bar: Some((fraction, mark.tone())),
            text,
            more: Vec::new(),
        }
    }

    /// A timed row: `mark`, `field`, `text` and `detail`.
    pub fn timed(mark: Mark, field: &str, text: &str, detail: &str) -> Self {
        Self::Timed {
            mark,
            field: field.to_owned(),
            text: text.to_owned(),
            detail: detail.to_owned(),
            more: Vec::new(),
        }
    }

    /// An item row: `mark`, `text` and `detail`.
    pub fn item(mark: Mark, text: &str, detail: &str) -> Self {
        Self::Item {
            mark,
            text: text.to_owned(),
            detail: detail.to_owned(),
        }
    }

    /// A row of free pieces.
    pub fn text(pieces: Vec<Piece>) -> Self {
        Self::Text(pieces)
    }

    /// A row of free pieces, `text`, with `detail` quietly on their right.
    pub fn line(text: Vec<Piece>, detail: &str) -> Self {
        Self::Line(Under {
            text,
            detail: detail.to_owned(),
        })
    }

    /// The row with `lines` added under its text; item rows, free pieces
    /// and lines take none.
    #[must_use]
    pub fn more(self, lines: Vec<Vec<Piece>>) -> Self {
        lines
            .into_iter()
            .fold(self, |row, text| row.under(text, ""))
    }

    /// The row with a line of `text` added under its text, `detail`
    /// quietly on its right; item rows, free pieces and lines take none.
    #[must_use]
    pub fn under(mut self, text: Vec<Piece>, detail: &str) -> Self {
        match &mut self {
            Self::Status { more, .. } | Self::Timed { more, .. } => more.push(Under {
                text,
                detail: detail.to_owned(),
            }),
            Self::Item { .. } | Self::Text(_) | Self::Line(_) | Self::Workers { .. } => {}
        }
        self
    }

    /// The row as lines for scripts and logs: on one line without a
    /// graphic, then each line under it with its detail.
    pub fn lines(&self) -> Vec<String> {
        row_text(self)
    }

    /// The lines the row takes `width` columns wide, as a sheet draws it.
    pub fn height(&self, width: usize) -> usize {
        row_lines(self, width, &PLAIN).len()
    }

    /// Its mark; `None` for free pieces and lines.
    pub fn mark(&self) -> Option<Mark> {
        match self {
            Self::Status { mark, .. }
            | Self::Timed { mark, .. }
            | Self::Item { mark, .. }
            | Self::Workers { mark, .. } => Some(*mark),
            Self::Text(_) | Self::Line(_) => None,
        }
    }
}

/// A fact of a band: a label quietly in its column, and a value that
/// wraps under itself.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Fact {
    /// Its label, ten columns at most; empty for a value that goes on
    /// from the fact above it.
    pub label: String,
    /// Its value.
    pub value: Vec<Piece>,
}

impl Fact {
    /// The fact `label` with `value`.
    pub fn new(label: &str, value: Vec<Piece>) -> Self {
        Self {
            label: label.to_owned(),
            value,
        }
    }

    /// Whether it says nothing at all.
    pub fn is_empty(&self) -> bool {
        self.label.is_empty() && panel::pieces_width(&self.value) == 0
    }

    /// The lines it takes `width` columns wide.
    pub fn height(&self, width: usize) -> usize {
        fact_lines(self, width, &PLAIN).len()
    }
}

/// What a block of a sheet holds.
#[derive(Debug, Clone, PartialEq)]
enum Holds {
    /// Rows across the frame.
    Rows(Vec<Row>),
    /// Facts in two columns, the right one starting where the divider of
    /// panes `split` columns in would.
    Pairs {
        /// The facts, left and right, a pair to a line or more.
        pairs: Vec<(Fact, Fact)>,
        /// The left column's width.
        split: usize,
    },
    /// Two panes side by side, drawn to one height.
    Panes {
        /// The left pane's blocks, a rule across that pane between each two.
        left: Vec<Vec<Row>>,
        /// The right pane's rows.
        right: Vec<Row>,
        /// The left pane's width.
        split: usize,
    },
}

impl Holds {
    /// Its rows, the left pane's then the right's for panes, none for
    /// facts.
    fn rows(&self) -> Vec<&Row> {
        match self {
            Self::Rows(rows) => rows.iter().collect(),
            Self::Pairs { .. } => Vec::new(),
            Self::Panes { left, right, .. } => left.iter().flatten().chain(right).collect(),
        }
    }

    /// The width of the left pane of panes; `None` for any other block.
    const fn split(&self) -> Option<usize> {
        match self {
            Self::Panes { split, .. } => Some(*split),
            Self::Rows(_) | Self::Pairs { .. } => None,
        }
    }
}

/// A block of a sheet.
#[derive(Debug, Clone, PartialEq)]
struct Block {
    /// What it holds.
    holds: Holds,
    /// Whether it goes on in the section above it, without a rule between.
    joined: bool,
}

/// A view printed once: a title, header rows, blocks of rows and a
/// footer.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sheet {
    /// What the view is or does, in lower-case words.
    words: String,
    /// What it works on, on the right of the title.
    context: String,
    /// The header's rows: each label and its value.
    header: Vec<(String, Vec<Piece>)>,
    /// The blocks, a rule between each two unless one joins the section
    /// above it.
    blocks: Vec<Block>,
    /// The footer: what the view holds or how long it took, then a hint.
    footer: Option<(Vec<Piece>, String)>,
    /// Whether its frame leaves out the credits, as on a console too low
    /// for them.
    no_credits: bool,
}

impl Sheet {
    /// An empty sheet titled `words`.
    pub fn new(words: &str) -> Self {
        Self {
            words: words.to_owned(),
            ..Self::default()
        }
    }

    /// The sheet with `text` on the right of its title.
    #[must_use]
    pub fn context(mut self, text: &str) -> Self {
        text.clone_into(&mut self.context);
        self
    }

    /// The sheet with a header row of `label` and `value`.
    #[must_use]
    pub fn label(mut self, label: &str, value: Vec<Piece>) -> Self {
        self.header.push((label.to_owned(), value));
        self
    }

    /// The sheet with a block of `rows`; an empty block is left out.
    #[must_use]
    pub fn block(mut self, rows: Vec<Row>) -> Self {
        if !rows.is_empty() {
            self.push(Holds::Rows(rows));
        }
        self
    }

    /// The sheet with a band of `pairs` of facts in two columns, the left
    /// one `split` columns wide and the right one lined up with the right
    /// pane of panes split there; an empty band is left out.
    #[must_use]
    pub fn pairs(mut self, pairs: Vec<(Fact, Fact)>, split: usize) -> Self {
        if !pairs.is_empty() {
            self.push(Holds::Pairs { pairs, split });
        }
        self
    }

    /// The sheet with two panes side by side: the left one `split`
    /// columns wide, its blocks with a rule across it between each two,
    /// and the right one with `right`, both drawn to the height of the
    /// taller, the rules above and below meeting the divider.
    #[must_use]
    pub fn panes(mut self, left: Vec<Vec<Row>>, right: Vec<Row>, split: usize) -> Self {
        let left: Vec<Vec<Row>> = left.into_iter().filter(|rows| !rows.is_empty()).collect();
        if !left.is_empty() || !right.is_empty() {
            self.push(Holds::Panes { left, right, split });
        }
        self
    }

    /// The sheet with its last block going on in the section above it,
    /// the title's for the first, without a rule between.
    #[must_use]
    pub fn joined(mut self) -> Self {
        if let Some(block) = self.blocks.last_mut() {
            block.joined = true;
        }
        self
    }

    /// Adds a block holding `holds`, after a rule.
    fn push(&mut self, holds: Holds) {
        self.blocks.push(Block {
            holds,
            joined: false,
        });
    }

    /// The sheet with a footer: `left`, then `hint` quietly on the right.
    #[must_use]
    pub fn footer(mut self, left: Vec<Piece>, hint: &str) -> Self {
        self.footer = Some((left, hint.to_owned()));
        self
    }

    /// The sheet with its frame's credits `shown`, as they are unless a
    /// console is too low for them.
    #[must_use]
    pub fn credits(mut self, shown: bool) -> Self {
        self.no_credits = !shown;
        self
    }

    /// The worst mark of its rows; the waiting mark when none has one.
    pub fn worst(&self) -> Mark {
        self.blocks
            .iter()
            .flat_map(|block| block.holds.rows())
            .filter_map(Row::mark)
            .max()
            .unwrap_or(Mark::Waiting)
    }

    /// The title's words in their tone: failed when a row failed.
    fn words(&self) -> Piece {
        let tone = if self.worst() == Mark::Failed {
            Tone::Failed
        } else {
            Tone::Plain
        };
        (tone, self.words.clone())
    }

    /// The sheet in a frame for a console `columns` wide, in the rounded
    /// set, its credits under the footer unless they are left out; every
    /// line exactly as wide as the frame. A console of
    /// [`panel::NARROWEST`] columns or fewer gets the narrowest frame.
    pub fn framed(&self, columns: usize, palette: &Palette) -> Vec<String> {
        let width = panel::frame_width(columns).unwrap_or(panel::NARROWEST);
        let inner = width - 4;
        let edged = |lines: Vec<String>| -> Vec<String> {
            lines
                .iter()
                .map(|line| panel::edge(line, palette))
                .collect()
        };
        let mut lines = vec![
            panel::top(width, palette),
            panel::edge(
                &panel::title_row(&[self.words()], &self.context, inner, palette),
                palette,
            ),
        ];
        if !self.header.is_empty() {
            lines.push(panel::rule(width, palette));
            lines.extend(edged(self.header_lines(inner, palette)));
        }
        let mut above = None;
        for block in &self.blocks {
            let below = block.holds.split().map(|split| divider(split, inner));
            if !block.joined {
                lines.push(rule_between(width, above, below, palette));
            }
            lines.extend(match &block.holds {
                Holds::Rows(rows) => edged(block_lines(rows, inner, palette)),
                Holds::Pairs { pairs, split } => {
                    edged(pairs_lines(pairs, divider(*split, inner), inner, palette))
                }
                Holds::Panes { left, right, split } => {
                    panes_lines(left, right, divider(*split, inner), inner, palette)
                }
            });
            above = below;
        }
        if let Some((left, hint)) = &self.footer {
            lines.push(rule_between(width, above, None, palette));
            lines.extend(edged(footer_lines(left, hint, inner, palette)));
            above = None;
        }
        let mut ending = if self.no_credits {
            vec![panel::base(width, palette)]
        } else {
            panel::bottom(width, palette)
        };
        if let Some(split) = above {
            let joint = (split + 3, '┴');
            let last = ending.len() - 1;
            if last > 0 {
                ending[0] = panel::split_rule(width, &[joint], palette);
            } else {
                ending[last] = base_under(width, joint, palette);
            }
        }
        lines.extend(ending);
        lines
    }

    /// The sheet unframed for a console `columns` wide, too narrow for a
    /// frame: the title with its context after it, the rows as in the
    /// frame, a blank line between blocks, and the footer wrapped, with its
    /// hint after its last line; no line reaches the console's last column.
    pub fn compact(&self, columns: usize, palette: &Palette) -> Vec<String> {
        let width = columns.saturating_sub(1).max(1);
        let mut title = vec![
            (Tone::Title, BRAND.to_owned()),
            (Tone::Quiet, String::from(" · ")),
            self.words(),
        ];
        follow(&mut title, &self.context, width);
        let mut lines = vec![trimmed(&panel::fit(&title, width, palette))];
        let mut blocks: Vec<Vec<String>> = Vec::new();
        if !self.header.is_empty() {
            blocks.push(self.header_lines(width, palette));
        }
        for block in &self.blocks {
            let mut drawn: Vec<Vec<String>> = match &block.holds {
                Holds::Rows(rows) => vec![block_lines(rows, width, palette)],
                Holds::Pairs { pairs, .. } => vec![
                    pairs
                        .iter()
                        .flat_map(|(first, second)| [first, second])
                        .filter(|fact| !fact.is_empty())
                        .flat_map(|fact| fact_lines(fact, width, palette))
                        .collect(),
                ],
                Holds::Panes { left, right, .. } => left
                    .iter()
                    .chain(std::iter::once(right))
                    .map(|rows| block_lines(rows, width, palette))
                    .collect(),
            };
            drawn.retain(|lines| !lines.is_empty());
            let mut drawn = drawn.into_iter();
            match (block.joined, blocks.last_mut(), drawn.next()) {
                (true, Some(last), Some(first)) => last.extend(first),
                (_, _, Some(first)) => blocks.push(first),
                (_, _, None) => {}
            }
            blocks.extend(drawn);
        }
        for (index, block) in blocks.iter().enumerate() {
            if index > 0 {
                lines.push(String::new());
            }
            lines.extend(block.iter().map(|line| trimmed(line)));
        }
        if let Some((left, hint)) = &self.footer {
            let mut footer = panel::wrap_pieces(left, width, width);
            if let Some(last) = footer.last_mut() {
                follow(last, hint, width);
            }
            lines.extend(
                footer
                    .iter()
                    .map(|line| trimmed(&panel::fit(line, width, palette))),
            );
        }
        lines
    }

    /// The sheet as plain lines for scripts and logs: the title and its
    /// context, the header rows, each row on a line of its own without a
    /// graphic and each line under a row on its own, and the footer and its
    /// hint, a blank line between each two parts; never wrapped and never
    /// coloured.
    pub fn lines(&self) -> Vec<String> {
        let mut title = format!("{BRAND} · {}", self.words);
        if !self.context.is_empty() {
            title.push_str(" · ");
            title.push_str(&self.context);
        }
        let mut sections = vec![vec![title]];
        if !self.header.is_empty() {
            sections.push(
                self.header
                    .iter()
                    .map(|(label, value)| trimmed(&format!("{label:<LABEL$}{}", text_of(value))))
                    .collect(),
            );
        }
        for block in &self.blocks {
            match &block.holds {
                Holds::Rows(rows) => sections.push(rows.iter().flat_map(row_text).collect()),
                Holds::Pairs { pairs, .. } => sections.push(
                    pairs
                        .iter()
                        .flat_map(|(first, second)| [first, second])
                        .filter(|fact| !fact.is_empty())
                        .map(|fact| {
                            trimmed(&format!("{:<LABEL$}{}", fact.label, text_of(&fact.value)))
                        })
                        .collect(),
                ),
                Holds::Panes { left, right, .. } => sections.extend(
                    left.iter()
                        .chain(std::iter::once(right))
                        .filter(|rows| !rows.is_empty())
                        .map(|rows| rows.iter().flat_map(row_text).collect()),
                ),
            }
        }
        if let Some((left, hint)) = &self.footer {
            let mut footer = text_of(left);
            if !hint.is_empty() {
                footer.push_str("  ");
                footer.push_str(hint);
            }
            sections.push(vec![footer]);
        }
        sections.join(&String::new())
    }

    /// The sheet as `surface` shows it: framed on a console wide enough,
    /// compact on a narrower one, plain lines otherwise; in its glyphs.
    pub fn draw(&self, surface: &Surface) -> Vec<String> {
        let lines = match surface {
            Surface::Console { .. } => {
                let columns = surface
                    .size()
                    .map_or(COLUMNS, |(columns, _)| usize::from(columns));
                if panel::frame_width(columns).is_some() {
                    self.framed(columns, surface.palette())
                } else {
                    self.compact(columns, surface.palette())
                }
            }
            Surface::Lines { .. } => self.lines(),
        };
        let glyphs: Glyphs = surface.glyphs();
        lines.iter().map(|line| glyphs.draw(line)).collect()
    }

    /// The header's rows, each `inner` columns wide: the label in its
    /// column and the value wrapped under itself.
    fn header_lines(&self, inner: usize, palette: &Palette) -> Vec<String> {
        self.header
            .iter()
            .flat_map(|(label, value)| fact_lines(&Fact::new(label, value.clone()), inner, palette))
            .collect()
    }
}

/// The lines of `fact`, each `width` columns wide: its label quietly in
/// its column and its value wrapped under itself; on a line too narrow for
/// both, the value goes under the label.
fn fact_lines(fact: &Fact, width: usize, palette: &Palette) -> Vec<String> {
    if width < LABEL + TEXT_LEAST {
        let head = panel::fit(&[(Tone::Quiet, fact.label.clone())], width, palette);
        return stacked(head, &fact.value, "", &[], width, palette);
    }
    let room = width - LABEL;
    panel::wrap_pieces(&fact.value, room, room)
        .iter()
        .enumerate()
        .map(|(index, line)| {
            if index == 0 {
                panel::label_row(&fact.label, line, width, palette)
            } else {
                format!("{}{}", " ".repeat(LABEL), panel::fit(line, room, palette))
            }
        })
        .collect()
}

/// The width of a left pane or column asked to be `split` columns wide
/// in a frame `inner` columns wide inside, leaving room for the divider.
fn divider(split: usize, inner: usize) -> usize {
    split.min(inner.saturating_sub(DIVIDER))
}

/// The lines a pair of facts takes in a band `inner` columns wide inside
/// whose left column is `split` wide, as the band draws it.
pub fn pair_height(first: &Fact, second: &Fact, split: usize, inner: usize) -> usize {
    pair_lines(first, second, divider(split, inner), inner, &PLAIN).len()
}

/// The lines of a band of `pairs` of facts, each `inner` columns wide.
fn pairs_lines(
    pairs: &[(Fact, Fact)],
    split: usize,
    inner: usize,
    palette: &Palette,
) -> Vec<String> {
    pairs
        .iter()
        .flat_map(|(first, second)| pair_lines(first, second, split, inner, palette))
        .collect()
}

/// The lines of a pair of facts, each `inner` columns wide: the first in
/// the left `split` columns and the second where the right pane of panes
/// split there starts, as tall as the taller; a first fact whose second
/// says nothing takes the whole line.
fn pair_lines(
    first: &Fact,
    second: &Fact,
    split: usize,
    inner: usize,
    palette: &Palette,
) -> Vec<String> {
    if second.is_empty() {
        return fact_lines(first, inner, palette);
    }
    let right = inner - split - DIVIDER;
    let gap = " ".repeat(DIVIDER);
    let left_lines = fact_lines(first, split, palette);
    let right_lines = fact_lines(second, right, palette);
    (0..left_lines.len().max(right_lines.len()))
        .map(|index| {
            let left_line = left_lines
                .get(index)
                .cloned()
                .unwrap_or_else(|| " ".repeat(split));
            let right_line = right_lines
                .get(index)
                .cloned()
                .unwrap_or_else(|| " ".repeat(right));
            format!("{left_line}{gap}{right_line}")
        })
        .collect()
}

/// The lines of two panes in a frame `inner` columns wide inside, each
/// with the frame's edges: the left pane `split` columns wide with its
/// blocks and a rule across it between each two, the right one with its
/// rows, the shorter pane filled out with blank lines to the taller's
/// height.
fn panes_lines(
    left: &[Vec<Row>],
    right: &[Row],
    split: usize,
    inner: usize,
    palette: &Palette,
) -> Vec<String> {
    let width = inner - split - DIVIDER;
    let mut lefts: Vec<Option<String>> = Vec::new();
    for (index, block) in left.iter().enumerate() {
        if index > 0 {
            lefts.push(None);
        }
        lefts.extend(block_lines(block, split, palette).into_iter().map(Some));
    }
    let rights = block_lines(right, width, palette);
    (0..lefts.len().max(rights.len()))
        .map(|index| {
            let right_line = rights
                .get(index)
                .cloned()
                .unwrap_or_else(|| " ".repeat(width));
            match lefts.get(index) {
                Some(None) => panel::left_rule(split, &right_line, palette),
                Some(Some(left_line)) => panel::panes(left_line, &right_line, palette),
                None => panel::panes(&" ".repeat(split), &right_line, palette),
            }
        })
        .collect()
}

/// The rule of a frame `width` columns wide between two blocks: plain, or
/// meeting the divider of panes ending `above` it or starting `below` it,
/// each the width of its left pane, crossing it where the two are one.
fn rule_between(
    width: usize,
    above: Option<usize>,
    below: Option<usize>,
    palette: &Palette,
) -> String {
    let joints: Vec<(usize, char)> = match (above, below) {
        (None, None) => return panel::rule(width, palette),
        (Some(above), Some(below)) if above == below => vec![(above + 3, '┼')],
        (above, below) => above
            .map(|split| (split + 3, '┴'))
            .into_iter()
            .chain(below.map(|split| (split + 3, '┬')))
            .collect(),
    };
    panel::split_rule(width, &joints, palette)
}

/// The bottom edge of a frame `width` columns wide that ends under panes,
/// `joint` where their divider meets it.
fn base_under(width: usize, joint: (usize, char), palette: &Palette) -> String {
    let line: String = (1..width.saturating_sub(1))
        .map(|column| if column == joint.0 { joint.1 } else { '─' })
        .collect();
    palette.paint(Tone::Quiet, &format!("╰{line}╯"))
}

/// Adds `text` after `pieces`, quietly behind a separator, when it fits
/// in `width` columns with them.
fn follow(pieces: &mut Vec<Piece>, text: &str, width: usize) {
    if !text.is_empty() && panel::pieces_width(pieces) + 3 + text.chars().count() <= width {
        pieces.push((Tone::Quiet, format!(" · {text}")));
    }
}

/// The footer's lines in a frame, each `inner` columns wide: `left`
/// wrapped, and `hint` quietly on the right of its last line, left out
/// whole when it does not fit there after a space.
fn footer_lines(left: &[Piece], hint: &str, inner: usize, palette: &Palette) -> Vec<String> {
    let wrapped = panel::wrap_pieces(left, inner, inner);
    let last = wrapped.len() - 1;
    wrapped
        .iter()
        .enumerate()
        .map(|(index, line)| {
            if index == last {
                panel::spread(line, &[(Tone::Quiet, hint.to_owned())], inner, palette)
            } else {
                panel::fit(line, inner, palette)
            }
        })
        .collect()
}

/// `line` without the spaces at its end.
fn trimmed(line: &str) -> String {
    line.trim_end_matches(' ').to_owned()
}

/// The text of `pieces`, without their tones, glue shown as spaces.
fn text_of(pieces: &[Piece]) -> String {
    pieces
        .iter()
        .map(|(_, text)| text.as_str())
        .collect::<String>()
        .replace('\u{a0}', " ")
}

/// The lines of the rows of `block`, each `inner` columns wide.
fn block_lines(block: &[Row], inner: usize, palette: &Palette) -> Vec<String> {
    block
        .iter()
        .flat_map(|row| row_lines(row, inner, palette))
        .collect()
}

/// The lines of `row`, each `inner` columns wide.
fn row_lines(row: &Row, inner: usize, palette: &Palette) -> Vec<String> {
    match row {
        Row::Status {
            mark,
            name,
            bar,
            text,
            more,
        } => status_lines(*mark, name, *bar, text, more, inner, palette),
        Row::Timed {
            mark,
            field,
            text,
            detail,
            more,
        } => {
            let field = format!("{field:>FIELD$}");
            let indent = 4 + field.chars().count();
            let first = |text: &str, detail: &str| {
                panel::timed_row(*mark, &field, text, detail, inner, palette)
            };
            if inner < indent + TEXT_LEAST {
                stacked(first("", ""), &plain(text), detail, more, inner, palette)
            } else {
                beside(indent, text, detail, more, inner, palette, &first)
            }
        }
        Row::Item { mark, text, detail } => {
            let first =
                |text: &str, detail: &str| panel::item_row(*mark, text, detail, inner, palette);
            if inner < INDENT + TEXT_LEAST {
                stacked(first("", ""), &plain(text), detail, &[], inner, palette)
            } else {
                beside(INDENT, text, detail, &[], inner, palette, &first)
            }
        }
        Row::Text(pieces) => text_lines(pieces, inner, palette),
        Row::Line(line) => under(std::slice::from_ref(line), 0, inner, palette),
        Row::Workers {
            mark,
            name,
            cells,
            span,
            text,
        } => vec![panel::workers_row(
            *mark, name, cells, *span, text, inner, palette,
        )],
    }
}

/// The lines of a row of free pieces, each `inner` columns wide: its first
/// at the row's start, the rest set in under the text of status rows, or
/// a little where the row is too narrow for that, so that no line but its
/// first looks like a row of its own.
fn text_lines(pieces: &[Piece], inner: usize, palette: &Palette) -> Vec<String> {
    let indent = if inner >= NAME + TEXT_LEAST {
        NAME
    } else {
        INDENT.min(inner / 2)
    };
    let room = inner - indent;
    panel::wrap_pieces(pieces, inner, room)
        .iter()
        .enumerate()
        .map(|(index, line)| {
            if index == 0 {
                panel::fit(line, inner, palette)
            } else {
                format!("{}{}", " ".repeat(indent), panel::fit(line, room, palette))
            }
        })
        .collect()
}

/// `text` as one plain piece.
fn plain(text: &str) -> Vec<Piece> {
    vec![(Tone::Plain, text.to_owned())]
}

/// The lines of a status row, each `inner` columns wide: its mark, name,
/// bar when it has one and room for it, and text wrapped under itself,
/// then the lines under it; on a row too narrow for text beside the name,
/// the text goes under it.
fn status_lines(
    mark: Mark,
    name: &str,
    bar: Option<(f64, Tone)>,
    text: &[Piece],
    more: &[Under],
    inner: usize,
    palette: &Palette,
) -> Vec<String> {
    if inner < NAME + TEXT_LEAST {
        let head = panel::fit(
            &[
                (mark.tone(), mark.glyph().to_string()),
                (Tone::Plain, String::from(" ")),
                (Tone::Bold, name.to_owned()),
            ],
            inner,
            palette,
        );
        return stacked(head, text, "", more, inner, palette);
    }
    let cells = panel::graphic_cells(inner);
    let graphic = bar
        .filter(|_| cells >= BAR_LEAST)
        .map(|(fraction, tone)| panel::bar(fraction, cells, tone, palette));
    let room = inner - NAME;
    let first = if graphic.is_some() {
        room - cells - 1
    } else {
        room
    };
    let mut lines: Vec<String> = panel::wrap_pieces(text, first, room)
        .iter()
        .enumerate()
        .map(|(index, line)| {
            if index == 0 {
                panel::status_row(mark, name, graphic.as_deref(), line, inner, palette)
            } else {
                panel::continued(line, inner, palette)
            }
        })
        .collect();
    lines.extend(under(more, NAME, inner, palette));
    lines
}

/// The lines of a timed or item row with room for its text beside its
/// head, each `inner` columns wide: `first` draws the first line from the
/// text and detail on it; the text wraps under itself, `indent` columns
/// in, with `detail` on the right of its last line, or right-aligned on a
/// line of its own when it does not fit there; then each of `more` wraps
/// under the text.
fn beside(
    indent: usize,
    text: &str,
    detail: &str,
    more: &[Under],
    inner: usize,
    palette: &Palette,
    first: &dyn Fn(&str, &str) -> String,
) -> Vec<String> {
    let room = inner - indent;
    let wrapped: Vec<String> = panel::wrap_pieces(&plain(text), room, room)
        .iter()
        .map(|line| text_of(line))
        .collect();
    let last = wrapped.len() - 1;
    let detail_width = detail.chars().count();
    let fits = detail.is_empty()
        || (wrapped[last].chars().count() + 1 + detail_width <= room && detail_width + 2 <= room);
    let mut lines = Vec::new();
    for (index, line) in wrapped.iter().enumerate() {
        let here = if index == last && fits { detail } else { "" };
        lines.push(if index == 0 {
            first(line, here)
        } else {
            panel::spread(
                &[
                    (Tone::Plain, " ".repeat(indent)),
                    (Tone::Plain, line.clone()),
                ],
                &[(Tone::Quiet, here.to_owned())],
                inner,
                palette,
            )
        });
    }
    if !fits {
        lines.extend(own_line(detail, inner, palette));
    }
    lines.extend(under(more, indent, inner, palette));
    lines
}

/// `detail` right-aligned on a line of its own, `inner` columns wide, or
/// wrapped over several when it is wider.
fn own_line(detail: &str, inner: usize, palette: &Palette) -> Vec<String> {
    let pieces = [(Tone::Quiet, detail.to_owned())];
    if detail.chars().count() < inner {
        vec![panel::spread(&[], &pieces, inner, palette)]
    } else {
        panel::wrap_pieces(&pieces, inner, inner)
            .iter()
            .map(|line| panel::fit(line, inner, palette))
            .collect()
    }
}

/// Each of `more` wrapped `indent` columns in, every line `inner` columns
/// wide, its detail quietly on the right of its last line, or right-aligned
/// on a line of its own when it does not fit there.
fn under(more: &[Under], indent: usize, inner: usize, palette: &Palette) -> Vec<String> {
    let indent = indent.min(inner.saturating_sub(1));
    let room = inner - indent;
    let mut lines = Vec::new();
    for Under { text, detail } in more {
        let wrapped = panel::wrap_pieces(text, room, room);
        let last = wrapped.len() - 1;
        let width = detail.chars().count();
        let fits = detail.is_empty()
            || (panel::pieces_width(&wrapped[last]) + 1 + width <= room && width + 2 <= room);
        for (index, line) in wrapped.iter().enumerate() {
            let here = if index == last && fits { detail } else { "" };
            lines.push(format!(
                "{}{}",
                " ".repeat(indent),
                panel::spread(line, &[(Tone::Quiet, here.to_owned())], room, palette)
            ));
        }
        if !fits {
            lines.extend(own_line(detail, inner, palette));
        }
    }
    lines
}

/// The lines of a row too narrow for text beside its head, each `inner`
/// columns wide: `head` on a line of its own, then `text` with `detail` on
/// its right and each of `more` wrapped under it, set in where there is
/// room.
fn stacked(
    head: String,
    text: &[Piece],
    detail: &str,
    more: &[Under],
    inner: usize,
    palette: &Palette,
) -> Vec<String> {
    let indent = if inner > 2 * INDENT { INDENT } else { 0 };
    let mut parts: Vec<Under> = Vec::new();
    if panel::pieces_width(text) > 0 || !detail.is_empty() {
        parts.push(Under {
            text: text.to_vec(),
            detail: detail.to_owned(),
        });
    }
    parts.extend(more.iter().cloned());
    let mut lines = vec![head];
    lines.extend(under(&parts, indent, inner, palette));
    lines
}

/// The plain lines of `row`: the row on one line without a graphic, then
/// each line under it on its own with its detail, set in under the row's
/// text.
fn row_text(row: &Row) -> Vec<String> {
    let (line, indent, more): (String, usize, &[Under]) = match row {
        Row::Status {
            mark,
            name,
            text,
            more,
            ..
        } => (
            format!("{} {name:<NAME_TEXT$} {}", mark.glyph(), text_of(text)),
            NAME,
            more,
        ),
        Row::Timed {
            mark,
            field,
            text,
            detail,
            more,
        } => {
            let field = format!("{field:>FIELD$}");
            (
                with_detail(format!("{} {field}  {text}", mark.glyph()), detail),
                4 + field.chars().count(),
                more,
            )
        }
        Row::Item { mark, text, detail } => (
            with_detail(format!("{} {text}", mark.glyph()), detail),
            INDENT,
            &[],
        ),
        Row::Text(pieces) => (text_of(pieces), 0, &[]),
        Row::Line(Under { text, detail }) => (with_detail(text_of(text), detail), 0, &[]),
        Row::Workers {
            mark,
            name,
            cells,
            text,
            ..
        } => (
            format!(
                "{} {name:<NAME_TEXT$} {}  {}",
                mark.glyph(),
                text_of(cells),
                text_of(text)
            ),
            NAME,
            &[],
        ),
    };
    std::iter::once(trimmed(&line))
        .chain(more.iter().map(|line| {
            trimmed(&with_detail(
                format!("{}{}", " ".repeat(indent), text_of(&line.text)),
                &line.detail,
            ))
        }))
        .collect()
}

/// `line` with `detail` after it, two spaces between, when there is one.
fn with_detail(mut line: String, detail: &str) -> String {
    if !detail.is_empty() {
        line.push_str("  ");
        line.push_str(detail);
    }
    line
}

#[cfg(test)]
mod tests {
    use super::{Fact, Row, Sheet, Under};
    use crate::panel::{
        BRAND, COLOURED, Glyphs, Mark, NAME, NARROWEST, PLAIN, Palette, Piece, Surface, Tone,
        WIDEST, bottom, frame_width, square_glyph, stray_glyphs, visible_width,
    };

    /// `text` in `tone`.
    fn piece(tone: Tone, text: &str) -> Piece {
        (tone, text.to_owned())
    }

    /// The quiet dot between facts.
    fn dot() -> Piece {
        piece(Tone::Quiet, " · ")
    }

    /// Status rows: short text, long text, a gauge and a line under a row.
    fn statuses() -> Vec<Row> {
        vec![
            Row::status(
                Mark::Done,
                "windows",
                vec![
                    piece(Tone::Plain, "Windows 11 Pro 26H2"),
                    dot(),
                    piece(Tone::Plain, "build 26300.10075"),
                ],
            ),
            Row::status(
                Mark::Info,
                "processor",
                vec![
                    piece(Tone::Plain, "Intel(R) Core(TM) i9-14900HX"),
                    dot(),
                    piece(Tone::Plain, "16 performance and 16 efficiency threads"),
                    dot(),
                    piece(
                        Tone::Quiet,
                        "the game's busy threads stay on performance cores",
                    ),
                ],
            ),
            Row::gauge(
                Mark::Done,
                "memory",
                0.55,
                vec![
                    piece(Tone::Plain, "17.3 of 31.6 GiB"),
                    piece(Tone::Quiet, " in use · "),
                    piece(Tone::Plain, "14.3 GiB free"),
                ],
            ),
            Row::status(
                Mark::Warning,
                "BCPack",
                vec![piece(
                    Tone::Plain,
                    "not imported: streamed textures need the tables",
                )],
            )
            .more(vec![vec![piece(
                Tone::Quiet,
                "ravana get bcpack FILE imports them",
            )]]),
            Row::status(
                Mark::Info,
                "on foot",
                vec![
                    piece(Tone::Plain, "32 actions"),
                    dot(),
                    piece(Tone::Plain, "1 changed"),
                    dot(),
                    piece(Tone::Quiet, "[controls.on_foot]"),
                ],
            )
            .more(vec![vec![piece(Tone::Plain, "view              V (View)")]])
            .under(changed_jump(), "changed"),
        ]
    }

    /// A line under a row with keys and the quiet controls they press.
    fn changed_jump() -> Vec<Piece> {
        vec![
            piece(Tone::Plain, "jump              Space"),
            piece(Tone::Quiet, " (X)"),
            dot(),
            piece(Tone::Plain, "Mouse4"),
            piece(Tone::Quiet, " (X)"),
        ]
    }

    /// Timed rows, item rows with details too wide for their row at the
    /// narrowest widths, a failure and free pieces.
    fn listing() -> Vec<Row> {
        vec![
            Row::timed(Mark::Info, "162", "msvcp140.dll", "beside the game").more(vec![vec![
                piece(
                    Tone::Quiet,
                    "imported by XboxBvhBuilder.dll · amd_fidelityfx_upscaler_xbox.dll · \
                     concrt140.dll · vccorlib140.dll",
                ),
            ]]),
            Row::timed(Mark::Done, "00:03", "graphics device ready", "2.6 s"),
            Row::item(
                Mark::Done,
                "amd_fidelityfx_framegeneration_dx12.dll",
                "5.4 MiB · signed by AMD",
            ),
            Row::item(
                Mark::Failed,
                "x.bin",
                "4.0 KiB · not the tables Ravana knows",
            ),
            Row::text(vec![piece(
                Tone::Plain,
                "built 1,186 · queued 1,324 · refused 0 · set aside 0",
            )]),
        ]
    }

    /// A sheet with a header, every kind of row and a footer.
    fn sample() -> Sheet {
        Sheet::new("doctor")
            .context("1.0.2.1 · Xbox Series X")
            .label(
                "game",
                vec![
                    piece(Tone::Plain, r"D:\Games\MyDump"),
                    dot(),
                    piece(Tone::Plain, "the folder ravana.exe is in"),
                ],
            )
            .label(
                "log",
                vec![piece(
                    Tone::Plain,
                    r"%LOCALAPPDATA%\Ravana\logs\game-1796057086.log",
                )],
            )
            .block(statuses())
            .block(listing())
            .footer(
                vec![
                    piece(Tone::Plain, "27 checks"),
                    piece(Tone::Warning, " · 1 warning"),
                    piece(Tone::Failed, " · 1 failure"),
                ],
                "the failures keep Ravana from running",
            )
    }

    /// `line` without its colour codes.
    fn visible(line: &str) -> String {
        let mut out = String::new();
        let mut escaped = false;
        for glyph in line.chars() {
            match (escaped, glyph) {
                (false, '\x1b') => escaped = true,
                (true, glyph) if glyph.is_ascii_alphabetic() => escaped = false,
                (true, _) => {}
                (false, glyph) => out.push(glyph),
            }
        }
        out
    }

    /// The sample drawn for a console `columns` wide, framed or compact
    /// as the console allows.
    fn drawn(columns: usize, palette: &Palette) -> Vec<String> {
        let sheet = sample();
        if frame_width(columns).is_some() {
            sheet.framed(columns, palette)
        } else {
            sheet.compact(columns, palette)
        }
    }

    /// Every line of the framed sheet is exactly as wide as the frame, at
    /// every width a frame takes, coloured or not.
    #[test]
    fn lines_align() {
        for width in NARROWEST..=WIDEST {
            for palette in [&COLOURED, &PLAIN] {
                let lines = sample().framed(width + 1, palette);
                assert!(lines.len() > 20);
                for line in &lines {
                    assert_eq!(visible_width(line), width, "{width}: {line}");
                }
            }
        }
    }

    /// Every word of every row, its details and the lines under it are in
    /// the sheet at any width that leaves its words room, framed or
    /// compact.
    #[test]
    fn sheets_never_cut() {
        let sheet = sample();
        let mut words: Vec<String> = Vec::new();
        let mut add = |pieces: &[Piece]| {
            for (_, text) in pieces {
                words.extend(
                    text.split(' ')
                        .filter(|word| !word.is_empty() && *word != "·")
                        .map(str::to_owned),
                );
            }
        };
        for (_, value) in &sheet.header {
            add(value);
        }
        for row in sheet.blocks.iter().flat_map(|block| block.holds.rows()) {
            let more: &[Under] = match row {
                Row::Status { text, more, .. } => {
                    add(text);
                    more.as_slice()
                }
                Row::Timed {
                    field,
                    text,
                    detail,
                    more,
                    ..
                } => {
                    add(&[(Tone::Plain, format!("{field} {text} {detail}"))]);
                    more.as_slice()
                }
                Row::Item { text, detail, .. } => {
                    add(&[(Tone::Plain, format!("{text} {detail}"))]);
                    &[]
                }
                Row::Text(pieces) => {
                    add(pieces);
                    &[]
                }
                Row::Line(line) => std::slice::from_ref(line),
                Row::Workers { cells, text, .. } => {
                    add(cells);
                    add(text);
                    &[]
                }
            };
            for line in more {
                add(&line.text);
                add(&[(Tone::Quiet, line.detail.clone())]);
            }
        }
        for columns in 40..=WIDEST {
            let inner = frame_width(columns).map_or(columns - 1, |width| width - 4);
            let room = inner - NAME;
            let shown: String = drawn(columns, &PLAIN)
                .iter()
                .map(|line| visible(line))
                .collect::<Vec<_>>()
                .join(" ");
            for word in words.iter().filter(|word| word.chars().count() <= room) {
                assert!(shown.contains(word.as_str()), "{columns}: {word}");
            }
        }
    }

    /// A console too narrow for a frame gets the compact form: unframed,
    /// the title with its context after it, and no line reaching the last
    /// column; a wider one gets the frame.
    #[test]
    fn compact_below_narrowest() {
        let narrow = Surface::Console {
            colour: false,
            glyphs: Glyphs::Rounded,
            size: || Some((60, 30)),
        };
        let lines = sample().draw(&narrow);
        assert_eq!(
            lines[0],
            format!("{BRAND} · doctor · 1.0.2.1 · Xbox Series X")
        );
        assert!(lines.iter().any(String::is_empty));
        for line in &lines {
            assert!(visible_width(line) < 60, "{line}");
            assert!(!line.contains('│') && !line.contains('╭'), "{line}");
        }
        assert_eq!(
            lines.last().map(String::as_str),
            Some("27 checks · 1 warning · 1 failure")
        );
        assert_eq!(lines, sample().compact(60, &PLAIN));
        let wide = Surface::Console {
            colour: false,
            glyphs: Glyphs::Square,
            size: || Some((81, 40)),
        };
        let framed = sample().draw(&wide);
        assert!(framed[0].starts_with('┌'), "{}", framed[0]);
        assert_eq!(visible_width(&framed[0]), 80);
        let short = Sheet::new("doctor").footer(
            vec![piece(Tone::Plain, "27 checks")],
            "everything Ravana checks is in order",
        );
        assert_eq!(
            short.compact(60, &PLAIN).last().map(String::as_str),
            Some("27 checks · everything Ravana checks is in order")
        );
    }

    /// Any console width draws, and no line reaches the console's last
    /// column.
    #[test]
    fn draws_at_any_size() {
        for columns in 1..=WIDEST {
            for line in drawn(columns, &COLOURED) {
                assert!(visible_width(&line) < columns.max(2), "{columns}: {line}");
            }
        }
    }

    /// The lines for scripts carry no colour codes and no box drawing,
    /// one line a row and one for each line under a row, a blank line
    /// between parts; in the ASCII set they are ASCII alone.
    #[test]
    fn lines_for_scripts() {
        let sheet = sample();
        let lines = sheet.lines();
        for line in &lines {
            assert!(!line.contains('\x1b'), "{line}");
            assert!(
                !line
                    .chars()
                    .any(|glyph| ('\u{2500}'..='\u{257f}').contains(&glyph)),
                "{line}"
            );
        }
        assert_eq!(
            lines[0],
            format!("{BRAND} · doctor · 1.0.2.1 · Xbox Series X")
        );
        assert_eq!(lines[1], "");
        assert_eq!(
            lines[2],
            r"game      D:\Games\MyDump · the folder ravana.exe is in"
        );
        assert!(lines.contains(&String::from(
            "√ windows     Windows 11 Pro 26H2 · build 26300.10075"
        )));
        assert!(lines.contains(&String::from(
            "√ memory      17.3 of 31.6 GiB in use · 14.3 GiB free"
        )));
        assert!(lines.contains(&String::from(
            "              ravana get bcpack FILE imports them"
        )));
        assert!(lines.contains(&String::from("»   162  msvcp140.dll  beside the game")));
        assert!(lines.contains(&String::from(
            "× x.bin  4.0 KiB · not the tables Ravana knows"
        )));
        let rows: usize = sheet
            .blocks
            .iter()
            .flat_map(|block| block.holds.rows())
            .map(|row| match row {
                Row::Status { more, .. } | Row::Timed { more, .. } => 1 + more.len(),
                Row::Item { .. } | Row::Text(_) | Row::Line(_) | Row::Workers { .. } => 1,
            })
            .sum();
        let parts = 1 + 1 + sheet.blocks.len() + 1;
        assert_eq!(lines.len(), 1 + sheet.header.len() + rows + 1 + (parts - 1));
        assert_eq!(
            lines.last().map(String::as_str),
            Some("27 checks · 1 warning · 1 failure  the failures keep Ravana from running")
        );
        let ascii = Surface::Lines {
            glyphs: Glyphs::Ascii,
        };
        let drawn = sheet.draw(&ascii);
        assert!(drawn.iter().all(|line| line.is_ascii()));
        assert_eq!(
            drawn[0],
            format!("{BRAND} - doctor - 1.0.2.1 - Xbox Series X")
        );
    }

    /// A line under a row keeps its detail quietly on its right, under the
    /// row's text; where the two do not fit on one line the detail goes
    /// right-aligned on a line of its own, and the lines for scripts keep
    /// it after two spaces.
    #[test]
    fn details_under_rows() {
        let sheet = Sheet::new("controls").block(vec![
            Row::status(
                Mark::Info,
                "on foot",
                vec![piece(Tone::Plain, "32 actions")],
            )
            .under(changed_jump(), "changed"),
        ]);
        let framed = sheet.framed(81, &PLAIN);
        assert_eq!(
            framed[4],
            "│               jump              Space (X) · Mouse4 (X)               changed │"
        );
        let narrow = sheet.framed(65, &COLOURED);
        let shown: Vec<String> = narrow.iter().map(|line| visible(line)).collect();
        assert!(
            shown.contains(&format!("│ {:>60} │", "changed")),
            "{shown:#?}"
        );
        assert!(narrow.iter().any(|line| line.contains("\x1b[90mchanged")));
        assert!(sheet.lines().contains(&String::from(
            "              jump              Space (X) · Mouse4 (X)  changed"
        )));
        assert_eq!(
            Row::item(Mark::Done, "a", "b").under(changed_jump(), "changed"),
            Row::item(Mark::Done, "a", "b")
        );
    }

    /// A line keeps its pieces' tones and its detail quietly on its right,
    /// or right-aligned on a line of its own where the two do not fit, at
    /// every width a frame takes; the lines for scripts keep the detail
    /// after two spaces.
    #[test]
    fn lines_keep_their_details() {
        let text = vec![
            piece(Tone::Accent, "» "),
            piece(Tone::Bold, "frame rate        "),
            piece(Tone::Accent, "< 30 a second >"),
        ];
        let sheet = Sheet::new("ready to play").block(vec![
            Row::line(text.clone(), "as the console"),
            Row::line(vec![piece(Tone::Plain, "  output")], ""),
        ]);
        assert_eq!(
            sheet.framed(81, &PLAIN)[3],
            "│ » frame rate        < 30 a second >                           as the console │"
        );
        for width in NARROWEST..=WIDEST {
            for palette in [&COLOURED, &PLAIN] {
                for line in sheet.framed(width + 1, palette) {
                    assert_eq!(visible_width(&line), width, "{width}: {line}");
                }
            }
        }
        let narrow = Sheet::new("ready to play").block(vec![Row::line(
            text,
            "a detail too long to sit beside the text",
        )]);
        let shown: Vec<String> = narrow.framed(65, &PLAIN);
        assert_eq!(shown.len(), 8, "{shown:#?}");
        assert!(shown[4].ends_with("a detail too long to sit beside the text │"));
        assert!(narrow.framed(81, &COLOURED)[3].contains("\x1b[36m< 30 a second >\x1b[0m"));
        assert_eq!(
            sheet.lines()[2],
            "» frame rate        < 30 a second >  as the console"
        );
        assert_eq!(Row::line(Vec::new(), "x").mark(), None);
    }

    /// The text of each line of `sheet` drawn without colour for a console
    /// `columns` wide: inside the frame's edges, its rules and the lines
    /// that end it left out, or compact on a console too narrow for a
    /// frame.
    fn inside(sheet: &Sheet, columns: usize) -> Vec<String> {
        let Some(width) = frame_width(columns) else {
            return sheet.compact(columns, &PLAIN);
        };
        let framed = sheet.framed(columns, &PLAIN);
        framed[..framed.len() - bottom(width, &PLAIN).len()]
            .iter()
            .filter(|line| line.starts_with('│'))
            .map(|line| {
                let glyphs: Vec<char> = line.chars().collect();
                glyphs[2..glyphs.len() - 2].iter().collect()
            })
            .collect()
    }

    /// The words of `text`, in order.
    fn words_of(text: &str) -> Vec<&str> {
        text.split_whitespace().collect()
    }

    /// A row of free pieces too long for its line wraps under the text of
    /// status rows, so that only its first line starts at the row's start;
    /// a footer too long for its line wraps rather than being cut, its hint
    /// on the right of its last line or left out whole; framed or compact,
    /// at every width from the compact form's 40 columns up.
    #[test]
    fn long_text_and_footers_wrap() {
        let listing = "000000  f090070a 01016b6d 00006c6b  image_sample_l v[107:109], [v109, \
                       v107, v108], s[4:11], s[32:35] dmask:0x7 dim:SQ_RSRC_IMG_2D";
        let text = Sheet::new("shader code").block(vec![Row::text(vec![
            piece(Tone::Quiet, "000000  "),
            piece(Tone::Plain, &listing[8..]),
        ])]);
        let left = "2:13 on 32 threads · 318 refused · 1 unknown opcode · 1 not read";
        let hint = "--show NAME prints one program";
        let footer = Sheet::new("shader census").footer(
            vec![
                piece(Tone::Plain, &left[..18]),
                piece(Tone::Warning, &left[18..]),
            ],
            hint,
        );
        let set_in = " ".repeat(NAME);
        for columns in 40..=105 {
            let lines = inside(&text, columns);
            assert!(lines.len() > 2, "{columns}: {lines:#?}");
            assert!(
                lines[1].starts_with("000000  f090070a"),
                "{columns}: {lines:#?}"
            );
            for line in &lines[2..] {
                assert!(line.starts_with(&set_in), "{columns}: {line}");
                assert!(!line[NAME..].starts_with(' '), "{columns}: {line}");
            }
            assert_eq!(words_of(&lines[1..].join(" ")), words_of(listing));
            let lines = inside(&footer, columns);
            let shown = lines[1..].join(" ");
            assert!(!shown.contains('…'), "{columns}: {shown}");
            let mut whole = words_of(left);
            if shown.contains(hint) {
                assert!(
                    lines[lines.len() - 1].trim_end().ends_with(hint),
                    "{columns}"
                );
                if frame_width(columns).is_none() {
                    whole.push("·");
                }
                whole.extend(words_of(hint));
            }
            assert_eq!(words_of(&shown), whole, "{columns}");
        }
        assert_eq!(inside(&footer, 81)[1].trim_end(), left);
        assert!(inside(&footer, 65).len() > 2);
    }

    /// The title's words take the failed tone when a row failed, and the
    /// worst mark is the most serious of the rows'.
    #[test]
    fn title_tells_the_worst() {
        let sheet = sample();
        assert_eq!(sheet.worst(), Mark::Failed);
        assert!(sheet.framed(81, &COLOURED)[1].contains("\x1b[31mdoctor"));
        let fine = Sheet::new("paths").block(vec![Row::status(Mark::Done, "game", Vec::new())]);
        assert_eq!(fine.worst(), Mark::Done);
        assert!(!fine.framed(81, &COLOURED)[1].contains("\x1b[31m"));
        assert_eq!(Sheet::new("help").worst(), Mark::Waiting);
    }

    /// A framed sheet ends with its credits in a section of their own
    /// under the footer, then the plain bottom edge, in every set, the
    /// ASCII set saying love for the heart; drawn without them, as for a
    /// console too low for them, it ends in the edge alone.
    #[test]
    fn ends_with_the_credits() {
        let sheet = Sheet::new("paths")
            .block(vec![Row::status(
                Mark::Done,
                "game",
                vec![piece(Tone::Plain, r"D:\Games\MyDump")],
            )])
            .footer(
                vec![piece(Tone::Plain, "Ravana writes only under its home")],
                "--home or RAVANA_HOME moves it",
            );
        let ending = |glyphs: Glyphs| -> Vec<String> {
            let surface = Surface::Console {
                colour: false,
                glyphs,
                size: || Some((81, 40)),
            };
            let lines = sheet.draw(&surface);
            lines[lines.len() - 4..].to_vec()
        };
        assert_eq!(
            ending(Glyphs::Rounded),
            [
                "│ Ravana writes only under its home             --home or RAVANA_HOME moves it │",
                "├──────────────────────────────────────────────────────────────────────────────┤",
                "│ Released under GPL-3.0 license                      Made with ♥ in Sri Lanka │",
                "╰──────────────────────────────────────────────────────────────────────────────╯",
            ]
        );
        assert_eq!(
            ending(Glyphs::Ascii),
            [
                "| Ravana writes only under its home             --home or RAVANA_HOME moves it |",
                "+------------------------------------------------------------------------------+",
                "| Released under GPL-3.0 license                   Made with love in Sri Lanka |",
                "+------------------------------------------------------------------------------+",
            ]
        );
        let full = sheet.framed(81, &PLAIN);
        let uncredited = sheet.clone().credits(false).framed(81, &PLAIN);
        assert_eq!(uncredited.len(), full.len() - 2);
        assert_eq!(uncredited[..uncredited.len() - 1], full[..full.len() - 3]);
        assert_eq!(uncredited.last(), full.last());
        assert_eq!(sheet.clone().credits(false).credits(true), sheet);
    }

    /// A sheet with a band of facts, joined to the title's section when
    /// `joined`, two panes and rows under them, its facts and its left pane
    /// 30 columns wide.
    fn paned(joined: bool) -> Sheet {
        let parts = |texts: &[&str]| -> Vec<Piece> {
            crate::panel::glued_parts(
                &texts
                    .iter()
                    .map(|text| piece(Tone::Plain, text))
                    .collect::<Vec<_>>(),
            )
        };
        let sheet = Sheet::new("ready to play").context("Xbox Series X").pairs(
            vec![
                (
                    Fact::new("graphics", parts(&["RTX 5070 Laptop GPU"])),
                    Fact::new("display", parts(&["2560x1600", "240 Hz"])),
                ),
                (
                    Fact::new("", parts(&["8 GB", "driver 621.47"])),
                    Fact::new("saves", parts(&["4 saves", "last written today"])),
                ),
            ],
            30,
        );
        let sheet = if joined { sheet.joined() } else { sheet };
        sheet
            .panes(
                vec![
                    vec![
                        Row::text(vec![piece(Tone::Plain, "  upscaling")]),
                        Row::text(vec![piece(Tone::Plain, "  display")]),
                    ],
                    vec![Row::text(vec![piece(Tone::Plain, "  get DLSS")])],
                ],
                vec![
                    Row::line(vec![piece(Tone::Bold, "upscaling")], "off by default"),
                    Row::text(vec![piece(Tone::Plain, "  DLAA")]),
                    Row::text(vec![piece(Tone::Plain, "  DLSS Quality")]),
                    Row::text(vec![piece(Tone::Bold, "Enter starts the game")]),
                ],
                30,
            )
            .block(vec![Row::text(vec![piece(Tone::Quiet, "What it does.")])])
            .block(vec![Row::line(
                vec![piece(Tone::Bold, "Enter"), piece(Tone::Quiet, " play")],
                "arrows choose",
            )])
    }

    /// A band of facts lines its right column up with the right pane, a
    /// fact wrapping only between its parts; two panes are drawn to one
    /// height, the left one's rule running to the divider and the rules
    /// above and below meeting it; a band joined to the title's section
    /// has no rule over it; every line is as wide as the frame at every
    /// width; and the compact form and the lines for scripts keep every
    /// fact and row.
    #[test]
    fn bands_and_panes() {
        let sheet = paned(false);
        let shown: Vec<String> = sheet.framed(71, &PLAIN);
        let line = |left: &str, gap: &str, right: &str| format!("│ {left:<30}{gap}{right:<33} │");
        let pane = |left: &str, right: &str| line(left, " │ ", right);
        let rule = |joint: &str| format!("├{}{joint}{}┤", "─".repeat(32), "─".repeat(35));
        assert_eq!(
            shown[2..14],
            [
                format!("├{}┤", "─".repeat(68)),
                line(
                    "graphics  RTX 5070 Laptop GPU",
                    "   ",
                    "display   2560x1600 · 240 Hz"
                ),
                line(
                    "          8 GB · driver 621.47",
                    "   ",
                    "saves     4 saves ·"
                ),
                line("", "   ", "          last written today"),
                rule("┬"),
                pane("  upscaling", "upscaling          off by default"),
                pane("  display", "  DLAA"),
                format!("├{}┤ {:<33} │", "─".repeat(32), "  DLSS Quality"),
                pane("  get DLSS", "Enter starts the game"),
                rule("┴"),
                line("What it does.", "   ", ""),
                format!("├{}┤", "─".repeat(68)),
            ]
        );
        let joined = paned(true).framed(71, &PLAIN);
        assert_eq!(joined[2], shown[3], "{joined:#?}");
        assert_eq!(joined[3..], shown[4..]);
        for width in NARROWEST..=WIDEST {
            for palette in [&COLOURED, &PLAIN] {
                for line in sheet.framed(width + 1, palette) {
                    assert_eq!(visible_width(&line), width, "{width}: {line}");
                }
            }
        }
        let compact = sheet.compact(60, &PLAIN).join("\n");
        let lines = sheet.lines().join("\n");
        for text in [
            "graphics  RTX 5070 Laptop GPU",
            "8 GB · driver 621.47",
            "upscaling",
            "get DLSS",
            "DLSS Quality",
            "What it does.",
        ] {
            assert!(compact.contains(text), "{text}: {compact}");
            assert!(lines.contains(text), "{text}: {lines}");
        }
        assert_eq!(Fact::new("saves", Vec::new()).height(40), 1);
        assert!(Fact::default().is_empty());
        let path = Fact::new(
            "backups",
            vec![piece(
                Tone::Plain,
                r"%LOCALAPPDATA%\Ravana\data\save-backups",
            )],
        );
        let alone = Sheet::new("saves")
            .pairs(vec![(path.clone(), Fact::default())], 30)
            .framed(71, &PLAIN);
        assert_eq!(
            alone[3],
            format!(
                "│ {:<66} │",
                r"backups   %LOCALAPPDATA%\Ravana\data\save-backups"
            )
        );
        assert_eq!(super::pair_height(&path, &Fact::default(), 30, 66), 1);
        assert_eq!(
            super::pair_height(&path, &path, 30, 66),
            path.height(30).max(path.height(33))
        );
        assert!(path.height(30) > 1);
        assert_eq!(Row::text(vec![piece(Tone::Plain, "a b c")]).height(40), 1);
    }

    /// The sheet draws only glyphs of the rounded set, and of the square
    /// set once drawn in it; so does its source.
    #[test]
    fn draws_only_safe_glyphs() {
        assert_eq!(stray_glyphs(include_str!("sheet.rs")), Vec::<char>::new());
        for columns in [40, 81, 105, WIDEST] {
            for line in drawn(columns, &PLAIN) {
                assert_eq!(stray_glyphs(&line), Vec::<char>::new(), "{line}");
                let square = Glyphs::Square.draw(&line);
                assert!(square.chars().all(square_glyph), "{square}");
            }
        }
    }
}
