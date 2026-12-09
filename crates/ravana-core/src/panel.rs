//! The pieces Ravana's console views are drawn with: the frame and its
//! credits, the rows every view shares, coloured text cut, padded or
//! wrapped to a width, bars, the glyph sets console fonts have, number
//! formats, the surface a view is drawn on, and the escape text that draws
//! a live panel over its last frame.

use std::cmp::Ordering;
use std::fmt::Write as _;
use std::time::Duration;

/// The narrowest frame drawn; narrower consoles get the compact form.
pub const NARROWEST: usize = 64;

/// The widest console the tests draw views for.
#[cfg(test)]
pub(crate) const WIDEST: usize = 300;

/// The rows a live panel needs at the least, its frame without the credits
/// and the row under it included; lower consoles get the compact form.
pub const LOWEST: usize = 18;

/// The columns of a status row besides its graphic, while the graphic is
/// narrower than [`GRAPHIC_MOST`]: its mark and name, a space and 39
/// columns of text.
const ROW_FIXED: usize = 54;

/// The most cells a status row's graphic takes: a wider row gives its text
/// the rest, so that a bar or a trace never stretches across a wide frame.
const GRAPHIC_MOST: usize = 46;

/// The columns of a status row's mark and name.
pub const NAME: usize = 14;

/// The columns of a header row's label.
pub const LABEL: usize = 10;

/// Ravana and its version, as every title row begins.
pub const BRAND: &str = concat!("RAVANA ", env!("CARGO_PKG_VERSION"));

/// The columns of a timed row's field, such as a clock or a count.
pub(crate) const FIELD: usize = 5;

/// The columns of a status row's name.
pub(crate) const NAME_TEXT: usize = 11;

/// The quiet dot between facts on one line, which wrapping keeps at the
/// end of a line.
const SEPARATOR: char = '·';

/// The quiet dot between parts, its spaces included.
const PARTS: &str = " · ";

/// The space that keeps the words of a part together: wrapping breaks
/// only at ordinary spaces, and a line drawn shows it as one.
const GLUE: char = '\u{a0}';

/// The columns of the divider between two panes, its spaces included.
pub const DIVIDER: usize = 3;

/// The mark of something waiting to start.
pub(crate) const WAITING: char = '·';

/// The mark of something done well.
pub(crate) const DONE: char = '√';

/// The mark of something under way.
pub(crate) const RUNNING: char = '●';

/// The mark of a plain piece of news.
pub(crate) const INFO: char = '»';

/// The mark of a warning.
pub(crate) const WARNING: char = '!';

/// The mark of a failure.
pub(crate) const FAILED: char = '×';

/// The frames of a spinner: a dot that swells and shrinks.
pub const SPINNER: [char; 4] = ['·', '•', '●', '•'];

/// A filled cell of a row of cells, such as a busy worker.
pub const FILLED: &str = "■";

/// An empty cell of a row of cells, such as an idle worker.
pub const EMPTY: &str = "□";

/// A filled cell of a bar.
const BAR_FILLED: char = '━';

/// Half a filled cell, at the tip of a bar.
const BAR_HALF: char = '╸';

/// An empty cell of a bar.
const BAR_EMPTY: char = '─';

/// What the square set draws in place of the rounded set's glyphs that
/// some console fonts lack.
const SQUARE: [(char, char); 10] = [
    ('╭', '┌'),
    ('╮', '┐'),
    ('╰', '└'),
    ('╯', '┘'),
    ('━', '═'),
    ('╸', '═'),
    ('┸', '╨'),
    ('╂', '╫'),
    ('●', '■'),
    ('□', '·'),
];

/// Marks besides ASCII, Latin-1 and the box and block ranges that panels
/// may draw.
const MARKS: [char; 8] = ['—', '•', '…', '√', '■', '□', '●', '♥'];

/// Marks of the rounded set that some console fonts lack.
const ROUNDED_MARKS: [char; 2] = ['●', '□'];

/// The box drawing every console font has: the single and double lines
/// of the old code pages.
const BOX_EVERYWHERE: &str = "─│┌┐└┘├┤┬┴┼═║╒╓╔╕╖╗╘╙╚╛╜╝╞╟╠╡╢╣╤╥╦╧╨╩╪╫╬";

/// The block elements every console font has.
const BLOCKS: &str = "▀▄█▌▐░▒▓";

/// What the ASCII set draws in place of the lines and marks views draw;
/// the other box drawing, corners and joins, becomes a plus, and any other
/// glyph beyond ASCII a question mark.
const ASCII: [(char, &str); 15] = [
    ('─', "-"),
    ('│', "|"),
    ('━', "="),
    ('═', "="),
    ('╸', "="),
    ('·', "-"),
    ('√', "+"),
    ('»', ">"),
    ('×', "x"),
    ('●', "*"),
    ('■', "*"),
    ('•', "*"),
    ('□', "."),
    ('…', "..."),
    ('—', "-"),
];

/// The box drawing range, whose corners and joins the ASCII set draws as a
/// plus.
const BOX_DRAWING: std::ops::RangeInclusive<char> = '\u{2500}'..='\u{257f}';

/// What a frame's credits say on their left.
const LICENCE: &str = "Released under GPL-3.0 license";

/// What a frame's credits say on their right before the heart.
const MADE_WITH: &str = "Made with ";

/// The heart in a frame's credits.
const HEART: &str = "♥";

/// What the ASCII set, which has no heart, says in its place.
const LOVE: &str = "love";

/// What a frame's credits say on their right after the heart.
const IN_SRI_LANKA: &str = " in Sri Lanka";

/// How a piece of a line is coloured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// Ordinary text.
    Plain,
    /// Quiet text, in the frame's colour.
    Quiet,
    /// The colour of work under way.
    Accent,
    /// The colour of work done well.
    Done,
    /// The colour of failures.
    Failed,
    /// The colour of warnings.
    Warning,
    /// Emphasis.
    Bold,
    /// A panel's title.
    Title,
}

/// A piece of a line and its tone.
pub type Piece = (Tone, String);

/// The colour codes a panel is drawn with; empty without colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    /// Ends a colour.
    pub reset: &'static str,
    /// The frame and quiet text.
    pub frame: &'static str,
    /// The title and work under way.
    pub accent: &'static str,
    /// Work done well.
    pub done: &'static str,
    /// Failures.
    pub failed: &'static str,
    /// Warnings.
    pub warning: &'static str,
    /// Emphasis.
    pub bold: &'static str,
    /// Titles.
    pub title: &'static str,
}

/// The colours of a colour console.
pub const COLOURED: Palette = Palette {
    reset: "\x1b[0m",
    frame: "\x1b[90m",
    accent: "\x1b[36m",
    done: "\x1b[32m",
    failed: "\x1b[31m",
    warning: "\x1b[33m",
    bold: "\x1b[1m",
    title: "\x1b[1;36m",
};

/// No colours.
pub const PLAIN: Palette = Palette {
    reset: "",
    frame: "",
    accent: "",
    done: "",
    failed: "",
    warning: "",
    bold: "",
    title: "",
};

impl Palette {
    /// The colour of `tone`.
    pub const fn of(&self, tone: Tone) -> &'static str {
        match tone {
            Tone::Plain => "",
            Tone::Quiet => self.frame,
            Tone::Accent => self.accent,
            Tone::Done => self.done,
            Tone::Failed => self.failed,
            Tone::Warning => self.warning,
            Tone::Bold => self.bold,
            Tone::Title => self.title,
        }
    }

    /// `text` in the colour of `tone`.
    pub fn paint(&self, tone: Tone, text: &str) -> String {
        let colour = self.of(tone);
        if colour.is_empty() {
            text.to_owned()
        } else {
            format!("{colour}{text}{}", self.reset)
        }
    }
}

