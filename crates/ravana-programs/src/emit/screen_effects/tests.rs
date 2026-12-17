//! The screen effects: the switches that leave each out, a program the
//! table lists changed only where its effect is left out and only where
//! every word it changes holds the word the table gives, the table's
//! entries and the instructions their words make, and, where
//! `RAVANA_GAME_DIR` names the game, every program the table lists found in
//! its archive with the words the table gives, translated with its effects
//! left out to a program the validator takes.

use std::collections::BTreeMap;

use super::table::LISTED;
use super::{
    EffectsLeftOut, Listed, ScreenEffects, drawn, drawn_in, leave_out, leave_out_in, left_out_by,
    left_out_of,
};
use crate::archive;
use crate::container::Tag;
use crate::container::tests::build;
use crate::dxil::tests::signed;
use crate::emit::named::{Word, fnv1a64};
use crate::emit::switches::lower_switches;
use crate::emit::translate::{translate, translated_program};
use crate::isa::{self, Encoding};
use crate::native::tests::{fssm, part};
use crate::native::{self, Stage};

/// The `XDAT` kind of a plain FSSM blob.
const FSSM_BLOB: u32 = 0x0c;

/// The test program's compare of its flag with 0, `s_cmp_eq_u32 s11, 0`,
/// and the compare of 0 with 0 put there.
const COMPARE: Word = Word {
    at: 0x10,
    expected: 0xBF06_800B,
    put: 0xBF06_8080,
};

/// The test program's operands of a median, `v6`, `s27` and a literal,
/// and the same with the first two the inline 0.
const OPERANDS: Word = Word {
    at: 0x24,
    expected: 0x03FC_3706,
    put: 0x03FD_0080,
};

/// The bytes of the test program's code.
const CODE_BYTES: usize = 128;

/// The test program's code: each dword its place's number, but the
/// compare and the operands at their bytes.
fn code() -> Vec<u8> {
    let mut code: Vec<u8> = (0..u32::try_from(CODE_BYTES / 4).unwrap())
        .flat_map(u32::to_le_bytes)
        .collect();
    for word in [COMPARE, OPERANDS] {
        code[word.at..word.at + 4].copy_from_slice(&word.expected.to_le_bytes());
    }
    code
}

/// `code` with `word`'s put word at its byte.
fn with(code: &[u8], word: Word) -> Vec<u8> {
    let mut changed = code.to_vec();
    changed[word.at..word.at + 4].copy_from_slice(&word.put.to_le_bytes());
    changed
}

/// The program part holding a pixel program of `code` alone.
fn pixel_part(code: &[u8]) -> Vec<u8> {
    part(&[(FSSM_BLOB, &fssm(&[(Stage::Ps, code)]))])
}

/// The pixel program of `code`.
fn program(code: &[u8]) -> native::Program {
    native::programs(&pixel_part(code)).unwrap().remove(0)
}

/// A table listing the program of `code` as drawing the vignette, by its
/// compare, and the depth of field, by its operands.
fn table(code: &[u8]) -> [Listed; 2] {
    let hash = fnv1a64(code);
    [
        Listed {
            effect: ScreenEffects::VIGNETTE,
            length: code.len(),
            hash,
            words: &[COMPARE],
        },
        Listed {
            effect: ScreenEffects::DEPTH_OF_FIELD,
            length: code.len(),
            hash,
            words: &[OPERANDS],
        },
    ]
}

/// The effects left out where the switches `pairs` names are set to their
/// texts.
fn read(pairs: &[(&str, &str)]) -> ScreenEffects {
    lower_switches(|name| {
        pairs
            .iter()
            .find(|(switch, _)| *switch == name)
            .map(|(_, text)| String::from(*text))
    })
    .effects_out
}

