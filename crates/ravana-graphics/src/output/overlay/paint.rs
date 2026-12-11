//! A panel drawn into pixels on the processor, at the size of its letters:
//! the ground inside a thin edge, the strip from gold to maroon along its
//! top, each line's text laid over the ground by the letters' coverage and
//! in capitals only, the rules between sections, the history strips'
//! filled areas across the panel with their underlined labels over their
//! left ends, the stacked bars with their parts' names inside, the rows
//! of tabs over their rule, the open tab framed and joined to what lies
//! under it, and the meters filled in the strip's colours. Every
//! line's letters are as large as the rows': titles, labels, names and
//! notes alike. Text is set by its capitals, not its letters' cells: a
//! row's capitals stand in the middle of its band, as a title's and a
//! bar's names do, so there is as much room above them as below. The
//! spacing follows the letters, so a panel drawn with larger letters is
//! larger in the same proportions.

use ravana_sys::font::Letters;

use super::panel::{
    CREDIT_GAP, Colour, EDGE, GOLD, GROUND, LABEL, Line, Panel, Part, STRIP, Span, TRACK, Tab,
    TabKind, VALUE, span,
};

/// The fewest pixels a history strip gives each value.
const SLOT_LEAST: u32 = 1;

/// How strongly a strip's area is filled, of 255.
const AREA: u8 = 92;

/// The lightness above which a bar's part takes dark letters.
const LIGHT: u32 = 150;

/// The coverage from which a pixel counts as ink when capitals are
/// measured: half.
const INK: u8 = 128;

/// The fewest letters' width a meter's bar takes.
const METER_LEAST: u32 = 10;

/// A meter filled whole, in the thousandths its fill is counted in.
const METER_WHOLE: u16 = 1_000;

/// The rows of `letters`' cell its capitals' ink takes, top and end, as an
/// H draws it; the whole cell when it draws none.
fn capitals(letters: &Letters) -> (u32, u32) {
    let width = usize::try_from(letters.cell.0).unwrap_or(usize::MAX).max(1);
    let inked: Vec<u32> = letters.cell_of('H').map_or_else(Vec::new, |cell| {
        (0_u32..)
            .zip(cell.chunks(width))
            .filter(|(_, row)| row.iter().any(|&ink| ink >= INK))
            .map(|(at, _)| at)
            .collect()
    });
    match (inked.first(), inked.last()) {
        (Some(&first), Some(&last)) => (first, last + 1),
        _ => (0, letters.cell.1),
    }
}

/// How far below the top of a band `band` pixels high letters whose
/// capitals take the rows `caps` of their cell are set, for their capitals
/// to stand in its middle.
fn centred(band: u32, caps: (u32, u32)) -> u32 {
    let tall = caps.1.saturating_sub(caps.0);
    (band.saturating_sub(tall) / 2).saturating_sub(caps.0)
}

/// A panel's spacing, from its letters' cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Look {
    /// The letters' cell, width and height.
    cell: (u32, u32),
    /// Between the panel's edges and what it holds.
    margin: u32,
    /// Below each line.
    gap: u32,
    /// The height of the strip along the top.
    edge: u32,
    /// A history strip's height: a row and a half, its label as large as a
    /// row's over the left end.
    strip: u32,
    /// Inside a bar, above and below its names.
    pad: u32,
    /// The rows the letters' capitals take in their cell.
    caps: (u32, u32),
}

impl Look {
    /// The spacing of panels drawn with `letters`.
    pub(super) fn of(letters: &Letters) -> Self {
        let height = letters.cell.1;
        Self {
            cell: letters.cell,
            margin: (height * 9 / 10).max(3),
            gap: (height / 6).max(1),
            edge: (height / 6).max(2),
            strip: (height * 3 / 2).max(6),
            pad: (height / 6).max(1),
            caps: capitals(letters),
        }
    }

    /// How far below a line's top its letters are set, for their capitals
    /// to stand in the middle of its band, the gap under it included.
    fn centring(&self) -> u32 {
        centred(self.cell.1 + self.gap, self.caps)
    }

    /// The height of `line`, the gap under it included.
    fn height(&self, line: &Line) -> u32 {
        match line {
            Line::Text { .. } | Line::Foot { .. } | Line::Heading(_) | Line::Meter { .. } => {
                self.cell.1 + self.gap
            }
            Line::Strip { .. } => self.strip + self.gap,
            Line::Bar(_) | Line::Tabs(_) => self.tabs(),
        }
    }

    /// The height of a row of tabs or a bar, its room above and below the
    /// letters and the gap under it included.
    pub(super) const fn tabs(&self) -> u32 {
        self.cell.1 + 2 * self.pad + self.gap
    }

    /// The width `line` needs, a letter apart where it has two sides; none
    /// for a line that takes the width it is given, and of the foot only
    /// its left, as its credit goes where it does not fit.
    fn needs(&self, line: &Line) -> u32 {
        match line {
            Line::Foot { left, .. } => letters_in(left) * self.cell.0,
            Line::Text { left, right } => {
                let between = u32::from(!left.is_empty() && !right.is_empty());
                (letters_in(left) + letters_in(right) + between) * self.cell.0
            }
            Line::Strip { label, .. } | Line::Heading(label) => {
                let label = u32::try_from(label.chars().count()).unwrap_or(u32::MAX);
                (label + 2) * self.cell.0
            }
            Line::Bar(_) => 0,
            Line::Meter { right, .. } => (letters_in(right) + 1 + METER_LEAST) * self.cell.0,
            Line::Tabs(tabs) => {
                let letters = tabs
                    .iter()
                    .map(|tab| tab.at.saturating_add(tab.width()))
                    .max()
                    .unwrap_or(0);
                letters * self.cell.0
            }
        }
    }

