//! The programs that draw the screen effects, by the length and FNV-1a 64
//! hash of their code, each with the words leaving its effect out changes:
//! the composites drawing the vignette; the depth of field's passes and the
//! temporal resolves weighing its circles of confusion; the early
//! composites and the in-scattering passes moving pixels by the heat haze;
//! and the composites and the luminance grid darkening the colour by its
//! place on the screen. Twelve of the composites draw the vignette and the
//! dark edges both, so 44 entries list 32 programs.

use super::{Listed, ScreenEffects};
use crate::emit::named::Word;

/// `s_cmp_eq_u32 0, 0`: a compare that always sets SCC.
const ALWAYS_EQUAL: u32 = 0xBF06_8080;

/// The inline constant 0 as a source operand.
const ZERO: u32 = 0x80;

/// The first two source operands of a VOP3 instruction's second dword.
const FIRST_TWO: u32 = 0x3_FFFF;

/// `v_mov_b32` of a vector register into another, without either
/// register: VOP1 with opcode 1 and the vector bit of its source.
const VECTOR_MOVE: u32 = 0x7E00_0300;

/// The destination register of a VOP1 or VOP2 instruction.
const DESTINATION: u32 = 0x01FE_0000;

/// A compare of a scalar register with 0, `s_cmp_eq_u32 s<n>, 0`, ahead of
/// the `s_cbranch_scc1` over the vignette's code, made the compare of 0
/// with 0: the branch is always taken, and the vignette never drawn.
const fn skipped(at: usize, compare: u32) -> Word {
    Word {
        at,
        expected: compare,
        put: ALWAYS_EQUAL,
    }
}

/// The second dword of a `v_med3_f32` holding a pixel's circle of
/// confusion between -23 and 23, or 0 and 23, its first two operands made
/// the inline 0: the median is 0, and every pixel lies in focus.
const fn focused(at: usize, operands: u32) -> Word {
    Word {
        at,
        expected: operands,
        put: (operands & !FIRST_TWO) | ZERO | (ZERO << 9),
    }
}

/// The literal 1e-5 of the `v_cmpx_lt_f32` keeping the pixels the heat
/// haze moves by more than it, made positive infinity: no pixel is kept,
/// and none is moved.
const fn still(at: usize) -> Word {
    Word {
        at,
        expected: 1e-5_f32.to_bits(),
        put: f32::INFINITY.to_bits(),
    }
}

/// A `v_mul_legacy_f32` of a colour channel and one of the two factors
/// darkening it by its place on the screen, made a move of the channel,
/// `channel` its vector register, into the product's register: each
/// channel keeps its value.
const fn undarkened(at: usize, product: u32, channel: u32) -> Word {
    Word {
        at,
        expected: product,
        put: VECTOR_MOVE | (product & DESTINATION) | channel,
    }
}

/// An entry for `effect`, of `length` bytes of code hashing to `hash`.
const fn listed(effect: ScreenEffects, length: usize, hash: u64, words: &'static [Word]) -> Listed {
    Listed {
        effect,
        length,
        hash,
        words,
    }
}

/// The vignette.
const VIGNETTE: ScreenEffects = ScreenEffects::VIGNETTE;

/// The depth of field.
const FOCUS: ScreenEffects = ScreenEffects::DEPTH_OF_FIELD;

/// The heat haze.
const HAZE: ScreenEffects = ScreenEffects::HEAT_HAZE;

/// The dark edges.
const EDGES: ScreenEffects = ScreenEffects::DARK_EDGES;