/// Each effect is left out where its switch is `0`, spaces around it
/// ignored, and kept unset, at `1` or at any other text; the lowering's
/// switches carry them, none unset and all four where every switch is
/// `0`; only the four are the effects' switches.
#[test]
fn each_switch_at_0_leaves_its_effect_out() {
    assert_eq!(read(&[]), ScreenEffects::NONE);
    for (effect, switch, _) in ScreenEffects::EACH {
        assert_eq!(read(&[(switch, "0")]), effect, "{switch}");
        assert_eq!(read(&[(switch, " 0 ")]), effect, "{switch}");
        for kept in ["1", "", "off", "00"] {
            assert_eq!(read(&[(switch, kept)]), ScreenEffects::NONE, "{switch}");
        }
        assert!(ScreenEffects::switch(switch));
    }
    let all: Vec<(&str, &str)> = ScreenEffects::EACH
        .iter()
        .map(|&(_, switch, _)| (switch, "0"))
        .collect();
    assert_eq!(read(&all), ScreenEffects::ALL);
    assert_eq!(
        lower_switches(|_| Some(String::from("0"))).effects_out,
        ScreenEffects::ALL
    );
    assert!(!ScreenEffects::switch("RAVANA_NAN_SCRUB"));
}

/// A set of effects reads as their names, a comma between two, or as
/// `none`; its bits read back, none where a bit names no effect.
#[test]
fn names_the_effects() {
    assert_eq!(ScreenEffects::NONE.to_string(), "none");
    assert_eq!(
        ScreenEffects::VIGNETTE
            .union(ScreenEffects::HEAT_HAZE)
            .to_string(),
        "vignette, heat haze"
    );
    assert_eq!(
        ScreenEffects::ALL.to_string(),
        "vignette, depth of field, heat haze, dark edges"
    );
    for bits in 0..=15 {
        assert_eq!(
            ScreenEffects::of_bits(bits).map(ScreenEffects::bits),
            Some(bits)
        );
    }
    assert_eq!(ScreenEffects::of_bits(16), None);
    let both = ScreenEffects::DARK_EDGES.union(ScreenEffects::DEPTH_OF_FIELD);
    assert!(both.contains(ScreenEffects::DARK_EDGES) && !both.contains(ScreenEffects::ALL));
    assert_eq!(
        both.intersection(ScreenEffects::DEPTH_OF_FIELD.union(ScreenEffects::VIGNETTE)),
        ScreenEffects::DEPTH_OF_FIELD
    );
}

/// A program the table lists as drawing the vignette and the depth of
/// field is changed only where the switch of one of them is `0`: unset,
/// at `1` or with another effect's switch at `0` its code stays the
/// console's; with the vignette's at `0` its compare alone is changed, and
/// with both at `0` its operands too.
#[test]
fn a_listed_program_is_changed_only_with_its_switch_at_0() {
    let code = code();
    let table = table(&code);
    let left = |out: ScreenEffects| {
        let mut made = program(&code);
        let done = leave_out_in(&table, &mut made, out);
        (made.code, done)
    };
    for kept in [
        read(&[]),
        read(&[("RAVANA_VIGNETTE", "1")]),
        read(&[("RAVANA_HEAT_HAZE", "0"), ("RAVANA_DARK_EDGES", "0")]),
    ] {
        assert_eq!(left(kept), (code.clone(), None));
    }
    assert_eq!(
        left(read(&[("RAVANA_VIGNETTE", "0")])),
        (
            with(&code, COMPARE),
            Some(EffectsLeftOut::Changed(ScreenEffects::VIGNETTE))
        )
    );
    assert_eq!(
        left(read(&[
            ("RAVANA_VIGNETTE", "0"),
            ("RAVANA_DEPTH_OF_FIELD", "0")
        ])),
        (
            with(&with(&code, COMPARE), OPERANDS),
            Some(EffectsLeftOut::Changed(
                ScreenEffects::VIGNETTE.union(ScreenEffects::DEPTH_OF_FIELD)
            ))
        )
    );
}

