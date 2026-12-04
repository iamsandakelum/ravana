//! Where Ravana's logo goes: inside the part of the buffer the game's frame
//! covers, never on the black bars beside it, at whole pixels, centred
//! across and a little above the middle, clear of the prompts along the
//! bottom.

use windows::Win32::Graphics::Direct3D12::D3D12_VIEWPORT;

/// How far down the image the logo's middle sits, in hundredths.
const MIDDLE: u32 = 47;

/// The narrowest logo drawn, in pixels.
const NARROWEST: u32 = 16;

/// A rectangle of whole pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Rect {
    /// Its left edge.
    pub(super) x: u32,
    /// Its top edge.
    pub(super) y: u32,
    /// Its width.
    pub(super) width: u32,
    /// Its height.
    pub(super) height: u32,
}

impl Rect {
    /// Its right edge, past its last column.
    pub(super) const fn right(self) -> u32 {
        self.x + self.width
    }

    /// Its bottom edge, past its last row.
    pub(super) const fn bottom(self) -> u32 {
        self.y + self.height
    }
}

/// The pixels of a buffer the frame drawn through `viewport` covers: those
/// whose centres lie inside it, a centre on its left or top edge counted as
/// the card counts it.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "edges are clamped to zero and window sizes are far below 2^24"
)]
pub(super) fn image(viewport: &D3D12_VIEWPORT) -> Rect {
    let edge = |value: f32| (value - 0.5).ceil().max(0.0) as u32;
    let (left, top) = (edge(viewport.TopLeftX), edge(viewport.TopLeftY));
    let right = edge(viewport.TopLeftX + viewport.Width);
    let bottom = edge(viewport.TopLeftY + viewport.Height);
    Rect {
        x: left,
        y: top,
        width: right.saturating_sub(left),
        height: bottom.saturating_sub(top),
    }
}

/// Where a logo `art` pixels wide and high goes in `image`: two fifths as
/// wide as the image, or as a 16:9 image of its height where it is wider,
/// rounded; as high as keeps the logo's shape, rounded up; centred across,
/// its middle 47% of the way down. `None` where the image is too small.
pub(super) fn logo(image: Rect, art: (u32, u32)) -> Option<Rect> {
    let span = u64::from(image.width).min(u64::from(image.height) * 16 / 9);
    let width = u32::try_from((span * 2 + 2) / 5).ok()?;
    let height =
        u32::try_from((u64::from(art.1) * u64::from(width)).div_ceil(u64::from(art.0.max(1))))
            .ok()?;
    let middle = u32::try_from(u64::from(image.height) * u64::from(MIDDLE) / 100).ok()?;
    let spot = Rect {
        x: image.x + (image.width - width) / 2,
        y: (image.y + middle).checked_sub(height / 2)?,
        width,
        height,
    };
    let inside = spot.y >= image.y && spot.bottom() <= image.bottom();
    (width >= NARROWEST && height > 0 && inside).then_some(spot)
}

#[cfg(test)]
mod tests {
    use super::{Rect, image, logo};
    use windows::Win32::Graphics::Direct3D12::D3D12_VIEWPORT;

    /// The viewport a picture of `width` by `height` is drawn through when
    /// fitted into a buffer of `buffer`, the whole buffer its area.
    #[expect(
        clippy::cast_precision_loss,
        reason = "buffer sizes are far below 2^24"
    )]
    fn fitted(width: f32, height: f32, buffer: (u32, u32), _area: [f32; 4]) -> D3D12_VIEWPORT {
        let (across, down) = (buffer.0 as f32, buffer.1 as f32);
        let scale = (across / width.max(1.0)).min(down / height.max(1.0));
        let (shown_width, shown_height) = (width * scale, height * scale);
        D3D12_VIEWPORT {
            TopLeftX: (across - shown_width) / 2.0,
            TopLeftY: (down - shown_height) / 2.0,
            Width: shown_width,
            Height: shown_height,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        }
    }

    /// The logo's size in the PNG.
    const ART: (u32, u32) = (2643, 1269);

    /// The image and the logo for a frame of `frame` shown in a buffer of
    /// `buffer`.
    fn placed(frame: (u32, u32), buffer: (u32, u32)) -> (Rect, Rect) {
        let (width, height) = (
            f32::from(u16::try_from(frame.0).unwrap()),
            f32::from(u16::try_from(frame.1).unwrap()),
        );
        let shown = image(&fitted(width, height, buffer, [0.0, 0.0, 1.0, 1.0]));
        (shown, logo(shown, ART).unwrap())
    }

    /// The panel, the office monitor and a 4K screen, for a 4K frame and a
    /// 1440p one, and the window test runs show: always two fifths of the
    /// image, on its pixels only.
    #[test]
    fn places_the_logo_for_each_screen() {
        let rect = |x, y, width, height| Rect {
            x,
            y,
            width,
            height,
        };
        for (frame, buffer, shown, spot) in [
            (
                (3840, 2160),
                (2560, 1600),
                rect(0, 80, 2560, 1440),
                rect(768, 510, 1024, 492),
            ),
            (
                (3840, 2160),
                (3440, 1440),
                rect(440, 0, 2560, 1440),
                rect(1208, 430, 1024, 492),
            ),
            (
                (3840, 2160),
                (3840, 2160),
                rect(0, 0, 3840, 2160),
                rect(1152, 646, 1536, 738),
            ),
            (
                (2560, 1440),
                (2560, 1600),
                rect(0, 80, 2560, 1440),
                rect(768, 510, 1024, 492),
            ),
            (
                (2560, 1440),
                (3440, 1440),
                rect(440, 0, 2560, 1440),
                rect(1208, 430, 1024, 492),
            ),
            (
                (2560, 1440),
                (3840, 2160),
                rect(0, 0, 3840, 2160),
                rect(1152, 646, 1536, 738),
            ),
            (
                (3840, 2160),
                (2538, 1427),
                rect(1, 0, 2536, 1427),
                rect(762, 427, 1014, 487),
            ),
        ] {
            assert_eq!(
                placed(frame, buffer),
                (shown, spot),
                "{frame:?} in {buffer:?}"
            );
        }
    }

    /// At every window size from 800 by 600 to 4000 by 2400 the logo is two
    /// fifths of the image, inside it, centred to a pixel, shaped as drawn
    /// and clear of the prompts' band.
    #[test]
    fn places_the_logo_at_any_size() {
        for frame in [(3840, 2160), (2560, 1440)] {
            for width in (800..=4000).step_by(37) {
                for height in (600..=2400).step_by(29) {
                    let (shown, spot) = placed(frame, (width, height));
                    let share = f64::from(spot.width) / f64::from(shown.width);
                    assert!(
                        (0.35..=0.45).contains(&share),
                        "{share} at {width}x{height}"
                    );
                    assert!(spot.x >= shown.x && spot.right() <= shown.right());
                    assert!(spot.y >= shown.y && spot.bottom() <= shown.bottom());
                    let left = spot.x - shown.x;
                    let right = shown.right() - spot.right();
                    assert!(left.abs_diff(right) <= 1);
                    assert!(spot.bottom() <= shown.y + shown.height * 93 / 100);
                    assert_eq!(spot.height, (1269 * spot.width).div_ceil(2643));
                }
            }
        }
    }
}
