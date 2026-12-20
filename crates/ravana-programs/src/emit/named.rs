//! Patches to named programs of the known build, kept as data: the
//! water's programs, on hosts whose widest wave is 32. The two tiled light
//! programs store each depth slab's light from the one lane holding the
//! tile's farthest depth, whose mask picked no lane in many tiles on such
//! hosts; every lane in the slab loop stores the same wave sums instead.
//! The tile list's lanes reserve their slots one each instead of the first
//! lane reserving the whole console wave's, whose hand-over across the two
//! host waves went wrong; and its class test sends every tile to the plain
//! list, as the list with local lights never ends its loops there. With
//! the mesh records switch, on any host, the tessellation pass stores its
//! mesh records as X by one by one, so the card can run them as made. With
//! the fog tile bounds switch, on any host, the atmospheric fog's tile
//! classifier appends no tile past its grid. With the shadow pairs switch,
//! on any host, the raster classification's two passes over the sun
//! shadow's tiles give no tile the paired-pixel class of its pair. A
//! program is known by its container's digest or short key and checked by
//! its code's length, a hash or the words a patch changes.

use crate::ShaderError;
use crate::native::{self, Stage};

/// The widest host wave the patches are for.
const PATCHED_WAVE: u32 = 32;

/// Why a translation fails when the tile list's code is not the expected
/// one.
const UNEXPECTED_TILE_LIST: &str = "the water's tile list is not the expected program";

/// A word of code a patch changes: its byte, the word expected there, and
/// the word put there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Word {
    /// Its byte in the code.
    pub(crate) at: usize,
    /// The word expected there.
    pub(crate) expected: u32,
    /// The word put there.
    pub(crate) put: u32,
}

/// A tiled light program the light-writer patch changes: its container's
/// digest, its code's length, and the three `s_and_saveexec_b64` that
/// narrow EXEC to the lane holding the farthest depth, each made an
/// `s_mov_b64` of EXEC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LightWriters {
    /// The container's digest.
    digest: [u8; 16],
    /// The code's bytes.
    length: usize,
    /// The words changed.
    words: [Word; 3],
}

/// The water's tiled light programs: the plain one, and the one with local
/// lights.
const LIGHT_WRITERS: [LightWriters; 2] = [
    LightWriters {
        digest: [
            0x24, 0x12, 0x6C, 0x14, 0xDC, 0x76, 0x19, 0xB0, 0x82, 0xEF, 0x57, 0x12, 0x96, 0x03,
            0x88, 0x90,
        ],
        length: 14_528,
        words: [
            Word {
                at: 0x2DA4,
                expected: 0xBE86_2406,
                put: 0xBE86_047E,
            },
            Word {
                at: 0x31C0,
                expected: 0xBE98_2400,
                put: 0xBE98_047E,
            },
            Word {
                at: 0x3644,
                expected: 0xBE98_2400,
                put: 0xBE98_047E,
            },
        ],
    },
    LightWriters {
        digest: [
            0x70, 0x99, 0xA5, 0x7F, 0xDE, 0xD1, 0x42, 0x61, 0x3B, 0x44, 0xF4, 0x10, 0x46, 0x3D,
            0x6B, 0xE6,
        ],
        length: 22_592,
        words: [
            Word {
                at: 0x4D20,
                expected: 0xBE86_244A,
                put: 0xBE86_047E,
            },
            Word {
                at: 0x5128,
                expected: 0xBE98_244A,
                put: 0xBE98_047E,
            },
            Word {
                at: 0x55A8,
                expected: 0xBE98_244A,
                put: 0xBE98_047E,
            },
        ],
    },
];

/// The tile list's container digest.
const TILE_LIST: [u8; 16] = [
    0xF5, 0xD1, 0x0C, 0xDE, 0x74, 0x33, 0x37, 0x82, 0xF3, 0x0F, 0x9B, 0xB5, 0x56, 0xC0, 0x73, 0xD4,
];

/// The tile list's code bytes.
const TILE_LIST_LENGTH: usize = 2112;

/// The FNV-1a 64 hash of the tile list's code.
const TILE_LIST_HASH: u64 = 0x377A_8D97_4FB8_631F;

/// The byte of the move whose source, made the inline 1, gives each lane
/// a count of one.
const UNIT_MOVE: usize = 0x6C4;