/// A program of the length and hash the table lists, a word of which is
/// not the word it gives, is left as it is, noted as kept, though the
/// other effect's word holds; leaving out the effect whose words hold
/// alone changes it. A program of another length or hash is not listed.
#[test]
fn a_program_whose_words_differ_is_left_alone() {
    let mut other = code();
    other[OPERANDS.at] ^= 1;
    let listed = table(&other);
    let mut made = program(&other);
    assert_eq!(
        leave_out_in(&listed, &mut made, ScreenEffects::ALL),
        Some(EffectsLeftOut::Kept(
            ScreenEffects::VIGNETTE.union(ScreenEffects::DEPTH_OF_FIELD)
        ))
    );
    assert_eq!(made.code, other);
    assert_eq!(
        leave_out_in(&listed, &mut made, ScreenEffects::VIGNETTE),
        Some(EffectsLeftOut::Changed(ScreenEffects::VIGNETTE))
    );
    assert_eq!(made.code, with(&other, COMPARE));
    let console = code();
    let listed = table(&console);
    for unlisted in [console[4..].to_vec(), with(&console, COMPARE)] {
        let mut made = program(&unlisted);
        assert_eq!(drawn_in(&listed, &unlisted), ScreenEffects::NONE);
        assert_eq!(leave_out_in(&listed, &mut made, ScreenEffects::ALL), None);
        assert_eq!(made.code, unlisted);
    }
}

/// The effects a container's program draws, of those left out, are those
/// the table lists it as drawing: none where none is left out, where its
/// container is none or holds no program the translation takes.
#[test]
fn a_container_draws_the_effects_listed_for_its_program() {
    let code = code();
    let table = table(&code);
    let data = build(&[(Tag::DXIL, &pixel_part(&code))]);
    assert_eq!(
        left_out_of(&data, ScreenEffects::ALL, &table),
        ScreenEffects::VIGNETTE.union(ScreenEffects::DEPTH_OF_FIELD)
    );
    assert_eq!(
        left_out_of(&data, ScreenEffects::DEPTH_OF_FIELD, &table),
        ScreenEffects::DEPTH_OF_FIELD
    );
    assert_eq!(
        left_out_of(&data, ScreenEffects::HEAT_HAZE, &table),
        ScreenEffects::NONE
    );
    assert_eq!(
        left_out_of(&data, ScreenEffects::NONE, &table),
        ScreenEffects::NONE
    );
    let geometry = build(&[(
        Tag::DXIL,
        &part(&[(FSSM_BLOB, &fssm(&[(Stage::Gs, &code)]))]),
    )]);
    for unread in [geometry.as_slice(), b"no container".as_slice()] {
        assert_eq!(
            left_out_of(unread, ScreenEffects::ALL, &table),
            ScreenEffects::NONE
        );
    }
    assert_eq!(left_out_by(&data, ScreenEffects::ALL), ScreenEffects::NONE);
}

/// The table lists 32 programs in 44 entries: 13 drawing the vignette, 12
/// the depth of field, 6 the heat haze and 13 the dark edges, 12 of the
/// last also drawing the vignette. Each word lies whole in its program's
/// code and changes it, and no two entries of a program change one word.
#[test]
fn the_table_lists_32_programs() {
    let mut programs: BTreeMap<(usize, u64), Vec<usize>> = BTreeMap::new();
    let mut counts: BTreeMap<u8, usize> = BTreeMap::new();
    for entry in &LISTED {
        assert!(entry.length.is_multiple_of(4) && !entry.words.is_empty());
        *counts.entry(entry.effect.bits()).or_default() += 1;
        let sites = programs.entry((entry.length, entry.hash)).or_default();
        for word in entry.words {
            assert!(word.at.is_multiple_of(4) && word.at + 4 <= entry.length);
            assert_ne!(word.expected, word.put);
            assert!(!sites.contains(&word.at), "{:#x}", word.at);
            sites.push(word.at);
        }
    }
    assert_eq!(LISTED.len(), 44);
    assert_eq!(programs.len(), 32);
    let each = |effect: ScreenEffects| counts.get(&effect.bits()).copied();
    assert_eq!(each(ScreenEffects::VIGNETTE), Some(13));
    assert_eq!(each(ScreenEffects::DEPTH_OF_FIELD), Some(12));
    assert_eq!(each(ScreenEffects::HEAT_HAZE), Some(6));
    assert_eq!(each(ScreenEffects::DARK_EDGES), Some(13));
    let both = LISTED
        .iter()
        .filter(|edges| {
            edges.effect == ScreenEffects::DARK_EDGES
                && LISTED.iter().any(|vignette| {
                    vignette.effect == ScreenEffects::VIGNETTE
                        && (vignette.length, vignette.hash) == (edges.length, edges.hash)
                })
        })
        .count();
    assert_eq!(both, 12);
}

