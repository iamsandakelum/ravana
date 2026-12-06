//! The counter drawn as a pill on the processor: one line of friendly
//! text, the semibold Segoe UI with its figures in slots of one width, on
//! the warm ground at four fifths of its cover, its ends fully round and
//! smooth, a hairline of gold at a low cover along its edge and a soft
//! shadow under it, so it floats over the picture; a small dot at its left
//! tells the frame rate at a glance, gold at 30 or more, ember below and
//! crimson below 20. The text is set by its capitals' ink, not its line's
//! box, so there is as much room above the figures as below them, the dot
//! on the same middle. The picture keeps each pixel's cover, its colour
//! premultiplied by it, for the card to lay it over the game's picture.
//! It is drawn again only when its text changes.

use ravana_sys::font::Run;

use super::paint::Picture;
use super::panel::{CRIMSON, Colour, EMBER, GOLD, GROUND, Span};

/// The ground's cover, of 1.
const GROUND_COVER: f32 = 0.8;

/// The hairline's cover, of 1.
const EDGE_COVER: f32 = 0.28;

/// The shadow's cover at its darkest, of 1.
const SHADOW_COVER: f32 = 0.34;

/// The frame rate the dot is gold from, and ember from.
const DOT_STEPS: (f64, f64) = (29.5, 19.5);

/// The coverage from which a pixel counts as ink when the capitals are
/// measured: half.
const INK: u8 = 128;

/// Whether `text` is set in capitals and figures alone, which stand
/// between the capitals' top and the baseline: the pieces the text is
/// centred by, the comma and the brackets left out.
fn capitals_only(text: &str) -> bool {
    text.chars()
        .all(|c| c.is_ascii_digit() || c.is_ascii_uppercase() || c == ' ' || c == '-')
}

/// The rows of `run` the ink of its pieces of capitals and figures takes,
/// of `pieces`, top and end; the whole run when none has ink.
pub(super) fn capital_rows(run: &Run, pieces: &[Span]) -> (u32, u32) {
    let width = usize::try_from(run.width).unwrap_or(0).max(1);
    let mut columns = vec![false; width];
    for (index, piece) in pieces.iter().enumerate() {
        if !capitals_only(&piece.text) {
            continue;
        }
        let start = run.starts.get(index).copied().unwrap_or(run.width);
        let end = run.starts.get(index + 1).copied().unwrap_or(run.width);
        for column in start..end.min(run.width) {
            if let Some(kept) = columns.get_mut(usize::try_from(column).unwrap_or(usize::MAX)) {
                *kept = true;
            }
        }
    }
    let inked: Vec<u32> = (0_u32..)
        .zip(run.coverage.chunks(width))
        .filter(|(_, row)| {
            row.iter()
                .zip(&columns)
                .any(|(&ink, &kept)| kept && ink >= INK)
        })
        .map(|(at, _)| at)
        .collect();
    match (inked.first(), inked.last()) {
        (Some(&first), Some(&last)) => (first, last + 1),
        _ => (0, run.height),
    }
}

/// `value` pixels as a float, a size or place far below 65,536.
fn float(value: u32) -> f32 {
    f32::from(u16::try_from(value).unwrap_or(u16::MAX))
}

/// The colour of the dot for a frame rate of `rate`: gold at 30 or more,
/// ember below, crimson below 20.
pub(super) fn dot_for(rate: f64) -> Colour {
    if rate >= DOT_STEPS.0 {
        GOLD
    } else if rate >= DOT_STEPS.1 {
        EMBER
    } else {
        CRIMSON
    }
}

/// Where a pill's parts go, for letters a cell `height` high and text
/// `text` pixels wide, with a dot when `dotted`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Shape {
    /// The room round the pill for its shadow.
    pub margin: u32,
    /// The pill's width and height.
    pub size: (u32, u32),
    /// How far its shadow falls below it.
    pub fall: f32,
    /// The dot's centre and radius, inside the pill, when it has one.
    pub dot: Option<(f32, f32, f32)>,
    /// Where the text's cell starts, inside the pill.
    pub text: (u32, u32),
}

