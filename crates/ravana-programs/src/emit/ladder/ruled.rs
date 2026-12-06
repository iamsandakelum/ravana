//! The programs the ladder's default order takes otherwise than every
//! other, by their short keys: a program whose console wave is its unit of
//! work, a probe, a tile, a sprite or a block of clusters whose 64 lanes
//! reduce, test or walk together, is widened as built before anything
//! else; a program whose wave-wide values steer its branches is widened
//! after its exact forms and before any approximate one; and a program
//! whose waves only allocate is taken in local waves first, where its
//! halves' exchange of the reservation through shared memory was seen to
//! lose tiles on the host. Every other program reaches widening last of
//! all, after the approximate local forms, as widening puts group barriers
//! inside branches and loops.

/// How the default order takes a program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Ruled {
    /// Widened as built before any other form.
    WaveFirst,
    /// Widened as built after its exact forms, before the approximate ones.
    AfterExact,
    /// In local waves first, where the allocation idiom holds.
    LocalFirst,
}

/// The programs widened before any other form: the hair shadow masks, the
/// irradiance cache's two shades, the local lights' transmission tiles,
/// the light atlas sprites, the sky probe fallbacks, the light clusters,
/// the six tiled shadow renderers whose wave-wide tests pick one filter
/// for a block, and the triangle heap's relocations, whose scan reads the
/// whole group's counts.
const WAVE_FIRST: [u64; 14] = [
    0x0A5E_CFEE_6B79_E13B,
    0xA53A_7977_FE76_2268,
    0xBE14_E72D_8636_2031,
    0x6F22_5B64_1C5B_0708,
    0x2561_AF95_77C4_7289,
    0xB795_3A05_B189_DFC1,
    0xD3E5_B737_EA7C_C150,
    0xF133_E35E_FED2_A48A,
    0x20B7_8EE1_2ECD_B57D,
    0xCE79_E9EB_A7AE_0348,
    0xFA0B_D10A_35BF_EF3C,
    0x922E_1D0E_E1E1_9A85,
    0xBE6C_E5D8_49D5_1127,
    0x0238_4A60_FDA6_F2D0,
];

/// The programs widened after their exact forms: the two decal resolves,
/// the density and diffusion gathers, the shader bin offsets and the
/// opaque tiling.
const AFTER_EXACT: [u64; 6] = [
    0xC418_3D3C_BEE2_8E8E,
    0xE4A9_F58E_3ACF_CF7B,
    0x1369_8681_2880_CEAD,
    0x8DD8_D739_047F_E557,
    0xCE23_78E5_E871_1AAD,
    0x2CC4_C197_EE29_E291,
];

/// The programs taken in local waves first: the water's tile lists.
const LOCAL_FIRST: [u64; 1] = [0x1AA2_47ED_3653_B616];

/// How the default order takes the program of short key `key`; none for
/// the order every other program takes.
pub(super) fn ruled(key: u64) -> Option<Ruled> {
    if WAVE_FIRST.contains(&key) {
        Some(Ruled::WaveFirst)
    } else if AFTER_EXACT.contains(&key) {
        Some(Ruled::AfterExact)
    } else if LOCAL_FIRST.contains(&key) {
        Some(Ruled::LocalFirst)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{Ruled, ruled};

    /// A program of each rule is found by its short key, and one of none.
    #[test]
    fn programs_are_ruled_by_short_key() {
        assert_eq!(ruled(0xD3E5_B737_EA7C_C150), Some(Ruled::WaveFirst));
        assert_eq!(ruled(0x8DD8_D739_047F_E557), Some(Ruled::AfterExact));
        assert_eq!(ruled(0x1AA2_47ED_3653_B616), Some(Ruled::LocalFirst));
        assert_eq!(ruled(0xBAD0_1F53_F532_48E5), None);
    }
}