    /// The top of each of `panel`'s lines and its height, the gap under it
    /// included, in pixels from the panel's top.
    pub(super) fn bands(&self, panel: &Panel) -> impl Iterator<Item = (u32, u32)> {
        panel
            .lines
            .iter()
            .scan(self.edge + self.margin, move |top, line| {
                let height = self.height(line);
                let band = (*top, height);
                *top += height;
                Some(band)
            })
    }

    /// A letter's width, in pixels.
    pub(super) const fn advance(&self) -> u32 {
        self.cell.0
    }

    /// The room between a panel's edges and what it holds.
    pub(super) const fn margin(&self) -> u32 {
        self.margin
    }

    /// The height of a line of text or a title, the gap under it included.
    pub(super) const fn line(&self) -> u32 {
        self.cell.1 + self.gap
    }

    /// The height a panel takes beyond its lines: the strip and the room
    /// above and below them.
    pub(super) const fn frame(&self) -> u32 {
        self.edge + self.margin + self.margin.saturating_sub(self.gap)
    }

    /// The width and height of `panel`, in pixels.
    pub(super) fn size(&self, panel: &Panel) -> (u32, u32) {
        let inner = self.inner(panel);
        let (first, second) = self.columns_of(panel);
        let below = self.margin.saturating_sub(self.gap);
        let across = if panel.fold == 0 {
            inner
        } else {
            2 * inner + self.margin
        };
        (
            2 * self.margin + across,
            self.edge + self.margin + first.max(second) + self.foot_apart(panel) + below,
        )
    }

    /// The height of `panel`'s foot where it stands apart, across both its
    /// columns under them: its last line, a foot, in a panel of two
    /// columns; 0 otherwise.
    fn foot_apart(&self, panel: &Panel) -> u32 {
        match panel.lines.last() {
            Some(foot @ Line::Foot { .. }) if panel.fold != 0 => self.height(foot),
            _ => 0,
        }
    }

    /// The width of `panel`'s column of lines: its least width or the
    /// widest line's need.
    fn inner(&self, panel: &Panel) -> u32 {
        let least = u32::from(panel.columns) * self.cell.0;
        panel
            .lines
            .iter()
            .map(|line| self.needs(line))
            .fold(least, u32::max)
    }

    /// The heights of `panel`'s first column of lines and its second, the
    /// second 0 in one column, a foot standing apart under both left out.
    fn columns_of(&self, panel: &Panel) -> (u32, u32) {
        let lines = if self.foot_apart(panel) == 0 {
            &panel.lines[..]
        } else {
            &panel.lines[..panel.lines.len() - 1]
        };
        let fold = if panel.fold == 0 {
            lines.len()
        } else {
            panel.fold.min(lines.len())
        };
        let (first, second) = lines.split_at(fold);
        let sum = |lines: &[Line]| lines.iter().map(|line| self.height(line)).sum::<u32>();
        (sum(first), sum(second))
    }

    /// `panel` in two columns, the second starting at the group or section
    /// that leaves the taller of the two lowest, its foot across both under
    /// them; as it is in one column when it has neither.
    pub(super) fn folded(&self, panel: &Panel) -> Panel {
        let foot = usize::from(matches!(panel.lines.last(), Some(Line::Foot { .. })));
        let last = panel.lines.len().saturating_sub(foot);
        let starts = panel.starts().into_iter().filter(|&start| start < last);
        let best = starts.min_by_key(|&start| {
            let mut tried = panel.clone();
            tried.fold = start;
            let (first, second) = self.columns_of(&tried);
            first.max(second)
        });
        let mut folded = panel.clone();
        folded.fold = best.unwrap_or(0);
        folded
    }
}

/// The foot's credit as drawn on a line `room` letters across after
/// `left`: all of it where both fit [`CREDIT_GAP`] letters apart, else none.
fn credited<'a>(left: &[Span], credit: &'a [Span], room: u32) -> &'a [Span] {
    if letters_in(left) + CREDIT_GAP + letters_in(credit) <= room {
        credit
    } else {
        &[]
    }
}

/// The letters `spans` hold.
fn letters_in(spans: &[Span]) -> u32 {
    let count: usize = spans.iter().map(|span| span.text.chars().count()).sum();
    u32::try_from(count).unwrap_or(u32::MAX)
}

/// A panel drawn: its width, height and pixels, rows top down.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Picture {
    /// Its width in pixels.
    pub width: u32,
    /// Its height in pixels.
    pub height: u32,
    /// Its pixels, row after row; a covered picture's colours are
    /// premultiplied by their covers.
    pub pixels: Vec<Colour>,
    /// Each pixel's cover, row after row, for a covered picture; empty for
    /// an opaque one.
    pub alpha: Vec<u8>,
}

impl Picture {
    /// Cuts it to at most `width` by `height`, keeping its top left.
    pub(super) fn crop(&mut self, width: u32, height: u32) {
        let (wide, tall) = (width.min(self.width), height.min(self.height));
        if (wide, tall) == (self.width, self.height) {
            return;
        }
        let (old, new) = (index(self.width), index(wide));
        let rows = index(tall);
        let mut kept = Vec::with_capacity(new * rows);
        let mut covers = Vec::with_capacity(if self.alpha.is_empty() { 0 } else { new * rows });
        for row in 0..rows {
            let start = row * old;
            kept.extend_from_slice(self.pixels.get(start..start + new).unwrap_or_default());
            if !self.alpha.is_empty() {
                covers.extend_from_slice(self.alpha.get(start..start + new).unwrap_or_default());
            }
        }
        self.pixels = kept;
        self.alpha = covers;
        self.width = wide;
        self.height = tall;
    }

    /// Makes it `size`, all ground, keeping its room.
    fn reset(&mut self, size: (u32, u32)) {
        self.width = size.0;
        self.height = size.1;
        self.pixels.clear();
        self.pixels.resize(area(size), GROUND);
        self.alpha.clear();
    }

