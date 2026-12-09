//! The known build's path through its upscaler, spec 14 3.12 and spec 15
//! 3.6.2. On a Series X the stock game draws its scene at two thirds of
//! the output and brings it up with its own temporal pass, never loading
//! its upscaler; these changes make it take the FidelityFX path a Series S
//! takes, its scene at a mode's share of the output, so that DLSS can take
//! its upscale dispatches:
//!
//! - the renderer's choice becomes the FidelityFX path's, renderer 7;
//! - the upscaler's sizing notes the mode's FidelityFX quality mode and
//!   takes the scaled branch;
//! - unless the mode is Quality, whose two thirds the branch loads
//!   already, the native branch's 1.0 becomes the mode's scale and the
//!   scaled branch loads it from there;
//! - the temporal pass's scene scale becomes the mode's too.
//!
//! The upscaler's sizing function itself, [`SIZING_FUNCTION`], is where
//! Ravana's code follows the game's to put the scene's size on 16-pixel
//! lines.
//!
//! On a Series S where neither DLSS nor AMD FSR answers the game's own
//! upscaling, [`temporal_pass`] makes the renderer the game's own temporal
//! upscaler, renderer 6, as on a Series X. This replaces the FidelityFX
//! path, whose network would run translated on the GPU.
//!
//! With DLSS, on either console, [`dlss_bias`] makes the level-of-detail
//! bias the FidelityFX path gives the game's samplers the log2 of the
//! scene's width over the output's, as DLSS asks, where the game takes one
//! more off it, as FSR asks; the game's texture streaming reads the same
//! bias and follows it.
//!
//! The stock bytes of each place are kept as their BLAKE3 hash, so none of
//! the game's bytes are in Ravana, and every place is checked before
//! anything is written.

use crate::hooks::{Function, PUSH_R14_RSI_RDI_RBX};

