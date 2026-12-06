//! Letters drawn by Windows for Ravana's own panels: a monospace system
//! face, Cascadia Mono where Windows has it and Consolas otherwise, in its
//! regular weight or a heavier cut, drawn by GDI with grey smoothing at a
//! cell height in pixels, one cell of coverage for each printable ASCII
//! character and a few marks every Windows face has; and short runs of
//! text in a friendly face, the semibold Segoe UI, its figures set in
//! slots of one width so they keep their places as they change; and the
//! friendly face's letters in its regular or semibold cut, each with how
//! far it moves on, for text of any length laid out without drawing
//! again. Nothing is shipped: the letters are the system's own, drawn when
//! a panel needs them.

use windows::Win32::Foundation::{COLORREF, SIZE};
use windows::Win32::Graphics::Gdi::{
    ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CLIP_DEFAULT_PRECIS,
    CreateCompatibleDC, CreateDIBSection, CreateFontW, DEFAULT_CHARSET, DIB_RGB_COLORS, DeleteDC,
    DeleteObject, FF_MODERN, FF_SWISS, FIXED_PITCH, FW_BOLD, FW_NORMAL, GdiFlush,
    GetTextExtentPoint32W, GetTextFaceW, GetTextMetricsW, HBITMAP, HDC, HFONT, HGDIOBJ, OPAQUE,
    OUT_TT_PRECIS, SelectObject, SetBkColor, SetBkMode, SetTextColor, TEXTMETRICW, TextOutW,
    VARIABLE_PITCH,
};
use windows::core::PCWSTR;

use crate::wide::{from_wide, to_wide};

/// The first character drawn, the space.
pub const FIRST: u8 = 0x20;

/// The printable ASCII characters drawn, the space to the tilde.
const ASCII: usize = 95;

/// The marks drawn after them, all in the glyph list every Windows face
/// covers: the middle dot, the times sign, the right guillemet, the check
/// root, the black circle, the bullet and the heart.
pub const MARKS: [char; 7] = ['·', '×', '»', '√', '●', '•', '♥'];

/// The characters drawn.
pub const COUNT: usize = ASCII + MARKS.len();

/// How heavy letters are drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Weight {
    /// The face's regular weight.
    Regular,
    /// A heavier cut: the semibold Cascadia Mono, or the bold Consolas.
    Heavy,
}

impl Weight {
    /// The faces tried for the weight, in order, each with the weight GDI
    /// is asked to draw it at: Cascadia Mono's semibold is a face of its
    /// own, so it is asked for at the regular weight and never thickened.
    fn faces(self) -> [(&'static str, u32); 2] {
        match self {
            Self::Regular => [("Cascadia Mono", FW_NORMAL.0), ("Consolas", FW_NORMAL.0)],
            Self::Heavy => [
                ("Cascadia Mono SemiBold", FW_NORMAL.0),
                ("Consolas", FW_BOLD.0),
            ],
        }
    }
}

/// The friendly faces tried, in order: the semibold Segoe UI Variable cut
/// for text, then the semibold Segoe UI.
const FRIENDLY: [&str; 2] = ["Segoe UI Variable Text Semibold", "Segoe UI Semibold"];

/// The regular friendly faces tried, in order.
const FRIENDLY_REGULAR: [&str; 2] = ["Segoe UI Variable Text", "Segoe UI"];

/// The signs drawn after the printable ASCII characters among friendly
/// letters, all in the glyph list every Windows face covers: the middle
/// dot, the times sign, the bullet, the black circle, the ellipsis, the
/// dashes, the closing quote, the pointers and arrows, the degree sign and
/// the heart.
pub const SIGNS: [char; 18] = [
    '·', '×', '•', '●', '…', '—', '–', '’', '◄', '►', '▲', '▼', '←', '↑', '→', '↓', '°', '♥',
];

/// How heavy friendly letters are drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cut {
    /// The regular Segoe UI.
    Regular,
    /// The semibold Segoe UI.
    Semibold,
}

impl Cut {
    /// The faces tried for the cut, in order.
    const fn faces(self) -> [&'static str; 2] {
        match self {
            Self::Regular => FRIENDLY_REGULAR,
            Self::Semibold => FRIENDLY,
        }
    }
}

/// Cells across the sheet the letters are drawn on.
const ACROSS: u32 = 16;

/// The least and most cell heights drawn, in pixels.
const HEIGHTS: (u32, u32) = (6, 160);

