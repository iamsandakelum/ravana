//! Swizzle modes of the console GPU (GFX10.3), by the hardware's numbers,
//! which are also what a console texture layout field carries.

use crate::patterns::{self, Table};

/// How a mode orders a block's elements.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    /// Rows, one after another.
    Linear,
    /// The standard order (`S`), the same on every GPU.
    Standard,
    /// The display order (`D`).
    Display,
    /// The render order (`R`).
    Render,
    /// Z-order (`Z`), for depth and stencil.
    Depth,
}

/// What a texture is: its dimension decides which modes it can use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dimension {
    /// A row of texels, or an array of rows.
    D1,
    /// A plane of texels, or an array of planes.
    D2,
    /// A volume.
    D3,
}

/// The pipe configuration of a console GPU, which the XOR modes spread a
/// texture over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Pipes {
    /// Series X: 32 pipes, 8 packers.
    #[default]
    SeriesX,
    /// Series S: 8 pipes, 4 packers.
    SeriesS,
}

impl Pipes {
    /// The row of a pattern table for this configuration.
    const fn row(self) -> usize {
        match self {
            Self::SeriesX => 0,
            Self::SeriesS => 1,
        }
    }
}

/// A swizzle mode, by its hardware number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Swizzle(pub u32);

impl Swizzle {
    /// Linear rows, 256-byte aligned.
    pub const LINEAR: Self = Self(0);
    /// 256-byte blocks, standard order.
    pub const SW_256B_S: Self = Self(1);
    /// 256-byte blocks, display order.
    pub const SW_256B_D: Self = Self(2);
    /// 4 KiB blocks, standard order.
    pub const SW_4KB_S: Self = Self(5);
    /// 4 KiB blocks, display order.
    pub const SW_4KB_D: Self = Self(6);
    /// 64 KiB blocks, standard order.
    pub(crate) const SW_64KB_S: Self = Self(9);
    /// 64 KiB blocks, display order.
    pub const SW_64KB_D: Self = Self(10);
    /// 64 KiB blocks, standard order, XOR by slice.
    pub const SW_64KB_S_T: Self = Self(17);
    /// 64 KiB blocks, display order, XOR by slice.
    pub const SW_64KB_D_T: Self = Self(18);
    /// 4 KiB blocks, standard order, pipe XOR.
    pub const SW_4KB_S_X: Self = Self(21);
    /// 4 KiB blocks, display order, pipe XOR.
    pub const SW_4KB_D_X: Self = Self(22);
    /// 64 KiB blocks, Z-order, pipe XOR.
    pub const SW_64KB_Z_X: Self = Self(24);
    /// 64 KiB blocks, standard order, pipe XOR.
    pub const SW_64KB_S_X: Self = Self(25);
    /// 64 KiB blocks, display order, pipe XOR.
    pub const SW_64KB_D_X: Self = Self(26);
    /// 64 KiB blocks, render order, pipe XOR.
    pub const SW_64KB_R_X: Self = Self(27);

    /// log2 of the block size in bytes, 0 for linear; `None` for a number
    /// the hardware has no mode for.
    pub(crate) const fn block_log2(self) -> Option<u32> {
        match self.0 {
            0 => Some(0),
            1 | 2 => Some(8),
            5 | 6 | 21 | 22 => Some(12),
            9 | 10 | 17 | 18 | 24..=27 => Some(16),
            _ => None,
        }
    }

    /// How the mode orders a block; `None` for a number the hardware has no
    /// mode for.
    pub const fn order(self) -> Option<Order> {
        match self.0 {
            0 => Some(Order::Linear),
            1 | 5 | 9 | 17 | 21 | 25 => Some(Order::Standard),
            2 | 6 | 10 | 18 | 22 | 26 => Some(Order::Display),
            27 => Some(Order::Render),
            24 => Some(Order::Depth),
            _ => None,
        }
    }

    /// Whether addresses depend on the pipe configuration (the `X` and `T`
    /// modes).
    pub const fn xor(self) -> bool {
        matches!(self.0, 17 | 18 | 21 | 22 | 24..=27)
    }

    /// Whether a texture of `dimension` can use the mode.
    pub const fn allowed(self, dimension: Dimension) -> bool {
        match dimension {
            Dimension::D1 => matches!(self.0, 0 | 24 | 27),
            Dimension::D2 => self.block_log2().is_some(),
            Dimension::D3 => matches!(self.0, 0 | 5 | 9 | 17 | 21 | 24..=27),
        }
    }

    /// Whether a volume in this mode stacks depth slices inside its blocks
    /// (the standard and display modes) rather than one slice a block.
    pub const fn thick(self, dimension: Dimension) -> bool {
        matches!(dimension, Dimension::D3)
            && matches!(self.order(), Some(Order::Standard | Order::Display))
    }

