//! The lowering's tests: scalar operations of constants fold to what the
//! hardware gives, every operation of unknown values and every shape of
//! control flow makes a program the validator takes, and what a program
//! cannot have refuses it only where an effect or a branch needs it.

use std::collections::BTreeMap;

use super::attempt::{Attempt, Form};
use super::options::{HostFacts, LowerSwitches};
use super::{LowerInput, LowerOutput, Refusal, lower_program};
use crate::dxil::tests::signed;
use crate::emit::binding::{UserWord, WordKind};
use crate::emit::console_signature::ConsoleSignatures;
use crate::emit::switches::Optimisation;
use crate::encode::{LITERAL, code, ds, find, int, sop1, sop2, sopc, sopk, sopp, vopc, written};
use crate::front::ir::Site;
use crate::isa::effects::Register;
use crate::native::{self, Dispatch, RootKind, RootParameter, Stage, StageIo};
use crate::prepare::{Prepared, prepare};

/// The first source register; with the next one, the first source pair.
const A: u32 = 10;

/// The second source register; with the next one, the second source pair.
const B: u32 = 14;

/// The destination register; with the next one, the destination pair.
const D: u32 = 12;

/// The register code that stands for SCC in a case's expectations.
const SCC: u32 = 256;

/// Why a signed carry is missing.
const SIGNED_CARRY: &str = "the carry of a scalar operation";

/// The source code of `vccz`.
const VCCZ: u32 = 251;

/// The source code of SCC.
const SCC_SOURCE: u32 = 253;

/// What a case must write to a register: its bits, or why it is missing.
type Expected = Result<u32, &'static str>;

/// One scalar instruction run on constants.
#[derive(Debug)]
struct Case {
    /// The registers set first, with their values.
    set: Vec<(u32, u32)>,
    /// SCC set first, when some.
    scc: Option<bool>,
    /// The instruction's name.
    name: &'static str,
    /// Its words.
    words: Vec<u32>,
    /// What it must write, by register code; SCC as [`SCC`].
    expect: Vec<(u32, Expected)>,
}

/// The case `name`, run as `words` after setting `set`, writing
/// `expect`.
fn case(
    name: &'static str,
    words: Vec<u32>,
    set: &[(u32, u32)],
    expect: &[(u32, Expected)],
) -> Case {
    Case {
        set: set.to_vec(),
        scc: None,
        name,
        words,
        expect: expect.to_vec(),
    }
}

/// `name D, A, B`.
fn two(name: &'static str, set: &[(u32, u32)], expect: &[(u32, Expected)]) -> Case {
    case(name, vec![sop2(name, D, A, B)], set, expect)
}

/// `name D, A`.
fn one(name: &'static str, set: &[(u32, u32)], expect: &[(u32, Expected)]) -> Case {
    case(name, vec![sop1(name, D, A)], set, expect)
}

/// `name A, B`.
fn compare(name: &'static str, set: &[(u32, u32)], expect: &[(u32, Expected)]) -> Case {
    case(name, vec![sopc(name, A, B)], set, expect)
}

/// `name register, immediate`.
fn constant(
    name: &'static str,
    register: u32,
    immediate: u16,
    set: &[(u32, u32)],
    expect: &[(u32, Expected)],
) -> Case {
    case(name, vec![sopk(name, register, immediate)], set, expect)
}

/// The same case with SCC set first to `scc`.
fn after(scc: bool, case: Case) -> Case {
    Case {
        scc: Some(scc),
        ..case
    }
}

