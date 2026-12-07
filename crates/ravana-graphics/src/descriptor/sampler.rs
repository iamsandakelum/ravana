//! Samplers: the console describes one in 27 words, the PC in 13. Of the
//! console's words, 1 and 2 are the magnification and minification
//! filters (point 0, bilinear 1, anisotropic point 2, anisotropic
//! bilinear 3), 3 the mip filter (none 0, point 1, linear 2), 5 the
//! reduction (plain 0, minimum 1, maximum 2), 6 to 8 the address modes,
//! 9 and 10 the least and most level of detail, 12 the bias, 13 the
//! anisotropy, 16 the comparison and 17 to 20 the border colour; the rest
//! tune the console's hardware and are not read. The game's samplers carry
//! their bias, or the one its upscaler sets for them all, in word 12 and
//! leave word 11 zero. Its sampler builder writes bilinear for a filter
//! the record marks linear, anisotropic bilinear for a record marked
//! anisotropic, and anisotropic point for every other, with the record's
//! anisotropy, one for those: anisotropic point of one sample reads one
//! texel, as point does, and is made a point filter, where the PC's
//! anisotropic filter would blend texels the game reads apart.

/// The PC's anisotropic filter.
const ANISOTROPIC: u32 = 0x55;

/// The PC's clamp address mode.
const CLAMP: u32 = 3;

/// The PC's comparison that never passes.
const NEVER: u32 = 1;

/// The least bias.
const LEAST_BIAS: f32 = -16.0;

/// The most bias.
const MOST_BIAS: f32 = 15.99;

/// The console's word that holds the bias.
const BIAS: usize = 12;

/// The PC reduction of a plain filter.
const PLAIN: u32 = 0;

/// The PC reduction of a comparison filter.
const COMPARISON: u32 = 1;

/// The PC reduction to the minimum.
const MINIMUM: u32 = 2;

/// The PC reduction to the maximum.
const MAXIMUM: u32 = 3;

/// Whether a console filter word is bilinear, anisotropic or not.
const fn linear(filter: u32) -> bool {
    matches!(filter, 1 | 3)
}

/// Whether a console filter word takes more than one sample with
/// `anisotropy` the most: anisotropic bilinear always, anisotropic point
/// only past one sample, where with one it reads a single texel.
const fn spreads(filter: u32, anisotropy: u32) -> bool {
    filter == 3 || (filter == 2 && anisotropy > 1)
}

/// A level of detail as the PC takes it: NaN 0, infinities the largest
/// float of their sign.
fn level(value: f32) -> f32 {
    if value.is_nan() {
        0.0
    } else {
        value.clamp(f32::MIN, f32::MAX)
    }
}

/// The PC description of the sampler the console's `words` describe:
/// filter, three address modes, bias, anisotropy, comparison, border
/// colour, least and most level of detail.
pub fn pc_sampler(words: &[u32; 27]) -> [u32; 13] {
    let float = |index: usize| f32::from_bits(words[index]);
    let (magnification, minification, mip) = (words[1], words[2], words[3]);
    let anisotropic = spreads(magnification, words[13]) || spreads(minification, words[13]);
    let mut filter = if anisotropic {
        ANISOTROPIC
    } else {
        u32::from(linear(minification)) << 4
            | u32::from(linear(magnification)) << 2
            | u32::from(mip == 2)
    };
    let compares = (2..=7).contains(&words[16]);
    let reduction = match words[5] {
        1 => MINIMUM,
        2 => MAXIMUM,
        _ if compares => COMPARISON,
        _ => PLAIN,
    };
    filter |= reduction << 7;
    let address = |index: usize| {
        if (1..=5).contains(&words[index]) {
            words[index]
        } else {
            CLAMP
        }
    };
    let bias = if float(BIAS).is_nan() {
        0.0
    } else {
        float(BIAS).clamp(LEAST_BIAS, MOST_BIAS)
    };
    let anisotropy = if anisotropic {
        words[13].clamp(1, 16)
    } else {
        1
    };
    let comparison = if reduction == COMPARISON {
        words[16]
    } else {
        NEVER
    };
    let least = level(float(9));
    let most = if mip == 0 || float(10).is_nan() {
        least
    } else {
        level(float(10)).max(least)
    };
    [
        filter,
        address(6),
        address(7),
        address(8),
        bias.to_bits(),
        anisotropy,
        comparison,
        words[17],
        words[18],
        words[19],
        words[20],
        least.to_bits(),
        most.to_bits(),
    ]
}