    /// The mode's block pattern for elements of `2^element_log2` bytes and
    /// `samples` samples on `pipes`; `None` for linear or a combination the
    /// hardware lacks.
    pub(crate) fn pattern(
        self,
        dimension: Dimension,
        element_log2: u32,
        samples: u32,
        pipes: Pipes,
    ) -> Option<&'static patterns::Pattern> {
        let table = self.table(dimension, samples)?;
        let row = table.get(pipes.row())?;
        let index = *row.get(usize::try_from(element_log2).ok()?)?;
        patterns::PATTERNS.get(usize::from(index))
    }

    /// The pattern table of the mode for `dimension` and `samples`.
    fn table(self, dimension: Dimension, samples: u32) -> Option<&'static Table> {
        if !self.allowed(dimension) {
            return None;
        }
        if dimension == Dimension::D3 {
            if samples != 1 {
                return None;
            }
            return match self.0 {
                24 => Some(&patterns::SW_64K_Z_X_1XAA),
                27 => Some(&patterns::SW_64K_R_X_1XAA),
                26 => Some(&patterns::SW_64K_D3_X),
                5 => Some(&patterns::SW_4K_S3),
                21 => Some(&patterns::SW_4K_S3_X),
                9 => Some(&patterns::SW_64K_S3),
                25 => Some(&patterns::SW_64K_S3_X),
                17 => Some(&patterns::SW_64K_S3_T),
                _ => None,
            };
        }
        match (self.0, samples) {
            (1, 1) => Some(&patterns::SW_256_S),
            (2, 1) => Some(&patterns::SW_256_D),
            (5, 1) => Some(&patterns::SW_4K_S),
            (6, 1) => Some(&patterns::SW_4K_D),
            (21, 1) => Some(&patterns::SW_4K_S_X),
            (22, 1) => Some(&patterns::SW_4K_D_X),
            (9, 1) => Some(&patterns::SW_64K_S),
            (10, 1) => Some(&patterns::SW_64K_D),
            (17, 1) => Some(&patterns::SW_64K_S_T),
            (18, 1) => Some(&patterns::SW_64K_D_T),
            (25, 1) => Some(&patterns::SW_64K_S_X),
            (26, 1) => Some(&patterns::SW_64K_D_X),
            (27, 1) => Some(&patterns::SW_64K_R_X_1XAA),
            (27, 2) => Some(&patterns::SW_64K_R_X_2XAA),
            (27, 4) => Some(&patterns::SW_64K_R_X_4XAA),
            (27, 8) => Some(&patterns::SW_64K_R_X_8XAA),
            (24, 1) => Some(&patterns::SW_64K_Z_X_1XAA),
            (24, 2) => Some(&patterns::SW_64K_Z_X_2XAA),
            (24, 4) => Some(&patterns::SW_64K_Z_X_4XAA),
            (24, 8) => Some(&patterns::SW_64K_Z_X_8XAA),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Dimension, Order, Pipes, Swizzle};

    /// Mode properties follow the hardware's table.
    #[test]
    fn modes() {
        assert_eq!(Swizzle::SW_64KB_R_X.block_log2(), Some(16));
        assert_eq!(Swizzle::SW_4KB_S.block_log2(), Some(12));
        assert_eq!(Swizzle(23).block_log2(), None);
        assert_eq!(Swizzle::SW_64KB_Z_X.order(), Some(Order::Depth));
        assert!(Swizzle::SW_64KB_S_T.xor());
        assert!(!Swizzle::SW_64KB_S.xor());
        assert!(Swizzle::SW_64KB_S.thick(Dimension::D3));
        assert!(!Swizzle::SW_64KB_R_X.thick(Dimension::D3));
        assert!(!Swizzle::SW_4KB_D.allowed(Dimension::D3));
        assert!(!Swizzle::SW_4KB_S.allowed(Dimension::D1));
    }

    /// Every allowed tiled mode has a pattern for every element size, and
    /// the XOR modes differ between the consoles.
    #[test]
    fn patterns_exist() {
        for number in [1, 2, 5, 6, 9, 10, 17, 18, 21, 22, 24, 25, 26, 27] {
            let mode = Swizzle(number);
            for log2 in 0..5 {
                assert!(
                    mode.pattern(Dimension::D2, log2, 1, Pipes::SeriesX)
                        .is_some()
                );
                assert!(
                    mode.pattern(Dimension::D2, log2, 1, Pipes::SeriesS)
                        .is_some()
                );
            }
        }
        let x = Swizzle::SW_64KB_R_X.pattern(Dimension::D2, 2, 1, Pipes::SeriesX);
        let s = Swizzle::SW_64KB_R_X.pattern(Dimension::D2, 2, 1, Pipes::SeriesS);
        assert_ne!(x, s);
        assert!(
            Swizzle::SW_64KB_S
                .pattern(Dimension::D3, 2, 1, Pipes::SeriesX)
                .is_some()
        );
        assert!(
            Swizzle::SW_64KB_S
                .pattern(Dimension::D2, 2, 4, Pipes::SeriesX)
                .is_none()
        );
    }
}