/// Letters drawn at one size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Letters {
    /// The face drawn.
    pub face: String,
    /// A cell's width and height in pixels.
    pub cell: (u32, u32),
    /// The baseline, in pixels below a cell's top.
    pub baseline: u32,
    /// Coverage from 0 to 255, cell after cell in character order, each
    /// cell's rows top down.
    pub coverage: Vec<u8>,
}

impl Letters {
    /// The coverage of `c`'s cell, rows top down; none for a character not
    /// drawn.
    pub fn cell_of(&self, c: char) -> Option<&[u8]> {
        let index = index_of(c)?;
        let area = usize::try_from(self.cell.0 * self.cell.1).ok()?;
        self.coverage.get(index * area..(index + 1) * area)
    }
}

/// Pieces of text drawn one after another in a friendly face.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    /// The face drawn.
    pub face: String,
    /// The width of the pieces together, in pixels.
    pub width: u32,
    /// Their height, the face's cell's.
    pub height: u32,
    /// The baseline, in pixels below the top.
    pub baseline: u32,
    /// Where each piece begins, in pixels from the left.
    pub starts: Vec<u32>,
    /// Coverage from 0 to 255, rows top down.
    pub coverage: Vec<u8>,
}

/// Friendly letters drawn at one size, for text of any length laid out
/// without drawing again: each character's coverage in a cell of its own,
/// drawn a margin in from the cell's left so ink reaching past its place is
/// kept, and how far each moves on, every figure as far as the widest so
/// numbers keep their width.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Glyphs {
    /// The face drawn.
    pub face: String,
    /// A cell's width and height in pixels.
    pub cell: (u32, u32),
    /// How far in from a cell's left a character's place starts.
    pub margin: u32,
    /// The baseline, in pixels below a cell's top.
    pub baseline: u32,
    /// How far each character moves on, in character order.
    pub advances: Vec<u32>,
    /// Coverage from 0 to 255, cell after cell in character order, each
    /// cell's rows top down.
    pub coverage: Vec<u8>,
}

impl Glyphs {
    /// Where `c` is among the characters drawn, a character not drawn
    /// standing as the question mark.
    fn index_of(c: char) -> usize {
        ascii_index(c)
            .or_else(|| {
                SIGNS
                    .iter()
                    .position(|&sign| sign == c)
                    .map(|place| ASCII + place)
            })
            .unwrap_or(usize::from(b'?' - FIRST))
    }

    /// How far `c` moves on, in pixels.
    #[must_use]
    pub fn advance(&self, c: char) -> u32 {
        self.advances.get(Self::index_of(c)).copied().unwrap_or(0)
    }

    /// The coverage of `c`'s cell, rows top down.
    #[must_use]
    pub fn cell_of(&self, c: char) -> &[u8] {
        let area = usize::try_from(self.cell.0 * self.cell.1).unwrap_or(0);
        let index = Self::index_of(c);
        self.coverage
            .get(index * area..(index + 1) * area)
            .unwrap_or_default()
    }

    /// The width of `text` laid out, in pixels.
    #[must_use]
    pub fn width(&self, text: &str) -> u32 {
        text.chars().map(|c| self.advance(c)).sum()
    }
}

/// Where `c` is among the printable ASCII characters; none for another.
fn ascii_index(c: char) -> Option<usize> {
    u32::from(c)
        .checked_sub(u32::from(FIRST))
        .and_then(|code| usize::try_from(code).ok())
        .filter(|&code| code < ASCII)
}

/// Where `c` is among the characters drawn; none for one not drawn.
fn index_of(c: char) -> Option<usize> {
    ascii_index(c).or_else(|| {
        MARKS
            .iter()
            .position(|&mark| mark == c)
            .map(|place| ASCII + place)
    })
}

/// The printable ASCII characters and then `extra`, in order.
fn characters(extra: &[char]) -> impl Iterator<Item = char> {
    (FIRST..FIRST + u8::try_from(ASCII).unwrap_or(0))
        .map(char::from)
        .chain(extra.iter().copied())
}

/// `c` as one UTF-16 unit; none for a character of two.
fn unit_of(c: char) -> Option<u16> {
    let mut unit = [0_u16; 2];
    let [unit] = c.encode_utf16(&mut unit) else {
        return None;
    };
    Some(*unit)
}