/// Every entry.
pub(super) const LISTED: [Listed; 44] = [
    listed(
        VIGNETTE,
        5888,
        0x87A3_6D85_8D6F_0E95,
        &[skipped(0x8F0, 0xBF06_800B), skipped(0x1204, 0xBF06_801B)],
    ),
    listed(
        VIGNETTE,
        5952,
        0xD615_4469_48FF_59D1,
        &[skipped(0x938, 0xBF06_800B), skipped(0x124C, 0xBF06_801B)],
    ),
    listed(
        VIGNETTE,
        7296,
        0x647F_88FB_E0EB_82E7,
        &[skipped(0x93C, 0xBF06_800B), skipped(0x127C, 0xBF06_801B)],
    ),
    listed(
        VIGNETTE,
        7360,
        0x832F_8A4F_AAC4_F4BF,
        &[skipped(0x984, 0xBF06_800B), skipped(0x12C4, 0xBF06_801B)],
    ),
    listed(
        VIGNETTE,
        5888,
        0x92CC_9787_45D9_FF21,
        &[skipped(0x900, 0xBF06_800B), skipped(0x120C, 0xBF06_802B)],
    ),
    listed(
        VIGNETTE,
        5952,
        0x5D31_187E_E21E_0397,
        &[skipped(0x950, 0xBF06_800B), skipped(0x1264, 0xBF06_802B)],
    ),
    listed(
        VIGNETTE,
        7360,
        0x33EE_0C14_5610_FF30,
        &[skipped(0x970, 0xBF06_800B), skipped(0x12B4, 0xBF06_801B)],
    ),
    listed(
        VIGNETTE,
        7424,
        0xDB43_9906_AB2E_FC9E,
        &[skipped(0x9C0, 0xBF06_800B), skipped(0x1304, 0xBF06_801B)],
    ),
    listed(
        VIGNETTE,
        8768,
        0x4948_6E8E_EAD0_229B,
        &[skipped(0x93C, 0xBF06_800B), skipped(0x1854, 0xBF06_801B)],
    ),
    listed(
        VIGNETTE,
        8832,
        0x4D6C_466F_1806_0F0A,
        &[skipped(0x984, 0xBF06_800B), skipped(0x189C, 0xBF06_801B)],
    ),
    listed(
        VIGNETTE,
        8832,
        0x39BC_C800_033A_8770,
        &[skipped(0x970, 0xBF06_800B), skipped(0x188C, 0xBF06_801B)],
    ),
    listed(
        VIGNETTE,
        8896,
        0x6946_E105_AA2F_10B3,
        &[skipped(0x9C0, 0xBF06_800B), skipped(0x18DC, 0xBF06_801B)],
    ),
    listed(
        VIGNETTE,
        1920,
        0x4944_F6F2_AF4F_0C8E,
        &[skipped(0x80, 0xBF06_8017)],
    ),
    listed(
        FOCUS,
        1920,
        0x6271_9571_CCE2_0A3D,
        &[focused(0x324, 0x03FC_3706), focused(0x524, 0x03FC_0106)],
    ),
    listed(
        FOCUS,
        1920,
        0xE78D_36F3_6163_D2C2,
        &[focused(0x324, 0x03FC_3706), focused(0x524, 0x03FC_0106)],
    ),
    listed(
        FOCUS,
        1920,
        0x1BE1_DB24_CA52_8265,
        &[focused(0x35C, 0x03FC_0B09), focused(0x41C, 0x03FC_2108)],
    ),
    listed(
        FOCUS,
        3968,
        0xFD7C_22F9_BCF4_7182,
        &[focused(0x3B4, 0x03FC_990D)],
    ),
    listed(
        FOCUS,
        4160,
        0x8E9A_37D4_B4EB_E0EF,
        &[focused(0x3B4, 0x03FC_990D)],
    ),
    listed(
        FOCUS,
        4160,
        0xF934_E33B_137C_11CC,
        &[focused(0x3BC, 0x03FC_A90D)],
    ),
    listed(
        FOCUS,
        4352,
        0x08B1_F959_69EF_D6EE,
        &[focused(0x3BC, 0x03FC_A90D)],
    ),
    listed(
        FOCUS,
        1152,
        0x8D2B_A078_709E_197D,
        &[focused(0x3A4, 0x03FC_1102)],
    ),
    listed(
        FOCUS,
        960,
        0xBE47_F59F_DFAD_4600,
        &[focused(0x2FC, 0x03FC_1102)],
    ),
    listed(
        FOCUS,
        896,
        0x90A1_779C_69F3_8800,
        &[
            focused(0x23C, 0x03FD_0107),
            focused(0x268, 0x03FD_010A),
            focused(0x278, 0x03FD_0108),
            focused(0x294, 0x03FD_0109),
        ],
    ),
    listed(
        FOCUS,
        1856,
        0xF209_82A0_780D_04F9,
        &[focused(0x2F4, 0x03FC_0107), focused(0x3BC, 0x03FC_0906)],
    ),
    listed(
        FOCUS,
        1792,
        0x8C74_87A9_9CA5_AF8D,
        &[focused(0x2DC, 0x03FC_0104), focused(0x3A4, 0x03FC_0903)],
    ),
    listed(HAZE, 3520, 0x17D7_3901_0876_FB73, &[still(0x2D8)]),
    listed(HAZE, 3584, 0x5E36_9F20_2228_936C, &[still(0x35C)]),
    listed(HAZE, 2560, 0x8191_5C3F_105B_FB2D, &[still(0x520)]),
    listed(HAZE, 2752, 0x2F7E_DB6A_E665_DDA0, &[still(0x544)]),
    listed(HAZE, 2624, 0xCB91_0D18_EEAE_CA44, &[still(0x520)]),
    listed(HAZE, 2816, 0x110B_5F53_7000_681D, &[still(0x544)]),
    listed(
        EDGES,
        2816,
        0x7EBE_AE6E_3B6B_3FC3,
        &[
            undarkened(0x420, 0x0E1C_670D, 51),
            undarkened(0x428, 0x0E1E_6330, 49),
            undarkened(0x42C, 0x0E20_6535, 50),
            undarkened(0x430, 0x0E1C_5F0E, 14),
            undarkened(0x434, 0x0E1E_290F, 15),
            undarkened(0x438, 0x0E20_4510, 16),
        ],
    ),
    listed(
        EDGES,
        5888,
        0x87A3_6D85_8D6F_0E95,
        &[
            undarkened(0x3F0, 0x0E0C_1511, 10),
            undarkened(0x3F4, 0x0E14_1712, 11),
            undarkened(0x3F8, 0x0E0C_2906, 6),
            undarkened(0x3FC, 0x0E16_2B0A, 10),
            undarkened(0x400, 0x0E14_1913, 12),
            undarkened(0x404, 0x0E14_1B0A, 10),
        ],
    ),
    listed(
        EDGES,
        5952,
        0xD615_4469_48FF_59D1,
        &[
            undarkened(0x420, 0x0E18_1F13, 15),
            undarkened(0x438, 0x0E16_1D12, 14),
            undarkened(0x444, 0x0E0E_1B11, 13),
            undarkened(0x448, 0x0E14_150C, 12),
            undarkened(0x44C, 0x0E16_2B0B, 11),
            undarkened(0x450, 0x0E0E_2907, 7),
        ],
    ),
    listed(
        EDGES,
        7296,
        0x647F_88FB_E0EB_82E7,
        &[
            undarkened(0x3F8, 0x0E0C_1511, 10),
            undarkened(0x3FC, 0x0E14_1712, 11),
            undarkened(0x400, 0x0E0C_2906, 6),
            undarkened(0x404, 0x0E16_2B0A, 10),
            undarkened(0x408, 0x0E14_1913, 12),
            undarkened(0x40C, 0x0E14_1B0A, 10),
        ],
    ),
    listed(
        EDGES,
        7360,
        0x832F_8A4F_AAC4_F4BF,
        &[
            undarkened(0x428, 0x0E18_1F13, 15),
            undarkened(0x440, 0x0E16_1D12, 14),
            undarkened(0x44C, 0x0E0C_1B11, 13),
            undarkened(0x450, 0x0E14_150C, 12),
            undarkened(0x454, 0x0E16_2B0B, 11),
            undarkened(0x458, 0x0E0C_2906, 6),
        ],
    ),
    listed(
        EDGES,
        5888,
        0x92CC_9787_45D9_FF21,
        &[
            undarkened(0x274, 0x0E0C_2106, 16),
            undarkened(0x284, 0x0E0C_1906, 6),
            undarkened(0x2FC, 0x0E18_230C, 17),
            undarkened(0x360, 0x0E18_210C, 12),
            undarkened(0x3A8, 0x0E26_2510, 18),
            undarkened(0x3D4, 0x0E1E_1B13, 19),
        ],
    ),
    listed(
        EDGES,
        5952,
        0x5D31_187E_E21E_0397,
        &[
            undarkened(0x42C, 0x0E18_270F, 19),
            undarkened(0x434, 0x0E1E_1110, 8),
            undarkened(0x43C, 0x0E1A_2912, 20),
            undarkened(0x44C, 0x0E18_2F0C, 12),
            undarkened(0x450, 0x0E10_310F, 15),
            undarkened(0x458, 0x0E1A_1D0D, 13),
        ],
    ),
    listed(
        EDGES,
        7360,
        0x33EE_0C14_5610_FF30,
        &[
            undarkened(0x2F0, 0x0E26_1913, 12),
            undarkened(0x304, 0x0E18_1B14, 13),
            undarkened(0x43C, 0x0E0C_2D13, 19),
            undarkened(0x440, 0x0E1A_2F0C, 12),
            undarkened(0x444, 0x0E18_1D15, 14),
            undarkened(0x448, 0x0E18_1F0C, 12),
        ],
    ),
    listed(
        EDGES,
        7424,
        0xDB43_9906_AB2E_FC9E,
        &[
            undarkened(0x33C, 0x0E1E_1F13, 15),
            undarkened(0x474, 0x0E1A_2114, 16),
            undarkened(0x488, 0x0E1C_2315, 17),
            undarkened(0x48C, 0x0E0C_2D0F, 15),
            undarkened(0x490, 0x0E1A_2F0D, 13),
            undarkened(0x494, 0x0E18_190E, 14),
        ],
    ),
    listed(
        EDGES,
        8768,
        0x4948_6E8E_EAD0_229B,
        &[
            undarkened(0x3F8, 0x0E0C_1511, 10),
            undarkened(0x3FC, 0x0E14_1712, 11),
            undarkened(0x400, 0x0E0C_2906, 6),
            undarkened(0x404, 0x0E16_2B0A, 10),
            undarkened(0x408, 0x0E14_1913, 12),
            undarkened(0x40C, 0x0E14_1B0A, 10),
        ],
    ),
    listed(
        EDGES,
        8832,
        0x4D6C_466F_1806_0F0A,
        &[
            undarkened(0x428, 0x0E18_1F13, 15),
            undarkened(0x440, 0x0E16_1D12, 14),
            undarkened(0x44C, 0x0E0C_1B11, 13),
            undarkened(0x450, 0x0E14_150C, 12),
            undarkened(0x454, 0x0E16_2B0B, 11),
            undarkened(0x458, 0x0E0C_2906, 6),
        ],
    ),
    listed(
        EDGES,
        8832,
        0x39BC_C800_033A_8770,
        &[
            undarkened(0x2F0, 0x0E26_1913, 12),
            undarkened(0x304, 0x0E18_1B14, 13),
            undarkened(0x43C, 0x0E0C_2D13, 19),
            undarkened(0x440, 0x0E1A_2F0C, 12),
            undarkened(0x444, 0x0E18_1D15, 14),
            undarkened(0x448, 0x0E18_1F0C, 12),
        ],
    ),
    listed(
        EDGES,
        8896,
        0x6946_E105_AA2F_10B3,
        &[
            undarkened(0x33C, 0x0E1E_1F13, 15),
            undarkened(0x474, 0x0E1A_2114, 16),
            undarkened(0x488, 0x0E1C_2315, 17),
            undarkened(0x48C, 0x0E0C_2D0F, 15),
            undarkened(0x490, 0x0E1A_2F0D, 13),
            undarkened(0x494, 0x0E18_190E, 14),
        ],
    ),
];
