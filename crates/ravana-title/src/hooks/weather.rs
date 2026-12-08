//! The game's weather manager: its weather types, the type it holds every
//! frame while one is forced, the levels of rain, wetness, puddles and dust
//! it keeps, and the overrides the game's scripts set, which a test tool
//! of Ravana's writes so that a scene has the same weather every run.

/// The weather manager's globals, as offsets from the image's base, and
/// the code checked before any is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Weather {
    /// The number of weather types, four bytes.
    pub type_count: usize,
    /// The types' address, eight bytes: [`TYPE_BYTES`] a type, its name's
    /// hash first and its data's address at [`TYPE_DATA`].
    pub types: usize,
    /// The number of name aliases, four bytes.
    pub alias_count: usize,
    /// The aliases' address, eight bytes: pairs of hashes, a name's and the
    /// one the type lookup goes on with, every pair looked at in order.
    pub aliases: usize,
    /// The previous type, four bytes, followed by the next type, four
    /// bytes, and the blend between them, a float.
    pub previous: usize,
    /// The type the game's cycle holds every frame while it is 0 or more,
    /// four bytes, -1 when none: nothing in the game writes it but its
    /// start and its clear.
    pub forced: usize,
    /// The rain level the update keeps, a float.
    pub rain: usize,
    /// Wetness, saturated, a float.
    pub wetness: usize,
    /// Puddles, clamped, a float.
    pub puddles: usize,
    /// Dust, a float.
    pub dust: usize,
    /// The scripts' wetness override, a float, -0.01 when not set.
    pub wetness_override: usize,
    /// The scripts' puddles override, a float, -0.01 when not set.
    pub puddles_override: usize,
    /// The card's rain system's intensity override, a float taken where 0
    /// or more.
    pub rain_override: usize,
    /// Code checked before anything is written, each with its offset: the
    /// type cycle's start, the type lookup whole, the cycle's read of the
    /// forced type into the previous and next types, the scripts' setters
    /// of the wetness and puddles overrides, and the rain system's compare
    /// with its intensity override.
    pub checks: [(usize, &'static [u8]); 6],
}

/// The bytes of a weather type.
pub const TYPE_BYTES: usize = 0x38;

/// Where a type's data's address lies in it, eight bytes.
pub const TYPE_DATA: usize = 0x28;

/// Where a type's rain level lies in its data, a float.
pub const DATA_RAIN: usize = 0x18;

/// Where a type's second precipitation level lies in its data, a float.
pub const DATA_SECOND: usize = 0x1C;

impl Weather {
    /// Checks the code in the image at `base` with `holds`, which says
    /// whether the bytes at an address are the ones given: the first that
    /// differs, as its offset from the base, or `None` when all are as
    /// expected.
    pub fn verify(&self, base: usize, holds: impl Fn(usize, &[u8]) -> bool) -> Option<usize> {
        self.checks
            .into_iter()
            .find(|&(offset, bytes)| !holds(base + offset, bytes))
            .map(|(offset, _)| offset)
    }
}

/// Build 1.0.2.1's.
pub(super) const WEATHER_1_0_2_1: Weather = Weather {
    type_count: 0xAB4_5E80,
    types: 0xAB4_5EB8,
    alias_count: 0xAB4_5ED4,
    aliases: 0xAB4_5ED8,
    previous: 0xAB4_6190,
    forced: 0xAB4_6418,
    rain: 0xAB4_6204,
    wetness: 0xAB4_6228,
    puddles: 0xAB4_6230,
    dust: 0xAB4_6234,
    wetness_override: 0xAB4_6410,
    puddles_override: 0xAB4_6414,
    rain_override: 0x9E6_FFD0,
    checks: [
        (
            0x237_0F50,
            &[
                0x56, 0x48, 0x83, 0xEC, 0x50, 0x83, 0x3D, 0xB4, 0xA1, 0x1A, 0x05, 0x00,
            ],
        ),
        (
            0x1CD_5210,
            &[
                0x8B, 0x05, 0xBE, 0x0C, 0xE7, 0x08, 0x48, 0x85, 0xC0, 0x74, 0x1D, 0x48, 0x8B, 0x15,
                0xB6, 0x0C, 0xE7, 0x08, 0x45, 0x31, 0xC0, 0x42, 0x39, 0x0C, 0xC2, 0x75, 0x05, 0x42,
                0x8B, 0x4C, 0xC2, 0x04, 0x49, 0xFF, 0xC0, 0x4C, 0x39, 0xC0, 0x75, 0xED, 0x8B, 0x15,
                0x42, 0x0C, 0xE7, 0x08, 0xB8, 0xFF, 0xFF, 0xFF, 0xFF, 0x48, 0x85, 0xD2, 0x74, 0x1B,
                0x4C, 0x8B, 0x0D, 0x69, 0x0C, 0xE7, 0x08, 0x45, 0x31, 0xC0, 0x41, 0x39, 0x09, 0x74,
                0x0D, 0x49, 0xFF, 0xC0, 0x49, 0x83, 0xC1, 0x38, 0x4C, 0x39, 0xC2, 0x75, 0xEF, 0xC3,
                0x44, 0x89, 0xC0, 0xC3,
            ],
        ),
        (
            0x237_1079,
            &[
                0x8B, 0x05, 0x99, 0x53, 0x7D, 0x08, 0x85, 0xC0, 0x78, 0x0C, 0x89, 0x05, 0x0B, 0x51,
                0x7D, 0x08, 0x89, 0x05, 0x01, 0x51, 0x7D, 0x08,
            ],
        ),
        (
            0x3E9_50E0,
            &[0xC5, 0xFA, 0x11, 0x05, 0x28, 0x13, 0xCB, 0x06, 0xC3],
        ),
        (
            0x3E9_5940,
            &[0xC5, 0xFA, 0x11, 0x05, 0xCC, 0x0A, 0xCB, 0x06, 0xC3],
        ),
        (0xE5_FAEF, &[0xC5, 0xF8, 0x2E, 0x05, 0xD9, 0x04, 0x01, 0x09]),
    ],
};

#[cfg(test)]
mod tests {
    use super::{TYPE_BYTES, TYPE_DATA, WEATHER_1_0_2_1};

    /// The RIP-relative address a 4-byte displacement at `at` in the check
    /// at `offset`, `bytes`, names, the instruction ending `end` bytes past
    /// the check's start.
    fn named(offset: usize, bytes: &[u8], at: usize, end: usize) -> usize {
        let displacement =
            i32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
        (offset + end).wrapping_add_signed(isize::try_from(displacement).unwrap())
    }

    /// The checked code names the globals the table gives: the lookup the
    /// aliases' count and address, the types' count and address and a
    /// type's size; the cycle's read the forced type, the next and the
    /// previous; the setters the overrides; the rain system the intensity
    /// override; and the check names the first part that differs.
    #[test]
    fn the_checked_code_names_the_weather_globals() {
        let weather = WEATHER_1_0_2_1;
        let [
            _,
            (lookup, code),
            (cycle, read),
            (wet, wet_code),
            (pud, pud_code),
            (rain, rain_code),
        ] = weather.checks;
        assert_eq!(named(lookup, code, 2, 6), weather.alias_count);
        assert_eq!(named(lookup, code, 14, 18), weather.aliases);
        assert_eq!(named(lookup, code, 42, 46), weather.type_count);
        assert_eq!(named(lookup, code, 59, 63), weather.types);
        assert_eq!(usize::from(code[77]), TYPE_BYTES);
        assert_eq!(named(cycle, read, 2, 6), weather.forced);
        assert_eq!(named(cycle, read, 12, 16), weather.previous + 4);
        assert_eq!(named(cycle, read, 18, 22), weather.previous);
        assert_eq!(named(wet, wet_code, 4, 8), weather.wetness_override);
        assert_eq!(named(pud, pud_code, 4, 8), weather.puddles_override);
        assert_eq!(named(rain, rain_code, 4, 8), weather.rain_override);
        const { assert!(TYPE_DATA + 8 <= TYPE_BYTES) };
        let base = 0x1_4000_0000;
        assert_eq!(weather.verify(base, |_, _| true), None);
        assert_eq!(
            weather.verify(base, |_, _| false),
            Some(weather.checks[0].0)
        );
        let setter = base + wet;
        assert_eq!(weather.verify(base, |at, _| at != setter), Some(wet));
    }
}