/// A memory device context and what was put in it, let go in turn.
struct Sheet {
    /// The context.
    context: HDC,
    /// The font chosen into it, once one is.
    font: Option<HFONT>,
    /// The bitmap chosen into it, once one is.
    bitmap: Option<HBITMAP>,
    /// What the context held before anything was chosen.
    first: Option<HGDIOBJ>,
}

impl Sheet {
    /// A context like the screen's; none when GDI makes none.
    fn new() -> Option<Self> {
        let context = unsafe { CreateCompatibleDC(None) };
        (!context.is_invalid()).then_some(Self {
            context,
            font: None,
            bitmap: None,
            first: None,
        })
    }

    /// Chooses `object` into the context, keeping what it held first.
    fn choose(&mut self, object: HGDIOBJ) {
        let before = unsafe { SelectObject(self.context, object) };
        if self.first.is_none() {
            self.first = Some(before);
        }
    }

    /// Chooses the face `name` at a cell `height` pixels high, `weight` and
    /// `pitch`, letting the last go: the face Windows chose, and whether it
    /// is the one asked; none when GDI makes no font.
    fn face(&mut self, name: &str, height: u32, weight: u32, pitch: u32) -> Option<(String, bool)> {
        let wide = to_wide(name);
        let font = unsafe {
            CreateFontW(
                i32::try_from(height).unwrap_or(i32::MAX),
                0,
                0,
                0,
                i32::try_from(weight).unwrap_or(400),
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_TT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                ANTIALIASED_QUALITY,
                pitch,
                PCWSTR(wide.as_ptr()),
            )
        };
        if font.is_invalid() {
            return None;
        }
        self.choose(HGDIOBJ(font.0));
        if let Some(old) = self.font.replace(font) {
            let _ = unsafe { DeleteObject(HGDIOBJ(old.0)) };
        }
        let mut chosen = [0_u16; 64];
        let length = unsafe { GetTextFaceW(self.context, Some(&mut chosen)) };
        let length = usize::try_from(length).unwrap_or(0).min(chosen.len());
        let chosen = from_wide(chosen.get(..length).unwrap_or_default());
        let matched = chosen.eq_ignore_ascii_case(name);
        Some((chosen, matched))
    }

    /// The chosen face's cell width and height and its baseline.
    fn metrics(&self) -> Option<(u32, u32, u32)> {
        let mut metrics = TEXTMETRICW::default();
        if !unsafe { GetTextMetricsW(self.context, &raw mut metrics) }.as_bool() {
            return None;
        }
        let mut size = SIZE::default();
        let wide = [u16::from(b'M')];
        if !unsafe { GetTextExtentPoint32W(self.context, &wide, &raw mut size) }.as_bool() {
            return None;
        }
        let width = u32::try_from(size.cx).ok().filter(|&width| width > 0)?;
        let height = u32::try_from(metrics.tmHeight)
            .ok()
            .filter(|&height| height > 0)?;
        let baseline = u32::try_from(metrics.tmAscent).ok()?.min(height);
        Some((width, height, baseline))
    }

    /// How far the chosen face moves on after `c`, in pixels; none for a
    /// character of two UTF-16 units or when GDI does not say.
    fn advance(&self, c: char) -> Option<u32> {
        let mut unit = [0_u16; 2];
        let [unit] = c.encode_utf16(&mut unit) else {
            return None;
        };
        let mut size = SIZE::default();
        if !unsafe { GetTextExtentPoint32W(self.context, &[*unit], &raw mut size) }.as_bool() {
            return None;
        }
        u32::try_from(size.cx).ok()
    }

    /// A new top-down canvas `width` by `height` chosen into the context,
    /// black, to draw white on: its pixels, blue, green, red and a spare
    /// byte each; none when GDI makes none.
    fn canvas(&mut self, width: u32, height: u32) -> Option<*mut [u8; 4]> {
        let header = BITMAPINFOHEADER {
            biSize: u32::try_from(size_of::<BITMAPINFOHEADER>()).ok()?,
            biWidth: i32::try_from(width).ok()?,
            biHeight: -i32::try_from(height).ok()?,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        };
        let info = BITMAPINFO {
            bmiHeader: header,
            ..Default::default()
        };
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let bitmap = unsafe {
            CreateDIBSection(
                Some(self.context),
                &raw const info,
                DIB_RGB_COLORS,
                &raw mut bits,
                None,
                0,
            )
        }
        .ok()?;
        self.bitmap = Some(bitmap);
        if bits.is_null() {
            return None;
        }
        self.choose(HGDIOBJ(bitmap.0));
        let _ = unsafe { SetTextColor(self.context, COLORREF(0x00FF_FFFF)) };
        let _ = unsafe { SetBkColor(self.context, COLORREF(0)) };
        let _ = unsafe { SetBkMode(self.context, OPAQUE) };
        Some(bits.cast::<[u8; 4]>())
    }