    /// Fills the box from `left`, `top` to before `right`, `bottom` with
    /// `colour`, cut at the edges.
    fn fill(&mut self, (left, top): (u32, u32), (right, bottom): (u32, u32), colour: Colour) {
        let (right, bottom) = (right.min(self.width), bottom.min(self.height));
        if left >= right {
            return;
        }
        let stride = index(self.width);
        for row in index(top)..index(bottom) {
            let start = row * stride;
            if let Some(span) = self
                .pixels
                .get_mut(start + index(left)..start + index(right))
            {
                span.fill(colour);
            }
        }
    }

    /// Lays `letters`' cell for `c` over the picture at `left`, `top` in
    /// `colour`, each pixel by its coverage, made a little fuller so light
    /// strokes on the dark ground read as firmly as dark ones on light; a
    /// question mark for a character not drawn.
    fn letter(&mut self, letters: &Letters, c: char, (left, top): (u32, u32), colour: Colour) {
        let Some(cell) = letters.cell_of(c).or_else(|| letters.cell_of('?')) else {
            return;
        };
        let (width, height) = letters.cell;
        let stride = index(self.width);
        for (row, coverage) in (0..height).zip(cell.chunks_exact(index(width))) {
            let y = top + row;
            if y >= self.height {
                break;
            }
            for (column, &ink) in (0..width).zip(coverage) {
                let x = left + column;
                if ink == 0 || x >= self.width {
                    continue;
                }
                if let Some(pixel) = self.pixels.get_mut(index(y) * stride + index(x)) {
                    *pixel = blend(*pixel, colour, fuller(ink));
                }
            }
        }
    }
}

/// `value` as an index.
fn index(value: u32) -> usize {
    usize::try_from(value).unwrap_or(usize::MAX)
}

/// Makes `sheet` of `size`, filled with the panels' ground, with `card` laid
/// in its middle: the cover over the whole picture.
pub(super) fn cover(card: &Picture, size: (u32, u32), sheet: &mut Picture) {
    sheet.reset(size);
    let left = size.0.saturating_sub(card.width) / 2;
    let top = size.1.saturating_sub(card.height) / 2;
    let wide = index(card.width.min(size.0));
    for row in 0..card.height.min(size.1) {
        let from = index(row).saturating_mul(index(card.width));
        let to = index(top + row)
            .saturating_mul(index(size.0))
            .saturating_add(index(left));
        if let (Some(source), Some(target)) = (
            card.pixels.get(from..from.saturating_add(wide)),
            sheet.pixels.get_mut(to..to.saturating_add(wide)),
        ) {
            target.copy_from_slice(source);
        }
    }
}

/// The pixels of a box of `size`.
fn area((width, height): (u32, u32)) -> usize {
    index(width).saturating_mul(index(height))
}

/// `ink` of 255 made fuller: halfway between itself and its square's
/// complement, so a stroke's soft edge shows more of its colour; none and
/// whole stay as they are.
fn fuller(ink: u8) -> u8 {
    let ink = u32::from(ink);
    let missing = 255 - ink;
    let filled = 255 - missing * missing / 255;
    u8::try_from(u32::midpoint(ink, filled)).unwrap_or(u8::MAX)
}

/// `colour` laid over `under` by `ink` of 255.
fn blend(under: Colour, colour: Colour, ink: u8) -> Colour {
    let ink = u32::from(ink);
    std::array::from_fn(|channel| {
        let mixed =
            (u32::from(colour[channel]) * ink + u32::from(under[channel]) * (255 - ink) + 127)
                / 255;
        u8::try_from(mixed).unwrap_or(u8::MAX)
    })
}

/// How light `colour` looks, of 255.
fn lightness(colour: Colour) -> u32 {
    (u32::from(colour[0]) * 299 + u32::from(colour[1]) * 587 + u32::from(colour[2]) * 114) / 1000
}

/// Draws `panel` with `letters` spaced as `look` says into `picture`; in
/// two columns, the foot across both under them.
pub(super) fn paint(panel: &Panel, letters: &Letters, look: &Look, picture: &mut Picture) {
    let size = look.size(panel);
    picture.reset(size);
    let inner = look.inner(panel);
    let mut sides = (look.margin, look.margin + inner);
    let mut top = look.edge + look.margin;
    let apart = look.foot_apart(panel);
    for (index, line) in panel.lines.iter().enumerate() {
        if panel.fold != 0 && index == panel.fold {
            sides = (sides.1 + look.margin, sides.1 + look.margin + inner);
            top = look.edge + look.margin;
        }
        if apart != 0 && index + 1 == panel.lines.len() {
            let (first, second) = look.columns_of(panel);
            sides = (look.margin, size.0.saturating_sub(look.margin));
            top = look.edge + look.margin + first.max(second);
        }
        match line {
            Line::Text { left, right } => {
                let set = top + look.centring();
                text(picture, letters, sides, set, (left, right));
            }
            Line::Foot { left, credit } => {
                let set = top + look.centring();
                let room = (sides.1 - sides.0) / look.cell.0.max(1);
                let credit = credited(left, credit, room);
                text(picture, letters, sides, set, (left, credit));
            }
            Line::Heading(title) => {
                let set = top + look.centring();
                heading(picture, letters, sides, (set, look.caps), title);
            }
            Line::Strip {
                label,
                values,
                colour,
            } => {
                let tall = (top, top + look.strip);
                strip(picture, letters, sides, tall, (label, values, *colour));
            }
            Line::Bar(parts) => {
                let bottom = top + letters.cell.1 + 2 * look.pad;
                bar(picture, letters, sides, (top, bottom), parts);
            }
            Line::Tabs(tabs) => {
                let bottom = top + letters.cell.1 + 2 * look.pad;
                tab_row(picture, letters, sides, (top, bottom), tabs);
            }
            Line::Meter { reached, right } => {
                let set = top + look.centring();
                meter(picture, letters, sides, (set, look.caps), (*reached, right));
            }
        }
        top += look.height(line);
    }
    frame(picture, look.edge);
}