/// The mark at the start of a row, telling its state by glyph and by
/// tone, so that it reads without colour too. Marks order from the least
/// to the most serious, so the worst of several is their greatest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mark {
    /// Not begun, or nothing known.
    Waiting,
    /// Done, or well.
    Done,
    /// Under way.
    Busy,
    /// A plain piece of news.
    Info,
    /// A warning.
    Warning,
    /// A failure.
    Failed,
}

impl Mark {
    /// The mark's glyph, in the rounded set.
    pub const fn glyph(self) -> char {
        match self {
            Self::Waiting => WAITING,
            Self::Done => DONE,
            Self::Busy => RUNNING,
            Self::Info => INFO,
            Self::Warning => WARNING,
            Self::Failed => FAILED,
        }
    }

    /// The mark's tone.
    pub const fn tone(self) -> Tone {
        match self {
            Self::Waiting => Tone::Quiet,
            Self::Done => Tone::Done,
            Self::Busy => Tone::Accent,
            Self::Info => Tone::Plain,
            Self::Warning => Tone::Warning,
            Self::Failed => Tone::Failed,
        }
    }

    /// How serious the mark is: a failure most, then a warning, work under
    /// way, news, something done, and something waiting least.
    const fn rank(self) -> u8 {
        match self {
            Self::Waiting => 0,
            Self::Done => 1,
            Self::Info => 2,
            Self::Busy => 3,
            Self::Warning => 4,
            Self::Failed => 5,
        }
    }
}

impl Ord for Mark {
    /// Orders marks by how serious they are.
    fn cmp(&self, other: &Self) -> Ordering {
        self.rank().cmp(&other.rank())
    }
}

impl PartialOrd for Mark {
    /// Orders marks by how serious they are.
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// The glyphs a view is drawn with. Views are drawn in the rounded set,
/// which Consolas and Cascadia have, the fonts Windows Terminal and the
/// console host offer first; the square set takes the place of each of its
/// glyphs that Lucida Console, Courier New or a raster font lacks. A glyph
/// a font lacks is drawn from another font at another width and pushes the
/// frame's right edge out. Lines read in another code page than UTF-8 are
/// written in the ASCII set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Glyphs {
    /// Rounded corners, heavy bars, the half cell and filled circles.
    Rounded,
    /// Square corners, double-line bars and squares, which every console
    /// font has.
    Square,
    /// ASCII alone, which every code page reads alike.
    Ascii,
}

impl Glyphs {
    /// The set for a console: rounded in Windows Terminal, or in the
    /// console host when its font, `font`, is Consolas or Cascadia; square
    /// otherwise.
    pub fn for_console(windows_terminal: bool, font: Option<&str>) -> Self {
        let rounded_font = font.is_some_and(|font| {
            let font = font.to_ascii_lowercase();
            font.contains("consolas") || font.contains("cascadia")
        });
        if windows_terminal || rounded_font {
            Self::Rounded
        } else {
            Self::Square
        }
    }

    /// `line`, drawn in the rounded set, in this set. The ASCII set has no
    /// heart: a frame's credits say love in its place, laid out again for
    /// the columns the word takes.
    pub fn draw(self, line: &str) -> String {
        match self {
            Self::Rounded => line.to_owned(),
            Self::Square => line
                .chars()
                .map(|glyph| {
                    SQUARE
                        .iter()
                        .find(|&&(rounded, _)| rounded == glyph)
                        .map_or(glyph, |&(_, square)| square)
                })
                .collect(),
            Self::Ascii => {
                let laid = ascii_credits(line);
                let line = laid.as_deref().unwrap_or(line);
                let mut out = String::with_capacity(line.len());
                for glyph in line.chars() {
                    match ASCII.iter().find(|&&(wide, _)| wide == glyph) {
                        Some((_, narrow)) => out.push_str(narrow),
                        None if glyph.is_ascii() => out.push(glyph),
                        None if BOX_DRAWING.contains(&glyph) => out.push('+'),
                        None => out.push('?'),
                    }
                }
                out
            }
        }
    }
}

/// Where a view is drawn: a console that takes colour codes and draws box
/// drawing one column wide, or lines, for a pipe, a file, a script or a
/// console asked for them.
#[derive(Debug, Clone, Copy)]
pub enum Surface {
    /// A console.
    Console {
        /// Whether in colour.
        colour: bool,
        /// The glyphs its font has.
        glyphs: Glyphs,
        /// Its window's columns and rows, asked whenever they matter;
        /// `None` when the console does not say.
        size: fn() -> Option<(u16, u16)>,
    },
    /// Lines without colour or frame.
    Lines {
        /// The glyphs the lines are written in.
        glyphs: Glyphs,
    },
}

impl Surface {
    /// The colours a view is drawn in.
    pub const fn palette(&self) -> &'static Palette {
        match self {
            Self::Console { colour: true, .. } => &COLOURED,
            Self::Console { .. } | Self::Lines { .. } => &PLAIN,
        }
    }

    /// The glyphs a view is drawn in.
    pub const fn glyphs(&self) -> Glyphs {
        match *self {
            Self::Console { glyphs, .. } | Self::Lines { glyphs } => glyphs,
        }
    }

    /// The console's columns and rows now; `None` for lines, or when the
    /// console does not say.
    pub fn size(&self) -> Option<(u16, u16)> {
        match self {
            Self::Console { size, .. } => size(),
            Self::Lines { .. } => None,
        }
    }
}

/// Whether panels may draw `glyph` in the rounded set: ASCII, Latin-1,
/// the box drawing range, the block elements every font has, and a few
/// marks.
pub fn rounded_glyph(glyph: char) -> bool {
    glyph.is_ascii()
        || ('\u{a0}'..='\u{ff}').contains(&glyph)
        || ('\u{2500}'..='\u{257f}').contains(&glyph)
        || BLOCKS.contains(glyph)
        || MARKS.contains(&glyph)
}

/// Whether every console font has `glyph`: ASCII, Latin-1, the box
/// drawing and blocks of the old code pages, and a few marks.
pub fn square_glyph(glyph: char) -> bool {
    glyph.is_ascii()
        || ('\u{a0}'..='\u{ff}').contains(&glyph)
        || BOX_EVERYWHERE.contains(glyph)
        || BLOCKS.contains(glyph)
        || (MARKS.contains(&glyph) && !ROUNDED_MARKS.contains(&glyph))
}

/// The glyphs of `text` panels may not draw in the rounded set.
pub fn stray_glyphs(text: &str) -> Vec<char> {
    text.chars()
        .filter(|&glyph| !rounded_glyph(glyph))
        .collect()
}

/// `text` safe to draw in a panel: control characters and escapes left
/// out, and a question mark for each character that may take two columns
/// or none, so that one character takes one column.
pub fn clean(text: &str) -> String {
    text.chars()
        .filter(|glyph| !glyph.is_control())
        .map(|glyph| {
            let narrow = (' '..='~').contains(&glyph)
                || ('\u{a0}'..='\u{24f}').contains(&glyph)
                || ('\u{370}'..='\u{4ff}').contains(&glyph)
                || rounded_glyph(glyph);
            if narrow { glyph } else { '?' }
        })
        .collect()
}

/// The columns `line` takes on a console: its characters, less its colour
/// codes.
pub fn visible_width(line: &str) -> usize {
    let mut width = 0;
    let mut escaped = false;
    for glyph in line.chars() {
        match (escaped, glyph) {
            (false, '\x1b') => escaped = true,
            (true, glyph) if glyph.is_ascii_alphabetic() => escaped = false,
            (true, _) => {}
            (false, _) => width += 1,
        }
    }
    width
}

/// `text` cut to `width` columns, with an ellipsis when cut.
pub fn clip(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.to_owned();
    }
    if width == 0 {
        return String::new();
    }
    let mut cut: String = text.chars().take(width - 1).collect();
    cut.push('…');
    cut
}