/// The byte of the word the rewritten regions are filled with.
const FILLER: usize = 0x6D8;

/// A region the tile-append rewrite writes: its bytes, and the spans of the
/// original code kept after the unit move, in order; the rest of it is
/// filled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Region {
    /// Its first byte.
    start: usize,
    /// The byte past it.
    end: usize,
    /// The spans of the original code it keeps, first and past bytes.
    kept: &'static [(usize, usize)],
}

/// The regions the tile-append rewrite writes.
const APPEND_REGIONS: [Region; 2] = [
    Region {
        start: 0x6A8,
        end: 0x704,
        kept: &[(0x6DC, 0x6E4), (0x6F0, 0x6F4)],
    },
    Region {
        start: 0x70C,
        end: 0x774,
        kept: &[
            (0x740, 0x748),
            (0x74C, 0x754),
            (0x75C, 0x760),
            (0x770, 0x774),
        ],
    },
];

/// The class test that sends tiles without local lights to the plain
/// list: `v_cmpx_eq_u32` of inline 0 and v10, made a test of v10 against
/// itself, true for every lane.
const CLASS_TEST: Word = Word {
    at: 0x6A0,
    expected: 0x7DA4_1480,
    put: 0x7DA4_150A,
};

/// The FNV-1a 64 offset basis.
const FNV_BASIS: u64 = 0xCBF2_9CE4_8422_2325;

/// The FNV-1a 64 prime.
const FNV_PRIME: u64 = 0x0100_0000_01B3;

/// Which water patches are on: each unless its switch is `0`, spaces
/// around it ignored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WaterSwitches {
    /// Every lane in the tiled light programs' slab loops stores.
    pub light_writers: bool,
    /// The tile list's lanes reserve their slots one each.
    pub tile_append: bool,
    /// The tile list sends every tile to the plain list.
    pub local_plain: bool,
}

impl Default for WaterSwitches {
    fn default() -> Self {
        Self {
            light_writers: true,
            tile_append: true,
            local_plain: true,
        }
    }
}

impl WaterSwitches {
    /// The switches the texts of the light-writer, tile-append and
    /// local-to-plain switches make.
    pub fn parse(
        light_writers: Option<&str>,
        tile_append: Option<&str>,
        local_plain: Option<&str>,
    ) -> Self {
        let on = |text: Option<&str>| text.map(str::trim) != Some("0");
        Self {
            light_writers: on(light_writers),
            tile_append: on(tile_append),
            local_plain: on(local_plain),
        }
    }
}

/// Which water patches a program was given.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Patched {
    /// The light-writer patch.
    pub light_writers: bool,
    /// The tile-append rewrite.
    pub tile_append: bool,
    /// The local-to-plain rewrite.
    pub local_plain: bool,
}

/// `program`, of the console container whose digest is `digest`, with the
/// water patches for a host whose widest wave has `widest` lanes, as
/// `switches` allow, and which patches it was given: on hosts of 32-lane
/// waves the tile list's tile-append and then local-to-plain rewrites,
/// then the light-writer patch, which leaves any program it does not know
/// as it is; none where no patch applies.
///
/// # Errors
///
/// Returns [`ShaderError::Malformed`] when the tile list is not a wave64
/// compute program of the expected code, so a rewrite of other bytes
/// cannot pass unseen.
pub fn patch_water(
    digest: [u8; 16],
    program: &native::Program,
    widest: u32,
    switches: WaterSwitches,
) -> Result<Option<(native::Program, Patched)>, ShaderError> {
    let named = digest == TILE_LIST || LIGHT_WRITERS.iter().any(|writers| writers.digest == digest);
    if widest != PATCHED_WAVE || !named {
        return Ok(None);
    }
    let mut patched = Patched::default();
    let mut code = program.code.clone();
    if digest == TILE_LIST {
        if switches.tile_append {
            let expected = program.stage == Stage::Cs
                && program.wave64
                && code.len() == TILE_LIST_LENGTH
                && fnv1a64(&code) == TILE_LIST_HASH;
            if !expected {
                return Err(ShaderError::Malformed(UNEXPECTED_TILE_LIST));
            }
            append_each(&mut code).ok_or(ShaderError::Malformed(UNEXPECTED_TILE_LIST))?;
            patched.tile_append = true;
        }
        if switches.local_plain {
            let expected = code.len() == TILE_LIST_LENGTH
                && word_at(&code, CLASS_TEST.at) == Some(CLASS_TEST.expected);
            if !expected {
                return Err(ShaderError::Malformed(UNEXPECTED_TILE_LIST));
            }
            put_word(&mut code, CLASS_TEST.at, CLASS_TEST.put);
            patched.local_plain = true;
        }
    }
    if switches.light_writers
        && program.stage == Stage::Cs
        && program.wave64
        && let Some(writers) = LIGHT_WRITERS.iter().find(|writers| {
            writers.digest == digest
                && writers.length == code.len()
                && writers
                    .words
                    .iter()
                    .all(|word| word_at(&code, word.at) == Some(word.expected))
        })
    {
        for word in writers.words {
            put_word(&mut code, word.at, word.put);
        }
        patched.light_writers = true;
    }
    if patched == Patched::default() {
        return Ok(None);
    }
    let mut made = program.clone();
    made.code = code;
    Ok(Some((made, patched)))
}