/// The cases of the 32-bit sums, differences, minimums and maximums.
fn sum_cases() -> Vec<Case> {
    let (d, scc) = (D, SCC);
    vec![
        two(
            "s_add_u32",
            &[(A, u32::MAX), (B, 2)],
            &[(d, Ok(1)), (scc, Ok(1))],
        ),
        two(
            "s_add_i32",
            &[(A, 5), (B, 7)],
            &[(d, Ok(12)), (scc, Err(SIGNED_CARRY))],
        ),
        two(
            "s_sub_u32",
            &[(A, 1), (B, 2)],
            &[(d, Ok(u32::MAX)), (scc, Ok(1))],
        ),
        two(
            "s_sub_i32",
            &[(A, 1), (B, 2)],
            &[(d, Ok(u32::MAX)), (scc, Err(SIGNED_CARRY))],
        ),
        after(
            true,
            two(
                "s_addc_u32",
                &[(A, u32::MAX), (B, 0)],
                &[(d, Ok(0)), (scc, Ok(1))],
            ),
        ),
        after(
            false,
            two(
                "s_addc_u32",
                &[(A, u32::MAX), (B, 0)],
                &[(d, Ok(u32::MAX)), (scc, Ok(0))],
            ),
        ),
        after(
            true,
            two("s_addc_u32", &[(A, 3), (B, 4)], &[(d, Ok(8)), (scc, Ok(0))]),
        ),
        after(
            true,
            two(
                "s_subb_u32",
                &[(A, 0), (B, 0)],
                &[(d, Ok(u32::MAX)), (scc, Ok(1))],
            ),
        ),
        after(
            false,
            two("s_subb_u32", &[(A, 5), (B, 3)], &[(d, Ok(2)), (scc, Ok(0))]),
        ),
        two(
            "s_min_i32",
            &[(A, u32::MAX), (B, 1)],
            &[(d, Ok(u32::MAX)), (scc, Ok(1))],
        ),
        two("s_min_u32", &[(A, 5), (B, 5)], &[(d, Ok(5)), (scc, Ok(0))]),
        two(
            "s_max_u32",
            &[(A, u32::MAX), (B, 1)],
            &[(d, Ok(u32::MAX)), (scc, Ok(1))],
        ),
        two(
            "s_max_i32",
            &[(A, u32::MAX), (B, 1)],
            &[(d, Ok(1)), (scc, Ok(0))],
        ),
        two(
            "s_lshl1_add_u32",
            &[(A, 1), (B, 1)],
            &[(d, Ok(3)), (scc, Ok(0))],
        ),
        two(
            "s_lshl1_add_u32",
            &[(A, 0x7FFF_FFFF), (B, 2)],
            &[(d, Ok(0)), (scc, Ok(1))],
        ),
        two(
            "s_lshl2_add_u32",
            &[(A, 0x4000_0001), (B, 1)],
            &[(d, Ok(5)), (scc, Ok(1))],
        ),
        two(
            "s_lshl4_add_u32",
            &[(A, 0x0800_0000), (B, 0)],
            &[(d, Ok(0x8000_0000)), (scc, Ok(0))],
        ),
    ]
}

/// The cases of the 32-bit products, bit fields, logic, shifts and
/// choices.
fn bit_cases() -> Vec<Case> {
    let (d, scc) = (D, SCC);
    vec![
        two(
            "s_mul_i32",
            &[(A, 0x1_0000), (B, 0x1_0001)],
            &[(d, Ok(0x1_0000))],
        ),
        two("s_mul_hi_u32", &[(A, u32::MAX), (B, 2)], &[(d, Ok(1))]),
        two(
            "s_mul_hi_i32",
            &[(A, u32::MAX), (B, 2)],
            &[(d, Ok(u32::MAX))],
        ),
        two(
            "s_bfe_u32",
            &[(A, 0xABCD_1234), (B, 0x0008_0008)],
            &[(d, Ok(0x12)), (scc, Ok(1))],
        ),
        two(
            "s_bfe_u32",
            &[(A, 0xABCD_1234), (B, 0x0028_0004)],
            &[(d, Ok(0x0ABC_D123))],
        ),
        two(
            "s_bfe_i32",
            &[(A, 0x0000_F000), (B, 0x0004_000C)],
            &[(d, Ok(u32::MAX))],
        ),
        two(
            "s_bfe_i32",
            &[(A, 0x0000_F000), (B, 0x0000_000C)],
            &[(d, Ok(0)), (scc, Ok(0))],
        ),
        two(
            "s_bfe_i32",
            &[(A, 0x8000_0000), (B, 0x0008_001C)],
            &[(d, Ok(0xFFFF_FFF8))],
        ),
        two("s_bfm_b32", &[(A, 4), (B, 8)], &[(d, Ok(0xF00))]),
        two(
            "s_and_b32",
            &[(A, 0xF0), (B, 0x0F)],
            &[(d, Ok(0)), (scc, Ok(0))],
        ),
        two(
            "s_or_b32",
            &[(A, 0xF0), (B, 0x0F)],
            &[(d, Ok(0xFF)), (scc, Ok(1))],
        ),
        two("s_xor_b32", &[(A, 0xFF), (B, 0x0F)], &[(d, Ok(0xF0))]),
        two(
            "s_andn2_b32",
            &[(A, 0xFF), (B, 0x0F)],
            &[(d, Ok(0xF0)), (scc, Ok(1))],
        ),
        two(
            "s_orn2_b32",
            &[(A, 0), (B, u32::MAX)],
            &[(d, Ok(0)), (scc, Ok(0))],
        ),
        two("s_nand_b32", &[(A, 1), (B, 1)], &[(d, Ok(0xFFFF_FFFE))]),
        two(
            "s_nor_b32",
            &[(A, u32::MAX), (B, 0)],
            &[(d, Ok(0)), (scc, Ok(0))],
        ),
        two(
            "s_xnor_b32",
            &[(A, 0), (B, 0)],
            &[(d, Ok(u32::MAX)), (scc, Ok(1))],
        ),
        two(
            "s_lshl_b32",
            &[(A, 1), (B, 33)],
            &[(d, Ok(2)), (scc, Ok(1))],
        ),
        two("s_lshr_b32", &[(A, 0x8000_0000), (B, 31)], &[(d, Ok(1))]),
        two(
            "s_ashr_i32",
            &[(A, 0x8000_0000), (B, 31)],
            &[(d, Ok(u32::MAX))],
        ),
        after(true, two("s_cselect_b32", &[(A, 3), (B, 4)], &[(d, Ok(3))])),
        after(
            false,
            two("s_cselect_b32", &[(A, 3), (B, 4)], &[(d, Ok(4))]),
        ),
    ]
}