    /// Draws `drawn`'s characters white on black into a new top-down sheet
    /// of `cell`s, sixteen across, each the given pixels in from its cell's
    /// left, and reads each cell's coverage back.
    fn draw(&mut self, cell: (u32, u32), drawn: &[(u16, u32)]) -> Option<Vec<u8>> {
        let count = drawn.len();
        let rows = u32::try_from(count).ok()?.div_ceil(ACROSS);
        let (width, height) = (cell.0 * ACROSS, cell.1 * rows);
        let bits = self.canvas(width, height)?;
        for (index, &(unit, offset)) in (0_u32..).zip(drawn) {
            let x = i32::try_from((index % ACROSS) * cell.0 + offset).ok()?;
            let y = i32::try_from((index / ACROSS) * cell.1).ok()?;
            let _ = unsafe { TextOutW(self.context, x, y, &[unit]) };
        }
        let _ = unsafe { GdiFlush() };
        let pixels = usize::try_from(width * height).ok()?;
        let sheet = unsafe { std::slice::from_raw_parts(bits.cast_const(), pixels) };
        let stride = usize::try_from(width).ok()?;
        let (cell_width, cell_height) =
            (usize::try_from(cell.0).ok()?, usize::try_from(cell.1).ok()?);
        let across = usize::try_from(ACROSS).ok()?;
        let mut coverage = Vec::with_capacity(count * cell_width * cell_height);
        for index in 0..count {
            let (left, top) = (
                (index % across) * cell_width,
                (index / across) * cell_height,
            );
            for row in top..top + cell_height {
                let start = row * stride + left;
                coverage.extend(
                    sheet
                        .get(start..start + cell_width)?
                        .iter()
                        .map(|pixel| pixel[1]),
                );
            }
        }
        Some(coverage)
    }
}

impl Drop for Sheet {
    /// Puts back what the context held first, then lets go of the font, the
    /// bitmap and the context.
    fn drop(&mut self) {
        if let Some(first) = self.first.take() {
            let _ = unsafe { SelectObject(self.context, first) };
        }
        if let Some(font) = self.font.take() {
            let _ = unsafe { DeleteObject(HGDIOBJ(font.0)) };
        }
        if let Some(bitmap) = self.bitmap.take() {
            let _ = unsafe { DeleteObject(HGDIOBJ(bitmap.0)) };
        }
        let _ = unsafe { DeleteDC(self.context) };
    }
}

/// The letters of the first of the faces of `weight` Windows has, at a
/// cell `height` pixels high, kept between 6 and 160; the face Windows puts
/// in place of the last when it has neither. None when GDI draws nothing.
pub fn monospace(height: u32, weight: Weight) -> Option<Letters> {
    let height = height.clamp(HEIGHTS.0, HEIGHTS.1);
    let mut sheet = Sheet::new()?;
    let mut face = String::new();
    for (name, asked) in weight.faces() {
        let pitch = u32::from(FIXED_PITCH.0 | FF_MODERN.0);
        let (chosen, matched) = sheet.face(name, height, asked, pitch)?;
        face = chosen;
        if matched {
            break;
        }
    }
    let (width, cell_height, baseline) = sheet.metrics()?;
    let drawn: Vec<(u16, u32)> = characters(&MARKS)
        .filter_map(unit_of)
        .map(|unit| (unit, 0))
        .collect();
    let coverage = sheet.draw((width, cell_height), &drawn)?;
    Some(Letters {
        face,
        cell: (width, cell_height),
        baseline,
        coverage,
    })
}