/// The tile-append rewrite of the tile list's `code`: each region becomes
/// the unit move, the spans of the original code it keeps, and the filler;
/// none when the code is too short for it.
fn append_each(code: &mut [u8]) -> Option<()> {
    let original = code.to_vec();
    let mut unit: [u8; 4] = original.get(UNIT_MOVE..UNIT_MOVE + 4)?.try_into().ok()?;
    unit[0] |= 1;
    let filler = original.get(FILLER..FILLER + 4)?;
    for Region { start, end, kept } in APPEND_REGIONS {
        let mut bytes = unit.to_vec();
        for &(from, to) in kept {
            bytes.extend_from_slice(original.get(from..to)?);
        }
        while bytes.len() < end - start {
            bytes.extend_from_slice(filler);
        }
        code.get_mut(start..end)?
            .copy_from_slice(bytes.get(..end - start)?);
    }
    Some(())
}

/// A compute program a patch of words changes: its short key, its code's
/// length, and the words changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct KeyedWords {
    /// Its container's short key.
    key: u64,
    /// The code's bytes.
    length: usize,
    /// The words changed.
    words: &'static [Word],
}

/// The tessellation pass, which stores each batch's mesh record as X, 0,
/// 0, 0 at 0x24c: its two moves of inline 0 into the record's Y and Z,
/// made moves of inline 1.
const MESH_RECORDS: KeyedWords = KeyedWords {
    key: 0x792A_F18F_4CA4_C474,
    length: 768,
    words: &[
        Word {
            at: 0x1C4,
            expected: 0x7E0A_0280,
            put: 0x7E0A_0281,
        },
        Word {
            at: 0x1C8,
            expected: 0x7E0C_0280,
            put: 0x7E0C_0281,
        },
    ],
};

/// The atmospheric fog's tile classifier, `CS_GenerateRayCoords`: each
/// group of 8 by 8 pixels appends the 2 by 2 tiles of 4 by 4 pixels it
/// covers, one lane a tile, to one of two lists in one buffer, the second
/// from the grid's tile count `w * h` on, an atomic add on the list's
/// counter giving each its place. Where the grid's tiles are an odd number
/// along a side, the last group along it covers tiles past the grid, which
/// take places too: the first list can run past `w * h` into the second's
/// places and write over its tiles, which are then never made, their fog
/// left as the frame before's. The patch loads `w` and `h` into `s12` and
/// `s13` where the lists' code begins, in the words of the jump over the
/// program's end, which goes to the end itself where no lane appends; and
/// before the add takes each lane whose tile lies past the grid out of
/// `EXEC`: its row against `h` in place of the wait for the group's memory,
/// which moves up in place of the move of 0 into the stored second dword;
/// its column, packed above the row, against `w` shifted up as far, in the
/// words of the size's reload; the move of 0 in place of the inversion of
/// the list's choice, folded into the choice. The list's stride is then
/// `w * h` of `s12` and `s13`. Every other word stays where it was.
const FOG_TILES: KeyedWords = KeyedWords {
    key: 0x022E_B453_1DA1_421B,
    length: 2240,
    words: &[
        Word {
            at: 0x708,
            expected: 0xBF88_0001,
            put: 0xBF88_002A,
        },
        Word {
            at: 0x70C,
            expected: 0xBF82_0002,
            put: 0xF424_0318,
        },
        Word {
            at: 0x710,
            expected: 0xBF81_0000,
            put: 0xFA00_0B90,
        },
        Word {
            at: 0x750,
            expected: 0x7E02_0280,
            put: 0xBF8C_C07F,
        },
        Word {
            at: 0x75C,
            expected: 0xBF8C_C07F,
            put: 0x7DA8_0A0D,
        },
        Word {
            at: 0x770,
            expected: 0x0011_0280,
            put: 0x0011_0081,
        },
        Word {
            at: 0x774,
            expected: 0xF424_0118,
            put: 0x8F0E_900C,
        },
        Word {
            at: 0x778,
            expected: 0xFA00_0B90,
            put: 0x7DA8_000E,
        },
        Word {
            at: 0x77C,
            expected: 0x3A04_0481,
            put: 0x7E02_0280,
        },
        Word {
            at: 0x798,
            expected: 0x9304_0405,
            put: 0x9304_0C0D,
        },
    ],
};

