//! Letter outlines from a font Windows ships: Segoe UI in bold, a
//! TrueType face whose outlines are quadratic curves already, as the
//! movie writes them; Arial in bold when it is missing. Outlines are read
//! unhinted at a large size and kept in ems, y up.

use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateFontW, DEFAULT_CHARSET, DeleteDC, DeleteObject, FIXED,
    FONT_CLIP_PRECISION, FONT_QUALITY, FW_BOLD, GET_GLYPH_OUTLINE_FORMAT,
    GGI_MARK_NONEXISTING_GLYPHS, GGO_NATIVE, GGO_UNHINTED, GLYPHMETRICS, GetGlyphIndicesW,
    GetGlyphOutlineW, HDC, HFONT, HGDIOBJ, MAT2, OUT_TT_ONLY_PRECIS, SelectObject, TT_PRIM_LINE,
    TT_PRIM_QSPLINE,
};
use windows::core::PCWSTR;

use crate::layout::{Glyph, Glyphs};
use crate::outline::{At, Edge, Outline};

/// The faces tried, in order.
const FACES: [&str; 2] = ["Segoe UI", "Arial"];

/// The size outlines are read at, in pixels to the em.
const EM: i32 = 2048;

/// The largest outline read.
const MOST_BYTES: u32 = 1 << 20;

/// The glyph index GDI gives a character the face lacks.
const MISSING: u16 = 0xFFFF;

/// What `GetGlyphOutlineW` returns on failure.
const FAILED: u32 = u32::MAX;

/// A bold face selected into a memory device context.
pub(crate) struct Font {
    /// The device context.
    dc: HDC,
    /// The face.
    font: HFONT,
}

impl Font {
    /// The first of [`FACES`] Windows has.
    #[must_use]
    pub(crate) fn open() -> Option<Self> {
        FACES.iter().find_map(|face| Self::open_face(face))
    }

    /// The face `name` in bold, when Windows has it under that name.
    fn open_face(name: &str) -> Option<Self> {
        let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
        let dc = unsafe { CreateCompatibleDC(None) };
        if dc.is_invalid() {
            return None;
        }
        let font = unsafe {
            CreateFontW(
                -EM,
                0,
                0,
                0,
                i32::try_from(FW_BOLD.0).unwrap_or(700),
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_TT_ONLY_PRECIS,
                FONT_CLIP_PRECISION(0),
                FONT_QUALITY(0),
                0,
                PCWSTR(wide.as_ptr()),
            )
        };
        if font.is_invalid() {
            let _ = unsafe { DeleteDC(dc) };
            return None;
        }
        let _ = unsafe { SelectObject(dc, HGDIOBJ(font.0)) };
        let opened = Self { dc, font };
        opened.has_face(name).then_some(opened)
    }

    /// Whether the face selected is `name`, not a stand-in GDI chose.
    fn has_face(&self, name: &str) -> bool {
        let mut buffer = [0u16; 64];
        let length =
            unsafe { windows::Win32::Graphics::Gdi::GetTextFaceW(self.dc, Some(&mut buffer)) };
        let length = usize::try_from(length).unwrap_or(0).min(buffer.len());
        let found = String::from_utf16_lossy(buffer.get(..length).unwrap_or_default());
        found.trim_end_matches('\0').eq_ignore_ascii_case(name)
    }
}

impl Drop for Font {
    fn drop(&mut self) {
        let _ = unsafe { DeleteDC(self.dc) };
        let _ = unsafe { DeleteObject(HGDIOBJ(self.font.0)) };
    }
}

