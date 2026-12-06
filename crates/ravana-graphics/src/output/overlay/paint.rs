//! A panel drawn into pixels on the processor, at the size of its letters:
//! the ground, a frame with Ravana's accent along its top when the panel
//! has one, the title band, each line's text laid over the ground by the
//! letters' coverage, the rules between sections, the graph's bars on a
//! base line, the history strips, and the thin bars' tracks, parts and
//! marks. The spacing follows the plain letters' cell, so a panel drawn
//! for a display of a larger scale is larger in the same proportions.

use ravana_sys::font::Letters;

use super::panel::{ACCENT, BAND, Colour, FRAME, GROUND, Kind, MARK, Panel, Piece, TRACK};

/// The letters a panel is drawn with: plain, and large for the head line's
/// figure, twice as high.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Type {
    /// The plain letters.
    pub plain: Letters,
    /// The large letters.
    pub large: Letters,
}

/// A panel's spacing, from its letters' cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Look {
    /// The plain letters' cell, width and height.
    cell: (u32, u32),
    /// The large letters' cell.
    large: (u32, u32),
    /// The plain and large letters' baselines, from their cells' tops.
    baselines: (u32, u32),
    /// Between the panel's edges and what it holds.
    margin: u32,
    /// Between lines.
    gap: u32,
    /// The height of the thinnest bar.
    unit: u32,
}

impl Look {
    /// The spacing of panels drawn with `letters`.
    pub(super) fn of(letters: &Type) -> Self {
        let (width, height) = letters.plain.cell;
        Self {
            cell: (width, height),
            large: letters.large.cell,
            baselines: (letters.plain.baseline, letters.large.baseline),
            margin: (height * 2 / 3).max(2),
            gap: (height / 5).max(1),
            unit: (height / 9).max(1),
        }
    }

    /// The height of a line of `kind`.
    fn height(&self, kind: &Kind) -> u32 {
        match kind {
            Kind::Text | Kind::Strip { .. } => self.cell.1 + self.gap,
            Kind::Title => self.cell.1 + 3 * self.gap,
            Kind::Rule => 2 * self.gap + 1,
            Kind::Head => self.large.1 + self.gap,
            Kind::Graph(_) => 2 * (self.cell.1 + self.gap),
            Kind::Bar { thick, .. } => u32::from(*thick).max(1) * self.unit + self.gap,
        }
    }

    /// The panel's top margin: none above a title band, which meets the
    /// frame.
    fn top(&self, panel: &Panel) -> u32 {
        let titled = panel
            .lines
            .first()
            .is_some_and(|line| line.kind == Kind::Title);
        if titled {
            u32::from(panel.framed) * self.edge()
        } else {
            self.margin
        }
    }

    /// The accent's height along a framed panel's top.
    fn edge(&self) -> u32 {
        (self.unit * 2).max(2)
    }

    /// The width and height of `panel`, in pixels.
    pub(super) fn size(&self, panel: &Panel) -> (u32, u32) {
        let width = 2 * self.margin + u32::from(panel.columns) * self.cell.0;
        let lines: u32 = panel.lines.iter().map(|line| self.height(&line.kind)).sum();
        (width, self.top(panel) + lines + self.margin)
    }
}

/// A panel drawn: its width, height and pixels, rows top down.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Picture {
    /// Its width in pixels.
    pub width: u32,
    /// Its height in pixels.
    pub height: u32,
    /// Its pixels, row after row.
    pub pixels: Vec<Colour>,
}

impl Picture {
    /// Makes it `size`, all ground, keeping its room.
    fn reset(&mut self, size: (u32, u32)) {
        self.width = size.0;
        self.height = size.1;
        self.pixels.clear();
        self.pixels.resize(area(size), GROUND);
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
    /// `colour`, each pixel by its coverage; a question mark for a
    /// character not drawn.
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
                    *pixel = blend(*pixel, colour, ink);
                }
            }
        }
    }
}

/// `value` as an index.
fn index(value: u32) -> usize {
    usize::try_from(value).unwrap_or(usize::MAX)
}