/// The word forming the paired-pixel predicate of the raster
/// classification's two passes over the sun shadow's tiles,
/// `s_and_b64 s[4:5], s[4:5], s[8:9]`: the lanes whose tile word has bit 9
/// clear, and those whose word has bit 4 set or whose constants' word 0
/// has the flag in bit 8. A live tile where it is set takes the
/// paired-pixel class of its pair, 2, 3, 5, 11, 12 or 14, in place of 0,
/// 1, 4, 9, 10 or 13; a tile of class 6 or 15 has no pair.
const PAIRS_PREDICATE: u32 = 0x8784_0804;

/// `s_mov_b64 s[4:5], 0` in place of the predicate: no tile takes a
/// paired-pixel class. The condition code the predicate set is written
/// again in both passes before anything reads it.
const NO_PAIRS: u32 = 0xBE84_0480;

/// The raster classification's count of each class's tiles in each group,
/// its predicate at 0x1c8.
const PAIRS_COUNT: KeyedWords = KeyedWords {
    key: 0xEAE3_498E_6553_AFA8,
    length: 4864,
    words: &[Word {
        at: 0x1C8,
        expected: PAIRS_PREDICATE,
        put: NO_PAIRS,
    }],
};

/// Its sort of the tiles into the lists of their classes, its predicate
/// at 0x1c4.
const PAIRS_LISTS: KeyedWords = KeyedWords {
    key: 0xB8F3_F797_9D6B_BC50,
    length: 4544,
    words: &[Word {
        at: 0x1C4,
        expected: PAIRS_PREDICATE,
        put: NO_PAIRS,
    }],
};

/// Whether `program`, of the console container whose short key is `key`,
/// is one of the raster classification's two passes over the sun shadow's
/// tiles and was made to give no tile the paired-pixel class of its pair:
/// both passes alike, so each class's list holds as many tiles as the
/// count made room for. Any other program, or one of these with other
/// code, is left as it is.
pub fn shadow_pairs_off(key: u64, program: &mut native::Program) -> bool {
    [PAIRS_COUNT, PAIRS_LISTS]
        .iter()
        .any(|patch| patched_words(patch, key, program))
}

/// Whether `program`, of the console container whose short key is `key`,
/// is the compute program `patch` names with the code it expects, the
/// patch's words then put in its code; any other program is left as it
/// is.
fn patched_words(patch: &KeyedWords, key: u64, program: &mut native::Program) -> bool {
    let known = key == patch.key
        && program.stage == Stage::Cs
        && program.code.len() == patch.length
        && patch
            .words
            .iter()
            .all(|word| word_at(&program.code, word.at) == Some(word.expected));
    if known {
        for word in patch.words {
            put_word(&mut program.code, word.at, word.put);
        }
    }
    known
}

/// Whether `program`, of the console container whose short key is `key`,
/// is the atmospheric fog's tile classifier and was made to take each lane
/// whose tile lies past the grid out of its lists before it takes a place:
/// the grid's size loaded where the lists' code begins, the tile's row and
/// its packed column tested against it before the add. Any other program,
/// or this one with other code, is left as it is.
pub fn bounded_fog_tiles(key: u64, program: &mut native::Program) -> bool {
    patched_words(&FOG_TILES, key, program)
}