impl Shape {
    /// The shape of a pill of letters a cell `height` pixels high, whose
    /// capitals take the rows `caps` of it, and text `text` pixels wide,
    /// dotted or not: a quarter of the letters' height above and below
    /// them, the capitals in its middle, the ends round, the text clear of
    /// their curve.
    pub(super) fn of(height: u32, caps: (u32, u32), text: u32, dotted: bool) -> Self {
        let pad = (height / 4).max(1);
        let tall = height + 2 * pad;
        let inked = caps.1.saturating_sub(caps.0);
        let set = (tall.saturating_sub(inked) / 2).saturating_sub(caps.0);
        let lead = (tall * 2 / 5).max(2);
        let radius = (height * 4 / 25).max(2);
        let gap = (height * 3 / 10).max(2);
        let dot_room = if dotted { 2 * radius + gap } else { 0 };
        let margin = (height / 4).max(3);
        let dot = dotted.then(|| (float(lead + radius), float(tall) / 2.0, float(radius)));
        Self {
            margin,
            size: (lead + dot_room + text + lead, tall),
            fall: float((height / 12).max(1)),
            dot,
            text: (lead + dot_room, set),
        }
    }

    /// The width and height of the picture the pill and its shadow take.
    pub(super) fn picture(&self) -> (u32, u32) {
        (self.size.0 + 2 * self.margin, self.size.1 + 2 * self.margin)
    }
}

/// How far the point `x`, `y` is from the edge of a pill of `size` whose
/// top left corner is at `left`, `top`: below zero inside.
fn distance((x, y): (f32, f32), (left, top): (f32, f32), size: (u32, u32)) -> f32 {
    let (width, height) = (float(size.0), float(size.1));
    let radius = height / 2.0;
    let centre = (left + width / 2.0, top + height / 2.0);
    let reach = ((x - centre.0).abs() - (width / 2.0 - radius)).max(0.0);
    let rise = (y - centre.1).abs();
    reach.hypot(rise) - radius
}

/// The cover of a pixel whose centre is `distance` from an edge, smooth
/// over one pixel.
fn edge_cover(distance: f32) -> f32 {
    (0.5 - distance).clamp(0.0, 1.0)
}

/// `colour` at `cover` laid over `under`, both premultiplied, as red,
/// green, blue and cover of 1.
fn over(under: [f32; 4], colour: Colour, cover: f32) -> [f32; 4] {
    let keep = 1.0 - cover;
    let [red, green, blue] = colour.map(|channel| f32::from(channel) / 255.0 * cover);
    [
        red + under[0] * keep,
        green + under[1] * keep,
        blue + under[2] * keep,
        cover + under[3] * keep,
    ]
}

/// A share of 1 as a byte.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a value clamped to 0 to 255"
)]
fn byte(share: f32) -> u8 {
    (share * 255.0).round().clamp(0.0, 255.0) as u8
}

/// The colour of the piece of `pieces` the pixel `x` pixels into the text
/// falls in, the pieces starting at `starts`.
fn colour_at(pieces: &[Span], starts: &[u32], x: u32) -> Colour {
    let index = starts.iter().rposition(|&start| start <= x).unwrap_or(0);
    pieces.get(index).map_or(GOLD, |piece| piece.colour)
}