/// `path` cut to `width` columns in its middle, keeping its file name.
pub fn clip_middle(path: &str, width: usize) -> String {
    let length = path.chars().count();
    if length <= width {
        return path.to_owned();
    }
    let name = path
        .rsplit(['\\', '/'])
        .next()
        .map_or(0, |name| name.chars().count() + 1);
    if name + 2 > width {
        return clip(path, width);
    }
    let head = width - name - 1;
    let start: String = path.chars().take(head).collect();
    let end: String = path.chars().skip(length - name).collect();
    format!("{start}…{end}")
}

/// The columns `pieces` take.
pub fn pieces_width(pieces: &[Piece]) -> usize {
    pieces.iter().map(|(_, text)| text.chars().count()).sum()
}

/// `pieces` in their colours, cut to `width` columns, without padding.
fn joined(pieces: &[Piece], width: usize, palette: &Palette) -> (String, usize) {
    let mut out = String::new();
    let mut used = 0;
    for (tone, text) in pieces {
        if used >= width {
            break;
        }
        let text = clip(text, width - used).replace(GLUE, " ");
        used += text.chars().count();
        out.push_str(&palette.paint(*tone, &text));
    }
    (out, used)
}

/// `text` with its spaces glued, so that wrapping never breaks inside it.
pub fn glued(text: &str) -> String {
    text.replace(' ', "\u{a0}")
}

/// `parts`, each glued, joined by quiet dots: wrapped, the line breaks
/// only between two parts, never inside one.
pub fn glued_parts(parts: &[Piece]) -> Vec<Piece> {
    let mut pieces = Vec::with_capacity(parts.len() * 2);
    for (index, (tone, text)) in parts.iter().enumerate() {
        if index > 0 {
            pieces.push((Tone::Quiet, PARTS.to_owned()));
        }
        pieces.push((*tone, glued(text)));
    }
    pieces
}

/// `parts` joined by quiet dots, as many of them as fit in `width`
/// columns: the last are left out whole when they do not fit, and none is
/// left when not even the first fits.
pub fn fit_parts(parts: &[Piece], width: usize) -> Vec<Piece> {
    let mut pieces = Vec::with_capacity(parts.len() * 2);
    let mut used = 0;
    for (index, (tone, text)) in parts.iter().enumerate() {
        let gap = if index == 0 { 0 } else { PARTS.chars().count() };
        let length = text.chars().count();
        if used + gap + length > width {
            break;
        }
        if index > 0 {
            pieces.push((Tone::Quiet, PARTS.to_owned()));
        }
        pieces.push((*tone, text.clone()));
        used += gap + length;
    }
    pieces
}

/// `pieces` in their colours, cut or padded to `width` columns.
pub fn fit(pieces: &[Piece], width: usize, palette: &Palette) -> String {
    let (mut out, used) = joined(pieces, width, palette);
    out.push_str(&" ".repeat(width - used));
    out
}

/// `left` at the left and `right` at the right of `width` columns; `right`
/// is left out when the two do not fit with a space between them.
pub fn spread(left: &[Piece], right: &[Piece], width: usize, palette: &Palette) -> String {
    let (mut out, used) = joined(left, width, palette);
    let room = width - used;
    let right_width = pieces_width(right);
    if right_width > 0 && right_width < room {
        out.push_str(&" ".repeat(room - right_width));
        out.push_str(&joined(right, right_width, palette).0);
    } else {
        out.push_str(&" ".repeat(room));
    }
    out
}

/// The top of a frame `width` columns wide.
pub fn top(width: usize, palette: &Palette) -> String {
    palette.paint(
        Tone::Quiet,
        &format!("╭{}╮", "─".repeat(width.saturating_sub(2))),
    )
}

/// A rule across a frame `width` columns wide.
pub fn rule(width: usize, palette: &Palette) -> String {
    palette.paint(
        Tone::Quiet,
        &format!("├{}┤", "─".repeat(width.saturating_sub(2))),
    )
}

/// A rule across a frame `width` columns wide that a divider meets: each
/// of `joints` is a column of the line, counted from the frame's left
/// edge, and the joint drawn there, `┬` where panes start under the rule
/// and `┴` where they end above it.
pub(crate) fn split_rule(width: usize, joints: &[(usize, char)], palette: &Palette) -> String {
    let line: String = (1..width.saturating_sub(1))
        .map(|column| {
            joints
                .iter()
                .find(|&&(at, _)| at == column)
                .map_or('─', |&(_, joint)| joint)
        })
        .collect();
    palette.paint(Tone::Quiet, &format!("├{line}┤"))
}

/// A line of two panes in a frame: `left` and `right`, each as wide as its
/// pane already, between the frame's edges and the divider.
pub(crate) fn panes(left: &str, right: &str, palette: &Palette) -> String {
    let bar = palette.paint(Tone::Quiet, "│");
    format!("{bar} {left} {bar} {right} {bar}")
}

/// A line of two panes whose left pane, `left` columns wide, holds a rule
/// from the frame's edge to the divider, beside `right`, as wide as its
/// pane already.
pub(crate) fn left_rule(left: usize, right: &str, palette: &Palette) -> String {
    format!(
        "{} {right} {}",
        palette.paint(Tone::Quiet, &format!("├{}┤", "─".repeat(left + 2))),
        palette.paint(Tone::Quiet, "│")
    )
}

/// The lines that end a frame `width` columns wide: the credits in a
/// section of their own, a rule and a row with the licence on its left and
/// the origin on its right, quiet, the heart in the failures' red; then the
/// plain bottom edge. A frame too narrow for both on the row leaves out the
/// origin, then the licence; a text is never cut, and with neither the
/// edge alone ends the frame.
pub fn bottom(width: usize, palette: &Palette) -> Vec<String> {
    let mut lines = match credits(width, HEART, palette) {
        Some(row) => vec![rule(width, palette), row],
        None => Vec::new(),
    };
    lines.push(base(width, palette));
    lines
}

/// The plain bottom edge of a frame `width` columns wide, which ends a
/// frame alone where its credits are left out.
pub fn base(width: usize, palette: &Palette) -> String {
    palette.paint(
        Tone::Quiet,
        &format!("╰{}╯", "─".repeat(width.saturating_sub(2))),
    )
}

/// The credits' row of a frame `width` columns wide, between its edges,
/// with `heart` in the origin: the licence on its left and the origin on
/// its right, or the licence alone where the two do not fit with a space
/// between them; `None` where the licence does not fit either.
fn credits(width: usize, heart: &str, palette: &Palette) -> Option<String> {
    let inner = width
        .checked_sub(4)
        .filter(|&inner| inner >= LICENCE.chars().count())?;
    let origin = [
        (Tone::Quiet, MADE_WITH.to_owned()),
        (Tone::Failed, heart.to_owned()),
        (Tone::Quiet, IN_SRI_LANKA.to_owned()),
    ];
    let row = spread(
        &[(Tone::Quiet, LICENCE.to_owned())],
        &origin,
        inner,
        palette,
    );
    Some(edge(&row, palette))
}

/// `line` laid out again for the ASCII set, love in place of the heart,
/// when it is the credits' row that [`bottom`] drew in either palette;
/// `None` for any other line.
fn ascii_credits(line: &str) -> Option<String> {
    if !line.contains(HEART) {
        return None;
    }
    let width = visible_width(line);
    [&COLOURED, &PLAIN]
        .into_iter()
        .find(|palette| credits(width, HEART, palette).as_deref() == Some(line))
        .and_then(|palette| credits(width, LOVE, palette))
}

/// `text`, already as wide as the frame's inside, between its edges.
pub fn edge(text: &str, palette: &Palette) -> String {
    format!(
        "{} {text} {}",
        palette.paint(Tone::Quiet, "│"),
        palette.paint(Tone::Quiet, "│")
    )
}

/// The width of a frame on a console `columns` wide: a column less than
/// the console, however wide, so that the console never wraps at its last
/// column; `None` at [`NARROWEST`] columns and fewer, where the compact
/// form takes its place.
pub fn frame_width(columns: usize) -> Option<usize> {
    (columns > NARROWEST).then(|| columns - 1)
}