/// Whether `program`, of the console container whose short key is `key`,
/// is the tessellation pass and was made to store its mesh records as X
/// by one by one, which the console's mesh dispatch reads as it reads X
/// with Y and Z 0, so the card can run them as made: its moves of 0 into
/// each record's Y and Z made moves of 1. Any other program, or this one
/// with other code, is left as it is.
pub fn whole_mesh_records(key: u64, program: &mut native::Program) -> bool {
    patched_words(&MESH_RECORDS, key, program)
}

/// The little-endian word of `code` at byte `at`; none past its end.
pub(crate) fn word_at(code: &[u8], at: usize) -> Option<u32> {
    let bytes = code.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}

/// Puts `word` at byte `at` of `code`, where it fits.
pub(crate) fn put_word(code: &mut [u8], at: usize, word: u32) {
    if let Some(place) = at.checked_add(4).and_then(|end| code.get_mut(at..end)) {
        place.copy_from_slice(&word.to_le_bytes());
    }
}

/// The FNV-1a 64 hash of `bytes`.
pub(crate) fn fnv1a64(bytes: &[u8]) -> u64 {
    bytes.iter().fold(FNV_BASIS, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(FNV_PRIME)
    })
}

#[cfg(test)]
mod tests {
    use super::{
        APPEND_REGIONS, CLASS_TEST, FILLER, KeyedWords, LIGHT_WRITERS, NO_PAIRS, PAIRS_COUNT,
        PAIRS_LISTS, PAIRS_PREDICATE, Patched, Region, TILE_LIST, TILE_LIST_LENGTH, UNIT_MOVE,
        WaterSwitches, append_each, fnv1a64, patch_water, shadow_pairs_off, word_at,
    };
    use crate::ShaderError;
    use crate::native::{self, Dispatch, Stage, StageIo};

    /// A compute program of `code`, in waves of 64 where `wave64`.
    fn compute(code: Vec<u8>, wave64: bool) -> native::Program {
        native::Program {
            stage: Stage::Cs,
            wave64,
            vgprs: 32,
            sgprs: 32,
            lds_bytes: 0,
            layout: Vec::new(),
            bindings: Vec::new(),
            io: StageIo::Compute(Dispatch {
                rsrc2: 0,
                threads: [64, 1, 1],
            }),
            code,
        }
    }

    /// Code of `length` bytes, each its place's low byte.
    fn numbered(length: usize) -> Vec<u8> {
        (0..length).map(|place| place.to_le_bytes()[0]).collect()
    }

    /// FNV-1a 64 of nothing is its basis, and of `a` the known value.
    #[test]
    fn hashes_as_fnv1a64() {
        assert_eq!(fnv1a64(b""), 0xCBF2_9CE4_8422_2325);
        assert_eq!(fnv1a64(b"a"), 0xAF63_DC4C_8601_EC8C);
        assert_eq!(fnv1a64(b"foobar"), 0x8594_4171_F739_67E8);
    }

    /// Spec 12 3.22, light writers: each tiled light program of the exact
    /// length whose three words match, in waves of 64 on a host of 32-lane
    /// waves, comes back with the three words changed and nothing else; a
    /// word that differs, another length, another digest, a program in
    /// waves of 32, a host of 64-lane waves or the switch off give none.
    #[test]
    fn light_writers_change_three_words() {
        for writers in LIGHT_WRITERS {
            let mut code = numbered(writers.length);
            for word in writers.words {
                code[word.at..word.at + 4].copy_from_slice(&word.expected.to_le_bytes());
            }
            let program = compute(code.clone(), true);
            let (made, patched) =
                patch_water(writers.digest, &program, 32, WaterSwitches::default())
                    .unwrap()
                    .unwrap();
            assert_eq!(
                patched,
                Patched {
                    light_writers: true,
                    ..Patched::default()
                }
            );
            let mut expected = code.clone();
            for word in writers.words {
                expected[word.at..word.at + 4].copy_from_slice(&word.put.to_le_bytes());
            }
            assert_eq!(made.code, expected);
            let off = WaterSwitches {
                light_writers: false,
                ..WaterSwitches::default()
            };
            let mut other = writers.digest;
            other[0] ^= 1;
            let mut wrong = code.clone();
            wrong[writers.words[1].at] ^= 1;
            let cases = [
                (
                    writers.digest,
                    compute(wrong, true),
                    32,
                    WaterSwitches::default(),
                ),
                (
                    writers.digest,
                    compute(code[4..].to_vec(), true),
                    32,
                    WaterSwitches::default(),
                ),
                (
                    other,
                    compute(code.clone(), true),
                    32,
                    WaterSwitches::default(),
                ),
                (
                    writers.digest,
                    compute(code.clone(), false),
                    32,
                    WaterSwitches::default(),
                ),
                (
                    writers.digest,
                    compute(code.clone(), true),
                    64,
                    WaterSwitches::default(),
                ),
                (writers.digest, compute(code.clone(), true), 32, off),
            ];
            for (digest, program, widest, switches) in cases {
                assert_eq!(patch_water(digest, &program, widest, switches), Ok(None));
            }
        }
    }

