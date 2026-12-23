//! The programs the ladder's default order takes otherwise than every
//! other, by their short keys: a program whose console wave is its unit of
//! work, a probe, a tile, a sprite or a block of clusters whose 64 lanes
//! reduce, test or walk together, is widened as built before anything
//! else, as is one with no exact local form whose lanes choose a whole
//! tile's, cell's or box's result, where an approximate form draws blocks
//! out of place; a program whose wave-wide values steer its branches is
//! widened after its exact forms and before any approximate one; and a
//! program whose waves only allocate is taken in local waves first, where
//! its halves' exchange of the reservation through shared memory was seen
//! to lose tiles on the host. A program in waves of 32 ruled so would be
//! widened where its quad reads fetch the lanes its early-outs left; none
//! is ruled so now. The water's transmission volumetrics are widened as
//! built first under a switch of their own. Every other program reaches
//! widening last of all, after the approximate local forms, as widening
//! puts group barriers inside branches and loops.

/// How the default order takes a program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Ruled {
    /// Widened as built before any other form.
    WaveFirst,
    /// Widened as built after its exact forms, before the approximate ones.
    AfterExact,
    /// In local waves before the first emission, where the allocation
    /// idiom holds with the spec's further rules.
    LocalFirst,
}

/// The programs widened before any other form: the shadow masks, hair
/// only, plain and traced, whose 64 lanes make one tile's box and test
/// its list together, the irradiance cache's two shades, the local
/// lights' transmission tiles, the light atlas sprites, the sky probe
/// fallbacks, the light clusters, the six tiled shadow renderers whose
/// wave-wide tests pick one filter for a block and which no exact local
/// form takes, and the triangle heap's
/// relocations, whose scan reads the whole group's counts; then the seven
/// other tiled cascade and misc shadow renderers, whose local forms are
/// not exact, so that every tile of the sun's shadow takes its filter as
/// the console does, and the five misc renderers of the local lights'
/// shadows, plain, checkerboard, with hair, and the two with their
/// further paths, whose wave-wide counts choose a tile's further depth
/// samples; then the
/// programs of the whole-wave table whose local forms are not exact and
/// whose lanes choose a whole tile's, cell's or box's result: the shadow
/// cascades' two tile clears, the traced shadows' tile classification and
/// screen-space rays, the sun shadow's vertical denoise, the deferred
/// indirect light's three fallbacks, its voxel resolve, ray bin offsets
/// and probe irradiance, the traced reflections' two tilings, ray bin
/// offsets and volumetrics resolve, the material tiles' first classifier,
/// the intensity-based light clusters, the light atlas trail, the
/// scattering gathers and ray tile sort, the water's optical depth, the
/// two fire resolves and the four liquid trail decal spawns. The table's
/// distant vehicle light culls and lens flare scans, which choose sprites
/// and no tile, take the order every other program takes.
const WAVE_FIRST: [u64; 56] = [
    0x0A5E_CFEE_6B79_E13B,
    0xBC76_C37F_9FA3_672B,
    0x12B0_005A_30BC_18A9,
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
    0xD7DB_5773_1ADA_919B,
    0xAB54_55FC_6ABB_804F,
    0x191E_CAED_66EE_A3B1,
    0x31D7_0320_7B51_549A,
    0xABD7_A221_0689_8C66,
    0x1D44_A723_BDEB_BF27,
    0xB4B0_4272_3270_7598,
    0x804B_342C_B4B9_D1E9,
    0x65DE_113E_23FA_4FDD,
    0x240C_B516_C1AF_0BC3,
    0x466E_C41D_3F9D_24C0,
    0x56F3_BF2D_9388_E5A7,
    0xEAB9_6ED5_D168_4967,
    0x0C02_8454_B585_43F0,
    0x2620_6188_6907_2A85,
    0xEB9A_057A_81D1_8C42,
    0x58EA_F4A1_7110_2E0A,
    0xF8F7_1293_0C60_6707,
    0x40BC_5FD0_52AC_FDF4,
    0x294E_7CDD_91EB_D1F1,
    0xA893_B565_F109_94B2,
    0x2809_DB6C_31DE_483D,
    0x0A5D_4F90_47B3_DCE4,
    0xA14C_1DA4_BE7B_9837,
    0x5E7C_D6D3_557A_6C35,
    0x9D1D_228B_02E5_6A96,
    0x89ED_0B98_1F99_573C,
    0xBAD0_1F53_F532_48E5,
    0x55D2_BCE9_1EC9_ABCC,
    0xC06A_A621_12FF_BA4C,
    0xB271_1644_CA55_66CC,
    0x0903_8027_4598_5664,
    0xA1BF_269D_5B19_F025,
    0xA929_1095_52CE_1E84,
    0x2E92_491C_2AE5_472B,
    0xDA90_3250_B26C_2B55,
    0x13FE_788A_3C12_362F,
    0x6D0D_87C9_4738_9C8D,
    0xA90B_4F95_3443_A7F4,
    0xEC19_B58C_520A_DD6C,
];

