//! What the GPU stores per element for each DXGI format, the console's own
//! format numbers included.

/// How a format is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Format {
    /// Bytes per element.
    pub bytes: u32,
    /// Texels per element side: 4 for block compression, else 1.
    pub block: u32,
    /// Whether it has a stencil, kept as a second plane of one byte per
    /// element after the depth plane.
    pub stencil: bool,
}

impl Format {
    /// A format of plain texels.
    const fn texels(bytes: u32) -> Self {
        Self {
            bytes,
            block: 1,
            stencil: false,
        }
    }

    /// A block-compressed format of `bytes` per 4x4 block.
    const fn blocks(bytes: u32) -> Self {
        Self {
            bytes,
            block: 4,
            stencil: false,
        }
    }

    /// A depth format of `bytes` with a stencil plane.
    const fn depth_stencil(bytes: u32) -> Self {
        Self {
            bytes,
            block: 1,
            stencil: true,
        }
    }

    /// log2 of the element size.
    pub const fn bytes_log2(self) -> u32 {
        self.bytes.trailing_zeros()
    }
}

/// The storage of DXGI format `number`; `None` for formats with no tiled
/// layout here: 96-bit, 1-bit, packed 4:2:2 and video formats.
pub const fn format(number: u32) -> Option<Format> {
    Some(match number {
        1..=4 => Format::texels(16),
        9..=18 => Format::texels(8),
        19..=22 | 44..=47 => Format::depth_stencil(4),
        23..=43 | 67 | 87..=93 | 116 | 117 | 189 | 191 => Format::texels(4),
        48..=59 | 85 | 86 | 115 => Format::texels(2),
        118..=120 => Format::depth_stencil(2),
        60..=65 | 190 => Format::texels(1),
        70..=72 | 79..=81 => Format::blocks(8),
        73..=78 | 82..=84 | 94..=99 => Format::blocks(16),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::format;

    /// Common formats have their sizes; depth with stencil has a stencil
    /// plane; block compression stores 4x4 blocks.
    #[test]
    fn formats() {
        assert_eq!(format(28).map(|f| f.bytes), Some(4));
        assert_eq!(format(10).map(|f| f.bytes), Some(8));
        assert_eq!(format(71).map(|f| (f.bytes, f.block)), Some((8, 4)));
        assert_eq!(format(98).map(|f| (f.bytes, f.block)), Some((16, 4)));
        assert_eq!(format(45).map(|f| f.stencil), Some(true));
        assert_eq!(format(40).map(|f| f.stencil), Some(false));
        assert_eq!(format(6), None);
        assert_eq!(format(28).map(super::Format::bytes_log2), Some(2));
    }
}