/// The cells of the graphic of a status row `inner` columns wide, such as
/// a bar or a trace: the columns left beside its mark, its name and 39
/// columns of text, at most 46, its width in a frame of 104 columns.
pub fn graphic_cells(inner: usize) -> usize {
    inner.saturating_sub(ROW_FIXED).min(GRAPHIC_MOST)
}

/// The title row, `inner` columns wide: Ravana and its version, then
/// `words`, what the view is or does; `context` quietly on the right, left
/// out whole when it does not fit.
pub fn title_row(words: &[Piece], context: &str, inner: usize, palette: &Palette) -> String {
    let mut left = vec![
        (Tone::Title, BRAND.to_owned()),
        (Tone::Quiet, String::from(" · ")),
    ];
    left.extend_from_slice(words);
    spread(&left, &[(Tone::Quiet, context.to_owned())], inner, palette)
}

/// A header row, `inner` columns wide: `label` quietly in its column, then
/// `value`, cut or padded.
pub fn label_row(label: &str, value: &[Piece], inner: usize, palette: &Palette) -> String {
    let mut pieces = vec![(Tone::Quiet, format!("{label:<LABEL$}"))];
    pieces.extend_from_slice(value);
    fit(&pieces, inner, palette)
}

/// A status row, `inner` columns wide: its mark, its name in bold, a
/// graphic when it has one, of [`graphic_cells`] cells by custom, and its
/// text, cut or padded to the rest.
pub fn status_row(
    mark: Mark,
    name: &str,
    graphic: Option<&str>,
    text: &[Piece],
    inner: usize,
    palette: &Palette,
) -> String {
    let mut out = palette.paint(mark.tone(), &mark.glyph().to_string());
    out.push(' ');
    out.push_str(&palette.paint(
        Tone::Bold,
        &format!("{:<NAME_TEXT$}", clip(name, NAME_TEXT)),
    ));
    out.push(' ');
    let mut used = NAME;
    if let Some(graphic) = graphic {
        used += visible_width(graphic) + 1;
        out.push_str(graphic);
        out.push(' ');
    }
    out.push_str(&fit(text, inner.saturating_sub(used), palette));
    out
}

/// `text` within `room` columns: whole where it fits, else its last parts
/// left out one at a time, each from its quiet dot on, never its first.
pub(crate) fn shortened(mut text: Vec<Piece>, room: usize) -> Vec<Piece> {
    while pieces_width(&text) > room {
        match text.iter().rposition(|(_, words)| words == PARTS) {
            Some(at) if at > 0 => text.truncate(at),
            _ => break,
        }
    }
    text
}

/// A row of workers, `inner` columns wide: its mark and name as a status
/// row has them, a cell for each worker in the graphic column, and `text`
/// after the column, shortened to fit. The cells keep one size in every
/// row of one `span`, the most workers such a row shows. Each cell is one
/// worker where the column holds `span` cells, else as many workers as
/// that takes. A cell of several workers is filled when half of them are.
pub(crate) fn workers_row(
    mark: Mark,
    name: &str,
    cells: &[Piece],
    span: usize,
    text: &[Piece],
    inner: usize,
    palette: &Palette,
) -> String {
    let column = graphic_cells(inner);
    let per = span.max(cells.len()).div_ceil(column.max(1)).max(1);
    let mut graphic = String::new();
    let mut drawn = 0;
    for group in cells.chunks(per) {
        let filled = group.iter().filter(|(_, glyph)| glyph == FILLED).count();
        let cell = if filled * 2 >= group.len() {
            group.iter().find(|(_, glyph)| glyph == FILLED)
        } else {
            group.iter().find(|(_, glyph)| glyph != FILLED)
        };
        if let Some((tone, glyph)) = cell {
            graphic.push_str(&palette.paint(*tone, glyph));
            drawn += 1;
        }
    }
    graphic.push_str(&" ".repeat(column.saturating_sub(drawn)));
    let room = inner.saturating_sub(NAME + column.max(drawn) + 1);
    status_row(
        mark,
        name,
        Some(&graphic),
        &shortened(text.to_vec(), room),
        inner,
        palette,
    )
}

/// A line under a status row, `inner` columns wide: `text` under the
/// row's text, cut or padded.
pub fn continued(text: &[Piece], inner: usize, palette: &Palette) -> String {
    let indent = NAME.min(inner);
    format!(
        "{}{}",
        " ".repeat(indent),
        fit(text, inner - indent, palette)
    )
}

/// A timed row, `inner` columns wide: its mark, `field` right-aligned in
/// five columns, quiet when it is a clock and plain when it is a count,
/// then `text`, cut to fit, and `detail` quietly on the right, left out
/// whole when it does not fit.
pub fn timed_row(
    mark: Mark,
    field: &str,
    text: &str,
    detail: &str,
    inner: usize,
    palette: &Palette,
) -> String {
    let field = format!("{field:>FIELD$}");
    let tone = if field.contains(':') {
        Tone::Quiet
    } else {
        Tone::Plain
    };
    marked(
        vec![
            (mark.tone(), mark.glyph().to_string()),
            (Tone::Plain, String::from(" ")),
            (tone, field),
            (Tone::Plain, String::from("  ")),
        ],
        text,
        detail,
        inner,
        palette,
    )
}

/// An item row, `inner` columns wide: its mark, `text`, cut to fit, and
/// `detail` quietly on the right, left out whole when it does not fit.
pub(crate) fn item_row(
    mark: Mark,
    text: &str,
    detail: &str,
    inner: usize,
    palette: &Palette,
) -> String {
    marked(
        vec![
            (mark.tone(), mark.glyph().to_string()),
            (Tone::Plain, String::from(" ")),
        ],
        text,
        detail,
        inner,
        palette,
    )
}

/// `left`, then `text` cut to fit, then `detail` quietly on the right when
/// it fits with a column to spare before it, `inner` columns in all.
fn marked(left: Vec<Piece>, text: &str, detail: &str, inner: usize, palette: &Palette) -> String {
    let area = inner.saturating_sub(pieces_width(&left));
    let detail_width = detail.chars().count();
    let room = if detail_width > 0 && detail_width + 2 <= area {
        area - detail_width - 1
    } else {
        area
    };
    let mut pieces = left;
    pieces.push((Tone::Plain, clip(text, room)));
    let right = if room < area {
        vec![(Tone::Quiet, detail.to_owned())]
    } else {
        Vec::new()
    };
    spread(&pieces, &right, inner, palette)
}

/// A time in a live panel's feed: minutes and seconds, or hours too in
/// work past its first hour, `long`, so that every row's time lines up.
pub fn feed_clock(at: Duration, long: bool) -> String {
    let seconds = at.as_secs();
    if long {
        format!(
            "{}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
    } else {
        format!("{:02}:{:02}", seconds / 60, seconds % 60)
    }
}

/// `count` and its noun, `one` or `many` as it agrees, the count grouped:
/// 1 warning, 1,204 warnings.
pub fn counted(count: u64, one: &str, many: &str) -> String {
    if count == 1 {
        format!("1 {one}")
    } else {
        format!("{} {many}", grouped(count))
    }
}

/// `text` broken into lines `width` columns wide at spaces.
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut line = String::new();
    for word in text.split(' ') {
        let fits = line.chars().count() + 1 + word.chars().count() <= width;
        if line.is_empty() || fits {
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        } else {
            lines.push(std::mem::take(&mut line));
            line.push_str(word);
        }
    }
    lines.push(line);
    lines
}

/// A glyph of text and its tone.
type Glyph = (Tone, char);

/// A word and the spaces before it: what wrapping moves to the next line
/// whole.
#[derive(Debug)]
struct Unit {
    /// The spaces before it.
    gap: Vec<Glyph>,
    /// The word, with a separator after it glued on.
    word: Vec<Glyph>,
}