/// The pixels of a box of `size`.
fn area((width, height): (u32, u32)) -> usize {
    index(width).saturating_mul(index(height))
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

/// Draws `panel` with `letters` spaced as `look` says into `picture`.
pub(super) fn paint(panel: &Panel, letters: &Type, look: &Look, picture: &mut Picture) {
    picture.reset(look.size(panel));
    let (width, height) = (picture.width, picture.height);
    let inner = u32::from(panel.framed);
    let left = look.margin;
    let right = width.saturating_sub(look.margin);
    let mut top = look.top(panel);
    for line in &panel.lines {
        let tall = look.height(&line.kind);
        let pieces_top = match &line.kind {
            Kind::Title => {
                picture.fill((inner, top), (width - inner, top + tall), BAND);
                top + look.gap + look.gap / 2
            }
            Kind::Rule => {
                let middle = top + look.gap;
                picture.fill((left, middle), (right, middle + 1), FRAME);
                top
            }
            Kind::Graph(bars) => {
                graph(picture, bars, (left, right), (top, top + tall - look.gap));
                top
            }
            Kind::Strip {
                values,
                colour,
                from,
            } => {
                let start = left + u32::from(*from) * look.cell.0;
                strip(
                    picture,
                    values,
                    *colour,
                    (start, right),
                    (top, top + look.cell.1),
                );
                top
            }
            Kind::Bar { parts, mark, thick } => {
                let bottom = top + u32::from(*thick).max(1) * look.unit;
                bar(picture, parts, (left, right), (top, bottom));
                if let Some(mark) = mark {
                    let x = along(left, right, *mark).min(right.saturating_sub(1));
                    let reach = look.gap / 2;
                    picture.fill(
                        (x, top.saturating_sub(reach)),
                        (x + 1, bottom + reach),
                        MARK,
                    );
                }
                top
            }
            Kind::Text | Kind::Head => top,
        };
        write_line(picture, line, letters, look, (left, right), pieces_top);
        top += tall;
    }
    if panel.framed {
        picture.fill((0, 0), (width, 1), FRAME);
        picture.fill((0, height - 1), (width, height), FRAME);
        picture.fill((0, 0), (1, height), FRAME);
        picture.fill((width - 1, 0), (width, height), FRAME);
        picture.fill((0, 0), (width, look.edge()), ACCENT);
    }
}

/// Writes `line`'s pieces from `top`: a head's first piece in the large
/// letters, two columns a letter, its others on its baseline; every other
/// piece in the plain letters.
fn write_line(
    picture: &mut Picture,
    line: &super::panel::Line,
    letters: &Type,
    look: &Look,
    (left, right): (u32, u32),
    top: u32,
) {
    let column = |piece: &Piece| left + u32::from(piece.column) * look.cell.0;
    if line.kind == Kind::Head {
        let mut pieces = line.pieces.iter();
        if let Some(first) = pieces.next() {
            write(
                picture,
                &letters.large,
                (column(first), top),
                (2 * look.cell.0, right),
                first,
            );
        }
        let plain_top = (top + look.baselines.1).saturating_sub(look.baselines.0);
        for piece in pieces {
            write(
                picture,
                &letters.plain,
                (column(piece), plain_top),
                (look.cell.0, right),
                piece,
            );
        }
        return;
    }
    for piece in &line.pieces {
        write(
            picture,
            &letters.plain,
            (column(piece), top),
            (look.cell.0, right),
            piece,
        );
    }
}

/// Writes `piece` with `letters` from `left`, `top`, a character each
/// `step` pixels, centred in it, cut before `right`.
fn write(
    picture: &mut Picture,
    letters: &Letters,
    (left, top): (u32, u32),
    (step, right): (u32, u32),
    piece: &Piece,
) {
    let inset = step.saturating_sub(letters.cell.0) / 2;
    let mut x = left;
    for c in piece.text.chars() {
        if x + step > right {
            break;
        }
        if c != ' ' {
            picture.letter(letters, c, (x + inset, top), piece.colour);
        }
        x += step;
    }
}

/// The place `share` of 65,535 along from `left` to `right`.
fn along(left: u32, right: u32, share: u16) -> u32 {
    let span = u64::from(right.saturating_sub(left));
    left + u32::try_from(span * u64::from(share) / u64::from(u16::MAX)).unwrap_or(0)
}

/// Draws a thin bar of `parts` over its track across `left` to `right`,
/// from `top` to `bottom`.
fn bar(
    picture: &mut Picture,
    parts: &[(u16, Colour)],
    (left, right): (u32, u32),
    (top, bottom): (u32, u32),
) {
    picture.fill((left, top), (right, bottom), TRACK);
    let mut at = 0_u32;
    for &(length, colour) in parts {
        let next = (at + u32::from(length)).min(u32::from(u16::MAX));
        let (from, to) = (
            along(left, right, u16::try_from(at).unwrap_or(u16::MAX)),
            along(left, right, u16::try_from(next).unwrap_or(u16::MAX)),
        );
        picture.fill((from, top), (to, bottom), colour);
        at = next;
    }
}

/// Draws `bars` standing on a base line at `bottom`, the newest against
/// `right`, in slots of three pixels, two of bar and one of space, as many
/// as fit from `left`; a bar of 255 reaches `top`.
fn graph(
    picture: &mut Picture,
    bars: &[(u8, Colour)],
    (left, right): (u32, u32),
    (top, bottom): (u32, u32),
) {
    let base = bottom.saturating_sub(1);
    picture.fill((left, base), (right, bottom), TRACK);
    let room = base.saturating_sub(top);
    let slot = 3;
    let fit = index(right.saturating_sub(left) / slot);
    let shown = &bars[bars.len().saturating_sub(fit)..];
    let mut x = right.saturating_sub(u32::try_from(shown.len()).unwrap_or(0) * slot);
    for &(tall, colour) in shown {
        let reach = (u32::from(tall) * room / 255).max(u32::from(tall > 0));
        picture.fill((x, base - reach), (x + slot - 1, base), colour);
        x += slot;
    }
}

/// Draws `values` as a strip from `left` to `right`, the newest against
/// `right`, two pixels a value, as many as fit: each a column from
/// `bottom` up to its height, 255 reaching `top`, in `colour` dimmed, its
/// top pixel in `colour` itself, over a dim track.
fn strip(
    picture: &mut Picture,
    values: &[u8],
    colour: Colour,
    (left, right): (u32, u32),
    (top, bottom): (u32, u32),
) {
    picture.fill((left, top), (right, bottom), TRACK);
    let room = bottom.saturating_sub(top);
    let slot = 2;
    let fit = index(right.saturating_sub(left) / slot);
    let shown = &values[values.len().saturating_sub(fit)..];
    let dim = blend(TRACK, colour, 110);
    let mut x = right.saturating_sub(u32::try_from(shown.len()).unwrap_or(0) * slot);
    for &value in shown {
        let reach = (u32::from(value) * room / 255).max(1);
        let peak = bottom - reach;
        picture.fill((x, peak + 1), (x + slot, bottom), dim);
        picture.fill((x, peak), (x + slot, peak + 1), colour);
        x += slot;
    }
}

#[cfg(test)]
mod tests {
    use ravana_sys::font::Letters;

    use super::{Look, Picture, Type, blend, paint};
    use crate::output::overlay::panel::{
        ACCENT, BAND, FRAME, GROUND, Kind, MARK, PLAIN, Panel, QUIET, TRACK, piece,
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

    /// Blocks of 4 by 8 and 8 by 16.
    fn letters() -> Type {
        Type {
            plain: blocks((4, 8)),
            large: blocks((8, 16)),
        }
    }

    /// The colour at `x`, `y` of `picture`.
    fn at(picture: &Picture, x: u32, y: u32) -> [u8; 3] {
        picture.pixels[usize::try_from(y * picture.width + x).unwrap()]
    }

    /// Coverage blends from the ground to the colour, whole and none
    /// exact.
    #[test]
    fn blends_by_coverage() {
        assert_eq!(blend(GROUND, PLAIN, 255), PLAIN);
        assert_eq!(blend(GROUND, PLAIN, 0), GROUND);
        assert_eq!(blend([0; 3], [255; 3], 128), [128; 3]);
    }

    /// A panel's lines lay out top down from the margin: its size is the
    /// margins, the columns and each line's height; text lands at its
    /// column, a value at the right edge, cut at the right margin; the
    /// head's first piece is large, its others on its baseline; a bar's
    /// parts fill their share of the track and its mark crosses it; the
    /// graph's newest bar stands at the right.
    #[test]
    fn lays_out_lines() {
        let type_ = letters();
        let look = Look::of(&type_);
        let mut panel = Panel::new(10, false);
        panel.push(
            Kind::Head,
            vec![piece(0, "30", PLAIN), piece(5, "fps", PLAIN)],
        );
        panel.row("ab", "1234", PLAIN);
        panel.row("", "123456789012", PLAIN);
        panel.bar(vec![(u16::MAX / 2, PLAIN)], Some(u16::MAX), 2);
        panel.push(
            Kind::Graph(vec![(255, PLAIN), (0, PLAIN), (128, MARK)]),
            Vec::new(),
        );
        let (margin, gap, unit) = (5, 1, 1);
        assert_eq!((look.margin, look.gap, look.unit), (margin, gap, unit));
        let head = 16 + gap;
        let text = 8 + gap;
        let bar = 2 * unit + gap;
        let graph = 2 * text;
        assert_eq!(
            look.size(&panel),
            (2 * margin + 40, 2 * margin + head + 2 * text + bar + graph)
        );
        let mut picture = Picture::default();
        paint(&panel, &type_, &look, &mut picture);
        assert_eq!((picture.width, picture.height), look.size(&panel));
        assert_eq!(at(&picture, 0, 0), GROUND);
        assert_eq!(at(&picture, margin, margin), PLAIN, "large figure");
        assert_eq!(at(&picture, margin + 15, margin + 15), PLAIN);
        assert_eq!(at(&picture, margin + 16, margin), GROUND, "two large cells");
        let fps_top = margin + 12 - 6;
        assert_eq!(at(&picture, margin + 20, fps_top), PLAIN, "on the baseline");
        assert_eq!(at(&picture, margin + 20, fps_top - 1), GROUND);
        let row = margin + head;
        assert_eq!(at(&picture, margin, row), QUIET, "label");
        assert_eq!(at(&picture, margin + 8, row), GROUND);
        assert_eq!(at(&picture, margin + 23, row), GROUND);
        assert_eq!(at(&picture, margin + 24, row), PLAIN, "value at the right");
        assert_eq!(at(&picture, margin + 39, row), PLAIN, "value to the edge");
        let long = row + text;
        assert_eq!(at(&picture, margin + 39, long), PLAIN);
        assert_eq!(at(&picture, margin + 40, long), GROUND, "cut at the margin");
        let bar_top = long + text;
        assert_eq!(at(&picture, margin, bar_top), PLAIN, "the part");
        assert_eq!(at(&picture, margin + 25, bar_top), TRACK, "the track");
        assert_eq!(at(&picture, margin + 39, bar_top), MARK, "the mark");
        let base = bar_top + bar + graph - gap - 1;
        assert_eq!(at(&picture, margin, base), TRACK, "the base line");
        assert_eq!(at(&picture, margin + 38, base - 1), MARK, "the newest bar");
        assert_eq!(at(&picture, margin + 32, base - 1), PLAIN, "the oldest");
        assert_eq!(at(&picture, margin + 35, base - 1), GROUND, "an empty bar");
    }

    /// A framed panel with a title band: the frame round it, the accent
    /// along its top, the band meeting the accent and its text on it, a
    /// rule across between the margins, and a strip's newest value at the
    /// right with its peak in its colour over a dim column.
    #[test]
    fn frames_titles_rules_and_strips() {
        let type_ = letters();
        let look = Look::of(&type_);
        let mut panel = Panel::new(10, true);
        panel.push(Kind::Title, vec![piece(0, "R", ACCENT)]);
        panel.rule();
        panel.push(
            Kind::Strip {
                values: vec![0, 255],
                colour: ACCENT,
                from: 5,
            },
            vec![piece(0, "fps", QUIET)],
        );
        let mut picture = Picture::default();
        paint(&panel, &type_, &look, &mut picture);
        let (edge, margin, gap) = (2, 5, 1);
        let (width, height) = (picture.width, picture.height);
        assert_eq!(
            (width, height),
            (
                50,
                edge + (8 + 3 * gap) + (2 * gap + 1) + (8 + gap) + margin
            )
        );
        assert_eq!(at(&picture, 20, 0), ACCENT, "the accent");
        assert_eq!(at(&picture, 20, edge - 1), ACCENT);
        assert_eq!(at(&picture, 0, 20), FRAME, "the frame");
        assert_eq!(at(&picture, width - 1, 20), FRAME);
        assert_eq!(at(&picture, 20, height - 1), FRAME);
        assert_eq!(at(&picture, 20, edge), BAND, "the band");
        let text_top = edge + gap + gap / 2;
        assert_eq!(at(&picture, margin, text_top), ACCENT, "the title's text");
        let rule = edge + 8 + 3 * gap + gap;
        assert_eq!(at(&picture, margin, rule), FRAME, "the rule");
        assert_eq!(at(&picture, margin - 1, rule), GROUND);
        let strip_top = edge + 8 + 3 * gap + 2 * gap + 1;
        assert_eq!(
            at(&picture, 44, strip_top),
            ACCENT,
            "the newest value's peak"
        );
        let below = at(&picture, 44, strip_top + 4);
        assert!(below != ACCENT && below != TRACK, "a dim column");
        assert_eq!(
            at(&picture, 41, strip_top + 7),
            ACCENT,
            "the oldest at the bottom"
        );
        assert_eq!(at(&picture, 41, strip_top), TRACK);
        assert_eq!(at(&picture, margin, strip_top), QUIET, "the strip's label");
    }
}