/// `pieces` drawn one after another in the first friendly face Windows
/// has, at a cell `height` pixels high, kept between 6 and 160, each figure
/// centred in a slot as wide as the widest figure so figures keep their
/// places as they change; none when GDI draws nothing.
pub fn friendly(pieces: &[&str], height: u32) -> Option<Run> {
    let height = height.clamp(HEIGHTS.0, HEIGHTS.1);
    let mut sheet = Sheet::new()?;
    let mut face = String::new();
    let pitch = u32::from(VARIABLE_PITCH.0 | FF_SWISS.0);
    for name in FRIENDLY {
        let (chosen, matched) = sheet.face(name, height, FW_NORMAL.0, pitch)?;
        face = chosen;
        if matched {
            break;
        }
    }
    let (_, cell, baseline) = sheet.metrics()?;
    let figure = ('0'..='9').filter_map(|c| sheet.advance(c)).max()?;
    let mut starts = Vec::with_capacity(pieces.len());
    let mut glyphs: Vec<(u16, u32)> = Vec::new();
    let mut x = 0_u32;
    for piece in pieces {
        starts.push(x);
        for c in piece.chars() {
            let mut unit = [0_u16; 2];
            let [unit] = c.encode_utf16(&mut unit) else {
                continue;
            };
            let own = sheet.advance(c)?;
            let slot = if c.is_ascii_digit() { figure } else { own };
            glyphs.push((*unit, x + slot.saturating_sub(own) / 2));
            x += slot;
        }
    }
    let width = x.max(1);
    let bits = sheet.canvas(width, cell)?;
    for (unit, at) in glyphs {
        let at = i32::try_from(at).ok()?;
        let _ = unsafe { TextOutW(sheet.context, at, 0, &[unit]) };
    }
    let _ = unsafe { GdiFlush() };
    let pixels = usize::try_from(width * cell).ok()?;
    let canvas = unsafe { std::slice::from_raw_parts(bits.cast_const(), pixels) };
    Some(Run {
        face,
        width,
        height: cell,
        baseline,
        starts,
        coverage: canvas.iter().map(|pixel| pixel[1]).collect(),
    })
}

/// The friendly letters of `cut` in the first of its faces Windows has, at
/// a cell `height` pixels high, kept between 6 and 160: the printable ASCII
/// characters and the [`SIGNS`], each figure centred in a place as wide as
/// the widest figure. None when GDI draws nothing.
pub fn glyphs(height: u32, cut: Cut) -> Option<Glyphs> {
    let height = height.clamp(HEIGHTS.0, HEIGHTS.1);
    let mut sheet = Sheet::new()?;
    let mut face = String::new();
    let pitch = u32::from(VARIABLE_PITCH.0 | FF_SWISS.0);
    for name in cut.faces() {
        let (chosen, matched) = sheet.face(name, height, FW_NORMAL.0, pitch)?;
        face = chosen;
        if matched {
            break;
        }
    }
    let (_, cell_height, baseline) = sheet.metrics()?;
    let figure = ('0'..='9').filter_map(|c| sheet.advance(c)).max()?;
    let own: Vec<(char, u32)> = characters(&SIGNS)
        .map(|c| sheet.advance(c).map(|advance| (c, advance)))
        .collect::<Option<_>>()?;
    let advances: Vec<u32> = own
        .iter()
        .map(|&(c, advance)| if c.is_ascii_digit() { figure } else { advance })
        .collect();
    let margin = (cell_height / 3).max(2);
    let widest = advances.iter().copied().max().unwrap_or(0);
    let cell = (widest + 2 * margin, cell_height);
    let drawn: Vec<(u16, u32)> = own
        .iter()
        .zip(&advances)
        .filter_map(|(&(c, advance), &place)| {
            Some((unit_of(c)?, margin + place.saturating_sub(advance) / 2))
        })
        .collect();
    let coverage = sheet.draw(cell, &drawn)?;
    Some(Glyphs {
        face,
        cell,
        margin,
        baseline,
        advances,
        coverage,
    })
}

#[cfg(test)]
mod tests {
    use super::{COUNT, Cut, MARKS, SIGNS, Weight, friendly, glyphs, monospace};

    /// Friendly text is drawn in the semibold Segoe UI, its pieces one
    /// after another, inked, and its figures in slots of one width, so a
    /// number keeps its width whatever its figures.
    #[test]
    fn draws_friendly_text() {
        let run = friendly(&["30", " FPS"], 26).unwrap();
        assert!(run.face.starts_with("Segoe UI"), "{}", run.face);
        assert_eq!(run.starts.len(), 2);
        assert_eq!(run.starts[0], 0);
        assert!(run.starts[1] > 0 && run.starts[1] < run.width);
        assert_eq!(
            run.coverage.len(),
            usize::try_from(run.width * run.height).unwrap()
        );
        assert!(run.coverage.iter().any(|&ink| ink > 200));
        assert!(run.baseline > run.height / 2 && run.baseline <= run.height);
        let ones = friendly(&["111"], 26).unwrap();
        let eights = friendly(&["888"], 26).unwrap();
        assert_eq!(ones.width, eights.width);
    }