/// The cases of the operations of one source, of 16-bit immediates and
/// of comparisons.
fn other_cases() -> Vec<Case> {
    let (d, scc) = (D, SCC);
    vec![
        one("s_mov_b32", &[(A, 7)], &[(d, Ok(7))]),
        one("s_brev_b32", &[(A, 1)], &[(d, Ok(0x8000_0000))]),
        one("s_not_b32", &[(A, u32::MAX)], &[(d, Ok(0)), (scc, Ok(0))]),
        one(
            "s_bcnt1_i32_b32",
            &[(A, 0xF0F0)],
            &[(d, Ok(8)), (scc, Ok(1))],
        ),
        one("s_flbit_i32_b32", &[(A, 1)], &[(d, Ok(31))]),
        one("s_flbit_i32_b32", &[(A, 0)], &[(d, Ok(u32::MAX))]),
        one("s_flbit_i32", &[(A, 0xFFFF_FFFE)], &[(d, Ok(31))]),
        one("s_ff1_i32_b32", &[(A, 8)], &[(d, Ok(3))]),
        one("s_ff1_i32_b32", &[(A, 0)], &[(d, Ok(u32::MAX))]),
        one(
            "s_abs_i32",
            &[(A, 0xFFFF_FFFB)],
            &[(d, Ok(5)), (scc, Ok(1))],
        ),
        one("s_quadmask_b32", &[(A, 0xF1)], &[(d, Ok(3)), (scc, Ok(1))]),
        one("s_quadmask_b32", &[(A, 0xF000_0000)], &[(d, Ok(0x80))]),
        one("s_bitset1_b32", &[(A, 4), (D, 1)], &[(d, Ok(0x11))]),
        one("s_bitset0_b32", &[(A, 36), (D, 0xFF)], &[(d, Ok(0xEF))]),
        constant("s_movk_i32", D, 0xFFFE, &[], &[(d, Ok(0xFFFF_FFFE))]),
        constant(
            "s_addk_i32",
            D,
            3,
            &[(D, 5)],
            &[(d, Ok(8)), (scc, Err(SIGNED_CARRY))],
        ),
        constant("s_mulk_i32", D, 0xFFFF, &[(D, 5)], &[(d, Ok(0xFFFF_FFFB))]),
        constant(
            "s_cmpk_lt_i32",
            A,
            0xFFFF,
            &[(A, 0xFFFF_FFFE)],
            &[(scc, Ok(1))],
        ),
        constant(
            "s_cmpk_lt_u32",
            A,
            0xFFFF,
            &[(A, 0xFFFF_FFFE)],
            &[(scc, Ok(0))],
        ),
        constant(
            "s_cmpk_eq_u32",
            A,
            0xFFFE,
            &[(A, 0xFFFF_FFFE)],
            &[(scc, Ok(0))],
        ),
        compare("s_cmp_gt_i32", &[(A, 1), (B, u32::MAX)], &[(scc, Ok(1))]),
        compare("s_cmp_gt_u32", &[(A, 1), (B, u32::MAX)], &[(scc, Ok(0))]),
        compare("s_cmp_le_u32", &[(A, 9), (B, 9)], &[(scc, Ok(1))]),
        compare("s_cmp_lg_i32", &[(A, 9), (B, 9)], &[(scc, Ok(0))]),
        compare("s_bitcmp1_b32", &[(A, 0x10), (B, 4)], &[(scc, Ok(1))]),
        compare("s_bitcmp0_b32", &[(A, 0x10), (B, 36)], &[(scc, Ok(0))]),
    ]
}