/// The water's transmission volumetrics, widened as built before any
/// other form while their switch is on: the water seen from above, through
/// its volumes' portals only and from under it. A console wave of each
/// runs its pixels in two or four copies, and a copy's lane holding the
/// greatest key in the group's shared memory stores the copy's averages
/// into the slices of the volumes the in-scatter feeds; a copy whose
/// lanes hold no such key, as an earlier copy's lane held a greater one,
/// skips those stores. Their forms without skips ran the stores with no
/// lane left, over a slice count read from the first lane of values no
/// lane had computed, until the round limit ended every lane before the
/// copy's outputs: whole blocks of 8 by 8 pixels kept the in-scatter and
/// transmittance their targets held, blocks of stale light under water.
const WATER_FIRST: [u64; 3] = [
    0x6871_D6E4_B3AC_9A10,
    0xA101_79AB_7EDA_0DC3,
    0x926C_46BA_B3B8_6BD6,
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

/// The programs widened where they fetch inactive lanes in a block not
/// every lane runs: none. The distant shadows' two temporal upsamples,
/// 17829ac71aab4e8d and afeea48bbb9913ad, were, for their quad reads of
/// the cells around each traced one, and are back in the last resort: in
/// the widened form the lanes of a tile past the list's count keep
/// running through the walks and the stores with the list's stale
/// entries, where any store left unmasked paints a 16 by 16 tile.
const FETCH_WIDENED: [u64; 0] = [];

/// The programs taken in local waves first: the water's tile lists, whose
/// first lane is elected by a lane number counted of a constant mask.
const LOCAL_FIRST: [u64; 1] = [0x1AA2_47ED_3653_B616];

/// The programs of several console waves a group whose first lanes may
/// reserve on a counter in the group's LDS with the allocation idiom's
/// further rules: the meshlets' and the plain triangle collections and the
/// decal trails' vertex and box builds, whose LDS dwords one lane writes
/// and another reads between two of the console's barriers are touched only
/// by atomics or by one lane alone, so a host wave reserving its own slots
/// there keeps every order the program relies on.
const LDS_COUNTERS: [u64; 4] = [
    0x6B82_BC7D_2201_6CB5,
    0x6832_A9DA_15C2_E584,
    0x1D43_4307_D981_352A,
    0x3B02_415F_67C6_B0D8,
];

/// The programs of [`LDS_COUNTERS`] that take the allocation idiom's
/// further rules, their reservation on the counter in their group's LDS and
/// their own barriers by default, each with the dwords of LDS its own
/// arrays take: the meshlets' and the plain triangle collections, which
/// every other form refuses. Their groups of 1,024 threads allocate all 32
/// KiB, and use dwords 0 to 8,186: four counters, then a bit for each
/// triangle in the 8,183 words the first phase zeroes, the visible count
/// clamped to their 261,856 bits; the five dwords past them hold what local
/// waves need besides.
const OWN_BARRIERS: [(u64, u32); 2] =
    [(0x6B82_BC7D_2201_6CB5, 8187), (0x6832_A9DA_15C2_E584, 8187)];

/// The programs that run two console lanes a host thread before any other
/// form unless lane pairs are switched off: the tiled shadow renderers
/// widened first with them off, two or four console waves a group using
/// no LDS, whose wave-wide tests pick one filter for a block: the six
/// other cascade and misc renderers and the five misc renderers of the
/// local lights' shadows; then the two light clusterings, widened programs
/// of one console wave a group that run faster so on the card; then seven
/// programs whose code moves values between lanes by DPP rows, permlanes
/// and lane reads, each on its own rule with lane pairs off: the two ray
/// bin offsets, the diffusion and density gathers, the water's optical
/// depth and the BVH fallback of the indirect light, one console wave a
/// group; and the shadow masks that sample hair on screen, one console
/// wave a group sharing memory. The sun's tiled cascade renderers that
/// test a tile's list of casters with the whole console wave, the six whose
/// reductions move values between lanes by DPP rows, `v_permlanex16_b32`
/// and lane reads of lanes 0 and 32 and the plain cascades' renderer, and
/// the cascades' tile clear before them are widened first instead: in lane
/// pairs the sun's shadow mask they write lost the shadows of whole palms
/// and bushes on some frames in play, as the console never does.
const LANE_PAIRS: [u64; 20] = [
    0xD7DB_5773_1ADA_919B,
    0xAB54_55FC_6ABB_804F,
    0x31D7_0320_7B51_549A,
    0xABD7_A221_0689_8C66,
    0x1D44_A723_BDEB_BF27,
    0xB4B0_4272_3270_7598,
    0x804B_342C_B4B9_D1E9,
    0x65DE_113E_23FA_4FDD,
    0x240C_B516_C1AF_0BC3,
    0x466E_C41D_3F9D_24C0,
    0x56F3_BF2D_9388_E5A7,
    0xD3E5_B737_EA7C_C150,
    0x55D2_BCE9_1EC9_ABCC,
    0x2809_DB6C_31DE_483D,
    0x9D1D_228B_02E5_6A96,
    0xCE23_78E5_E871_1AAD,
    0x1369_8681_2880_CEAD,
    0xA929_1095_52CE_1E84,
    0xF8F7_1293_0C60_6707,
    0x2889_C213_28C6_9E58,
];

/// The programs that run two console lanes a host thread before any other
/// form under their own switch, apart from lane pairs: the tiled lights'
/// material masks, which otherwise skip deep, and the clouds' time-sliced
/// multiple scattering cache, which otherwise widens its loops; then those
/// whose lanes update or write the group's memory in branches each takes
/// alone, otherwise widened: the tree batch cull and its impostor-only
/// twin, the tiled lights' first material tiles and the water's tiled
/// transmission volumetrics, and the luminance bilateral grid, otherwise
/// skipping; each one console wave a host wave, with the same bytes as
/// those forms. Then four whose loops each lane leaves on its own read
/// other lanes in their closing blocks, where two host waves of a console
/// wave cannot meet as the lanes leave at different rounds: the shadow
/// mask's two Poisson-disc denoises, whose eight loops each read a value
/// at a lane each lane names, the entity fire's classification and the
/// liquid trail's decal ray pre-pass, whose loops serve one descriptor a
/// round; in lane pairs each loop goes round with its whole console wave,
/// with the bytes of the widened forms.
const LANE_PAIRS_MORE: [u64; 11] = [
    0xF0C9_1B4D_2578_F5BF,
    0xA64F_464C_720E_BAED,
    0x5567_9A05_4764_9D0B,
    0x89D0_8E56_1897_D4E5,
    0xBAD0_1F53_F532_48E5,
    0x5DC3_B259_8662_2949,
    0xFD46_5200_3220_8BED,
    0xB1EB_5DB3_61C1_0621,
    0xC078_2359_1D4C_66C0,
    0x41AA_4D3D_5109_4531,
    0x8149_6061_1204_0C03,
];

/// The programs whose stripped forms keep the branches they leave out as
/// marks when the switch takes marks: those whose console code skips, when
/// no lane of the wave is left, scalar code a wave walking it would run on
/// the scalars it held, loads at offsets taken from records the console
/// never reads and loops on what they load: the tiled shadow renderers,
/// the tile and ray classifiers, the decal and particle passes, the irradiance
/// cache's requests, the tree culls and the other compute programs of the
/// title whose stripped forms walk such code.
const MARKED: [u64; 57] = [
    0xE75A_B410_050A_E3E0,
    0x5C62_24A6_BC3A_4066,
    0x9BDD_33D7_7FB8_CA0F,
    0xE24D_FF38_7942_41AB,
    0x78C0_4F8D_197A_2904,
    0xEAE3_498E_6553_AFA8,
    0x058B_0F63_79A8_E312,
    0x5B2C_E592_C3A5_DD09,
    0xA1F6_CDF8_8749_60A9,
    0xF8F5_0AB8_5E7B_10BB,
    0xDF3C_F10A_274E_26CA,
    0x92C1_2C7A_7D60_7A9A,
    0x7C40_02C5_BAA2_8F33,
    0x6474_43E8_B7B6_8415,
    0x9D1D_228B_02E5_6A96,
    0x2809_DB6C_31DE_483D,
    0xDD41_1D22_D78B_3625,
    0xBFAD_8C67_43AC_5977,
    0xE07A_678D_3F79_D4CD,
    0xE798_CC38_DF9D_ABC0,
    0x119E_E96F_602F_1668,
    0x1426_4103_296A_A43A,
    0x0E90_505E_FF27_4AA4,
    0x1F1F_BD86_759B_3DA2,
    0xB968_8048_2A17_F632,
    0x03E3_E267_83A5_799B,
    0xD2B1_69B8_2F67_EC5B,
    0x7168_DD78_1CA7_EFB9,
    0xF133_E35E_FED2_A48A,
    0x20B7_8EE1_2ECD_B57D,
    0xCE79_E9EB_A7AE_0348,
    0xFA0B_D10A_35BF_EF3C,
    0x922E_1D0E_E1E1_9A85,
    0xBE6C_E5D8_49D5_1127,
    0xD7DB_5773_1ADA_919B,
    0xAB54_55FC_6ABB_804F,
    0x191E_CAED_66EE_A3B1,
    0x31D7_0320_7B51_549A,
    0x56F3_BF2D_9388_E5A7,
    0x804B_342C_B4B9_D1E9,
    0xABD7_A221_0689_8C66,
    0x1D44_A723_BDEB_BF27,
    0xB4B0_4272_3270_7598,
    0x240C_B516_C1AF_0BC3,
    0x466E_C41D_3F9D_24C0,
    0x65DE_113E_23FA_4FDD,
    0x0C02_8454_B585_43F0,
    0xA1BF_269D_5B19_F025,
    0x5DC3_B259_8662_2949,
    0x2B17_036B_F3A1_D615,
    0xF8A6_133B_FEDC_5759,
    0xB22A_16A1_7897_6E1B,
    0x89D0_8E56_1897_D4E5,
    0x5567_9A05_4764_9D0B,
    0x369C_BE90_6EA7_2764,
    0xB8F3_F797_9D6B_BC50,
    0xC9DA_71DA_40AF_2E28,
];

/// Whether the program of short key `key` is widened where it fetches
/// inactive lanes in a block not every lane runs.
pub(super) fn fetch_widened(key: u64) -> bool {
    FETCH_WIDENED.contains(&key)
}

/// Whether the program of short key `key` keeps marks in its stripped
/// forms when the switch takes marks.
pub(super) fn marked(key: u64) -> bool {
    MARKED.contains(&key)
}

/// Whether the program of short key `key` runs two console lanes a host
/// thread unless lane pairs are switched off.
pub(super) fn lane_paired(key: u64) -> bool {
    LANE_PAIRS.contains(&key)
}

/// Whether the program of short key `key` runs two console lanes a host
/// thread while its own switch for more lane pairs is on.
pub(super) fn more_paired(key: u64) -> bool {
    LANE_PAIRS_MORE.contains(&key)
}

/// Whether the program of short key `key` is one of the water's
/// volumetrics, widened as built first while their switch is on.
pub(super) fn water_first(key: u64) -> bool {
    WATER_FIRST.contains(&key)
}

/// Whether the program of short key `key` may reserve on a counter in its
/// group's LDS.
pub(super) fn lds_counter(key: u64) -> bool {
    LDS_COUNTERS.contains(&key)
}

/// The dwords of LDS the program of short key `key` takes with its own
/// barriers by default, as [`OWN_BARRIERS`] rules; none for another.
pub(super) fn own_barriers(key: u64) -> Option<u32> {
    OWN_BARRIERS
        .iter()
        .find(|&&(found, _)| found == key)
        .map(|&(_, dwords)| dwords)
}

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
    use super::{
        Ruled, fetch_widened, lane_paired, lds_counter, marked, more_paired, own_barriers, ruled,
        water_first,
    };

    /// Neither distant-shadow upsample is widened for its fetch, and both
    /// take the order every other program takes.
    #[test]
    fn the_distant_upsamples_are_not_widened_for_their_fetch() {
        for key in [0x1782_9AC7_1AAB_4E8D, 0xAFEE_A48B_BB99_13AD] {
            assert!(!fetch_widened(key), "{key:016x}");
            assert_eq!(ruled(key), None, "{key:016x}");
        }
    }

    /// The six tiled shadow renderers whose reductions move values between
    /// lanes.
    const CROSSING_RENDERERS: [u64; 6] = [
        0xF133_E35E_FED2_A48A,
        0x20B7_8EE1_2ECD_B57D,
        0xCE79_E9EB_A7AE_0348,
        0xFA0B_D10A_35BF_EF3C,
        0x922E_1D0E_E1E1_9A85,
        0xBE6C_E5D8_49D5_1127,
    ];

    /// The plain cascades' tiled renderer.
    const PLAIN_CASCADES: u64 = 0x191E_CAED_66EE_A3B1;

    /// The cascades' tile clear.
    const CASCADE_TILE_CLEAR: u64 = 0x0C02_8454_B585_43F0;

    /// The eleven other tiled shadow renderers.
    const OTHER_RENDERERS: [u64; 11] = [
        0x804B_342C_B4B9_D1E9,
        0x65DE_113E_23FA_4FDD,
        0x466E_C41D_3F9D_24C0,
        0x56F3_BF2D_9388_E5A7,
        0x31D7_0320_7B51_549A,
        0x240C_B516_C1AF_0BC3,
        0x1D44_A723_BDEB_BF27,
        0xB4B0_4272_3270_7598,
        0xABD7_A221_0689_8C66,
        0xAB54_55FC_6ABB_804F,
        0xD7DB_5773_1ADA_919B,
    ];

    /// The six tiled shadow renderers whose reductions move values between
    /// lanes, the plain cascades' renderer and the cascades' tile clear
    /// are widened first and never run two console lanes a host thread;
    /// the eleven other tiled renderers do, widened first with lane pairs
    /// off. Every renderer keeps marks in its stripped forms.
    #[test]
    fn tiled_shadow_renderers_run_two_lanes_a_thread() {
        for key in CROSSING_RENDERERS
            .into_iter()
            .chain([PLAIN_CASCADES, CASCADE_TILE_CLEAR])
        {
            assert!(!lane_paired(key), "{key:016x}");
            assert_eq!(ruled(key), Some(Ruled::WaveFirst), "{key:016x}");
            assert!(marked(key), "{key:016x}");
        }
        for key in OTHER_RENDERERS {
            assert!(lane_paired(key), "{key:016x}");
            assert_eq!(ruled(key), Some(Ruled::WaveFirst), "{key:016x}");
            assert!(marked(key), "{key:016x}");
        }
    }

    /// The programs that move values between lanes by DPP rows,
    /// permlanes and lane reads run two console lanes a host thread, each
    /// on its own rule with lane pairs off: the ray bin offsets, the
    /// water's optical depth and the BVH fallback widened first, the
    /// density and diffusion gathers widened after their exact forms, and
    /// the hair shadow masks in the order every other program takes.
    #[test]
    fn lane_crossing_programs_run_two_lanes_a_thread() {
        let widened = [
            0x2809_DB6C_31DE_483D,
            0x9D1D_228B_02E5_6A96,
            0xA929_1095_52CE_1E84,
            0xF8F7_1293_0C60_6707,
        ];
        for key in widened {
            assert!(lane_paired(key), "{key:016x}");
            assert_eq!(ruled(key), Some(Ruled::WaveFirst), "{key:016x}");
        }
        for key in [0x1369_8681_2880_CEAD, 0xCE23_78E5_E871_1AAD] {
            assert!(lane_paired(key), "{key:016x}");
            assert_eq!(ruled(key), Some(Ruled::AfterExact), "{key:016x}");
        }
        assert!(lane_paired(0x2889_C213_28C6_9E58));
        assert_eq!(ruled(0x2889_C213_28C6_9E58), None);
    }

    /// The programs sharing a counter in LDS are found by their short keys,
    /// and no other.
    #[test]
    fn lds_counters_are_found_by_short_key() {
        assert!(lds_counter(0x1D43_4307_D981_352A));
        assert!(lds_counter(0x6B82_BC7D_2201_6CB5));
        assert!(!lds_counter(0x3C19_6D81_ECA7_FF15));
    }

    /// The triangle collections take their own barriers by default, with
    /// the dwords their own arrays take, each also sharing a counter in
    /// LDS; the decal trails, which share one too, do not.
    #[test]
    fn own_barriers_are_found_by_short_key() {
        assert_eq!(own_barriers(0x6B82_BC7D_2201_6CB5), Some(8187));
        assert_eq!(own_barriers(0x6832_A9DA_15C2_E584), Some(8187));
        assert!(lds_counter(0x6B82_BC7D_2201_6CB5) && lds_counter(0x6832_A9DA_15C2_E584));
        assert_eq!(own_barriers(0x1D43_4307_D981_352A), None);
        assert!(lds_counter(0x1D43_4307_D981_352A));
    }

    /// The programs run two console lanes a host thread are found by their
    /// short keys, each also widened first, and no other.
    #[test]
    fn lane_pairs_are_found_by_short_key() {
        assert!(!lane_paired(0x191E_CAED_66EE_A3B1));
        assert_eq!(ruled(0x191E_CAED_66EE_A3B1), Some(Ruled::WaveFirst));
        assert!(lane_paired(0x804B_342C_B4B9_D1E9));
        assert_eq!(ruled(0x804B_342C_B4B9_D1E9), Some(Ruled::WaveFirst));
        assert!(lane_paired(0x65DE_113E_23FA_4FDD));
        assert!(lane_paired(0x56F3_BF2D_9388_E5A7));
        assert_eq!(ruled(0x240C_B516_C1AF_0BC3), Some(Ruled::WaveFirst));
        assert_eq!(ruled(0x466E_C41D_3F9D_24C0), Some(Ruled::WaveFirst));
        assert!(lane_paired(0xD3E5_B737_EA7C_C150));
        assert!(lane_paired(0x55D2_BCE9_1EC9_ABCC));
        assert!(!lane_paired(0xBC76_C37F_9FA3_672B));
        assert!(!lane_paired(0xEAB9_6ED5_D168_4967));
        assert!(!lane_paired(0x40BC_5FD0_52AC_FDF4));
        assert!(!lane_paired(0x89ED_0B98_1F99_573C));
    }

    /// The material masks and the clouds' scattering cache run two console
    /// lanes a host thread under their own switch, apart from lane pairs
    /// and with no rule of their own, and so do the tree culls, the first
    /// material tiles, the water's transmission volumetrics and the
    /// luminance bilateral grid, with their rules kept for the switch off,
    /// and the shadow mask's two denoises, the entity fire's classification
    /// and the liquid trail's decal ray pre-pass; no other program does so, the raster classification results, which
    /// have a built-in replacement, among them.
    #[test]
    fn more_lane_pairs_are_found_by_short_key() {
        for key in [0xF0C9_1B4D_2578_F5BF, 0xA64F_464C_720E_BAED] {
            assert!(more_paired(key), "{key:016x}");
            assert!(!lane_paired(key), "{key:016x}");
            assert_eq!(ruled(key), None, "{key:016x}");
        }
        for key in [
            0x5567_9A05_4764_9D0B,
            0x89D0_8E56_1897_D4E5,
            0xBAD0_1F53_F532_48E5,
            0x5DC3_B259_8662_2949,
            0xFD46_5200_3220_8BED,
            0xB1EB_5DB3_61C1_0621,
            0xC078_2359_1D4C_66C0,
            0x41AA_4D3D_5109_4531,
            0x8149_6061_1204_0C03,
        ] {
            assert!(more_paired(key), "{key:016x}");
            assert!(!lane_paired(key), "{key:016x}");
        }
        assert!(!more_paired(0xB8F3_F797_9D6B_BC50));
        assert!(!more_paired(0x191E_CAED_66EE_A3B1));
    }

    /// The water's three transmission volumetrics are found by their short
    /// keys, ruled by no table of their own, and neither their tiled twins
    /// nor their temporal passes are.
    #[test]
    fn water_volumetrics_are_found_by_short_key() {
        for key in [
            0x6871_D6E4_B3AC_9A10,
            0xA101_79AB_7EDA_0DC3,
            0x926C_46BA_B3B8_6BD6,
        ] {
            assert!(water_first(key), "{key:016x}");
            assert_eq!(ruled(key), None, "{key:016x}");
        }
        for key in [
            0x5DC3_B259_8662_2949,
            0x6F22_5B64_1C5B_0708,
            0x9E27_BDED_35FE_7C33,
            0x5C79_138E_77A3_3090,
        ] {
            assert!(!water_first(key), "{key:016x}");
        }
    }

    /// The programs keeping marks are found by their short keys, and no
    /// other.
    #[test]
    fn marked_programs_are_found_by_short_key() {
        assert!(marked(0x5567_9A05_4764_9D0B));
        assert!(marked(0xB968_8048_2A17_F632));
        assert!(!marked(0x3C19_6D81_ECA7_FF15));
    }

    /// A program of each rule is found by its short key, and one of none.
    #[test]
    fn programs_are_ruled_by_short_key() {
        assert_eq!(ruled(0xD3E5_B737_EA7C_C150), Some(Ruled::WaveFirst));
        assert_eq!(ruled(0x8DD8_D739_047F_E557), Some(Ruled::AfterExact));
        assert_eq!(ruled(0x1AA2_47ED_3653_B616), Some(Ruled::LocalFirst));
        assert_eq!(ruled(0x191E_CAED_66EE_A3B1), Some(Ruled::WaveFirst));
        assert_eq!(ruled(0xBAD0_1F53_F532_48E5), Some(Ruled::WaveFirst));
        assert_eq!(ruled(0xBC76_C37F_9FA3_672B), Some(Ruled::WaveFirst));
        assert_eq!(ruled(0x12B0_005A_30BC_18A9), Some(Ruled::WaveFirst));
        assert_eq!(ruled(0x3C19_6D81_ECA7_FF15), None);
    }
}