impl Glyphs for Font {
    fn glyph(&self, character: char) -> Option<Glyph> {
        let mut units = [0u16; 2];
        let [unit] = *character.encode_utf16(&mut units) else {
            return None;
        };
        let mut index = MISSING;
        let text = [unit, 0];
        let _ = unsafe {
            GetGlyphIndicesW(
                self.dc,
                PCWSTR(text.as_ptr()),
                1,
                &raw mut index,
                GGI_MARK_NONEXISTING_GLYPHS,
            )
        };
        if index == MISSING {
            return None;
        }
        let one = FIXED { fract: 0, value: 1 };
        let zero = FIXED { fract: 0, value: 0 };
        let identity = MAT2 {
            eM11: one,
            eM12: zero,
            eM21: zero,
            eM22: one,
        };
        let format = GET_GLYPH_OUTLINE_FORMAT(GGO_NATIVE.0 | GGO_UNHINTED.0);
        let mut metrics = GLYPHMETRICS::default();
        let size = unsafe {
            GetGlyphOutlineW(
                self.dc,
                u32::from(unit),
                format,
                &raw mut metrics,
                0,
                None,
                &raw const identity,
            )
        };
        if size == FAILED || size > MOST_BYTES {
            return None;
        }
        let mut bytes = vec![0u8; usize::try_from(size).ok()?];
        let written = unsafe {
            GetGlyphOutlineW(
                self.dc,
                u32::from(unit),
                format,
                &raw mut metrics,
                size,
                Some(bytes.as_mut_ptr().cast()),
                &raw const identity,
            )
        };
        if written != size {
            return None;
        }
        Some(Glyph {
            outlines: outlines(&bytes)?,
            advance: f64::from(metrics.gmCellIncX) / f64::from(EM),
        })
    }
}

/// The outlines of a native glyph outline: polygon headers (a size, a
/// type and a start) each followed by curve records (a kind, a count and
/// that many points), every point two 16.16 fixed-point pixels; in ems,
/// y up.
fn outlines(bytes: &[u8]) -> Option<Vec<Outline>> {
    let word = |at: usize| Some(u16::from_le_bytes(*bytes.get(at..)?.first_chunk()?));
    let long = |at: usize| Some(u32::from_le_bytes(*bytes.get(at..)?.first_chunk()?));
    let point = |at: usize| -> Option<At> {
        let fixed = |at: usize| Some(f64::from(long(at)?.cast_signed()) / 65_536.0 / f64::from(EM));
        Some([fixed(at)?, fixed(at + 4)?])
    };
    let mut found = Vec::new();
    let mut at = 0usize;
    while at < bytes.len() {
        let size = usize::try_from(long(at)?).ok()?;
        let end = at
            .checked_add(size)
            .filter(|&end| size >= 16 && end <= bytes.len())?;
        let start = point(at + 8)?;
        let mut edges: Vec<Edge> = Vec::new();
        let mut record = at + 16;
        while record < end {
            let kind = u32::from(word(record)?);
            let count = usize::from(word(record + 2)?);
            let next = record + 4 + count * 8;
            if next > end {
                return None;
            }
            let points = (0..count)
                .map(|number| point(record + 4 + number * 8))
                .collect::<Option<Vec<At>>>()?;
            match kind {
                TT_PRIM_LINE => edges.extend(points.iter().map(|&to| Edge::Line(to))),
                TT_PRIM_QSPLINE => {
                    for (number, pair) in points.windows(2).enumerate() {
                        let (control, after) = (pair[0], pair[1]);
                        let to = if number + 2 == points.len() {
                            after
                        } else {
                            [
                                f64::midpoint(control[0], after[0]),
                                f64::midpoint(control[1], after[1]),
                            ]
                        };
                        edges.push(Edge::Quad(control, to));
                    }
                }
                _ => return None,
            }
            record = next;
        }
        if edges.last().map(|edge| edge.end()) != Some(start) {
            edges.push(Edge::Line(start));
        }
        found.push(Outline { start, edges });
        at = end;
    }
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::Font;
    use crate::layout::Glyphs;

    /// The face Windows ships outlines letters, digits and signs with
    /// closed contours and a sensible advance; a character it lacks has no
    /// glyph.
    #[test]
    fn outlines_the_legend_characters() {
        let Some(font) = Font::open() else {
            return;
        };
        for character in "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789`-=[]\\;',./*+".chars() {
            let glyph = font
                .glyph(character)
                .unwrap_or_else(|| panic!("{character}"));
            assert!(!glyph.outlines.is_empty(), "{character}");
            assert!(glyph.advance > 0.1 && glyph.advance < 1.5, "{character}");
            for outline in &glyph.outlines {
                assert_eq!(
                    outline.edges.last().map(|edge| edge.end()),
                    Some(outline.start)
                );
            }
        }
        assert!(font.glyph('\u{E000}').is_none());
        let o = font.glyph('O').unwrap();
        assert_eq!(o.outlines.len(), 2);
    }
}