/// Draws the counter's `pieces` as a pill into `picture`, its friendly
/// letters a cell `height` pixels high, a dot of `dot` at its left when
/// given; false when Windows draws no text.
pub(super) fn paint(
    pieces: &[Span],
    dot: Option<Colour>,
    height: u32,
    picture: &mut Picture,
) -> bool {
    let texts: Vec<&str> = pieces.iter().map(|piece| piece.text.as_str()).collect();
    let Some(run) = ravana_sys::font::friendly(&texts, height) else {
        return false;
    };
    let caps = capital_rows(&run, pieces);
    let shape = Shape::of(run.height, caps, run.width, dot.is_some());
    let (width, tall) = shape.picture();
    picture.width = width;
    picture.height = tall;
    picture.pixels.clear();
    picture.alpha.clear();
    let corner = (float(shape.margin), float(shape.margin));
    let shadow_corner = (corner.0, corner.1 + shape.fall);
    let blur = float(shape.margin);
    for y in 0..tall {
        for x in 0..width {
            let point = (float(x) + 0.5, float(y) + 0.5);
            let inside = distance(point, corner, shape.size);
            let below = distance(point, shadow_corner, shape.size);
            let darkness = ((blur - below) / (blur + 1.0)).clamp(0.0, 1.0);
            let mut pixel = over([0.0; 4], [0, 0, 0], SHADOW_COVER * darkness * darkness);
            let body = edge_cover(inside);
            pixel = over(pixel, GROUND, GROUND_COVER * body);
            let ring = (1.0 - (inside + 0.75).abs()).clamp(0.0, 1.0);
            pixel = over(pixel, GOLD, EDGE_COVER * ring * body);
            if let (Some(colour), Some((dx, dy, radius))) = (dot, shape.dot) {
                let spot = (point.0 - corner.0 - dx).hypot(point.1 - corner.1 - dy) - radius;
                pixel = over(pixel, colour, edge_cover(spot));
            }
            let text_x = x.checked_sub(shape.margin + shape.text.0);
            let text_y = y.checked_sub(shape.margin + shape.text.1);
            if let (Some(text_x), Some(text_y)) = (text_x, text_y)
                && text_x < run.width
                && text_y < run.height
            {
                let at = usize::try_from(text_y * run.width + text_x).unwrap_or(usize::MAX);
                let ink = run.coverage.get(at).copied().unwrap_or(0);
                if ink > 0 {
                    let colour = colour_at(pieces, &run.starts, text_x);
                    pixel = over(pixel, colour, f32::from(ink) / 255.0);
                }
            }
            picture
                .pixels
                .push([byte(pixel[0]), byte(pixel[1]), byte(pixel[2])]);
            picture.alpha.push(byte(pixel[3]));
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::{Shape, capital_rows, colour_at, distance, dot_for, edge_cover, over, paint};
    use crate::output::overlay::paint::Picture;
    use crate::output::overlay::panel::{CRIMSON, EMBER, GOLD, LABEL, SAPPHIRE, span};
    use ravana_sys::font::Run;

    /// The dot is gold at 30 or more, ember below and crimson below 20.
    #[test]
    fn colours_the_dot() {
        assert_eq!(dot_for(30.2), GOLD);
        assert_eq!(dot_for(29.6), GOLD);
        assert_eq!(dot_for(25.0), EMBER);
        assert_eq!(dot_for(12.0), CRIMSON);
    }

    /// A pill is a quarter of its letters' height above and below them,
    /// its ends round, its capitals in its middle, the dot and the text
    /// inside it, the shadow's room round it.
    #[test]
    fn shapes_the_pill() {
        let plain = Shape::of(28, (7, 22), 100, false);
        assert_eq!(plain.size, (16 + 100 + 16, 28 + 14));
        assert_eq!(plain.text, (16, 6));
        assert_eq!(plain.picture(), (132 + 14, 42 + 14));
        assert_eq!(plain.dot, None);
        let dotted = Shape::of(28, (7, 22), 100, true);
        assert_eq!(dotted.text.0, 16 + 2 * 4 + 8);
        assert_eq!(dotted.dot, Some((20.0, 21.0, 4.0)));
    }

    /// Inside a pill is below zero, its edge at zero, its round ends as
    /// round as its height; a pixel's cover is smooth over one pixel.
    #[test]
    fn measures_the_edge() {
        let size = (100, 40);
        assert!((distance((50.0, 20.0), (0.0, 0.0), size) + 20.0).abs() < 1e-4);
        assert!(distance((50.0, 0.0), (0.0, 0.0), size).abs() < 1e-4);
        assert!(distance((0.0, 20.0), (0.0, 0.0), size).abs() < 1e-4);
        assert!(
            distance((2.0, 2.0), (0.0, 0.0), size) > 0.0,
            "the round corner"
        );
        assert!((edge_cover(-3.0) - 1.0).abs() < 1e-6);
        assert!((edge_cover(0.0) - 0.5).abs() < 1e-6);
        assert!(edge_cover(2.0).abs() < 1e-6);
        let laid = over([0.0, 0.0, 0.0, 0.5], [255, 0, 0], 0.5);
        assert!((laid[0] - 0.5).abs() < 1e-6 && (laid[3] - 0.75).abs() < 1e-6);
    }

    /// The capitals are measured from the pieces of capitals and figures
    /// alone, a comma or a bracket reaching lower or higher not counted.
    #[test]
    fn measures_the_capitals() {
        let (width, height) = (4_u32, 10_u32);
        let mut coverage = vec![0_u8; 40];
        for row in 3..8 {
            coverage[row * 4] = 255;
        }
        for row in 1..10 {
            coverage[row * 4 + 3] = 255;
        }
        let run = Run {
            face: String::from("test"),
            width,
            height,
            baseline: 8,
            starts: vec![0, 3],
            coverage,
        };
        let pieces = [span("30", GOLD), span("(x2)", LABEL)];
        assert_eq!(capital_rows(&run, &pieces), (3, 8));
        let none = [span("(", LABEL), span(")", LABEL)];
        assert_eq!(capital_rows(&run, &none), (0, 10));
    }

    /// Drawn, the pill has as much room above its gold figures' ink as
    /// below it, within a pixel, with frame generation's part and without.
    #[test]
    fn centres_the_figures() {
        for pieces in [
            vec![span("30", GOLD), span(" FPS", LABEL)],
            vec![
                span("30", GOLD),
                span(" FPS", LABEL),
                span(", ", LABEL),
                span("61", SAPPHIRE),
                span(" FG ", LABEL),
                span("(x2)", LABEL),
            ],
        ] {
            let mut picture = Picture::default();
            assert!(paint(&pieces, Some(GOLD), 26, &mut picture));
            let width = usize::try_from(picture.width).unwrap();
            let gold = |row: &[[u8; 3]]| {
                row.iter()
                    .any(|&[red, green, blue]| red > 200 && green > 140 && blue < 120)
            };
            let rows: Vec<&[[u8; 3]]> = picture.pixels.chunks(width).collect();
            let covers: Vec<&[u8]> = picture.alpha.chunks(width).collect();
            let inked: Vec<usize> = (0..rows.len()).filter(|&row| gold(rows[row])).collect();
            let middle = width / 2;
            let body: Vec<usize> = (0..rows.len())
                .filter(|&row| covers[row][middle] >= 160)
                .collect();
            let above = inked[0] - body[0];
            let below = body[body.len() - 1] - inked[inked.len() - 1];
            assert!(above.abs_diff(below) <= 1, "{above} above, {below} below");
        }
    }

    /// The text's colours follow its pieces.
    #[test]
    fn colours_the_pieces() {
        let pieces = [span("30", GOLD), span(" FPS", LABEL), span("61", SAPPHIRE)];
        let starts = [0, 20, 60];
        assert_eq!(colour_at(&pieces, &starts, 5), GOLD);
        assert_eq!(colour_at(&pieces, &starts, 20), LABEL);
        assert_eq!(colour_at(&pieces, &starts, 70), SAPPHIRE);
    }

    /// The pill drawn: its middle the warm ground at four fifths of its
    /// cover over its shadow, its corners clear, a cover for every pixel,
    /// and the text's gold inked inside it.
    #[test]
    fn paints_the_pill() {
        let pieces = [span("30", GOLD), span(" FPS", LABEL)];
        let mut picture = Picture::default();
        assert!(paint(&pieces, Some(GOLD), 26, &mut picture));
        let (width, height) = (picture.width, picture.height);
        assert_eq!(picture.alpha.len(), picture.pixels.len());
        assert_eq!(
            picture.pixels.len(),
            usize::try_from(width * height).unwrap()
        );
        assert_eq!(picture.alpha[0], 0, "a clear corner");
        let middle = usize::try_from((height / 2) * width + width - 12).unwrap();
        assert!(
            (205..=230).contains(&picture.alpha[middle]),
            "{}",
            picture.alpha[middle]
        );
        let gold = picture
            .pixels
            .iter()
            .zip(&picture.alpha)
            .any(|(&[red, green, _], &cover)| cover == 255 && red > 230 && green > 170);
        assert!(gold, "the gold figures");
    }
}