/// What a place must hold before anything is written.
#[derive(Debug, Clone, PartialEq)]
pub enum Stock {
    /// Bytes whose BLAKE3 hash, lowercase hexadecimal, is this.
    Hash(&'static str),
    /// A little-endian `f32` that is one of these.
    Scale(&'static [f32]),
}

/// A place the known build must hold as `stock` says.
#[derive(Debug, Clone, PartialEq)]
pub struct Check {
    /// Where, relative to the image's base.
    pub rva: u32,
    /// How many bytes.
    pub length: usize,
    /// What it must hold.
    pub stock: Stock,
}

/// Bytes written at a place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Write {
    /// Where, relative to the image's base.
    pub rva: u32,
    /// The bytes.
    pub bytes: Vec<u8>,
}

/// The renderer's choice: an eight-byte instruction.
const RENDERER: u32 = 0x007E_9421;

/// The renderer's choice as the known build holds it, by its BLAKE3 hash.
const RENDERER_STOCK: Stock =
    Stock::Hash("f0633abf37df17124108b1e37be64645bd4b2412b0524c2f89334f22bd948464");

/// The game's own temporal upscaler, the renderer a Series X takes.
const TEMPORAL: u8 = 6;

/// The FidelityFX path, the renderer a Series S takes.
const FIDELITYFX: u8 = 7;

/// The upscaler's sizing: fourteen bytes from the console check on.
const SIZING: u32 = 0x028E_F69A;

/// The native branch's load of 1.0: ten bytes, its literal at +4.
const NATIVE_LOAD: u32 = 0x028E_F6A8;

/// The scaled branch's load of the upscaler's scale: eight bytes, its
/// displacement at +4.
const SCALED_LOAD: u32 = 0x028E_F6B2;

/// The upscaler's scale, shared with other code: checked, not written.
const UPSCALER_SCALE: u32 = 0x0615_D95C;

/// The temporal pass's scene scale, an immediate of an instruction.
const SCENE_SCALE: u32 = 0x028F_1E7E;

/// The FidelityFX quality mode whose scale the scaled branch loads as it
/// is: Quality's two thirds.
const QUALITY: u32 = 1;

/// The add of one less to the upscaler's level-of-detail bias, the log2 of
/// the scene's width over the output's: an eight-byte instruction whose one
/// lies apart and is shared with other code.
const BIAS_LESS_ONE: u32 = 0x028F_19E5;

/// An eight-byte instruction that does nothing.
const NOTHING_EIGHT: [u8; 8] = [0x0F, 0x1F, 0x84, 0, 0, 0, 0, 0];

/// The upscaler's sizing function, `(upscaler, width, height, output
/// width, output height) -> height`: it writes the size the scene is drawn
/// at, each side of the output times the scale truncated, and returns the
/// height. Its four pushes lie before the sizing's changed bytes.
pub const SIZING_FUNCTION: Function = Function {
    offset: 0x028E_F680,
    start: PUSH_R14_RSI_RDI_RBX,
    moved: &[],
};

/// The checks and writes that make the known build draw its scene at
/// `scale` of the output through its upscaler, noting FidelityFX quality
/// mode `mode`.
pub fn changes(mode: u32, scale: f32) -> (Vec<Check>, Vec<Write>) {
    let checks = vec![
        Check {
            rva: RENDERER,
            length: 8,
            stock: RENDERER_STOCK,
        },
        Check {
            rva: SIZING,
            length: 14,
            stock: Stock::Hash("2ae2ac102d12ca003cb218413ef018e4dba68fc2003654a30c1743e13a820ffd"),
        },
        Check {
            rva: NATIVE_LOAD,
            length: 10,
            stock: Stock::Hash("2579c24601d173b086a8136edf54ffd82720e6bf186f9139274bb09a45ddadf5"),
        },
        Check {
            rva: SCALED_LOAD,
            length: 8,
            stock: Stock::Hash("e218882c95d2e16163a409d55b3451519414eb87c4d6220785dc09852d4e14f4"),
        },
        Check {
            rva: UPSCALER_SCALE,
            length: 4,
            stock: Stock::Scale(&[2.0 / 3.0]),
        },
        Check {
            rva: SCENE_SCALE,
            length: 4,
            stock: Stock::Scale(&[2.0 / 3.0, 1.0]),
        },
    ];
    let [mode_byte, ..] = mode.to_le_bytes();
    let mut writes = vec![
        Write {
            rva: RENDERER,
            bytes: renderer(FIDELITYFX),
        },
        Write {
            rva: SIZING,
            bytes: vec![
                0xB8, mode_byte, 0, 0, 0, 0x41, 0x89, 0x86, 0x90, 0, 0, 0, 0xEB, 0x0A,
            ],
        },
    ];
    if mode != QUALITY {
        let literal = NATIVE_LOAD + 4;
        let displacement = i64::from(literal) - i64::from(SCALED_LOAD + 8);
        let displacement = i32::try_from(displacement).unwrap_or(0);
        writes.push(Write {
            rva: literal,
            bytes: scale.to_le_bytes().to_vec(),
        });
        writes.push(Write {
            rva: SCALED_LOAD + 4,
            bytes: displacement.to_le_bytes().to_vec(),
        });
    }
    writes.push(Write {
        rva: SCENE_SCALE,
        bytes: scale.to_le_bytes().to_vec(),
    });
    (checks, writes)
}

/// The renderer's choice made `renderer`: a move of it into `eax`, then
/// three instructions that do nothing.
fn renderer(renderer: u8) -> Vec<u8> {
    vec![0xB8, renderer, 0, 0, 0, 0x90, 0x90, 0x90]
}

/// The check and the write that make the renderer the game's own
/// temporal upscaler, renderer 6. It draws the scene at the stock two
/// thirds of the output and scales it up itself, without loading the
/// FidelityFX upscaler.
pub fn temporal_pass() -> (Check, Write) {
    (
        Check {
            rva: RENDERER,
            length: 8,
            stock: RENDERER_STOCK,
        },
        Write {
            rva: RENDERER,
            bytes: renderer(TEMPORAL),
        },
    )
}

/// The check and the write that make the level-of-detail bias the
/// FidelityFX path gives every sampler the log2 of the scene's width over
/// the output's, as DLSS asks: the add of one less becomes an instruction
/// that does nothing, the one it adds staying where other code reads it.
pub fn dlss_bias() -> (Check, Write) {
    (
        Check {
            rva: BIAS_LESS_ONE,
            length: NOTHING_EIGHT.len(),
            stock: Stock::Hash("53d3f82453f32c582ed91d7771e2a7a6a1aedd3ff546abedba5e19fd39183767"),
        },
        Write {
            rva: BIAS_LESS_ONE,
            bytes: NOTHING_EIGHT.to_vec(),
        },
    )
}

/// Whether `bytes` hold what `stock` asks.
pub fn holds(bytes: &[u8], stock: &Stock) -> bool {
    match stock {
        Stock::Hash(hash) => blake3::hash(bytes).to_hex().as_str() == *hash,
        Stock::Scale(scales) => <[u8; 4]>::try_from(bytes)
            .is_ok_and(|four| scales.iter().any(|scale| scale.to_le_bytes() == four)),
    }
}

#[cfg(test)]
mod tests {
    use std::ops::Range;