    /// Friendly letters come in Segoe UI's regular and semibold cuts, every
    /// character and sign inked in a cell of its own but the space, figures
    /// as wide as each other, a character not drawn standing as the
    /// question mark, and the semibold laying more ink than the regular.
    #[test]
    fn draws_friendly_letters() {
        let regular = glyphs(24, Cut::Regular).unwrap();
        let semibold = glyphs(24, Cut::Semibold).unwrap();
        for letters in [&regular, &semibold] {
            assert!(letters.face.starts_with("Segoe UI"), "{}", letters.face);
            assert!(letters.baseline > letters.cell.1 / 2);
            assert_eq!(letters.advances.len(), 95 + SIGNS.len());
            assert!(letters.cell_of(' ').iter().all(|&ink| ink == 0));
            for c in "Ag0%~".chars().chain(SIGNS) {
                assert!(letters.cell_of(c).iter().any(|&ink| ink > 128), "{c}");
            }
            assert_eq!(letters.width("111"), letters.width("888"));
            assert!(letters.width("WWW") > letters.width("iii"));
            assert_eq!(letters.cell_of('\u{2603}'), letters.cell_of('?'));
            assert_eq!(letters.advance('\u{2603}'), letters.advance('?'));
            assert_ne!(letters.cell_of('◄'), letters.cell_of('►'));
        }
        let ink = |letters: &super::Glyphs| -> u64 {
            "ABCDEFGH0123"
                .chars()
                .flat_map(|c| letters.cell_of(c).iter())
                .map(|&ink| u64::from(ink))
                .sum()
        };
        assert!(ink(&semibold) * 100 > ink(&regular) * 108);
    }

    /// A monospace face draws at the height asked: cells as high as asked,
    /// narrower than high, a cell for every character, the space blank and
    /// letters inked, and the same cells drawn again at the same height.
    #[test]
    fn draws_monospace_letters() {
        let letters = monospace(20, Weight::Regular).unwrap();
        assert!(["Cascadia Mono", "Consolas"].contains(&letters.face.as_str()));
        let (width, height) = letters.cell;
        assert!((18..=22).contains(&height), "{height}");
        assert!(width > 0 && width < height);
        assert!(letters.baseline > height / 2 && letters.baseline <= height);
        assert_eq!(
            letters.coverage.len(),
            COUNT * usize::try_from(width * height).unwrap()
        );
        assert!(letters.cell_of(' ').unwrap().iter().all(|&ink| ink == 0));
        for c in ['A', 'g', '0', '%', '~'].into_iter().chain(MARKS) {
            let cell = letters.cell_of(c).unwrap();
            assert!(cell.iter().any(|&ink| ink > 160), "{c}");
        }
        assert_ne!(letters.cell_of('●'), letters.cell_of('•'));
        assert!(letters.cell_of('\u{7f}').is_none());
        assert!(letters.cell_of('\u{1f}').is_none());
        assert!(letters.cell_of('━').is_none());
        assert_eq!(monospace(20, Weight::Regular), Some(letters));
        let small = monospace(1, Weight::Regular).unwrap();
        assert!(small.cell.1 >= 6);
    }

    /// The heavier cut is a face of its own, the semibold Cascadia Mono or
    /// Consolas, and lays more ink on the same letters than the regular.
    #[test]
    fn draws_a_heavier_cut() {
        let regular = monospace(24, Weight::Regular).unwrap();
        let heavy = monospace(24, Weight::Heavy).unwrap();
        assert!(
            ["Cascadia Mono SemiBold", "Consolas"].contains(&heavy.face.as_str()),
            "{}",
            heavy.face
        );
        let ink = |letters: &super::Letters| -> u64 {
            "ABCDEFGH0123"
                .chars()
                .filter_map(|c| letters.cell_of(c))
                .flatten()
                .map(|&ink| u64::from(ink))
                .sum()
        };
        let (light, dark) = (ink(&regular), ink(&heavy));
        assert!(dark * 100 > light * 108, "{light} {dark} {}", heavy.face);
    }
}
