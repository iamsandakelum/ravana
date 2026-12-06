//! Letters drawn by Windows for Ravana's own panels: a monospace system
//! face, Cascadia Mono where Windows has it and Consolas otherwise, in its
//! regular weight or a heavier cut, drawn by GDI with grey smoothing at a
//! cell height in pixels, one cell of coverage for each printable ASCII
//! character and a few marks every Windows face has. Nothing is shipped:
//! the letters are the system's own, drawn once when a panel needs them.

use windows::Win32::Foundation::{COLORREF, SIZE};
use windows::Win32::Graphics::Gdi::{
    ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CLIP_DEFAULT_PRECIS,
    CreateCompatibleDC, CreateDIBSection, CreateFontW, DEFAULT_CHARSET, DIB_RGB_COLORS, DeleteDC,
    DeleteObject, FF_MODERN, FIXED_PITCH, FW_BOLD, FW_NORMAL, GdiFlush, GetTextExtentPoint32W,
    GetTextFaceW, GetTextMetricsW, HBITMAP, HDC, HFONT, HGDIOBJ, OPAQUE, OUT_TT_PRECIS,
    SelectObject, SetBkColor, SetBkMode, SetTextColor, TEXTMETRICW, TextOutW,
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

/// Where `c` is among the characters drawn; none for one not drawn.
fn index_of(c: char) -> Option<usize> {
    let ascii = u32::from(c)
        .checked_sub(u32::from(FIRST))
        .and_then(|code| usize::try_from(code).ok())
        .filter(|&code| code < ASCII);
    ascii.or_else(|| {
        MARKS
            .iter()
            .position(|&mark| mark == c)
            .map(|place| ASCII + place)
    })
}

/// The characters drawn, in order, as UTF-16 units.
fn drawn() -> impl Iterator<Item = u16> {
    let end = u16::from(FIRST) + u16::try_from(ASCII).unwrap_or(0);
    (u16::from(FIRST)..end).chain(MARKS.iter().filter_map(|&mark| {
        let mut unit = [0_u16; 2];
        let encoded = mark.encode_utf16(&mut unit);
        (encoded.len() == 1).then_some(unit[0])
    }))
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

    /// Chooses the face `name` at a cell `height` pixels high and `weight`,
    /// letting the last go: the face Windows chose, and whether it is the
    /// one asked; none when GDI makes no font.
    fn face(&mut self, name: &str, height: u32, weight: u32) -> Option<(String, bool)> {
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
                u32::from(FIXED_PITCH.0 | FF_MODERN.0),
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

    /// Draws every character white on black into a new top-down sheet of
    /// `cell`s, sixteen across, and reads each cell's coverage back.
    fn draw(&mut self, cell: (u32, u32)) -> Option<Vec<u8>> {
        let rows = u32::try_from(COUNT).ok()?.div_ceil(ACROSS);
        let (width, height) = (cell.0 * ACROSS, cell.1 * rows);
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
        for (index, unit) in (0_u32..).zip(drawn()) {
            let x = i32::try_from((index % ACROSS) * cell.0).ok()?;
            let y = i32::try_from((index / ACROSS) * cell.1).ok()?;
            let _ = unsafe { TextOutW(self.context, x, y, &[unit]) };
        }
        let _ = unsafe { GdiFlush() };
        let pixels = usize::try_from(width * height).ok()?;
        let sheet = unsafe { std::slice::from_raw_parts(bits.cast::<[u8; 4]>(), pixels) };
        let stride = usize::try_from(width).ok()?;
        let (cell_width, cell_height) =
            (usize::try_from(cell.0).ok()?, usize::try_from(cell.1).ok()?);
        let across = usize::try_from(ACROSS).ok()?;
        let mut coverage = Vec::with_capacity(COUNT * cell_width * cell_height);
        for index in 0..COUNT {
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
        let (chosen, matched) = sheet.face(name, height, asked)?;
        face = chosen;
        if matched {
            break;
        }
    }
    let (width, cell_height, baseline) = sheet.metrics()?;
    let coverage = sheet.draw((width, cell_height))?;
    Some(Letters {
        face,
        cell: (width, cell_height),
        baseline,
        coverage,
    })
}

#[cfg(test)]
mod tests {
    use super::{COUNT, MARKS, Weight, monospace};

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