    use super::{SIZING, SIZING_FUNCTION, Stock, changes, dlss_bias, holds, temporal_pass};

    /// The sizing function's start, which a jump covers, ends before the
    /// first byte the path change writes in it.
    #[test]
    fn the_sizing_function_starts_before_its_changes() {
        let start_end = SIZING_FUNCTION.offset + SIZING_FUNCTION.start.len();
        assert!(start_end <= usize::try_from(SIZING).unwrap());
        assert_eq!(SIZING_FUNCTION.start.len(), 5);
        assert_eq!(SIZING_FUNCTION.moved, &[] as &[usize]);
    }

    /// Balanced writes its quality mode, its scale in place of the native
    /// branch's 1.0 with the scaled branch reaching it, and the scene
    /// scale; Quality leaves the branches' loads as they are.
    #[test]
    fn modes_write_their_numbers() {
        let (checks, writes) = changes(2, 0.58);
        assert_eq!(checks.len(), 6);
        assert_eq!(writes.len(), 5);
        assert_eq!(writes[1].bytes[1], 2);
        assert_eq!(writes[2].rva, 0x028E_F6AC);
        assert_eq!(writes[2].bytes, 0.58_f32.to_le_bytes());
        assert_eq!(writes[3].rva, 0x028E_F6B6);
        assert_eq!(writes[3].bytes, (-14_i32).to_le_bytes());
        assert_eq!(writes[4].bytes, 0.58_f32.to_le_bytes());
        let (_, quality) = changes(1, 2.0 / 3.0);
        assert_eq!(quality.len(), 3);
        assert_eq!(quality[1].bytes[1], 1);
    }

    /// The bias change checks the eight bytes of the add of one less
    /// against a hash and writes over them an eight-byte instruction that
    /// does nothing, which the check then refuses, so a changed image is
    /// never changed again; it lies apart from every place the path change
    /// checks or writes, in every FidelityFX quality mode.
    #[test]
    fn the_dlss_bias_drops_the_one() {
        let (check, write) = dlss_bias();
        assert_eq!((check.rva, check.length), (0x028F_19E5, 8));
        assert_eq!(write.rva, check.rva);
        assert_eq!(write.bytes, [0x0F, 0x1F, 0x84, 0, 0, 0, 0, 0]);
        let Stock::Hash(hash) = &check.stock else {
            panic!("the bias's place is checked by its hash");
        };
        assert_eq!(hash.len(), 64);
        assert!(hash.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert!(!holds(&write.bytes, &check.stock));
        let span = |rva: u32, length: usize| -> Range<u64> {
            let start = u64::from(rva);
            start..start + u64::try_from(length).unwrap()
        };
        let bias = span(check.rva, check.length);
        for (mode, scale) in [
            (0, 1.0),
            (1, 2.0 / 3.0),
            (2, 0.58),
            (3, 0.5),
            (4, 1.0 / 3.0),
        ] {
            let (checks, writes) = changes(mode, scale);
            let places = checks
                .iter()
                .map(|place| span(place.rva, place.length))
                .chain(
                    writes
                        .iter()
                        .map(|place| span(place.rva, place.bytes.len())),
                );
            for place in places {
                assert!(place.end <= bias.start || bias.end <= place.start);
            }
        }
    }

    /// The temporal pass checks the renderer's choice as the path change
    /// does and writes a move of renderer 6 where the path change moves 7,
    /// eight bytes either way.
    #[test]
    fn the_temporal_pass_takes_renderer_six() {
        let (check, write) = temporal_pass();
        let (checks, writes) = changes(2, 0.58);
        assert_eq!(check, checks[0]);
        assert_eq!(write.rva, writes[0].rva);
        assert_eq!(write.bytes, [0xB8, 6, 0, 0, 0, 0x90, 0x90, 0x90]);
        assert_eq!(writes[0].bytes, [0xB8, 7, 0, 0, 0, 0x90, 0x90, 0x90]);
    }

    /// A scale reads against its allowed values; a hash against the bytes'.
    #[test]
    fn stock_reads() {
        let two_thirds = (2.0_f32 / 3.0).to_le_bytes();
        assert!(holds(&two_thirds, &Stock::Scale(&[2.0 / 3.0, 1.0])));
        assert!(!holds(&0.5_f32.to_le_bytes(), &Stock::Scale(&[2.0 / 3.0])));
        let hash = blake3::hash(b"abc").to_hex().to_string();
        let leaked: &'static str = Box::leak(hash.into_boxed_str());
        assert!(holds(b"abc", &Stock::Hash(leaked)));
        assert!(!holds(b"abd", &Stock::Hash(leaked)));
    }
}