/// `pieces` broken into lines at spaces, the first `first` columns wide
/// and the rest `rest`, each glyph keeping its tone. A separator `·` stays
/// at the end of a line with the word before it, so that no line starts
/// with one; a word longer than its line breaks after its last `\` that
/// fits, or where the line ends. Spaces at the start of the text are kept
/// on its first line, and those where it breaks are left out.
pub fn wrap_pieces(pieces: &[Piece], first: usize, rest: usize) -> Vec<Vec<Piece>> {
    let mut done: Vec<Vec<Glyph>> = Vec::new();
    let mut line: Vec<Glyph> = Vec::new();
    let mut width = first.max(1);
    for (index, Unit { gap, mut word }) in units(pieces).into_iter().enumerate() {
        let keeps_gap = !line.is_empty() || index == 0;
        let gap_width = if keeps_gap { gap.len() } else { 0 };
        if line.len() + gap_width + word.len() <= width {
            if keeps_gap {
                line.extend(gap);
            }
            line.extend(word);
            continue;
        }
        if !line.is_empty() {
            done.push(std::mem::take(&mut line));
            width = rest.max(1);
        }
        while word.len() > width {
            let tail = word.split_off(break_after(&word, width));
            done.push(word);
            width = rest.max(1);
            word = tail;
        }
        line = word;
    }
    done.push(line);
    done.iter().map(|line| toned(line)).collect()
}

/// The words of `pieces` with the spaces before each, a separator `·`
/// glued to the word before it.
fn units(pieces: &[Piece]) -> Vec<Unit> {
    let mut units: Vec<Unit> = Vec::new();
    let mut gap: Vec<Glyph> = Vec::new();
    let mut word: Vec<Glyph> = Vec::new();
    for (tone, text) in pieces {
        for glyph in text.chars() {
            if glyph == ' ' {
                if !word.is_empty() {
                    push_unit(
                        &mut units,
                        std::mem::take(&mut gap),
                        std::mem::take(&mut word),
                    );
                }
                gap.push((*tone, glyph));
            } else {
                word.push((*tone, glyph));
            }
        }
    }
    if !word.is_empty() {
        push_unit(&mut units, gap, word);
    }
    units
}

/// Adds `word` and the spaces before it, `gap`, to `units`, or glues them
/// to the word before when `word` is a separator.
fn push_unit(units: &mut Vec<Unit>, gap: Vec<Glyph>, word: Vec<Glyph>) {
    let separator = matches!(word.as_slice(), [(_, SEPARATOR)]);
    match units.last_mut() {
        Some(last) if separator => {
            last.word.extend(gap);
            last.word.extend(word);
        }
        _ => units.push(Unit { gap, word }),
    }
}

/// Where `word`, longer than `width` columns, breaks: after its last `\`
/// within them, or at their end; earlier when the rest would start with a
/// space or a separator glued to the word.
fn break_after(word: &[Glyph], width: usize) -> usize {
    let mut cut = word
        .iter()
        .take(width)
        .rposition(|&(_, glyph)| glyph == '\\')
        .map_or(width, |at| at + 1);
    while cut > 1
        && word
            .get(cut)
            .is_some_and(|&(_, glyph)| glyph == ' ' || glyph == SEPARATOR)
    {
        cut -= 1;
    }
    cut
}

/// `glyphs` as pieces, one for each run of a tone.
fn toned(glyphs: &[Glyph]) -> Vec<Piece> {
    let mut pieces: Vec<Piece> = Vec::new();
    for &(tone, glyph) in glyphs {
        match pieces.last_mut() {
            Some((last, text)) if *last == tone => text.push(glyph),
            _ => pieces.push((tone, glyph.to_string())),
        }
    }
    pieces
}

/// The half cells of `cells` that `fraction` fills.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "a fraction of a short bar"
)]
pub fn filled_halves(fraction: f64, cells: usize) -> usize {
    ((fraction.clamp(0.0, 1.0) * (2 * cells) as f64).round() as usize).min(2 * cells)
}

/// A bar of `cells` columns filled to `fraction` in `tone`, its empty part
/// drawn quietly in a lighter line, so that it reads without colour too.
pub fn bar(fraction: f64, cells: usize, tone: Tone, palette: &Palette) -> String {
    let halves = filled_halves(fraction, cells);
    let full = halves / 2;
    let half = halves % 2 == 1;
    let filled: String = std::iter::repeat_n(BAR_FILLED, full)
        .chain(half.then_some(BAR_HALF))
        .collect();
    let rest = cells - full - usize::from(half);
    let empty: String = std::iter::repeat_n(BAR_EMPTY, rest).collect();
    let mut out = String::new();
    if !filled.is_empty() {
        out.push_str(&palette.paint(tone, &filled));
    }
    if !empty.is_empty() {
        out.push_str(&palette.paint(Tone::Quiet, &empty));
    }
    out
}

/// `value` with its thousands grouped: 26,503.
pub fn grouped(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// A byte count in the largest binary unit that keeps it above one, with
/// one decimal: 393.2 MiB.
#[expect(
    clippy::cast_precision_loss,
    reason = "byte counts are shown to one decimal"
)]
pub fn bytes(value: u64) -> String {
    const UNITS: [&str; 5] = ["KiB", "MiB", "GiB", "TiB", "PiB"];
    if value < 1024 {
        return format!("{value} B");
    }
    let mut amount = value as f64 / 1024.0;
    let mut unit = 0;
    while amount >= 1024.0 && unit + 1 < UNITS.len() {
        amount /= 1024.0;
        unit += 1;
    }
    format!("{amount:.1} {}", UNITS[unit])
}

/// A byte count in gibibytes to one decimal, without the unit: 9.6.
#[expect(
    clippy::cast_precision_loss,
    reason = "byte counts are shown to one decimal"
)]
pub fn gib(value: u64) -> String {
    format!("{:.1}", value as f64 / f64::from(1_u32 << 30))
}

/// A rate in megabytes a second, whole: 41 MB/s.
pub fn megabytes_a_second(bytes_a_second: f64) -> String {
    format!("{:.0} MB/s", (bytes_a_second / 1e6).max(0.0))
}

/// A duration the way people read one: 0.4 s, 42 s, 3:07, 1:02:03.
pub fn duration(value: Duration) -> String {
    let seconds = value.as_secs();
    if seconds < 10 {
        format!("{}.{} s", seconds, value.subsec_millis() / 100)
    } else if seconds < 60 {
        format!("{seconds} s")
    } else {
        clock(value, false)
    }
}