/// Draws the thin edge round `picture` and the strip `edge` pixels high
/// along its top, running through [`STRIP`]'s colours left to right.
fn frame(picture: &mut Picture, edge: u32) {
    let (width, height) = (picture.width, picture.height);
    picture.fill((0, height.saturating_sub(1)), (width, height), EDGE);
    picture.fill((0, 0), (1, height), EDGE);
    picture.fill((width.saturating_sub(1), 0), (width, height), EDGE);
    let last = width.saturating_sub(1);
    for x in 0..width {
        picture.fill((x, 0), (x + 1, edge), strip_colour(x, last));
    }
}

/// The colour of [`STRIP`] `at` pixels along a run of it whose last pixel
/// is `last` along: gold at its start, ember in its middle and maroon at
/// its end.
fn strip_colour(at: u32, last: u32) -> Colour {
    let along = at.min(last) * 510 / last.max(1);
    let (from, to, by) = if along < 255 {
        (STRIP[0], STRIP[1], along)
    } else {
        (STRIP[1], STRIP[2], along - 255)
    };
    blend(from, to, u8::try_from(by).unwrap_or(u8::MAX))
}

/// Draws a meter across `sides` with `letters`, set at `top` as a line of
/// text is, its capitals taking the rows `caps` of a cell: `figure` ending
/// at the right edge, and before it, a letter apart, a bar as tall as the
/// capitals over the track, filled from its left to `reached` thousandths
/// of its length, each column in the colour [`STRIP`] has as far along
/// the whole bar.
fn meter(
    picture: &mut Picture,
    letters: &Letters,
    (left, right): (u32, u32),
    (top, caps): (u32, (u32, u32)),
    (reached, figure): (u16, &[Span]),
) {
    text(picture, letters, (left, right), top, (&[], figure));
    let end = right
        .saturating_sub((letters_in(figure) + 1) * letters.cell.0)
        .max(left);
    let (high, low) = (top + caps.0, top + caps.1);
    picture.fill((left, high), (end, low), TRACK);
    let length = end - left;
    let filled = u64::from(length) * u64::from(reached.min(METER_WHOLE)) / u64::from(METER_WHOLE);
    let last = length.saturating_sub(1);
    for at in 0..u32::try_from(filled).unwrap_or(length) {
        picture.fill(
            (left + at, high),
            (left + at + 1, low),
            strip_colour(at, last),
        );
    }
}

/// Draws a section's `title` with `letters` in gold set at `top` from
/// `sides`' left, and a thin rule running on from it to the right, level
/// with the middle of its capitals, which take the rows `caps` of a cell.
fn heading(
    picture: &mut Picture,
    letters: &Letters,
    (left, right): (u32, u32),
    (top, caps): (u32, (u32, u32)),
    title: &str,
) {
    let text = span(title, GOLD);
    let ended = write(picture, letters, (left, top), right, &text);
    let level = top + u32::midpoint(caps.0, caps.1);
    picture.fill(
        (ended + letters.cell.0 / 2, level),
        (right, level + 1),
        EDGE,
    );
}

/// Writes `span` with `letters` from `x`, `top`, a letter each cell, in
/// capitals, stopping before `limit`: where it ended.
fn write(
    picture: &mut Picture,
    letters: &Letters,
    (x, top): (u32, u32),
    limit: u32,
    span: &Span,
) -> u32 {
    let step = letters.cell.0;
    let mut x = x;
    for c in span.text.chars() {
        if x + step > limit {
            break;
        }
        if c != ' ' {
            let shown = if span.exact {
                c
            } else {
                c.to_ascii_uppercase()
            };
            picture.letter(letters, shown, (x, top), span.colour);
        }
        x += step;
    }
    x
}

/// Writes a line's `left` spans from `sides`' left and its `right` spans
/// ending at its right, at `top` with `letters`; the left stops a letter
/// before the right begins.
fn text(
    picture: &mut Picture,
    letters: &Letters,
    (start, end): (u32, u32),
    top: u32,
    (left, right): (&[Span], &[Span]),
) {
    let step = letters.cell.0;
    let begins = end.saturating_sub(letters_in(right) * step).max(start);
    let limit = if right.is_empty() {
        end
    } else {
        begins.saturating_sub(step)
    };
    let mut x = start;
    for span in left {
        x = write(picture, letters, (x, top), limit, span);
    }
    let mut x = begins;
    for span in right {
        x = write(picture, letters, (x, top), end, span);
    }
}

