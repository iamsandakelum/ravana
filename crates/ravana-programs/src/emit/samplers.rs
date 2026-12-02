//! Immediate samplers: the four words of a sampler a console program
//! writes into its own code, as the static sampler the PC's root signature
//! declares at the slot's register. The words follow the GPU's public
//! `SQ_IMG_SAMP_WORD0..3` layout; the fields given are D3D12's values.

/// The D3D12 address mode of each console clamp mode: wrap, mirror,
/// clamp, mirror once, clamp for a half-texel border, mirror once, border
/// and mirror once.
const ADDRESS: [u32; 8] = [1, 2, 3, 5, 3, 5, 4, 5];

/// The D3D12 reduction of each console filter mode: filtering, minimum,
/// maximum, and filtering for the mode with no meaning.
const REDUCTION: [u32; 4] = [0, 2, 3, 0];

/// Where a D3D12 filter holds its reduction.
const REDUCTION_SHIFT: u32 = 7;

/// A D3D12 filter's reduction bits.
const REDUCTION_BITS: u32 = 3 << REDUCTION_SHIFT;

/// The D3D12 reduction that compares, in place.
const COMPARISON: u32 = 1 << REDUCTION_SHIFT;

/// The D3D12 filter that is anisotropic with a point mip filter.
const ANISOTROPIC_POINT_MIP: u32 = 0x54;

/// The console mip filter that reads one level.
const MIP_NONE: u32 = 0;

/// The console mip filter that blends two levels.
const MIP_LINEAR: u32 = 2;

/// A static sampler, by the fields D3D12 gives it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StaticSampler {
    /// The filter.
    pub filter: u32,
    /// The address modes across, down and in depth.
    pub address: [u32; 3],
    /// What is added to the level of detail.
    pub mip_lod_bias: f32,
    /// The anisotropy at most, a power of two up to 16.
    pub max_anisotropy: u32,
    /// The comparison function, from 1 never to 8 always.
    pub comparison: u32,
    /// The border colour: transparent black, opaque black or opaque white.
    pub border: u32,
    /// The finest level of detail read.
    pub min_lod: f32,
    /// The coarsest level of detail read.
    pub max_lod: f32,
}

impl StaticSampler {
    /// The static sampler of the console sampler `words`, for comparing
    /// samples when `comparison`. The console names a comparison in every
    /// sampler, less-equal when unused, so the sampling instruction says
    /// whether it compares: its filter then compares instead of reducing.
    pub fn decode(words: [u32; 4], comparison: bool) -> Self {
        let [modes, levels, filters, colour] = words;
        let magnify = field(filters, 20, 2);
        let minify = field(filters, 22, 2);
        let mip = field(filters, 26, 2);
        let blend = u32::from(mip == MIP_LINEAR);
        let shape = if (magnify | minify) & 2 != 0 {
            ANISOTROPIC_POINT_MIP | blend
        } else {
            (minify & 1) << 4 | (magnify & 1) << 2 | blend
        };
        let reduction = if comparison {
            COMPARISON
        } else {
            REDUCTION[field(modes, 29, 2) as usize] << REDUCTION_SHIFT
        };
        let (min_lod, max_lod) = if mip == MIP_NONE {
            (0.0, 0.0)
        } else {
            (lod(field(levels, 0, 12)), lod(field(levels, 12, 12)))
        };
        Self {
            filter: shape | reduction,
            address: [0, 3, 6].map(|low| ADDRESS[field(modes, low, 3) as usize]),
            mip_lod_bias: bias(field(filters, 0, 14)),
            max_anisotropy: 1 << field(modes, 9, 3).min(4),
            comparison: field(modes, 12, 3) + 1,
            border: field(colour, 30, 2) % 3,
            min_lod,
            max_lod,
        }
    }

    /// The sampler as a host takes it: one that cannot filter
    /// anisotropically with a point mip filter, as
    /// `D3D12_OPTIONS19.AnisoFilterWithPointMipSupported` tells, blends
    /// two levels instead, its reduction and levels of detail kept.
    #[must_use]
    pub const fn for_host(mut self, anisotropic_point_mip: bool) -> Self {
        if !anisotropic_point_mip && self.filter & !REDUCTION_BITS == ANISOTROPIC_POINT_MIP {
            self.filter |= 1;
        }
        self
    }
}