/// The cases of the operations of 64 bits: sources and destination are
/// pairs.
fn wide_cases() -> Vec<Case> {
    let (d, high, scc) = (D, D + 1, SCC);
    let pair = |a: (u32, u32), b: (u32, u32)| vec![(A, a.0), (A + 1, a.1), (B, b.0), (B + 1, b.1)];
    let both = |low: u32, top: u32| vec![(d, Ok(low)), (high, Ok(top))];
    vec![
        two(
            "s_or_b64",
            &pair((1, 0), (0, 2)),
            &[both(1, 2), vec![(scc, Ok(1))]].concat(),
        ),
        two(
            "s_and_b64",
            &pair((1, 0), (2, 0)),
            &[both(0, 0), vec![(scc, Ok(0))]].concat(),
        ),
        two(
            "s_xnor_b64",
            &pair((0, 0), (0, 1)),
            &both(u32::MAX, 0xFFFF_FFFE),
        ),
        one(
            "s_not_b64",
            &pair((0, u32::MAX), (0, 0)),
            &[both(u32::MAX, 0), vec![(scc, Ok(1))]].concat(),
        ),
        two(
            "s_lshl_b64",
            &pair((1, 0), (33, 0)),
            &[both(0, 2), vec![(scc, Ok(1))]].concat(),
        ),
        two("s_lshr_b64", &pair((0, 1), (1, 0)), &both(0x8000_0000, 0)),
        two(
            "s_ashr_i64",
            &pair((0, 0x8000_0000), (4, 0)),
            &both(0, 0xF800_0000),
        ),
        compare("s_cmp_eq_u64", &pair((1, 2), (1, 2)), &[(scc, Ok(1))]),
        compare("s_cmp_lg_u64", &pair((1, 2), (1, 3)), &[(scc, Ok(1))]),
        compare("s_bitcmp0_b64", &pair((0, 0x10), (36, 0)), &[(scc, Ok(0))]),
        compare("s_bitcmp1_b64", &pair((0x10, 0), (36, 0)), &[(scc, Ok(0))]),
        one("s_ff1_i32_b64", &pair((0, 4), (0, 0)), &[(d, Ok(34))]),
        one("s_ff1_i32_b64", &pair((8, 4), (0, 0)), &[(d, Ok(3))]),
        one("s_ff1_i32_b64", &pair((0, 0), (0, 0)), &[(d, Ok(u32::MAX))]),
        one(
            "s_bcnt1_i32_b64",
            &pair((3, 1), (0, 0)),
            &[(d, Ok(3)), (scc, Ok(1))],
        ),
        one(
            "s_quadmask_b64",
            &pair((0xF, 0xF0), (0, 0)),
            &[both(0x201, 0), vec![(scc, Ok(1))]].concat(),
        ),
        one("s_mov_b64", &pair((5, 6), (0, 0)), &both(5, 6)),
        after(
            true,
            two("s_cselect_b64", &pair((1, 2), (3, 4)), &both(1, 2)),
        ),
        after(
            false,
            two("s_cselect_b64", &pair((1, 2), (3, 4)), &both(3, 4)),
        ),
    ]
}

/// The cases of inline constants and special sources.
fn operand_cases() -> Vec<Case> {
    let moved = |source: u32, expect: Expected| {
        case(
            "s_mov_b32",
            vec![sop1("s_mov_b32", D, source)],
            &[],
            &[(D, expect)],
        )
    };
    vec![
        moved(int(64), Ok(64)),
        moved(208, Ok(0xFFFF_FFF0)),
        moved(242, Ok(0x3F80_0000)),
        moved(248, Ok(0x3E22_F983)),
        moved(VCCZ, Err("a special operand")),
        after(true, moved(SCC_SOURCE, Ok(1))),
        case(
            "s_mov_b64",
            vec![sop1("s_mov_b64", D, 193)],
            &[],
            &[(D, Ok(u32::MAX)), (D + 1, Ok(u32::MAX))],
        ),
        case(
            "s_mov_b64",
            vec![sop1("s_mov_b64", D, LITERAL), 0x8000_0000],
            &[],
            &[(D, Ok(0x8000_0000)), (D + 1, Ok(0))],
        ),
    ]
}