    /// Spec 12 7.2, the tile-append rewrite: each region holds the unit
    /// move with its source made the inline 1, the spans of the original
    /// code it keeps, then the filler; bytes outside the regions keep
    /// their values.
    #[test]
    fn tile_append_rewrites_two_regions() {
        let original = numbered(TILE_LIST_LENGTH);
        let mut code = original.clone();
        append_each(&mut code).unwrap();
        let mut unit = original[UNIT_MOVE..UNIT_MOVE + 4].to_vec();
        unit[0] |= 1;
        let filler = &original[FILLER..FILLER + 4];
        for Region { start, end, kept } in APPEND_REGIONS {
            let mut expected = unit.clone();
            for &(from, to) in kept {
                expected.extend_from_slice(&original[from..to]);
            }
            while expected.len() < end - start {
                expected.extend_from_slice(filler);
            }
            assert_eq!(&code[start..end], &expected[..end - start]);
        }
        let outside = |place: usize| {
            APPEND_REGIONS
                .iter()
                .all(|region| place < region.start || place >= region.end)
        };
        for place in (0..TILE_LIST_LENGTH).filter(|&place| outside(place)) {
            assert_eq!(code[place], original[place], "byte {place:#x}");
        }
    }

    /// Spec 12 3.22, the tile list: a program whose code is not the expected
    /// one fails the translation for the tile-append rewrite, and for the
    /// local-to-plain rewrite where its class test is not the expected word;
    /// with the class test there and the tile-append switch off, the class
    /// test is made true for every lane; with both switches off, or on a
    /// host of 64-lane waves, there is no patch.
    #[test]
    fn tile_list_checks_its_code() {
        let unexpected = Err(ShaderError::Malformed(super::UNEXPECTED_TILE_LIST));
        let mut code = numbered(TILE_LIST_LENGTH);
        let program = compute(code.clone(), true);
        assert_eq!(
            patch_water(TILE_LIST, &program, 32, WaterSwitches::default()),
            unexpected
        );
        let plain_only = WaterSwitches {
            tile_append: false,
            ..WaterSwitches::default()
        };
        assert_eq!(patch_water(TILE_LIST, &program, 32, plain_only), unexpected);
        code[CLASS_TEST.at..CLASS_TEST.at + 4].copy_from_slice(&CLASS_TEST.expected.to_le_bytes());
        let program = compute(code.clone(), true);
        let (made, patched) = patch_water(TILE_LIST, &program, 32, plain_only)
            .unwrap()
            .unwrap();
        assert!(patched.local_plain && !patched.tile_append);
        assert_eq!(word_at(&made.code, CLASS_TEST.at), Some(CLASS_TEST.put));
        let none = WaterSwitches {
            light_writers: true,
            tile_append: false,
            local_plain: false,
        };
        for (widest, switches) in [(32, none), (64, WaterSwitches::default())] {
            assert_eq!(patch_water(TILE_LIST, &program, widest, switches), Ok(None));
        }
    }

    /// Each water switch is on unless its text is 0, spaces around it
    /// ignored.
    #[test]
    fn reads_the_water_switches() {
        assert_eq!(
            WaterSwitches::parse(None, None, None),
            WaterSwitches::default()
        );
        let parsed = WaterSwitches::parse(Some(" 0 "), Some("1"), Some("no"));
        assert_eq!(
            parsed,
            WaterSwitches {
                light_writers: false,
                tile_append: true,
                local_plain: true,
            }
        );
        let parsed = WaterSwitches::parse(Some(""), Some("0"), Some("0"));
        assert_eq!(
            parsed,
            WaterSwitches {
                light_writers: true,
                tile_append: false,
                local_plain: false,
            }
        );
    }