/// The `width` bits of `word` from bit `low`.
const fn field(word: u32, low: u32, width: u32) -> u32 {
    (word >> low) & ((1 << width) - 1)
}

/// A level of detail held as unsigned 4.8 fixed point.
fn lod(bits: u32) -> f32 {
    u16::try_from(bits).map_or(0.0, f32::from) / 256.0
}

/// A level-of-detail bias held as signed 5.8 fixed point in 14 bits.
fn bias(bits: u32) -> f32 {
    i16::try_from((bits << 18).cast_signed() >> 18).map_or(0.0, f32::from) / 256.0
}

#[cfg(test)]
mod tests {
    use super::StaticSampler;

    /// The console sampler words with filter fields `magnify`, `minify`,
    /// `mip` and the filter mode `mode` set, the rest zero.
    fn filtered(magnify: u32, minify: u32, mip: u32, mode: u32) -> [u32; 4] {
        [mode << 29, 0, magnify << 20 | minify << 22 | mip << 26, 0]
    }

    /// The filter of the console sampler `words`, plain.
    fn filter(words: [u32; 4]) -> u32 {
        StaticSampler::decode(words, false).filter
    }

    /// Samplers as the console's compiler writes them decode to their
    /// D3D12 fields.
    #[test]
    fn decodes_compiled_samplers() {
        let first = StaticSampler::decode([0x3088, 0x0054_0100, 0x1400_0080, 0x8000_0000], false);
        let expected = StaticSampler {
            filter: 0,
            address: [1, 2, 3],
            mip_lod_bias: 0.5,
            max_anisotropy: 1,
            comparison: 4,
            border: 2,
            min_lod: 1.0,
            max_lod: 5.25,
        };
        assert_eq!(first, expected);
        let second = StaticSampler::decode([0x369E, 0x00FF_F000, 0x18F0_3E00, 0x8000_0000], false);
        assert_eq!(
            (second.filter, second.address, second.max_anisotropy),
            (0x55, [4, 5, 3], 8)
        );
        assert_eq!(
            (second.mip_lod_bias, second.max_lod),
            (-2.0, 4095.0 / 256.0)
        );
        let third = StaticSampler::decode([0x3006, 0, 0x1450_0000, 0x4000_0000], false);
        assert_eq!(
            (third.filter, third.address, third.border),
            (0x14, [4, 1, 1], 1)
        );
        let fourth = StaticSampler::decode([0x2000_3003, 0, 0x1850_0000, 0], false);
        assert_eq!((fourth.filter, fourth.address[0]), (0x115, 5));
        let fifth = StaticSampler::decode([0x3002, 0, 0x1810_0000, 0], false);
        assert_eq!((fifth.filter, fifth.max_lod), (0x05, 0.0));
        let sixth = StaticSampler::decode([0x4000_3800, 0, 0x18F0_0F00, 0], false);
        assert_eq!(
            (sixth.filter, sixth.max_anisotropy, sixth.mip_lod_bias),
            (0x1D5, 16, 15.0)
        );
    }

    /// An anisotropic filter keeps its reduction and blends levels only
    /// with a linear mip filter; one anisotropic side is enough.
    #[test]
    fn filters_anisotropically() {
        for (mode, plain) in [(0, 0x54), (1, 0x154), (2, 0x1D4)] {
            for mip in [0, 1] {
                assert_eq!(filter(filtered(3, 3, mip, mode)), plain);
            }
            assert_eq!(filter(filtered(3, 3, 2, mode)), plain | 1);
        }
        assert_eq!(filter(filtered(2, 1, 1, 0)), 0x54);
        assert_eq!(filter(filtered(1, 2, 2, 0)), 0x55);
    }

    /// Point and linear filters take their D3D12 bits, and a filter mode
    /// with no meaning filters.
    #[test]
    fn filters_plainly() {
        let cases = [
            (filtered(0, 0, 0, 0), 0x00),
            (filtered(1, 0, 0, 0), 0x04),
            (filtered(0, 1, 0, 0), 0x10),
            (filtered(1, 1, 2, 0), 0x15),
            (filtered(0, 0, 3, 0), 0x00),
            (filtered(1, 1, 1, 3), 0x14),
        ];
        for (words, expected) in cases {
            assert_eq!(filter(words), expected, "{words:x?}");
        }
    }