/// The words that set each register of `set` and SCC when `scc` says,
/// then `words` and the end, with every register taken from the user
/// data instead of its constant when `unknown`.
fn program(set: &[(u32, u32)], scc: Option<bool>, words: &[u32], unknown: bool) -> Vec<u32> {
    let mut all = Vec::new();
    for (place, &(register, value)) in (0..).zip(set) {
        if unknown {
            all.push(sop1("s_mov_b32", register, place % 4));
        } else {
            all.extend([sop1("s_mov_b32", register, LITERAL), value]);
        }
    }
    match (scc, unknown) {
        (Some(_), true) => all.push(sopc("s_cmp_eq_u32", 0, 1)),
        (Some(scc), false) => all.push(sopc("s_cmp_eq_u32", int(0), int(u32::from(!scc)))),
        (None, _) => {}
    }
    all.extend_from_slice(words);
    all.push(sopp("s_endpgm", 0));
    all
}

/// The words of `case` followed by a branch on what it writes, so that
/// its results reach a terminator and are written out: on its
/// destination's two dwords compared when it writes the destination, else
/// on its SCC; none when that is missing.
fn branching(case: &Case) -> Vec<u32> {
    let writes = case.expect.iter().any(|&(code, _)| code == D);
    let read = if writes { D } else { SCC };
    let mut words = case.words.clone();
    if case
        .expect
        .iter()
        .any(|&(code, expected)| code == read && expected.is_err())
    {
        return words;
    }
    if writes {
        words.push(sopc("s_cmp_eq_u32", D, D + 1));
    }
    words.extend([sopp("s_cbranch_scc1", 1), sop1("s_mov_b32", 20, int(1))]);
    words
}

/// A compute program of 64 threads a group running `words`, with four
/// dwords of root constants in its first user SGPRs.
fn compute(words: &[u32]) -> native::Program {
    native::Program {
        stage: Stage::Cs,
        wave64: false,
        vgprs: 4,
        sgprs: 106,
        lds_bytes: 0,
        layout: vec![RootParameter {
            kind: RootKind::Constants,
            table_offset: 0,
            dwords: 4,
            base_register: 0,
            user_data: 0,
            slot: 0,
        }],
        bindings: Vec::new(),
        io: StageIo::Compute(Dispatch {
            rsrc2: 4 << 1,
            threads: [64, 1, 1],
        }),
        code: code(words),
    }
}

/// The switches with every clean-up pass off, so that the validator sees
/// every instruction the lowering made.
fn untidied() -> LowerSwitches {
    LowerSwitches {
        optimisation: Optimisation::parse(Some("0")),
        ..LowerSwitches::default()
    }
}

/// `native` lowered with `switches`.
fn lowered(native: &native::Program, switches: LowerSwitches) -> Result<LowerOutput, Refusal> {
    let prepared = prepare(native).unwrap();
    lower_program(&LowerInput {
        program: 0,
        native,
        prepared: &prepared,
        signatures: &ConsoleSignatures::default(),
        host: HostFacts::default(),
        switches,
        modes: crate::lower::options::LowerModes::default(),
    })
}

/// `words` lowered tidied and untidied, each program as the validator
/// takes it; the tidied one.
fn validated(words: &[u32]) -> LowerOutput {
    let native = compute(words);
    let raw = lowered(&native, untidied()).unwrap();
    assert_eq!(signed(&raw.finished.container), raw.finished.container);
    let tidied = lowered(&native, LowerSwitches::default()).unwrap();
    assert_eq!(
        signed(&tidied.finished.container),
        tidied.finished.container
    );
    tidied
}