/// A time on a clock that starts at zero: 3:07, or 1:02:03 from an hour;
/// minutes with two digits when `padded`: 03:07.
pub fn clock(value: Duration, padded: bool) -> String {
    let seconds = value.as_secs();
    if seconds >= 3600 {
        format!(
            "{}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
    } else if padded {
        format!("{:02}:{:02}", seconds / 60, seconds % 60)
    } else {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }
}

/// Draws a panel over its last frame, in place.
#[derive(Debug, Default)]
pub struct Redraw {
    /// The columns each line of the last frame took.
    drawn: Vec<usize>,
}

impl Redraw {
    /// The rows the last frame takes on a console `columns` wide.
    fn rows(&self, columns: usize) -> usize {
        self.drawn
            .iter()
            .map(|&width| width.div_ceil(columns.max(1)).max(1))
            .sum()
    }

    /// The escape text that prints `above` where the last frame began and
    /// then draws `lines` below it, on a console `columns` wide.
    pub fn frame(&mut self, above: &[String], lines: &[String], columns: usize) -> String {
        let mut out = String::from("\x1b[?2026h");
        let rows = self.rows(columns);
        if rows > 0 {
            let _ = write!(out, "\x1b[{rows}F");
        }
        for line in above.iter().chain(lines) {
            let _ = writeln!(out, "{line}\x1b[K");
        }
        out.push_str("\x1b[J\x1b[?2026l");
        self.drawn = lines.iter().map(|line| visible_width(line)).collect();
        out
    }

    /// The escape text that erases the last frame, on a console `columns`
    /// wide; the next frame starts where it was.
    pub fn clear(&mut self, columns: usize) -> String {
        let rows = self.rows(columns);
        self.drawn.clear();
        if rows == 0 {
            String::new()
        } else {
            format!("\x1b[{rows}F\x1b[J")
        }
    }

    /// Forgets the last frame, which is kept on the console: the next one
    /// starts below it.
    pub fn keep(&mut self) {
        self.drawn.clear();
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{
        COLOURED, GRAPHIC_MOST, Glyphs, Mark, NAME, NARROWEST, PLAIN, Redraw, SQUARE, Tone, WIDEST,
        bar, base, bottom, bytes, clean, clip, clip_middle, clock, counted, duration, fit,
        fit_parts, frame_width, gib, glued_parts, graphic_cells, grouped, item_row, left_rule,
        panes, rounded_glyph, split_rule, spread, square_glyph, status_row, stray_glyphs,
        timed_row, visible_width, wrap_pieces,
    };

    /// Parts join with quiet dots and leave out their last whole where
    /// they do not fit; glued, a part never breaks when wrapped, and a
    /// drawn line shows its glue as spaces.
    #[test]
    fn parts_fit_whole() {
        let parts = [
            (Tone::Plain, String::from("1484x835")),
            (Tone::Plain, String::from("34% of the pixels")),
        ];
        let shown = |width: usize| -> String {
            fit_parts(&parts, width)
                .iter()
                .map(|(_, text)| text.as_str())
                .collect()
        };
        assert_eq!(shown(28), "1484x835 · 34% of the pixels");
        assert_eq!(shown(27), "1484x835");
        assert_eq!(shown(8), "1484x835");
        assert_eq!(shown(7), "");
        assert_eq!(fit_parts(&parts, 40)[1], (Tone::Quiet, String::from(" · ")));
        let glued = glued_parts(&[
            (Tone::Plain, String::from("8 GB")),
            (Tone::Plain, String::from("driver 621.47")),
        ]);
        let drawn: Vec<String> = wrap_pieces(&glued, 14, 14)
            .iter()
            .map(|line| fit(line, 14, &PLAIN))
            .collect();
        assert_eq!(drawn, ["8 GB ·        ", "driver 621.47 "]);
        assert_eq!(
            fit(&glued, 30, &COLOURED),
            format!("8 GB\x1b[90m · \x1b[0mdriver 621.47{}", " ".repeat(10))
        );
    }

    /// A rule a divider meets has its joints where asked, and a line of
    /// panes, with or without a rule in its left pane, is as wide as the
    /// frame, its divider under the joint.
    #[test]
    fn panes_line_up() {
        assert_eq!(split_rule(12, &[(4, '┬')], &PLAIN), "├───┬──────┤");
        assert_eq!(
            split_rule(12, &[(4, '┴'), (8, '┬')], &PLAIN),
            "├───┴───┬──┤"
        );
        assert_eq!(panes("ab", "cd", &PLAIN), "│ ab │ cd │");
        assert_eq!(left_rule(2, "cd", &PLAIN), "├────┤ cd │");
        for palette in [&COLOURED, &PLAIN] {
            let rule = split_rule(11, &[(5, '┬')], palette);
            assert_eq!(visible_width(&rule), 11);
            assert_eq!(visible_width(&panes("ab", "cd", palette)), 11);
            assert_eq!(visible_width(&left_rule(2, "cd", palette)), 11);
        }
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

    /// Status rows keep the grid at every width a frame takes, coloured
    /// or not: exactly as wide as the frame's inside, the text at column
    /// 14 without a graphic and 39 columns from the end after one, 37 at
    /// 80 columns, until the graphic is at its widest in a frame of 104
    /// columns; past that the text starts at column 61 and takes the rest.
    /// A frame is a column narrower than its console, however wide.
    #[test]
    fn status_rows_keep_the_grid() {
        let text = [
            (Tone::Plain, String::from("17.3 of 31.6 GiB in use")),
            (Tone::Quiet, String::from(" · ")),
            (Tone::Plain, String::from("14.3 GiB free")),
        ];
        for width in NARROWEST..=WIDEST {
            let inner = width - 4;
            assert_eq!(frame_width(width + 1), Some(width));
            for palette in [&COLOURED, &PLAIN] {
                let bare = status_row(Mark::Done, "memory", None, &text, inner, palette);
                assert_eq!(visible_width(&bare), inner);
                let bare = visible(&bare);
                assert_eq!(
                    bare.find("17.3").map(|at| bare[..at].chars().count()),
                    Some(NAME)
                );
                let cells = graphic_cells(inner);
                let graphic = bar(0.5, cells, Tone::Done, palette);
                let row = status_row(Mark::Done, "memory", Some(&graphic), &text, inner, palette);
                assert_eq!(visible_width(&row), inner);
                let row = visible(&row);
                let column = row.find("17.3").map(|at| row[..at].chars().count());
                assert_eq!(column, Some((inner - 39).min(61)), "{width}");
                assert_eq!(cells == GRAPHIC_MOST, width >= 104, "{width}");
                if width == 80 {
                    assert_eq!(column, Some(37));
                }
            }
        }
        assert_eq!(frame_width(64), None);
        assert_eq!(frame_width(400), Some(399));
    }

    /// Timed and item rows keep their width, with the detail on the right
    /// only when it fits.
    #[test]
    fn marked_rows_fit() {
        for palette in [&COLOURED, &PLAIN] {
            let feed = timed_row(
                Mark::Done,
                "00:03",
                "graphics device ready",
                "2.6 s",
                76,
                palette,
            );
            assert_eq!(visible_width(&feed), 76);
            assert!(visible(&feed).starts_with("√ 00:03  graphics device ready"));
            assert!(visible(&feed).ends_with(" 2.6 s"));
            let count = timed_row(
                Mark::Info,
                "162",
                "msvcp140.dll",
                "beside the game",
                76,
                palette,
            );
            assert!(visible(&count).starts_with("»   162  msvcp140.dll"));
            let item = item_row(Mark::Failed, "x.bin", "4.0 KiB", 20, palette);
            assert_eq!(visible(&item), format!("× x.bin{}4.0 KiB", " ".repeat(6)));
            let crowded = item_row(Mark::Failed, "x.bin", "a detail far too long", 20, palette);
            assert_eq!(visible(&crowded), format!("× x.bin{}", " ".repeat(13)));
        }
    }

    /// The worst of several marks is the most serious: a failure, then a
    /// warning, work under way, news, something done and something waiting.
    #[test]
    fn marks_rank_by_seriousness() {
        let ranked = [
            Mark::Waiting,
            Mark::Done,
            Mark::Info,
            Mark::Busy,
            Mark::Warning,
            Mark::Failed,
        ];
        for pair in ranked.windows(2) {
            assert!(pair[0] < pair[1], "{pair:?}");
        }
        assert_eq!(
            [Mark::Done, Mark::Busy, Mark::Info].into_iter().max(),
            Some(Mark::Busy)
        );
        assert_eq!(Mark::Busy.glyph(), '●');
        assert_eq!(Mark::Warning.tone(), Tone::Warning);
    }

    /// Counts agree with their nouns, grouped.
    #[test]
    fn counts_agree() {
        assert_eq!(counted(0, "warning", "warnings"), "0 warnings");
        assert_eq!(counted(1, "warning", "warnings"), "1 warning");
        assert_eq!(counted(2, "warning", "warnings"), "2 warnings");
        assert_eq!(counted(1_204, "warning", "warnings"), "1,204 warnings");
        assert_eq!(
            counted(1, "line only in the log", "lines only in the log"),
            "1 line only in the log"
        );
    }

    /// Wrapped pieces keep their tones, no line starts with a separator,
    /// a long path breaks after a backslash and a long word where its line
    /// ends.
    #[test]
    fn wraps_pieces() {
        let text = [
            (Tone::Plain, String::from("CLZERO")),
            (Tone::Quiet, String::from(" · ")),
            (Tone::Plain, String::from("MONITORX/MWAITX")),
            (Tone::Quiet, String::from(" · ")),
            (
                Tone::Plain,
                String::from("RDPRU absent: Ravana patches each once"),
            ),
        ];
        for width in 6..=60 {
            let lines = wrap_pieces(&text, width, width);
            let joined: String = lines
                .iter()
                .flatten()
                .map(|(_, text)| text.as_str())
                .collect();
            assert_eq!(
                joined.replace(' ', ""),
                "CLZERO·MONITORX/MWAITX·RDPRUabsent:Ravanapatcheseachonce"
            );
            for line in &lines {
                let shown: String = line.iter().map(|(_, text)| text.as_str()).collect();
                assert!(!shown.starts_with('·'), "{width}: {shown}");
                assert!(!shown.starts_with(' '), "{width}: {shown}");
                assert!(shown.chars().count() <= width, "{width}: {shown}");
                for (tone, piece) in line {
                    let expected = if piece.contains('·') {
                        Tone::Quiet
                    } else {
                        Tone::Plain
                    };
                    if piece.trim().is_empty() {
                        continue;
                    }
                    assert_eq!(*tone, expected, "{width}: {piece}");
                }
            }
        }
        let shown: Vec<String> = wrap_pieces(&text, 26, 26)
            .iter()
            .map(|line| line.iter().map(|(_, text)| text.as_str()).collect())
            .collect();
        assert_eq!(
            shown,
            [
                "CLZERO · MONITORX/MWAITX ·",
                "RDPRU absent: Ravana",
                "patches each once"
            ]
        );
        let path = [(
            Tone::Plain,
            String::from(r"%LOCALAPPDATA%\Ravana\cache\translated\PS_Example_ps.dxil"),
        )];
        let lines = wrap_pieces(&path, 40, 40);
        let shown: Vec<String> = lines
            .iter()
            .map(|line| line.iter().map(|(_, text)| text.as_str()).collect())
            .collect();
        assert_eq!(
            shown,
            [
                r"%LOCALAPPDATA%\Ravana\cache\translated\",
                "PS_Example_ps.dxil"
            ]
        );
        let word = [(Tone::Plain, String::from("abcdefghij"))];
        let shown: Vec<String> = wrap_pieces(&word, 4, 3)
            .iter()
            .map(|line| line.iter().map(|(_, text)| text.as_str()).collect())
            .collect();
        assert_eq!(shown, ["abcd", "efg", "hij"]);
        assert_eq!(wrap_pieces(&[], 10, 10), vec![Vec::new()]);
    }

    /// The ASCII set draws every glyph of the other two sets in ASCII, the
    /// marks as look-alikes.
    #[test]
    fn ascii_set() {
        let every: String = (0..=0xffff_u32)
            .filter_map(char::from_u32)
            .filter(|&glyph| rounded_glyph(glyph) || square_glyph(glyph))
            .collect();
        assert!(Glyphs::Ascii.draw(&every).is_ascii());
        assert_eq!(Glyphs::Ascii.draw("╭─╮ │ ├┤ ╰─╯"), "+-+ | ++ +-+");
        assert_eq!(Glyphs::Ascii.draw("┌═╸┐ ╨╫┸╂"), "+==+ ++++");
        assert_eq!(
            Glyphs::Ascii.draw("· √ ● ■ • » ! × □ … —"),
            "- + * * * > ! x . ... -"
        );
        assert_eq!(Glyphs::Ascii.draw("Écran"), "?cran");
    }

    /// Panels draw only the glyphs of the rounded set, and the square set
    /// puts glyphs every console font has in place of the others.
    #[test]
    fn draws_only_glyphs_of_its_sets() {
        assert_eq!(stray_glyphs(include_str!("panel.rs")), Vec::<char>::new());
        for (rounded, square) in SQUARE {
            assert!(rounded_glyph(rounded), "{rounded}");
            assert!(square_glyph(square), "{square}");
        }
        for glyph in ['╭', '━', '╸', '●', '□', '┸', '╂'] {
            assert!(!square_glyph(glyph), "{glyph}");
            assert!(square_glyph(
                Glyphs::Square
                    .draw(&glyph.to_string())
                    .chars()
                    .next()
                    .unwrap()
            ));
        }
    }

    /// The lines that end a frame, at every width from 20 to 300, in every
    /// set and palette, are exactly as wide as the frame: a rule and the
    /// credits' row, the licence on its left and the origin on its right
    /// while both fit with a space between them, then the licence alone;
    /// then the plain bottom edge, which alone ends a frame too narrow for
    /// the licence. In the ASCII set the origin says love for the heart.
    #[test]
    fn bottom_ends_with_the_credits() {
        let sets = [
            (
                Glyphs::Rounded,
                ['├', '┤', '╰', '╯', '─', '│'],
                "Made with ♥ in Sri Lanka",
            ),
            (
                Glyphs::Square,
                ['├', '┤', '└', '┘', '─', '│'],
                "Made with ♥ in Sri Lanka",
            ),
            (
                Glyphs::Ascii,
                ['+', '+', '+', '+', '-', '|'],
                "Made with love in Sri Lanka",
            ),
        ];
        let licence = "Released under GPL-3.0 license";
        for (glyphs, [join, end, corner, last, fill, side], origin) in sets {
            let across = |width: usize, from: char, to: char| {
                format!("{from}{}{to}", fill.to_string().repeat(width - 2))
            };
            let origin_width = origin.chars().count();
            for width in 20..=WIDEST {
                let inner = width - 4;
                let mut expected = Vec::new();
                if inner > 30 + origin_width {
                    expected.push(across(width, join, end));
                    expected.push(format!(
                        "{side} {licence}{}{origin} {side}",
                        " ".repeat(inner - 30 - origin_width)
                    ));
                } else if inner >= 30 {
                    expected.push(across(width, join, end));
                    expected.push(format!("{side} {licence}{} {side}", " ".repeat(inner - 30)));
                }
                expected.push(across(width, corner, last));
                for palette in [&COLOURED, &PLAIN] {
                    let drawn: Vec<String> = bottom(width, palette)
                        .iter()
                        .map(|line| glyphs.draw(line))
                        .collect();
                    for line in &drawn {
                        assert_eq!(visible_width(line), width, "{glyphs:?} at {width}");
                    }
                    let shown: Vec<String> = drawn.iter().map(|line| visible(line)).collect();
                    assert_eq!(shown, expected, "{glyphs:?} at {width}");
                }
            }
        }
    }

    /// As a frame narrows its credits leave out the origin first, below 59
    /// columns in the rounded and square sets and below 62 in the ASCII
    /// set, whose word is wider than the heart; then the licence, and the
    /// section with it, below 34. Every set draws the same credits at 80
    /// columns in its own glyphs, and the licence alone at 44; the heart,
    /// or the ASCII set's word for it, is red where there is colour and
    /// the rest quiet.
    #[test]
    fn bottom_drops_the_origin_first() {
        let drawn = |glyphs: Glyphs, width: usize| -> Vec<String> {
            bottom(width, &PLAIN)
                .iter()
                .map(|line| glyphs.draw(line))
                .collect()
        };
        let shows = |glyphs: Glyphs, width: usize, text: &str| {
            drawn(glyphs, width).iter().any(|line| line.contains(text))
        };
        for (glyphs, least) in [
            (Glyphs::Rounded, 59),
            (Glyphs::Square, 59),
            (Glyphs::Ascii, 62),
        ] {
            assert!(shows(glyphs, least, "Sri Lanka"), "{glyphs:?}");
            assert!(!shows(glyphs, least - 1, "Made"), "{glyphs:?}");
            assert!(
                shows(glyphs, least - 1, "Released under GPL-3.0 license"),
                "{glyphs:?}"
            );
            assert!(
                shows(glyphs, 34, "Released under GPL-3.0 license"),
                "{glyphs:?}"
            );
            assert_eq!(drawn(glyphs, 33).len(), 1, "{glyphs:?}");
        }
        assert_eq!(
            bottom(80, &PLAIN),
            [
                "├──────────────────────────────────────────────────────────────────────────────┤",
                "│ Released under GPL-3.0 license                      Made with ♥ in Sri Lanka │",
                "╰──────────────────────────────────────────────────────────────────────────────╯",
            ]
        );
        assert_eq!(
            drawn(Glyphs::Square, 80),
            [
                "├──────────────────────────────────────────────────────────────────────────────┤",
                "│ Released under GPL-3.0 license                      Made with ♥ in Sri Lanka │",
                "└──────────────────────────────────────────────────────────────────────────────┘",
            ]
        );
        assert_eq!(
            drawn(Glyphs::Ascii, 80),
            [
                "+------------------------------------------------------------------------------+",
                "| Released under GPL-3.0 license                   Made with love in Sri Lanka |",
                "+------------------------------------------------------------------------------+",
            ]
        );
        assert_eq!(
            bottom(44, &PLAIN),
            [
                "├──────────────────────────────────────────┤",
                "│ Released under GPL-3.0 license           │",
                "╰──────────────────────────────────────────╯",
            ]
        );
        assert_eq!(
            drawn(Glyphs::Ascii, 44),
            [
                "+------------------------------------------+",
                "| Released under GPL-3.0 license           |",
                "+------------------------------------------+",
            ]
        );
        assert_eq!(bottom(33, &PLAIN), [base(33, &PLAIN)]);
        assert_eq!(base(33, &PLAIN), format!("╰{}╯", "─".repeat(31)));
        assert_eq!(
            bottom(80, &COLOURED)[1],
            "\x1b[90m│\x1b[0m \x1b[90mReleased under GPL-3.0 license\x1b[0m                      \
             \x1b[90mMade with \x1b[0m\x1b[31m♥\x1b[0m\x1b[90m in Sri Lanka\x1b[0m \x1b[90m│\x1b[0m"
        );
        assert!(
            Glyphs::Ascii
                .draw(&bottom(80, &COLOURED)[1])
                .contains("\x1b[31mlove\x1b[0m")
        );
    }

    /// Windows Terminal and the console host with Consolas or Cascadia
    /// draw the rounded set; other fonts the square one.
    #[test]
    fn chooses_glyphs_by_font() {
        assert_eq!(Glyphs::for_console(true, None), Glyphs::Rounded);
        assert_eq!(
            Glyphs::for_console(false, Some("Consolas")),
            Glyphs::Rounded
        );
        assert_eq!(
            Glyphs::for_console(false, Some("Cascadia Mono")),
            Glyphs::Rounded
        );
        assert_eq!(
            Glyphs::for_console(false, Some("Lucida Console")),
            Glyphs::Square
        );
        assert_eq!(Glyphs::for_console(false, None), Glyphs::Square);
        assert_eq!(Glyphs::Square.draw("╭━╸─╮ ●□"), "┌══─┐ ■·");
    }

    /// Text from the system is cleaned to one column a character.
    #[test]
    fn cleans_text() {
        assert_eq!(
            clean("Speakers (Realtek(R) Audio)"),
            "Speakers (Realtek(R) Audio)"
        );
        assert_eq!(clean("a\x1b[31mb\tc\u{85}d"), "a[31mbcd");
        assert_eq!(clean("\u{30b9}\u{30d4}\u{30fc}\u{30ab}\u{30fc}"), "?????");
        assert_eq!(clean("Écran Café"), "Écran Café");
    }

    /// Text is cut with an ellipsis; paths in their middle, keeping the
    /// file name.
    #[test]
    fn clips() {
        assert_eq!(clip("abcdef", 6), "abcdef");
        assert_eq!(clip("abcdef", 4), "abc…");
        assert_eq!(clip("abcdef", 0), "");
        let path = r"C:\Users\Someone\AppData\Local\Ravana\logs\game-1796057086.log";
        let cut = clip_middle(path, 40);
        assert_eq!(cut.chars().count(), 40);
        assert!(cut.ends_with(r"\game-1796057086.log"), "{cut}");
        assert!(cut.starts_with(r"C:\Users\"), "{cut}");
        assert_eq!(clip_middle("short", 40), "short");
        assert_eq!(clip_middle(path, 10).chars().count(), 10);
    }

    /// A bar fills whole and half cells, and its empty part shows without
    /// colour too.
    #[test]
    fn bars() {
        assert_eq!(bar(0.0, 4, Tone::Done, &PLAIN), "────");
        assert_eq!(bar(1.0, 4, Tone::Done, &PLAIN), "━━━━");
        assert_eq!(bar(0.5, 4, Tone::Done, &PLAIN), "━━──");
        assert_eq!(bar(0.4, 4, Tone::Done, &PLAIN), "━╸──");
        assert_eq!(bar(2.0, 4, Tone::Done, &PLAIN), "━━━━");
        let coloured = bar(0.5, 4, Tone::Done, &COLOURED);
        assert_eq!(visible_width(&coloured), 4);
        assert!(coloured.contains("\x1b[32m━━"));
    }

    /// Rows are cut or padded to their width, and the right part is left
    /// out when it does not fit.
    #[test]
    fn rows_fit() {
        let left = [
            (Tone::Bold, String::from("RAVANA")),
            (Tone::Plain, String::from(" · run")),
        ];
        let right = [(Tone::Quiet, String::from("1.0.2.1"))];
        assert_eq!(spread(&left, &right, 20, &PLAIN), "RAVANA · run 1.0.2.1");
        assert_eq!(spread(&left, &right, 19, &PLAIN), "RAVANA · run       ");
        assert_eq!(fit(&left, 8, &PLAIN), "RAVANA …");
        assert_eq!(fit(&left, 7, &PLAIN), "RAVANA…");
        for palette in [&COLOURED, &PLAIN] {
            assert_eq!(visible_width(&spread(&left, &right, 30, palette)), 30);
            assert_eq!(visible_width(&fit(&left, 3, palette)), 3);
        }
    }

    /// Numbers read the way people write them.
    #[test]
    fn formats_numbers() {
        assert_eq!(grouped(0), "0");
        assert_eq!(grouped(999), "999");
        assert_eq!(grouped(26_503), "26,503");
        assert_eq!(grouped(1_234_567), "1,234,567");
        assert_eq!(bytes(512), "512 B");
        assert_eq!(bytes(411_695_600), "392.6 MiB");
        assert_eq!(gib(10_307_921_510), "9.6");
        assert_eq!(duration(Duration::from_millis(400)), "0.4 s");
        assert_eq!(duration(Duration::from_secs(42)), "42 s");
        assert_eq!(duration(Duration::from_secs(187)), "3:07");
        assert_eq!(duration(Duration::from_secs(3723)), "1:02:03");
        assert_eq!(clock(Duration::from_secs(344), true), "05:44");
        assert_eq!(clock(Duration::from_secs(344), false), "5:44");
        assert_eq!(clock(Duration::from_secs(6044), true), "1:40:44");
    }

    /// A frame goes back over the rows the last one took, wrapped lines
    /// included, and prints what goes above it first.
    #[test]
    fn redraws_in_place() {
        let mut redraw = Redraw::default();
        let lines = vec![String::from("abcd"), String::from("\x1b[32mef\x1b[0m")];
        let first = redraw.frame(&[], &lines, 80);
        assert!(!first.contains("\x1b[2F"));
        let second = redraw.frame(&[String::from("raw")], &lines, 3);
        assert!(second.contains("\x1b[3F"), "{second:?}");
        assert!(second.find("raw").unwrap() < second.find("abcd").unwrap());
        assert_eq!(redraw.clear(80), "\x1b[2F\x1b[J");
        assert_eq!(redraw.clear(80), "");
    }
}
