//! The pieces Ravana's live console panels are drawn with: the frame, rows
//! of coloured text cut or padded to a width, bars, the glyph sets console
//! fonts have, number formats, and the escape text that draws a panel over
//! its last frame.

use std::fmt::Write as _;
use std::time::Duration;

/// The mark of something waiting to start.
pub const WAITING: char = '·';

/// The mark of something done well.
pub const DONE: char = '√';

/// The mark of something under way.
pub const RUNNING: char = '●';

/// The mark of a plain piece of news.
pub const INFO: char = '»';

/// The mark of a warning.
pub const WARNING: char = '!';

/// The mark of a failure.
pub const FAILED: char = '×';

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
const MARKS: [char; 7] = ['—', '•', '…', '√', '■', '□', '●'];

/// Marks of the rounded set that some console fonts lack.
const ROUNDED_MARKS: [char; 2] = ['●', '□'];

/// The box drawing every console font has: the single and double lines
/// of the old code pages.
const BOX_EVERYWHERE: &str = "─│┌┐└┘├┤┬┴┼═║╒╓╔╕╖╗╘╙╚╛╜╝╞╟╠╡╢╣╤╥╦╧╨╩╪╫╬";

/// The block elements every console font has.
const BLOCKS: &str = "▀▄█▌▐░▒▓";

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

/// The glyphs a panel is drawn with. Panels are drawn in the rounded set,
/// which Consolas and Cascadia have, the fonts Windows Terminal and the
/// console host offer first; the square set takes the place of each of its
/// glyphs that Lucida Console, Courier New or a raster font lacks. A glyph
/// a font lacks is drawn from another font at another width and pushes the
/// frame's right edge out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Glyphs {
    /// Rounded corners, heavy bars, the half cell and filled circles.
    Rounded,
    /// Square corners, double-line bars and squares, which every console
    /// font has.
    Square,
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

    /// `line`, drawn in the rounded set, in this set.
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
        let text = clip(text, width - used);
        used += text.chars().count();
        out.push_str(&palette.paint(*tone, &text));
    }
    (out, used)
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

/// The bottom of a frame `width` columns wide.
pub fn bottom(width: usize, palette: &Palette) -> String {
    palette.paint(
        Tone::Quiet,
        &format!("╰{}╯", "─".repeat(width.saturating_sub(2))),
    )
}

/// `text`, already as wide as the frame's inside, between its edges.
pub fn edge(text: &str, palette: &Palette) -> String {
    format!(
        "{} {text} {}",
        palette.paint(Tone::Quiet, "│"),
        palette.paint(Tone::Quiet, "│")
    )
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
        COLOURED, Glyphs, PLAIN, Redraw, SQUARE, Tone, bar, bytes, clean, clip, clip_middle, clock,
        duration, fit, gib, grouped, rounded_glyph, spread, square_glyph, stray_glyphs,
        visible_width,
    };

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