/// Draws a history strip across `sides` from `top` to `bottom`: its values
/// as an area filled in its colour over the track, the newest against the
/// right, each as wide as a strip of a full history's values across the
/// panel gives it, at least [`SLOT_LEAST`], the area's top a line of
/// the colour itself, joined from one value to the next; then its label
/// with `letters` over the area's left end, on a patch of the ground and
/// underlined in the colour.
fn strip(
    picture: &mut Picture,
    letters: &Letters,
    (left, right): (u32, u32),
    (top, bottom): (u32, u32),
    (label, values, colour): (&str, &[u8], Colour),
) {
    picture.fill((left, top), (right, bottom), TRACK);
    let room = bottom - top;
    let held = u32::try_from(super::status::HISTORY)
        .unwrap_or(u32::MAX)
        .max(1);
    let slot = ((right - left) / held).max(SLOT_LEAST);
    let fit = index((right - left) / slot);
    let shown = &values[values.len().saturating_sub(fit)..];
    let filled = blend(TRACK, colour, AREA);
    let mut x = right - u32::try_from(shown.len()).unwrap_or(0) * slot;
    let mut before: Option<u32> = None;
    for &value in shown {
        let reach = (u32::from(value) * room / 255).max(1);
        let peak = bottom - reach;
        picture.fill((x, peak), (x + slot, bottom), filled);
        picture.fill((x, peak), (x + slot, peak + 1), colour);
        let (high, low) = before.map_or((peak, peak), |last| (last.min(peak), last.max(peak)));
        picture.fill((x, high), (x + 1, low + 1), colour);
        before = Some(peak);
        x += slot;
    }
    let (cell_width, cell_height) = letters.cell;
    let thick = (cell_height / 12).max(1);
    let indent = left + cell_width / 2;
    let label_top = top + thick;
    let letters_wide = u32::try_from(label.chars().count()).unwrap_or(0);
    let patch = (indent + (letters_wide * cell_width) + cell_width / 2).min(right);
    let under = (label_top + letters.baseline + thick).min(bottom.saturating_sub(2 * thick));
    picture.fill((left, top), (patch, under + 2 * thick), GROUND);
    let text = span(label, LABEL);
    let ended = write(picture, letters, (indent, label_top), right, &text);
    picture.fill((indent, under), (ended, under + thick), colour);
}

/// Draws a row of `tabs` across `sides` from `top` to `bottom` with
/// `letters`: a rule along the bottom from side to side; the open tab
/// framed on its top and sides and filled a shade lighter down over the
/// rule, so it opens into what lies under it; a key cap's frame and fill a
/// little inside its place, clear of the rule; each piece's letters a
/// letter in from its start, a mark's at its start.
fn tab_row(
    picture: &mut Picture,
    letters: &Letters,
    (left, right): (u32, u32),
    (top, bottom): (u32, u32),
    tabs: &[Tab],
) {
    let step = letters.cell.0;
    let rule = bottom.saturating_sub(1);
    picture.fill((left, rule), (right, bottom), EDGE);
    let set = top + centred(bottom - top, capitals(letters));
    let inset = (bottom - top).saturating_sub(letters.cell.1) / 4;
    for tab in tabs {
        let start = left + tab.at * step;
        let end = (start + tab.width() * step).min(right);
        match tab.kind {
            TabKind::Open => {
                picture.fill((start, top), (end, bottom), TRACK);
                picture.fill((start, top), (end, top + 1), EDGE);
                picture.fill((start, top), (start + 1, bottom), EDGE);
                picture.fill((end.saturating_sub(1), top), (end, bottom), EDGE);
            }
            TabKind::Cap => {
                let (x0, x1) = (start + step / 2, end.saturating_sub(step / 2));
                let (y0, y1) = (top + inset, rule.saturating_sub(inset));
                picture.fill((x0, y0), (x1, y1), EDGE);
                picture.fill(
                    (x0 + 1, y0 + 1),
                    (x1.saturating_sub(1), y1.saturating_sub(1)),
                    TRACK,
                );
            }
            TabKind::Shut | TabKind::Mark => {}
        }
        let text = if tab.kind == TabKind::Mark {
            start
        } else {
            start + step
        };
        write(picture, letters, (text, set), end, &tab.span);
    }
}

/// The place `share` of 65,535 along from `left` to `right`.
fn along(left: u32, right: u32, share: u32) -> u32 {
    let span = u64::from(right.saturating_sub(left));
    let share = u64::from(share.min(u32::from(u16::MAX)));
    left + u32::try_from(span * share / u64::from(u16::MAX)).unwrap_or(0)
}

/// Draws a stacked bar of `parts` over its track across `sides`, from
/// `top` to `bottom`: each part from where the last ended, a pixel of the
/// ground between two, its name inside it with `letters` where it fits,
/// dark on a light part and white on a dark one.
fn bar(
    picture: &mut Picture,
    letters: &Letters,
    (left, right): (u32, u32),
    (top, bottom): (u32, u32),
    parts: &[Part],
) {
    picture.fill((left, top), (right, bottom), TRACK);
    let cell_width = letters.cell.0;
    let name_top = top + centred(bottom - top, capitals(letters));
    let mut at = 0_u32;
    for (place, part) in parts.iter().enumerate() {
        let next = at + u32::from(part.share);
        let from = along(left, right, at);
        let to = along(left, right, next);
        let end = if place + 1 < parts.len() {
            to.saturating_sub(1).max(from)
        } else {
            to
        };
        picture.fill((from, top), (end, bottom), part.colour);
        picture.fill((end, top), (to, bottom), GROUND);
        let wide = u32::try_from(part.name.len()).unwrap_or(u32::MAX) * cell_width;
        if end.saturating_sub(from) >= wide + cell_width {
            let ink = if lightness(part.colour) > LIGHT {
                GROUND
            } else {
                VALUE
            };
            let x = from + (end - from - wide) / 2;
            write(picture, letters, (x, name_top), end, &span(part.name, ink));
        }
        at = next;
    }
}

#[cfg(test)]
mod tests {
    use ravana_sys::font::Letters;

    use super::{Look, Picture, blend, capitals, centred, cover, fuller, paint};
    use crate::output::overlay::panel::{
        CRIMSON, DIM, EDGE, EMBER, GOLD, GROUND, LABEL, Line, Panel, Part, SAND, STRIP, TRACK, Tab,
        TabKind, VALUE, span, value,
    };

    /// Letters of a `cell` whose every character is a solid block,
    /// baseline at three quarters.
    fn blocks(cell: (u32, u32)) -> Letters {
        Letters {
            face: String::from("blocks"),
            cell,
            baseline: cell.1 * 3 / 4,
            coverage: vec![
                255;
                ravana_sys::font::COUNT * usize::try_from(cell.0 * cell.1).unwrap()
            ],
        }
    }

    /// Blocks of 10 by 20.
    fn letters() -> Letters {
        blocks((10, 20))
    }