/// The instruction a whole word makes.
fn instruction(word: u32) -> isa::Instruction {
    isa::instruction(&word.to_le_bytes(), 0).unwrap()
}

/// The bits of `word` from `low`, `count` of them.
const fn field(word: u32, low: u32, count: u32) -> u32 {
    (word >> low) & ((1 << count) - 1)
}

/// The words of each entry make what the table says: the vignette's
/// compares of a scalar register with 0 become compares of 0 with 0; the
/// depth of field's second dwords keep their third operand with the first
/// two the inline 0; the heat haze's literal 1e-5 becomes infinity; and
/// the dark edges' products of two vector registers become moves of one
/// of them into the product's register.
#[test]
fn the_words_make_the_instructions_listed() {
    for entry in &LISTED {
        for word in entry.words {
            match entry.effect {
                ScreenEffects::VIGNETTE => {
                    let compare = instruction(word.expected);
                    assert_eq!(compare.encoding, Encoding::Sopc);
                    assert_eq!(compare.name(), "s_cmp_eq_u32");
                    assert_eq!(field(word.expected, 8, 8), 0x80);
                    assert!(field(word.expected, 0, 8) < 106);
                    assert_eq!(instruction(word.put).name(), "s_cmp_eq_u32");
                    assert_eq!(word.put, 0xBF06_8080);
                }
                ScreenEffects::DEPTH_OF_FIELD => {
                    assert_eq!(field(word.put, 0, 9), 0x80);
                    assert_eq!(field(word.put, 9, 9), 0x80);
                    assert_eq!(word.put >> 18, word.expected >> 18);
                }
                ScreenEffects::HEAT_HAZE => {
                    assert_eq!(word.expected, 1e-5_f32.to_bits());
                    assert_eq!(word.put, f32::INFINITY.to_bits());
                }
                _ => {
                    let product = instruction(word.expected);
                    assert_eq!(
                        (product.encoding, product.name()),
                        (Encoding::Vop2, "v_mul_legacy_f32")
                    );
                    let moved = instruction(word.put);
                    assert_eq!(
                        (moved.encoding, moved.name()),
                        (Encoding::Vop1, "v_mov_b32")
                    );
                    assert_eq!(field(word.put, 17, 8), field(word.expected, 17, 8));
                    let factors = [field(word.expected, 0, 9), 256 + field(word.expected, 9, 8)];
                    assert!(factors.contains(&field(word.put, 0, 9)), "{:#x}", word.at);
                }
            }
        }
    }
}

/// The instruction of `code` holding byte `at`.
fn holding(code: &[u8], at: usize) -> isa::Instruction {
    isa::decode(code)
        .unwrap()
        .into_iter()
        .find(|instruction| (instruction.offset as usize..instruction.next()).contains(&at))
        .unwrap()
}

/// The first branch of `code` after byte `at`, where no scalar
/// instruction, which may set SCC, comes before it; none otherwise.
fn branch_after(code: &[u8], at: usize) -> Option<isa::Instruction> {
    isa::decode(code)
        .unwrap()
        .into_iter()
        .filter(|instruction| instruction.offset as usize > at)
        .find(|instruction| {
            matches!(
                instruction.encoding,
                Encoding::Sop1 | Encoding::Sop2 | Encoding::Sopc | Encoding::Sopk
            ) || instruction.name().contains("branch")
        })
        .filter(|instruction| instruction.name().contains("branch"))
}