    /// Code of the length `patch` expects, each byte its place's low byte,
    /// holding at each place the word it expects there.
    fn expected_code(patch: &KeyedWords) -> Vec<u8> {
        let mut code = numbered(patch.length);
        for word in patch.words {
            code[word.at..word.at + 4].copy_from_slice(&word.expected.to_le_bytes());
        }
        code
    }

    /// The shadow pairs patch: each pass of the classification, known by
    /// its key and its code's length, with the predicate at its place,
    /// comes back with that one word made a move of 0 and every other byte
    /// as it was; the predicate one bit off, the predicate at the other
    /// pass's place, code a word longer or shorter, another key, the other
    /// pass's key or a program of another stage are left as they were.
    #[test]
    fn shadow_pairs_change_one_word_in_each_pass() {
        for (patch, other) in [(PAIRS_COUNT, PAIRS_LISTS), (PAIRS_LISTS, PAIRS_COUNT)] {
            let &[word] = patch.words else {
                panic!("the patch of {:016x} changes one word", patch.key);
            };
            assert_eq!((word.expected, word.put), (PAIRS_PREDICATE, NO_PAIRS));
            let code = expected_code(&patch);
            let mut program = compute(code.clone(), true);
            assert!(shadow_pairs_off(patch.key, &mut program));
            let mut expected = code.clone();
            expected[word.at..word.at + 4].copy_from_slice(&NO_PAIRS.to_le_bytes());
            assert_eq!(program.code, expected);
            let mut off_by_a_bit = code.clone();
            off_by_a_bit[word.at] ^= 1;
            let mut moved = numbered(patch.length);
            let elsewhere = other.words[0].at;
            moved[elsewhere..elsewhere + 4].copy_from_slice(&PAIRS_PREDICATE.to_le_bytes());
            let mut longer = code.clone();
            longer.extend_from_slice(&[0; 4]);
            let shorter = code[..code.len() - 4].to_vec();
            let cases = [
                (patch.key, compute(off_by_a_bit, true)),
                (patch.key, compute(moved, true)),
                (patch.key, compute(longer, true)),
                (patch.key, compute(shorter, true)),
                (patch.key ^ 1, compute(code.clone(), true)),
                (other.key, compute(code.clone(), true)),
                (
                    patch.key,
                    native::Program {
                        stage: Stage::Ps,
                        ..compute(code.clone(), true)
                    },
                ),
            ];
            for (key, mut program) in cases {
                let before = program.clone();
                assert!(!shadow_pairs_off(key, &mut program), "{key:016x}");
                assert_eq!(program, before, "{key:016x}");
            }
        }
    }

    /// The game's two passes, read from its archive where `RAVANA_GAME_DIR`
    /// names the dump, are the programs the patch knows: each one's console
    /// code holds `s_and_b64 s[4:5], s[4:5], s[8:9]` at the patch's place
    /// and comes back with that instruction made `s_mov_b64 s[4:5], 0` and
    /// every other word as it was. Skipped without the archive.
    #[test]
    fn shadow_pairs_change_the_games_passes() {
        let passes = [
            ("eae3498e6553afa8", PAIRS_COUNT),
            ("b8f3f7979d6bbc50", PAIRS_LISTS),
        ];
        for (short, patch) in passes {
            let Some(container) = crate::replace::card::console(short) else {
                return;
            };
            let key = crate::lift::key(&container);
            assert_eq!(key, patch.key, "{short}");
            let program = crate::emit::translate::translated_program(&container).unwrap();
            let at = patch.words[0].at;
            let text = |code: &[u8]| {
                crate::isa::instruction(code, at)
                    .unwrap()
                    .text(program.wave64)
            };
            assert_eq!(
                text(&program.code),
                "s_and_b64 s[4:5], s[4:5], s[8:9]",
                "{short}"
            );
            let mut patched = program.clone();
            assert!(shadow_pairs_off(key, &mut patched), "{short}");
            assert_eq!(text(&patched.code), "s_mov_b64 s[4:5], 0", "{short}");
            let changed: Vec<usize> = program
                .code
                .as_chunks::<4>()
                .0
                .iter()
                .zip(patched.code.as_chunks::<4>().0)
                .enumerate()
                .filter(|(_, (before, after))| before != after)
                .map(|(place, _)| place * 4)
                .collect();
            assert_eq!(changed, [at], "{short}");
        }
    }
}