    /// The colour at `x`, `y` of `picture`.
    fn at(picture: &Picture, x: u32, y: u32) -> [u8; 3] {
        picture.pixels[usize::try_from(y * picture.width + x).unwrap()]
    }

    /// A panel in two columns has its foot across both, under the taller,
    /// its name at the panel's left edge and its credit at the right; the
    /// columns are balanced without it, and it takes one line of its own.
    #[test]
    fn puts_the_foot_of_two_columns_under_both() {
        let letters = letters();
        let look = Look::of(&letters);
        let mut panel = Panel::new(24);
        for _ in 0..6 {
            panel.note("ABCDEFGH", LABEL);
        }
        panel.rank(1);
        for _ in 0..4 {
            panel.note("ABCDEFGH", LABEL);
        }
        panel.foot();
        let folded = look.folded(&panel);
        assert_eq!(folded.fold, 6);
        let (first, second) = look.columns_of(&folded);
        assert_eq!((first, second), (6 * look.line(), 4 * look.line()));
        let (width, height) = look.size(&folded);
        assert_eq!(height, look.size(&panel).1 - 4 * look.line());
        let mut picture = Picture::default();
        paint(&folded, &letters, &look, &mut picture);
        let row = look.edge + look.margin() + first + 1;
        assert_eq!(at(&picture, look.margin(), row), SAND, "the name");
        assert_eq!(
            at(&picture, width - look.margin() - 1, row),
            DIM,
            "the credit at the right edge"
        );
        assert_ne!(
            at(&picture, look.margin(), row - look.line()),
            SAND,
            "the left column above it"
        );
    }

    /// Capitals are measured from an H's ink, the rows of its cell from its
    /// top to its baseline; set by them, a line has as much room above its
    /// capitals as below them in its band, within a pixel.
    #[test]
    fn sets_text_by_its_capitals() {
        let mut letters = blocks((10, 20));
        let area = 10 * 20;
        let h = ('H' as usize - 0x20) * area;
        for (at, ink) in letters.coverage[h..h + area].iter_mut().enumerate() {
            let row = at / 10;
            *ink = if (5..17).contains(&row) { 255 } else { 0 };
        }
        assert_eq!(capitals(&letters), (5, 17));
        assert_eq!(capitals(&blocks((8, 16))), (0, 16));
        let band = 23;
        let set = centred(band, (5, 17));
        let above = set + 5;
        let below = band - (set + 17);
        assert!(above.abs_diff(below) <= 1, "{above} {below}");
        assert_eq!(centred(10, (0, 20)), 0, "never above the band");
    }

    /// Coverage blends from the ground to the colour, whole and none
    /// exact; a soft edge is made fuller, never past whole.
    #[test]
    fn blends_by_coverage() {
        assert_eq!(blend(GROUND, VALUE, 255), VALUE);
        assert_eq!(blend(GROUND, VALUE, 0), GROUND);
        assert_eq!(blend([0; 3], [255; 3], 128), [128; 3]);
        assert_eq!((fuller(0), fuller(255)), (0, 255));
        assert!(fuller(128) > 140 && fuller(128) < 180, "{}", fuller(128));
    }

    /// A panel's lines lay out top down under the strip along its top: its
    /// size is the padding, its least width and each line's height; the
    /// strip runs from gold at the left to maroon at the right over the
    /// edge, which goes round the rest; a label lands at the left in its
    /// colour, its capitals in the middle of its band, and a value ends at
    /// the right margin, its units after it; a section's title is gold with
    /// a rule running on from it, and it and a note are as tall as a row; a
    /// line longer than the least width widens the panel.
    #[test]
    fn lays_out_rows_titles_and_the_frame() {
        let letters = letters();
        let look = Look::of(&letters);
        let (margin, gap, edge) = (18, 3, 3);
        assert_eq!((look.margin, look.gap, look.edge), (margin, gap, edge));
        let mut panel = Panel::new(10);
        panel.row("ab", value("12", CRIMSON, "%"));
        panel.heading("x");
        panel.note("x", LABEL);
        let height = edge + margin + 3 * (20 + gap) + (margin - gap);
        assert_eq!(look.size(&panel), (2 * margin + 100, height));
        let mut picture = Picture::default();
        paint(&panel, &letters, &look, &mut picture);
        let width = picture.width;
        assert_eq!(at(&picture, 0, 0), STRIP[0], "the strip's gold end");
        assert_eq!(
            at(&picture, width - 1, edge - 1),
            STRIP[2],
            "its maroon end"
        );
        assert_eq!(at(&picture, 0, edge + 4), EDGE, "the edge");
        assert_eq!(at(&picture, width - 1, edge + 4), EDGE);
        assert_eq!(at(&picture, 5, picture.height - 1), EDGE);
        let row = edge + margin + 1;
        assert_eq!(at(&picture, margin, row - 1), GROUND, "set by its capitals");
        assert_eq!(at(&picture, margin, row), LABEL, "the label");
        assert_eq!(at(&picture, margin + 20, row), GROUND);
        assert_eq!(at(&picture, width - margin - 1, row), DIM, "the units");
        assert_eq!(at(&picture, width - margin - 11, row), CRIMSON, "the value");
        assert_eq!(at(&picture, width - margin - 30, row), CRIMSON);
        assert_eq!(at(&picture, width - margin - 31, row), GROUND);
        assert_eq!(at(&picture, width - margin, row), GROUND, "the margin");
        let title = row + 20 + gap;
        assert_eq!(at(&picture, margin, title), GOLD, "the section's title");
        let level = title + 10;
        assert_eq!(at(&picture, margin + 15, level), EDGE, "its rule");
        assert_eq!(at(&picture, margin + 14, level), GROUND);
        assert_eq!(at(&picture, width - margin - 1, level), EDGE);
        assert_eq!(at(&picture, width - margin, level), GROUND);
        let mut wide = Panel::new(2);
        wide.row("label", vec![span("1234567890", GOLD)]);
        assert_eq!(look.size(&wide).0, 2 * margin + 160);
    }