/// Whether the word at byte `at` of `code` is one the table's `effect`
/// changes: a compare whose next branch, before anything else sets SCC,
/// skips forward on it, for the vignette; the operands of a median, for
/// the depth of field; the literal of a compare setting `EXEC`, for the
/// heat haze; and a legacy product, for the dark edges.
fn of_its_kind(code: &[u8], at: usize, effect: ScreenEffects) -> bool {
    let holder = holding(code, at);
    let start = holder.offset as usize;
    match effect {
        ScreenEffects::VIGNETTE => {
            holder.name() == "s_cmp_eq_u32"
                && start == at
                && branch_after(code, at).is_some_and(|branch| {
                    branch.name() == "s_cbranch_scc1" && branch.branch_target() > at.cast_signed()
                })
        }
        ScreenEffects::DEPTH_OF_FIELD => {
            holder.encoding == Encoding::Vop3 && holder.name() == "v_med3_f32" && start + 4 == at
        }
        ScreenEffects::HEAT_HAZE => {
            holder.name() == "v_cmpx_lt_f32" && start < at && holder.next() == at + 4
        }
        _ => holder.name() == "v_mul_legacy_f32" && start == at,
    }
}

/// The effects in the game, skipped without `RAVANA_GAME_DIR`: every
/// program the table lists is the program a translation takes of a
/// container in the game's archive, every word to change holding the word
/// listed in an instruction of the kind its entry changes; no replacement
/// or lift takes such a container; the cache keys it by the effects it
/// draws; and its translation with every effect left out notes them left
/// out, differs from its plain translation, and the validator takes both.
#[test]
fn every_listed_program_is_in_the_game() {
    let Some(data) = crate::pack::tests::game_archive() else {
        return;
    };
    let mut found: BTreeMap<(usize, u64), BTreeMap<u64, Vec<u8>>> = BTreeMap::new();
    for record in archive::records(&data) {
        let Ok(container) = record.unpack() else {
            continue;
        };
        let Some(program) = translated_program(&container) else {
            continue;
        };
        if drawn(&program.code).is_empty() {
            continue;
        }
        found
            .entry((program.code.len(), fnv1a64(&program.code)))
            .or_default()
            .insert(crate::lift::key(&container), container);
    }
    assert_eq!(found.len(), 32);
    for entry in &LISTED {
        assert!(
            found.contains_key(&(entry.length, entry.hash)),
            "{} bytes, {:016x}",
            entry.length,
            entry.hash
        );
    }
    let mut options = crate::replace::card::card_options();
    for containers in found.values() {
        for (&key, container) in containers {
            let short = format!("{key:016x}");
            let mut program = translated_program(container).unwrap();
            let effects = drawn(&program.code);
            assert!(!crate::lift::listed(key), "{short}");
            assert!(
                crate::replace::BUILT_IN
                    .iter()
                    .all(|&(named, ..)| named != short),
                "{short}"
            );
            assert_eq!(left_out_by(container, ScreenEffects::ALL), effects);
            let hash = fnv1a64(&program.code);
            for entry in LISTED
                .iter()
                .filter(|entry| (entry.length, entry.hash) == (program.code.len(), hash))
            {
                for word in entry.words {
                    assert!(
                        of_its_kind(&program.code, word.at, entry.effect),
                        "{short} {:#x}",
                        word.at
                    );
                }
            }
            let plain = program.code.clone();
            assert_eq!(
                leave_out(&mut program, ScreenEffects::ALL),
                Some(EffectsLeftOut::Changed(effects)),
                "{short}"
            );
            assert_ne!(program.code, plain);
            options.switches.effects_out = ScreenEffects::NONE;
            let kept = translate(container, &options).unwrap();
            options.switches.effects_out = ScreenEffects::ALL;
            let left = translate(container, &options).unwrap();
            assert_eq!(kept.effects, None, "{short}");
            assert_eq!(
                left.effects,
                Some(EffectsLeftOut::Changed(effects)),
                "{short}"
            );
            assert_ne!(left.finished.container, kept.finished.container, "{short}");
            for made in [&kept, &left] {
                assert_eq!(
                    signed(&made.finished.container),
                    made.finished.container,
                    "{short}"
                );
            }
        }
    }
}
