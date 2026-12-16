//! Point samples moved onto the texel the console reads. A console sampler
//! that filters by point, its levels too, with its truncation bit clear
//! rounds the scaled coordinate on its grid of a texel before it drops the
//! fraction; the host truncates. A coordinate of `n` times the reciprocal
//! of a width that is not a power of two lies a few steps of a float below
//! texel `n`'s edge, which the console reads as `n` and the host as
//! `n - 1`. In every program, each such sample at coordinates of the
//! texture's size moves up by a 512th of a texel of the level the host
//! reads, half the console's grid, so a coordinate that close below an
//! edge reads the texel past it and any other the texel it read before.
//! The sun shadow's minimum and maximum pyramid builds its coarse levels
//! so: read a texel up and to the left, those levels held each block's
//! neighbour's depths, and the tile classifier reading them took 16 by 16
//! tiles of lit ground as shaded and shaded ground as lit.

/// The bit of a sampler's first word that truncates coordinates.
const TRUNCATES: u32 = 1 << 27;

/// The bits of a sampler's third word naming its magnification and
/// minification filters, 0 for points.
const FILTERS: u32 = 0xF << 20;

/// Whether the console sampler of first word `modes` and third word
/// `filters` rounds a point sample: its truncation bit clear, its
/// magnification and minification filters points and its levels' filter
/// none or a point.
pub(crate) const fn rounds(modes: u32, filters: u32) -> bool {
    modes & TRUNCATES == 0 && filters & FILTERS == 0 && (filters >> 26) & 3 <= 1
}

#[cfg(test)]
mod tests {
    use super::rounds;

    /// The pyramid's sampler rounds; one that truncates, one that filters
    /// linearly and one whose levels blend do not.
    #[test]
    fn point_samplers_that_round_are_told() {
        assert!(rounds(0x92, 0x1400_0000));
        assert!(!rounds(0x92 | 1 << 27, 0x1400_0000));
        assert!(!rounds(0x92, 0x1400_0000 | 1 << 20));
        assert!(!rounds(0x92, 0x0800_0000));
    }
}