    /// Every console clamp mode has its address mode, the anisotropy stops
    /// at 16, a custom border colour is transparent black, and no mip
    /// filter reads level 0 only.
    #[test]
    fn decodes_fields() {
        let addresses: Vec<u32> = (0..8)
            .map(|mode| StaticSampler::decode([mode | mode << 3 | mode << 6, 0, 0, 0], false))
            .inspect(|sampler| assert_eq!(sampler.address[0], sampler.address[2]))
            .map(|sampler| sampler.address[1])
            .collect();
        assert_eq!(addresses, [1, 2, 3, 5, 3, 5, 4, 5]);
        let anisotropy: Vec<u32> = (0..8)
            .map(|ratio| StaticSampler::decode([ratio << 9, 0, 0, 0], false).max_anisotropy)
            .collect();
        assert_eq!(anisotropy, [1, 2, 4, 8, 16, 16, 16, 16]);
        let borders: Vec<u32> = (0..4)
            .map(|colour| StaticSampler::decode([0, 0, 0, colour << 30], false).border)
            .collect();
        assert_eq!(borders, [0, 1, 2, 0]);
        let comparisons: Vec<u32> = (0..8)
            .map(|function| StaticSampler::decode([function << 12, 0, 0, 0], false).comparison)
            .collect();
        assert_eq!(comparisons, [1, 2, 3, 4, 5, 6, 7, 8]);
        let levels = |mip: u32| {
            let sampler = StaticSampler::decode([0, 0x0054_0100, mip << 26, 0], false);
            (sampler.min_lod, sampler.max_lod)
        };
        assert_eq!(levels(0), (0.0, 0.0));
        assert_eq!(levels(1), (1.0, 5.25));
        let bias = |bits: u32| StaticSampler::decode([0, 0, bits, 0], false).mip_lod_bias;
        assert_eq!(
            [bias(0x1FFF), bias(0x2000), bias(0x3FFF)],
            [8191.0 / 256.0, -32.0, -1.0 / 256.0]
        );
    }

    /// A sampler a comparison instruction uses compares in place of its
    /// reduction, and is otherwise the plain one.
    #[test]
    fn compares_for_comparison_instructions() {
        let words = [0x3088, 0x0054_0100, 0x1400_0080, 0x8000_0000];
        let plain = StaticSampler::decode(words, false);
        let compared = StaticSampler::decode(words, true);
        assert_eq!(compared.filter, plain.filter | 0x80);
        assert_eq!(
            StaticSampler {
                filter: 0,
                ..compared
            },
            plain
        );
        for mode in [1, 2] {
            assert_eq!(
                StaticSampler::decode(filtered(1, 1, 2, mode), true).filter,
                0x95
            );
        }
    }

    /// A host without anisotropic filtering at a point mip filter blends
    /// two levels instead, keeping the reduction and levels of detail; a
    /// host with it, and every other filter, keep the sampler.
    #[test]
    fn falls_back_on_hosts_without_point_mips() {
        for (mode, comparison, plain) in [
            (0, false, 0x54),
            (0, true, 0xD4),
            (1, false, 0x154),
            (2, false, 0x1D4),
        ] {
            for mip in [0, 1] {
                let sampler = StaticSampler::decode(filtered(3, 3, mip, mode), comparison);
                assert_eq!(sampler.filter, plain);
                assert_eq!(sampler.for_host(true), sampler);
                let fallen = sampler.for_host(false);
                assert_eq!(
                    StaticSampler {
                        filter: plain,
                        ..fallen
                    },
                    sampler
                );
                assert_eq!(fallen.filter, plain | 1);
            }
        }
        for (mip, levels) in [(0, (0.0, 0.0)), (1, (1.0, 5.25))] {
            let sampler = StaticSampler::decode([0, 0x0054_0100, 3 << 20 | mip << 26, 0], false);
            let fallen = sampler.for_host(false);
            assert_eq!(
                (fallen.filter, fallen.min_lod, fallen.max_lod),
                (0x55, levels.0, levels.1)
            );
        }
        for magnify in 0..2 {
            for minify in 0..2 {
                for mip in 0..4 {
                    for mode in 0..4 {
                        let sampler =
                            StaticSampler::decode(filtered(magnify, minify, mip, mode), false);
                        assert_eq!(sampler.for_host(false), sampler);
                    }
                }
            }
        }
    }
}
