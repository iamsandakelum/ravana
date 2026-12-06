//! What draws on a covered picture, each pixel's colour premultiplied by
//! its cover: rectangles with round corners and smooth edges, filled or
//! ringed by a hairline, the sheet's soft shadow, a strip of three colours,
//! and friendly text laid out letter by letter from glyphs drawn once, set
//! by its capitals in a band, cut to fit with an ellipsis or wrapped into
//! lines.

use ravana_sys::font::Glyphs;

use super::super::paint::Picture;
use super::super::panel::Colour;

/// A rectangle: its left, top, right and bottom, in pixels.
pub(super) type Rect = [u32; 4];

/// The coverage from which a pixel counts as ink when capitals are
/// measured: half.
const INK: u8 = 128;

/// The ellipsis that ends a text cut short.
const ELLIPSIS: char = '…';

/// `value` pixels as a float, a size or place far below 65,536.
pub(super) fn float(value: u32) -> f32 {
    f32::from(u16::try_from(value).unwrap_or(u16::MAX))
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

/// Lays `colour` at `cover` over the pixel at `at` of `picture`.
pub(super) fn over(picture: &mut Picture, at: usize, colour: Colour, cover: f32) {
    if cover <= 0.0 {
        return;
    }
    let keep = 1.0 - cover;
    if let Some(pixel) = picture.pixels.get_mut(at) {
        for (channel, &value) in pixel.iter_mut().zip(&colour) {
            *channel = byte((f32::from(value) * cover + f32::from(*channel) * keep) / 255.0);
        }
    }
    if let Some(alpha) = picture.alpha.get_mut(at) {
        *alpha = byte(cover + f32::from(*alpha) / 255.0 * keep);
    }
}

/// Makes `picture` `size`, clear.
pub(super) fn clear(picture: &mut Picture, size: (u32, u32)) {
    let area = usize::try_from(u64::from(size.0) * u64::from(size.1)).unwrap_or(0);
    picture.width = size.0;
    picture.height = size.1;
    picture.pixels.clear();
    picture.pixels.resize(area, [0; 3]);
    picture.alpha.clear();
    picture.alpha.resize(area, 0);
}

/// How far `point` is from the edge of `rect` with corners round as
/// `radius`: below zero inside.
pub(super) fn distance(point: (f32, f32), rect: Rect, radius: f32) -> f32 {
    let [left, top, right, bottom] = rect.map(float);
    let half = ((right - left) / 2.0, (bottom - top) / 2.0);
    let radius = radius.min(half.0).min(half.1).max(0.0);
    let centre = (left + half.0, top + half.1);
    let reach = (
        (point.0 - centre.0).abs() - (half.0 - radius),
        (point.1 - centre.1).abs() - (half.1 - radius),
    );
    reach.0.max(0.0).hypot(reach.1.max(0.0)) + reach.0.max(reach.1).min(0.0) - radius
}

/// The cover of a pixel whose centre is `distance` from an edge, smooth
/// over one pixel.
pub(super) fn edge(distance: f32) -> f32 {
    (0.5 - distance).clamp(0.0, 1.0)
}

/// The cover of a hairline just inside an edge, for a pixel whose centre
/// is `distance` from it.
pub(super) fn hairline(distance: f32) -> f32 {
    (1.0 - (distance + 0.75).abs()).clamp(0.0, 1.0) * edge(distance)
}

/// Each pixel of `rect` within `picture`, row after row, with its place in
/// the picture and its centre.
fn pixels(picture: &Picture, rect: Rect) -> impl Iterator<Item = (usize, (f32, f32))> + use<> {
    let (width, height) = (picture.width, picture.height);
    let (right, bottom) = (rect[2].min(width), rect[3].min(height));
    (rect[1]..bottom).flat_map(move |y| {
        (rect[0]..right).map(move |x| {
            let at = usize::try_from(u64::from(y) * u64::from(width) + u64::from(x)).unwrap_or(0);
            (at, (float(x) + 0.5, float(y) + 0.5))
        })
    })
}

/// Fills `rect` with corners round as `radius` in `colour` at `cover`.
pub(super) fn fill(picture: &mut Picture, rect: Rect, radius: f32, colour: Colour, cover: f32) {
    for (at, point) in pixels(picture, rect) {
        over(
            picture,
            at,
            colour,
            cover * edge(distance(point, rect, radius)),
        );
    }
}

/// Rings `rect` with corners round as `radius` by a hairline just inside
/// its edge, in `colour` at `cover`.
pub(super) fn ring(picture: &mut Picture, rect: Rect, radius: f32, colour: Colour, cover: f32) {
    for (at, point) in pixels(picture, rect) {
        over(
            picture,
            at,
            colour,
            cover * hairline(distance(point, rect, radius)),
        );
    }
}

/// What a sheet is laid as: its ground's colour and cover, the hairline
/// along its edge and its cover, and its shadow's cover at its darkest.
#[derive(Debug, Clone, Copy)]
pub(super) struct Sheet {
    /// The ground's colour.
    pub ground: Colour,
    /// The ground's cover, of 1.
    pub cover: f32,
    /// The hairline's colour.
    pub line: Colour,
    /// The hairline's cover, of 1.
    pub line_cover: f32,
    /// The shadow's cover at its darkest, of 1.
    pub shadow: f32,
}

/// Draws onto a clear `picture` a sheet filling `rect` with corners round
/// as `radius`, laid as `sheet`, its shadow falling `fall` below it and
/// fading over `blur` pixels.
pub(super) fn sheet(
    picture: &mut Picture,
    rect: Rect,
    radius: f32,
    (fall, blur): (f32, f32),
    sheet: Sheet,
) {
    let whole = [0, 0, picture.width, picture.height];
    for (at, point) in pixels(picture, whole) {
        let inside = distance(point, rect, radius);
        let below = distance((point.0, point.1 - fall), rect, radius);
        let darkness = ((blur - below) / (blur + 1.0)).clamp(0.0, 1.0);
        over(picture, at, [0, 0, 0], sheet.shadow * darkness * darkness);
        let body = edge(inside);
        over(picture, at, sheet.ground, sheet.cover * body);
        over(picture, at, sheet.line, sheet.line_cover * hairline(inside));
    }
}

/// Lays `colours` along `rect`, left to right, each blending into the next.
pub(super) fn strip(picture: &mut Picture, rect: Rect, colours: [Colour; 3]) {
    let span = float(rect[2].saturating_sub(rect[0]).max(2) - 1);
    for x in rect[0]..rect[2].min(picture.width) {
        let share = float(x - rect[0]) / span * 2.0;
        let (from, to, part) = if share < 1.0 {
            (colours[0], colours[1], share)
        } else {
            (colours[1], colours[2], share - 1.0)
        };
        let mixed = [0, 1, 2].map(|channel| {
            byte((f32::from(from[channel]) * (1.0 - part) + f32::from(to[channel]) * part) / 255.0)
        });
        fill(picture, [x, rect[1], x + 1, rect[3]], 0.0, mixed, 1.0);
    }
}

/// The rows of a cell of `letters` an H's ink takes: its top and end.
pub(super) fn capitals(letters: &Glyphs) -> (u32, u32) {
    let width = usize::try_from(letters.cell.0).unwrap_or(1).max(1);
    let inked: Vec<u32> = (0_u32..)
        .zip(letters.cell_of('H').chunks(width))
        .filter(|(_, row)| row.iter().any(|&ink| ink >= INK))
        .map(|(at, _)| at)
        .collect();
    match (inked.first(), inked.last()) {
        (Some(&first), Some(&last)) => (first, last + 1),
        _ => (0, letters.cell.1),
    }
}

/// Where the top of a cell whose capitals take the rows `caps` goes in a
/// band from `top`, `height` high, for the capitals to sit in its middle.
pub(super) const fn set_in(caps: (u32, u32), top: u32, height: u32) -> u32 {
    let inked = caps.1.saturating_sub(caps.0);
    (top + height.saturating_sub(inked) / 2).saturating_sub(caps.0)
}

/// Draws `text` in `letters` from `x`, its cells' tops at `top`, in
/// `colour`, nothing at or past `right`; where it ends.
pub(super) fn text(
    picture: &mut Picture,
    letters: &Glyphs,
    text: &str,
    (x, top): (u32, u32),
    colour: Colour,
    right: u32,
) -> u32 {
    let (cell_width, cell_height) = letters.cell;
    let right = right.min(picture.width);
    let width = usize::try_from(cell_width).unwrap_or(0);
    let mut pen = x;
    for c in text.chars() {
        let advance = letters.advance(c);
        if pen + advance > right {
            break;
        }
        let cell = letters.cell_of(c);
        for (row, line) in (0_u32..cell_height).zip(cell.chunks(width.max(1))) {
            let y = top + row;
            if y >= picture.height {
                break;
            }
            for (column, &ink) in (0_u32..).zip(line) {
                let Some(place) = (pen + column).checked_sub(letters.margin) else {
                    continue;
                };
                if ink == 0 || place >= right {
                    continue;
                }
                let at =
                    usize::try_from(u64::from(y) * u64::from(picture.width) + u64::from(place))
                        .unwrap_or(usize::MAX);
                over(picture, at, colour, f32::from(ink) / 255.0);
            }
        }
        pen += advance;
    }
    pen
}

/// `text` cut to fit `width` pixels in `letters`, an ellipsis after what is
/// kept when cut.
pub(super) fn fitted(letters: &Glyphs, text: &str, width: u32) -> String {
    if letters.width(text) <= width {
        return text.to_owned();
    }
    let room = width.saturating_sub(letters.advance(ELLIPSIS));
    let mut kept = String::new();
    let mut used = 0;
    for c in text.chars() {
        let advance = letters.advance(c);
        if used + advance > room {
            break;
        }
        used += advance;
        kept.push(c);
    }
    kept.truncate(kept.trim_end().len());
    kept.push(ELLIPSIS);
    kept
}

/// `text` broken at spaces into lines at most `width` pixels wide in
/// `letters`, at most `most` of them, the last cut with an ellipsis when
/// more is left.
pub(super) fn wrapped(letters: &Glyphs, text: &str, width: u32, most: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut line = String::new();
    let mut words = text.split_whitespace().peekable();
    while let Some(word) = words.next() {
        let longer = if line.is_empty() {
            word.to_owned()
        } else {
            format!("{line} {word}")
        };
        if line.is_empty() || letters.width(&longer) <= width {
            line = longer;
            continue;
        }
        if lines.len() + 1 == most {
            let rest: Vec<&str> = std::iter::once(word).chain(words).collect();
            lines.push(fitted(
                letters,
                &format!("{line} {}", rest.join(" ")),
                width,
            ));
            return lines;
        }
        lines.push(std::mem::replace(&mut line, word.to_owned()));
    }
    if !line.is_empty() && lines.len() < most {
        lines.push(fitted(letters, &line, width));
    }
    lines
}

#[cfg(test)]
mod tests {
    use ravana_sys::font::{Cut, glyphs};

    use super::{capitals, clear, distance, edge, fill, fitted, ring, set_in, text, wrapped};
    use crate::output::overlay::paint::Picture;

    /// Inside a rectangle is below zero and its edge at zero; its round
    /// corners keep their radius; a pixel's cover is smooth over one pixel.
    #[test]
    fn measures_round_rectangles() {
        let rect = [0, 0, 100, 40];
        assert!((distance((50.0, 20.0), rect, 8.0) + 20.0).abs() < 1e-4);
        assert!(distance((50.0, 0.0), rect, 8.0).abs() < 1e-4);
        assert!(distance((0.0, 20.0), rect, 8.0).abs() < 1e-4);
        assert!(distance((1.0, 1.0), rect, 8.0) > 0.0, "the round corner");
        assert!(distance((1.0, 1.0), rect, 0.0) < 0.0, "a square corner");
        assert!((edge(-2.0) - 1.0).abs() < 1e-6);
        assert!((edge(0.0) - 0.5).abs() < 1e-6);
    }

    /// A fill covers its rectangle at its cover, premultiplied, and only
    /// it; a ring covers its edge and not its middle.
    #[test]
    fn fills_and_rings() {
        let mut picture = Picture::default();
        clear(&mut picture, (20, 10));
        fill(&mut picture, [2, 2, 12, 8], 0.0, [200, 100, 0], 0.5);
        let at = |x: usize, y: usize| y * 20 + x;
        assert_eq!(picture.alpha[at(5, 5)], 128);
        assert_eq!(picture.pixels[at(5, 5)], [100, 50, 0]);
        assert_eq!(picture.alpha[at(15, 5)], 0);
        assert_eq!(picture.alpha[at(1, 1)], 0);
        let mut ringed = Picture::default();
        clear(&mut ringed, (20, 10));
        ring(&mut ringed, [0, 0, 20, 10], 0.0, [255, 255, 255], 1.0);
        assert!(ringed.alpha[at(0, 5)] > 100);
        assert_eq!(ringed.alpha[at(10, 5)], 0);
    }

    /// Text is laid out from glyphs, its ink in its colour inside the
    /// picture and nothing past its right; a band sets its capitals in the
    /// middle.
    #[test]
    fn lays_out_text() {
        let letters = glyphs(24, Cut::Semibold).unwrap();
        let mut picture = Picture::default();
        clear(&mut picture, (200, 40));
        let end = text(
            &mut picture,
            &letters,
            "Frame rate",
            (4, 2),
            [255, 194, 61],
            200,
        );
        assert_eq!(end, 4 + letters.width("Frame rate"));
        assert!(picture.alpha.iter().any(|&cover| cover > 200));
        let short = text(
            &mut picture,
            &letters,
            "Frame rate",
            (4, 2),
            [255, 194, 61],
            30,
        );
        assert!(short <= 30);
        let caps = capitals(&letters);
        assert!(caps.0 < caps.1 && caps.1 <= letters.cell.1);
        let top = set_in(caps, 100, 50);
        let inked = caps.1 - caps.0;
        let above = top + caps.0 - 100;
        let below = 150 - (top + caps.1);
        assert!(above.abs_diff(below) <= 1, "{above} {below} {inked}");
    }

    /// A long text is cut with an ellipsis to fit; words wrap into lines,
    /// the last cut when more is left.
    #[test]
    fn cuts_and_wraps() {
        let letters = glyphs(20, Cut::Regular).unwrap();
        assert_eq!(fitted(&letters, "short", 500), "short");
        let cut = fitted(&letters, "a rather long line of words", 80);
        assert!(cut.ends_with('…'));
        assert!(letters.width(&cut) <= 80);
        let text = "DLSS draws the scene smaller and NVIDIA's model rebuilds the detail at the output's size";
        let lines = wrapped(&letters, text, 260, 2);
        assert_eq!(lines.len(), 2);
        assert!(lines.iter().all(|line| letters.width(line) <= 260));
        assert!(lines[1].ends_with('…'));
        assert_eq!(wrapped(&letters, "two words", 500, 2), ["two words"]);
        assert_eq!(wrapped(&letters, "", 500, 2), Vec::<String>::new());
    }
}