    /// The foot keeps Ravana's name at the left and, where the line has
    /// room for both two letters apart, the credit ending at the right
    /// margin, the heart crimson; the credit never widens the panel, and a
    /// panel too narrow for both draws the name alone, nothing cut.
    #[test]
    fn credits_the_foot_where_it_fits() {
        let letters = letters();
        let look = Look::of(&letters);
        let (margin, edge, step) = (18, 3, 10);
        let brand = u32::try_from(ravana_core::panel::BRAND.chars().count()).unwrap();
        let credit = 24;
        let mut wide = Panel::new(u16::try_from(brand + 2 + credit).unwrap());
        wide.foot();
        let mut picture = Picture::default();
        paint(&wide, &letters, &look, &mut picture);
        assert_eq!(picture.width, 2 * margin + (brand + 2 + credit) * step);
        let row = edge + margin + 1;
        let right = picture.width - margin;
        assert_eq!(at(&picture, margin, row), SAND, "the name");
        assert_eq!(
            at(&picture, margin + brand * step, row),
            GROUND,
            "room after it"
        );
        assert_eq!(at(&picture, right - credit * step - 1, row), GROUND);
        assert_eq!(at(&picture, right - credit * step, row), DIM, "the credit");
        assert_eq!(at(&picture, right - 14 * step, row), CRIMSON, "the heart");
        assert_eq!(at(&picture, right - 1, row), DIM, "its end at the margin");
        assert_eq!(at(&picture, right, row), GROUND);
        let mut narrow = Panel::new(u16::try_from(brand + 1 + credit).unwrap());
        narrow.foot();
        paint(&narrow, &letters, &look, &mut picture);
        assert_eq!(
            picture.width,
            2 * margin + (brand + 1 + credit) * step,
            "the credit never widens it"
        );
        assert_eq!(at(&picture, margin, row), SAND);
        assert_eq!(
            at(&picture, margin + brand * step - 1, row),
            SAND,
            "the name whole"
        );
        for x in margin + brand * step..picture.width - margin {
            assert_eq!(at(&picture, x, row), GROUND, "no credit at {x}");
        }
        let mut least = Panel::new(1);
        least.foot();
        assert_eq!(
            look.size(&least).0,
            2 * margin + brand * step,
            "as wide as the name"
        );
    }

    /// A history strip fills its values across the panel against the
    /// right, the newest last, its top in the colour itself over a fainter
    /// area, and lays its label over the left end on a patch of ground,
    /// underlined in its colour; a stacked bar fills each part's share with
    /// a pixel of ground between two and names a part wide enough, dark on
    /// a light part, white on a dark one.
    #[test]
    fn draws_strips_and_bars() {
        let letters = letters();
        let look = Look::of(&letters);
        let mut panel = Panel::new(24);
        panel.strip("FPS", vec![0, 255], GOLD);
        let half = u16::MAX / 2;
        panel.bar(vec![
            Part {
                share: half,
                colour: VALUE,
                name: "TEX",
            },
            Part {
                share: half,
                colour: [40, 40, 120],
                name: "FREE",
            },
        ]);
        let mut picture = Picture::default();
        paint(&panel, &letters, &look, &mut picture);
        let (margin, gap, tall) = (18, 3, 30);
        let top = 3 + margin;
        let right = picture.width - margin;
        let (indent, label_top) = (margin + 5, top + 1);
        assert_eq!(at(&picture, indent, label_top), LABEL, "the strip's label");
        let under = label_top + 15 + 1;
        assert_eq!(at(&picture, indent + 4, under), GOLD, "underlined");
        assert_eq!(at(&picture, margin, top), GROUND, "on a patch of ground");
        assert_eq!(at(&picture, indent + 3 * 10 + 4, top), GROUND);
        assert_eq!(at(&picture, indent + 3 * 10 + 5, top), TRACK, "the track");
        assert_eq!(at(&picture, right - 1, top), GOLD, "the newest's peak");
        let below = at(&picture, right - 1, top + 10);
        assert!(below != GOLD && below != TRACK, "the area");
        assert_eq!(
            at(&picture, right - 3, top + tall - 1),
            GOLD,
            "the oldest at the bottom"
        );
        assert_eq!(at(&picture, right - 2, top + 10), GOLD, "the rise joined");
        assert_eq!(at(&picture, right - 3, top + 10), TRACK, "above the oldest");
        let bar = top + tall + gap;
        let split = margin + (right - margin) * u32::from(half) / u32::from(u16::MAX);
        assert_eq!(at(&picture, margin, bar), VALUE, "the first part");
        assert_eq!(at(&picture, split - 2, bar), VALUE);
        assert_eq!(at(&picture, split - 1, bar), GROUND, "between the parts");
        assert_eq!(
            at(&picture, split + 1, bar),
            [40, 40, 120],
            "the second part"
        );
        let name_top = bar + (20 + 2 * 3 - 20) / 2;
        let tex = margin + (split - 1 - margin - 30) / 2;
        assert_eq!(at(&picture, tex, name_top), GROUND, "dark on light");
        let end = margin + (right - margin) * (2 * u32::from(half)) / u32::from(u16::MAX);
        let free = split + (end - split - 40) / 2;
        assert_eq!(at(&picture, free, name_top), VALUE, "white on dark");
    }