/// What `check` makes of the attempt that walked `words` and the program
/// it walked.
fn walked<R>(words: &[u32], check: impl FnOnce(&Prepared, &Attempt<'_>) -> R) -> R {
    walked_on(&compute(words), check)
}

/// What `check` makes of the attempt that walked `native` and the program
/// it walked.
pub(super) fn walked_on<R>(
    native: &native::Program,
    check: impl FnOnce(&Prepared, &Attempt<'_>) -> R,
) -> R {
    walked_as(native, 0, check)
}

/// What `check` makes of the attempt that walked `native` as the program
/// of short key `key` and the program it walked.
pub(super) fn walked_as<R>(
    native: &native::Program,
    key: u64,
    check: impl FnOnce(&Prepared, &Attempt<'_>) -> R,
) -> R {
    let prepared = prepare(native).unwrap();
    let input = LowerInput {
        program: key,
        native,
        prepared: &prepared,
        signatures: &ConsoleSignatures::default(),
        host: HostFacts::default(),
        switches: LowerSwitches::default(),
        modes: crate::lower::options::LowerModes::default(),
    };
    let missing = BTreeMap::new();
    let mut attempt = Attempt::new(&input, &missing, false).unwrap();
    attempt.walk().unwrap();
    check(&prepared, &attempt)
}

/// The constant `form` is: a dword's bits, 0 or 1 for a bit, or why it is
/// missing; none for a value that is not a constant.
pub(super) fn constant_in(attempt: &Attempt<'_>, form: Option<Form>) -> Option<Expected> {
    let bits = |made| attempt.out.module.int_value(made);
    match form? {
        Form::Number(made) => bits(made)
            .and_then(|value| u32::try_from(value.cast_unsigned() & u64::from(u32::MAX)).ok())
            .map(Ok),
        Form::Bit(made) => bits(made).map(|value| Ok(u32::from(value != 0))),
        Form::Missing(reason) => Some(Err(reason)),
    }
}

/// The register `code` names in a case: a scalar, or SCC for [`SCC`].
fn register(code: u32) -> Register {
    if code == SCC {
        Register::SCC
    } else {
        Register::scalar(u16::try_from(code).unwrap())
    }
}

/// The site of the last instruction named `name`.
fn last(prepared: &Prepared, name: &str) -> Site {
    let count = prepared
        .program
        .blocks
        .iter()
        .flat_map(|block| &block.ops)
        .filter(|op| op.machine.name() == name)
        .count();
    find(&prepared.program, name, count - 1)
}

/// Every case writes what it must when run on constants, and every case
/// run on the user data makes a program the validator takes, tidied or
/// not.
#[test]
fn scalar_operations() {
    let cases = [
        sum_cases(),
        bit_cases(),
        other_cases(),
        wide_cases(),
        operand_cases(),
    ];
    for case in cases.iter().flatten() {
        let words = program(&case.set, case.scc, &case.words, false);
        walked(&words, |prepared, attempt| {
            let site = last(prepared, case.name);
            for &(code, expected) in &case.expect {
                let value = written(&prepared.program, site, register(code));
                let form = attempt.values[value.0 as usize];
                assert_eq!(
                    constant_in(attempt, form),
                    Some(expected),
                    "{} {:x?} {code}",
                    case.name,
                    case.set
                );
            }
        });
        validated(&program(&case.set, case.scc, &branching(case), true));
    }
}

/// The program counter is the byte after `s_getpc_b64`, with 0 above.
#[test]
fn program_counter() {
    let words = [
        sop1("s_mov_b32", A, int(1)),
        sop1("s_getpc_b64", D, 0),
        sopp("s_endpgm", 0),
    ];
    walked(&words, |prepared, attempt| {
        let site = find(&prepared.program, "s_getpc_b64", 0);
        for (code, expected) in [(D, 8), (D + 1, 0)] {
            let value = written(&prepared.program, site, register(code));
            let form = attempt.values[value.0 as usize];
            assert_eq!(constant_in(attempt, form), Some(Ok(expected)));
        }
    });
}

/// The root constants' dwords a program reads are listed by user-data
/// index, and the program reads that many dwords of user data.
#[test]
fn reads_user_data() {
    let output = validated(&[sop2("s_add_u32", D, 1, 3), sopp("s_endpgm", 0)]);
    let dword = |index| UserWord {
        index,
        slot: 0,
        kind: WordKind::Constants,
        dword: index,
    };
    assert_eq!(output.user_data, [dword(1), dword(3)]);
    assert_eq!(output.finished.user_dwords, 4);
}

/// A loop closed by a branch counts its rounds and leaves at the limit by
/// the other edge; one closed by a jump leaves by the abort block.
#[test]
fn counts_loop_rounds() {
    let branching = [
        sop1("s_mov_b32", D, int(0)),
        sop2("s_add_u32", D, D, 0),
        sopc("s_cmp_lt_u32", D, 1),
        sopp("s_cbranch_scc1", -3),
        sopp("s_endpgm", 0),
    ];
    validated(&branching);
    walked(&branching, |_, attempt| {
        assert_eq!(attempt.counters.len(), 1);
        assert!(attempt.abort.is_none());
    });
    let jumping = [
        sop1("s_mov_b32", D, int(0)),
        sop2("s_add_u32", D, D, 0),
        sopc("s_cmp_ge_u32", D, 1),
        sopp("s_cbranch_scc1", 1),
        sopp("s_branch", -4),
        sopp("s_endpgm", 0),
    ];
    validated(&jumping);
    walked(&jumping, |_, attempt| {
        assert_eq!(attempt.counters.len(), 1);
        assert!(attempt.abort.is_some());
    });
}

/// A branch to a block another block also goes to passes through a block
/// of its own, which the join there takes its value from.
#[test]
fn splits_critical_edges() {
    let words = [
        sopc("s_cmp_eq_u32", 0, int(0)),
        sopp("s_cbranch_scc1", 1),
        sop1("s_mov_b32", D, int(1)),
        sop1("s_mov_b32", D + 1, D),
        sopp("s_endpgm", 0),
    ];
    validated(&words);
    walked(&words, |prepared, attempt| {
        assert_eq!(attempt.edges.keys().copied().collect::<Vec<_>>(), [(0, 2)]);
        let site = find(&prepared.program, "s_mov_b32", 1);
        let value = written(&prepared.program, site, register(D + 1));
        assert!(matches!(
            attempt.values[value.0 as usize],
            Some(Form::Number(_))
        ));
    });
}

/// A join read with a value missing on one edge is lowered again missing,
/// and the branch that reads it then refuses the program; a join nobody
/// reads takes 0 there instead.
#[test]
fn joins_found_missing() {
    let reading = [
        sopc("s_cmp_eq_u32", 0, int(0)),
        sopp("s_cbranch_scc1", 1),
        sop2("s_add_i32", D, D, D),
        sopp("s_cbranch_scc1", 1),
        sop1("s_mov_b32", D + 1, int(1)),
        sopp("s_endpgm", 0),
    ];
    assert_eq!(
        lowered(&compute(&reading), LowerSwitches::default()).map(|_| ()),
        Err(Refusal {
            offset: 12,
            reason: SIGNED_CARRY
        })
    );
    let unread = [
        sopc("s_cmp_eq_u32", 0, int(0)),
        sopp("s_cbranch_scc1", 1),
        sop2("s_add_i32", D, D, D),
        sop1("s_mov_b32", D + 1, int(1)),
        sopp("s_endpgm", 0),
    ];
    validated(&unread);
}

/// A branch on a missing SCC, or on a lane's bit of a compare that is
/// missing, refuses the program at the branch; an instruction with an
/// effect the lowering does not take yet refuses it at the instruction.
#[test]
fn refuses_where_needed() {
    let branch = [
        sop2("s_add_i32", D, D, D),
        sopp("s_cbranch_scc1", 1),
        sop1("s_mov_b32", D + 1, int(1)),
        sopp("s_endpgm", 0),
    ];
    assert_eq!(
        lowered(&compute(&branch), LowerSwitches::default()).map(|_| ()),
        Err(Refusal {
            offset: 4,
            reason: SIGNED_CARRY
        })
    );
    let lanes = [
        vopc("v_cmp_eq_f64", int(0), 0),
        sopp("s_cbranch_vccnz", 1),
        sop1("s_mov_b32", D, int(1)),
        sopp("s_endpgm", 0),
    ];
    assert_eq!(
        lowered(&compute(&lanes), LowerSwitches::default()).map(|_| ()),
        Err(Refusal {
            offset: 4,
            reason: "v_cmp_eq_f64"
        })
    );
    let [head, tail] = ds("ds_write_b32", 0, 1, 0);
    let store = [
        sop1("s_mov_b32", D, int(1)),
        head,
        tail,
        sopp("s_endpgm", 0),
    ];
    assert_eq!(
        lowered(&compute(&store), LowerSwitches::default()).map(|_| ()),
        Err(Refusal {
            offset: 4,
            reason: "LDS the program does not allocate"
        })
    );
}