    /// A row of tabs stands over a rule from margin to margin, left out
    /// under the open tab, which is framed on its top and sides, filled a
    /// shade lighter and holds its letters a letter in; another tab's
    /// letters lie on the ground; a key cap's letter sits in a small framed
    /// box clear of the rule; the row is as wide as its pieces need.
    #[test]
    fn draws_tabs() {
        let letters = letters();
        let look = Look::of(&letters);
        let mut panel = Panel::new(10);
        panel.lines.push(Line::Tabs(vec![
            Tab {
                at: 0,
                span: span("Q", LABEL),
                kind: TabKind::Cap,
            },
            Tab {
                at: 4,
                span: span("AB", GOLD),
                kind: TabKind::Open,
            },
            Tab {
                at: 8,
                span: span("CD", DIM),
                kind: TabKind::Shut,
            },
        ]));
        assert_eq!(look.size(&panel), (2 * 18 + 120, 3 + 18 + 29 + 15));
        let mut picture = Picture::default();
        paint(&panel, &letters, &look, &mut picture);
        let (top, rule) = (21, 46);
        let open = 18 + 40;
        assert_eq!(
            at(&picture, open + 5, rule),
            TRACK,
            "no rule under the open tab"
        );
        assert_eq!(at(&picture, open + 5, top), EDGE, "its top");
        assert_eq!(at(&picture, open, top + 10), EDGE, "its left side");
        assert_eq!(at(&picture, open + 39, top + 10), EDGE, "its right side");
        assert_eq!(at(&picture, open + 5, top + 10), TRACK, "its fill");
        assert_eq!(
            at(&picture, open + 10, top + 10),
            GOLD,
            "its letters a letter in"
        );
        assert_eq!(at(&picture, 18 + 90, top + 10), DIM, "a shut tab's letters");
        assert_eq!(at(&picture, 18 + 85, top + 10), GROUND, "on the ground");
        assert_eq!(at(&picture, 18 + 85, rule), EDGE, "over the rule");
        assert_eq!(at(&picture, 18 + 35, rule), EDGE, "the rule between");
        assert_eq!(at(&picture, 18 + 119, rule), EDGE, "to the right margin");
        assert_eq!(at(&picture, 17, rule), GROUND, "not into the margin");
        assert_eq!(at(&picture, 23, top + 10), EDGE, "the cap's frame");
        assert_eq!(at(&picture, 25, top + 10), TRACK, "its fill");
        assert_eq!(at(&picture, 30, top + 10), LABEL, "its letter");
        assert_eq!(at(&picture, 30, rule - 1), GROUND, "clear of the rule");
    }

    /// A meter's bar runs from the left margin to a letter before its
    /// figure, which ends at the right margin, as tall as the capitals with
    /// the ground above and below; it is filled from its left to its share
    /// of its length in the strip's colours, gold at its start and maroon
    /// at its end when whole, the track after; empty it is all track; it
    /// needs room for its figure, a letter and ten letters of bar.
    #[test]
    fn fills_a_meter_in_the_strips_colours() {
        let letters = letters();
        let look = Look::of(&letters);
        let figure = || vec![span("50%", VALUE)];
        let mut half = Panel::new(24);
        half.meter(500, figure());
        let mut picture = Picture::default();
        paint(&half, &letters, &look, &mut picture);
        assert_eq!(picture.width, 2 * 18 + 240);
        let (bar, middle) = (22, 27);
        assert_eq!(at(&picture, 18, middle), GOLD, "gold at its start");
        let tip = at(&picture, 117, middle);
        assert!(
            tip[1] < GOLD[1] && tip[1] >= EMBER[1],
            "toward ember: {tip:?}"
        );
        assert_eq!(at(&picture, 118, middle), TRACK, "the track after");
        assert_eq!(at(&picture, 217, middle), TRACK, "to a letter before");
        assert_eq!(at(&picture, 218, middle), GROUND, "the letter apart");
        assert_eq!(at(&picture, 228, middle), VALUE, "the figure");
        assert_eq!(at(&picture, 257, middle), VALUE, "ending at the margin");
        assert_eq!(at(&picture, 258, middle), GROUND);
        assert_eq!(at(&picture, 18, bar - 1), GROUND, "above it");
        assert_eq!(at(&picture, 18, bar), GOLD);
        assert_eq!(at(&picture, 18, bar + 19), GOLD);
        assert_eq!(at(&picture, 18, bar + 20), GROUND, "below it");
        let mut whole = Panel::new(24);
        whole.meter(1_000, figure());
        paint(&whole, &letters, &look, &mut picture);
        assert_eq!(at(&picture, 217, middle), STRIP[2], "maroon at its end");
        let mut empty = Panel::new(24);
        empty.meter(0, figure());
        paint(&empty, &letters, &look, &mut picture);
        assert_eq!(at(&picture, 18, middle), TRACK, "empty");
        let mut narrow = Panel::new(2);
        narrow.meter(0, figure());
        assert_eq!(look.size(&narrow).0, 2 * 18 + (3 + 1 + 10) * 10);
        assert!(matches!(narrow.lines[0], Line::Meter { reached: 0, .. }));
    }

    /// The cover is the whole output in the ground's colour with the card
    /// laid in its middle, and a card larger than the output is cut.
    #[test]
    fn covers_with_the_card_in_the_middle() {
        let card = Picture {
            width: 2,
            height: 2,
            pixels: vec![VALUE; 4],
            alpha: Vec::new(),
        };
        let mut sheet = Picture::default();
        cover(&card, (6, 4), &mut sheet);
        assert_eq!((sheet.width, sheet.height), (6, 4));
        assert_eq!(sheet.alpha, Vec::<u8>::new());
        let lit: Vec<usize> = sheet
            .pixels
            .iter()
            .enumerate()
            .filter(|(_, pixel)| **pixel == VALUE)
            .map(|(at, _)| at)
            .collect();
        assert_eq!(lit, [8, 9, 14, 15]);
        assert_eq!(sheet.pixels[0], GROUND);
        cover(&card, (1, 1), &mut sheet);
        assert_eq!(sheet.pixels, [VALUE]);
    }
}
