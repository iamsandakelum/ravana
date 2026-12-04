//! The run of a whole-wave section over the console's lanes, the cases of
//! spec 12 8.8: the lanes a DPP read takes, the lanes a move into `EXEC`
//! sets, prefixes over 32 and 64 lanes and what is not one, a DPP move
//! with `EXEC` not full, a constant moved through DPP after `EXEC` is set
//! whole, and a masked term whose identity a VGPR holds.

use super::{Held, Reduction, Run, Shape, Term, Written, dpp_source, moved_mask};
use crate::encode::{
    LITERAL, built, int, sop1, sopp, vgpr, vop1, vop2, vop3, vop3_carry, vop3_three,
};
use crate::front::ir::{Program, Site, Value};
use crate::isa::effects::Register;
use crate::isa::fields::{Dpp, Field};

/// The SGPR code of `EXEC`'s low dword.
const EXEC_LOW: u32 = 126;

/// The SGPR code of `EXEC`'s high dword.
const EXEC_HIGH: u32 = 127;

/// The SGPR a section saves `EXEC` in.
const SAVED: u32 = 20;

/// The inline constant -1.
const MINUS_ONE: u32 = 193;

/// The inline constant -2.
const MINUS_TWO: u32 = 194;

/// The source code that says a DPP dword follows.
const DPP: u32 = 250;

/// The source code that says a DPP8 dword follows.
const DPP8: u32 = 0xE9;

/// The SGPR code of VCC's low dword.
const VCC_LOW: u32 = 106;

/// The rows of a DPP read by `ctrl` of VGPR `source`, every row and bank
/// writing.
const fn rows(source: u32, ctrl: u32) -> u32 {
    source | (ctrl << 8) | (0xF << 24) | (0xF << 28)
}

/// Spec 12 8.8.1: a row shift right by 1 with bound control makes lane 16
/// read none, given 0, and lane 17 read 16; a row mirror makes lane 3 read
/// 12; a DPP8 swap of pairs makes lane 8 read 9.
#[test]
fn dpp_reads_its_lanes() {
    let shifted = Dpp::Rows {
        ctrl: 0x111,
        fetch_inactive: false,
        bound_ctrl: true,
        bank_mask: 0xF,
        row_mask: 0xF,
    };
    assert_eq!(dpp_source(shifted, 16), Some((None, true, true)));
    assert_eq!(dpp_source(shifted, 17), Some((Some(16), true, true)));
    let mirrored = Dpp::Rows {
        ctrl: 0x140,
        fetch_inactive: false,
        bound_ctrl: false,
        bank_mask: 0xF,
        row_mask: 0xF,
    };
    assert_eq!(
        dpp_source(mirrored, 3).map(|(read, ..)| read),
        Some(Some(12))
    );
    let selects = [1, 0, 3, 2, 5, 4, 7, 6]
        .iter()
        .enumerate()
        .fold(0, |word, (place, &select)| word | (select << (3 * place)));
    let swapped = Dpp::Eights {
        selects,
        fetch_inactive: false,
    };
    assert_eq!(dpp_source(swapped, 8).map(|(read, ..)| read), Some(Some(9)));
}

/// Spec 12 8.8.3: a 64-bit move into `EXEC` takes -2, -4 and -16
/// sign-extended, -1 as every lane, the null SGPR as none and a literal as
/// it is, and no inline float; a 32-bit move takes -2, -1.0 as its bits,
/// the null SGPR as none and a literal as it is, and no SGPR.
#[test]
fn moves_into_exec_set_lanes() {
    let wide = |field| moved_mask(field, true);
    assert_eq!(wide(Field::Inline(MINUS_TWO_CODE)), Some(!1));
    assert_eq!(wide(Field::Inline(196)), Some(!3));
    assert_eq!(wide(Field::Inline(208)), Some(!15));
    assert_eq!(wide(Field::Inline(193)), Some(u64::MAX));
    let null = Field::Scalar {
        code: 125,
        dwords: 2,
    };
    assert_eq!(wide(null), Some(0));
    assert_eq!(wide(Field::Inline(243)), None);
    assert_eq!(wide(Field::Literal(0x1234_5678)), Some(0x1234_5678));
    let narrow = |field| moved_mask(field, false);
    assert_eq!(narrow(Field::Inline(MINUS_TWO_CODE)), Some(0xFFFF_FFFE));
    assert_eq!(narrow(Field::Inline(243)), Some(0xBF80_0000));
    assert_eq!(narrow(null), Some(0));
    assert_eq!(narrow(Field::Literal(7)), Some(7));
    let scalar = Field::Scalar { code: 4, dwords: 1 };
    assert_eq!(narrow(scalar), None);
}

/// The source code of the inline constant -2.
const MINUS_TWO_CODE: u16 = 194;

/// A run over `lanes` lanes with one term of identity 0.
fn run_of(lanes: u32) -> Run {
    let mut run = Run::new(lanes, 20);
    run.terms.push(Term {
        source: Value(1),
        site: Site { block: 0, op: 0 },
        mask: Field::Scalar {
            code: 20,
            dwords: 2,
        },
        identity: 0,
    });
    run
}

/// The lanes below `count`, a bit each.
const fn below(count: u32) -> u64 {
    if count >= 64 {
        u64::MAX
    } else {
        (1 << count) - 1
    }
}

/// The sums of the term over the lanes below each lane of `lanes`, and the
/// lane itself where `inclusive`.
fn prefix(lanes: u32, inclusive: bool) -> Vec<Held> {
    (0..lanes)
        .map(|lane| {
            let count = if inclusive { lane + 1 } else { lane };
            match count {
                0 => Held::Constant(0),
                1 => Held::Lanes {
                    term: 0,
                    reduction: None,
                    lanes: 1,
                },
                _ => Held::Lanes {
                    term: 0,
                    reduction: Some(Reduction::Add),
                    lanes: below(count),
                },
            }
        })
        .collect()
}

/// Spec 12 8.8.2 and 8.8.9: sums over the lanes up to and including each,
/// and below each, are prefixes over 32 and 64 lanes; a wrong term or a
/// non-identity in lane 0, lane 1 covering two lanes, or one lane short,
/// is none; the full sum in every lane is the whole wave's.
#[test]
fn prefixes_are_recognised() {
    for lanes in [32, 64] {
        let run = run_of(lanes);
        for inclusive in [true, false] {
            let held = prefix(lanes, inclusive);
            assert_eq!(
                run.vector_shape(&held),
                Some(Shape::Prefix(Reduction::Add, 0, inclusive)),
                "{lanes} lanes, inclusive {inclusive}"
            );
        }
        let mut wrong_identity = prefix(lanes, false);
        wrong_identity[0] = Held::Constant(5);
        assert_eq!(run.vector_shape(&wrong_identity), None);
        let mut two_lanes = prefix(lanes, false);
        two_lanes[1] = Held::Lanes {
            term: 0,
            reduction: Some(Reduction::Add),
            lanes: 3,
        };
        assert_eq!(run.vector_shape(&two_lanes), None);
        let mut other_term = prefix(lanes, true);
        other_term[0] = Held::Lanes {
            term: 1,
            reduction: None,
            lanes: 1,
        };
        assert_eq!(run.vector_shape(&other_term), None);
        let mut short = prefix(lanes, true);
        if let Some(Held::Lanes { lanes: last, .. }) = short.last_mut() {
            *last >>= 1;
        }
        assert_eq!(run.vector_shape(&short), None);
        let whole = vec![
            Held::Lanes {
                term: 0,
                reduction: Some(Reduction::Add),
                lanes: below(lanes),
            };
            lanes as usize
        ];
        assert_eq!(
            run.vector_shape(&whole),
            Some(Shape::Active(Reduction::Add, 0))
        );
    }
}

/// The run over the section of `words`, a program in waves of 64 lanes
/// where `wave64`, starting at its first instruction and ending before its
/// last: the program and the run.
fn ran(words: &[u32], wave64: bool) -> (Program, Run) {
    let program = built(words, wave64, 8);
    let ops = &program.blocks[0].ops;
    let mut run = Run::new(if wave64 { 64 } else { 32 }, 20);
    for (place, op) in ops.iter().enumerate().take(ops.len() - 2).skip(1) {
        run.step(
            op,
            Site {
                block: 0,
                op: place,
            },
        );
    }
    (program, run)
}

/// What the section of `words` left in VGPR 1, as the last value written
/// to it.
fn left_in_one(program: &Program, run: &Run) -> Option<Written> {
    let register = Register::vector(1);
    program.blocks[0]
        .ops
        .iter()
        .flat_map(|op| &op.writes)
        .rfind(|&&(written, _)| written == register)
        .and_then(|&(_, value)| run.written.get(&value).cloned())
}

/// Spec 12 8.8.4: a DPP move with `EXEC` narrowed to -2 is nothing the run
/// follows, in waves of 32 lanes and of 64.
#[test]
fn dpp_moves_need_a_full_exec() {
    for wave64 in [false, true] {
        let (save, set, restore) = if wave64 {
            ("s_or_saveexec_b64", "s_mov_b64", "s_mov_b64")
        } else {
            ("s_or_saveexec_b32", "s_mov_b32", "s_mov_b32")
        };
        let words = [
            sop1(save, SAVED, MINUS_ONE),
            vop1("v_mov_b32", 2, int(7)),
            sop1(set, EXEC_LOW, MINUS_TWO),
            vop1("v_mov_b32", 1, DPP),
            rows(2, 0x111),
            sop1(restore, EXEC_LOW, SAVED),
            sopp("s_endpgm", 0),
        ];
        let (program, run) = ran(&words, wave64);
        let Some(Written::Vector(lanes)) = left_in_one(&program, &run) else {
            panic!("v1 was written");
        };
        assert!(
            lanes.iter().all(|&held| held == Held::Unknown),
            "wave64 {wave64}"
        );
    }
}

/// Spec 12 8.8.8: in a wave of 32 lanes, `EXEC` set whole by a 64-bit move,
/// or by its low and high dwords apart, lets a DPP move of the constant 7,
/// each lane reading its row's mirror, leave 7 in every lane.
#[test]
fn a_constant_moved_through_dpp_stays_constant() {
    let whole = [sop1("s_mov_b64", EXEC_LOW, MINUS_ONE)];
    let apart = [
        sop1("s_mov_b32", EXEC_LOW, MINUS_ONE),
        sop1("s_mov_b32", EXEC_HIGH, MINUS_ONE),
    ];
    for set in [&whole[..], &apart[..]] {
        let words = [
            &[
                sop1("s_or_saveexec_b32", SAVED, MINUS_ONE),
                vop1("v_mov_b32", 2, int(7)),
            ][..],
            set,
            &[
                vop1("v_mov_b32", 1, DPP),
                rows(2, 0x140),
                vop1("v_mov_b32", 3, vgpr(1)),
                sop1("s_mov_b32", EXEC_LOW, SAVED),
                sopp("s_endpgm", 0),
            ],
        ]
        .concat();
        let (program, run) = ran(&words, false);
        let left = left_in_one(&program, &run);
        let Some(Written::Vector(lanes)) = left else {
            panic!("v1 was written");
        };
        assert!(
            lanes.iter().all(|&held| held == Held::Constant(7)),
            "{lanes:?}"
        );
    }
}

/// Spec 12 3.19 simulation step 5: a `v_cndmask_b32` whose identity is a
/// VGPR the section set to +infinity, of a value from before and the saved
/// mask, makes each lane its own one-lane term with that identity, as the
/// compiler's float minimum starts.
#[test]
fn identities_held_in_vgprs_make_terms() {
    let infinity = 0x7F80_0000;
    let mut words = vec![
        sop1("s_or_saveexec_b32", SAVED, MINUS_ONE),
        vop1("v_mov_b32", 2, LITERAL),
        infinity,
    ];
    words.extend(vop3_three("v_cndmask_b32", 1, vgpr(2), vgpr(3), SAVED));
    words.extend([sop1("s_mov_b32", EXEC_LOW, SAVED), sopp("s_endpgm", 0)]);
    let (program, run) = ran(&words, false);
    let Some(Written::Vector(lanes)) = left_in_one(&program, &run) else {
        panic!("v1 was written");
    };
    assert!((0..).zip(&lanes).all(|(lane, &held)| held
        == Held::Lanes {
            term: 0,
            reduction: None,
            lanes: 1 << lane,
        }));
    assert_eq!(run.terms[0].identity, infinity);
}

/// What the section of `words` left in VGPR `register`, as the last value
/// written to it.
fn left_in(program: &Program, run: &Run, register: u16) -> Option<Written> {
    let register = Register::vector(register);
    program.blocks[0]
        .ops
        .iter()
        .flat_map(|op| &op.writes)
        .rfind(|&&(written, _)| written == register)
        .and_then(|&(_, value)| run.written.get(&value).cloned())
}

/// Spec 12 3.19 simulation step 5, the 64-bit integer add (addendum of
/// 2026-12-04): each lane's two dwords put in by `v_cndmask_b32` with
/// identity 0 under the saved mask, each pair of lanes brought together by
/// DPP8 moves and added by `v_add_co_u32` and the `v_add_co_ci_u32` that
/// takes its carry, leaves each lane the low dwords' sum and the high dword
/// of the 64-bit sum over its pair.
#[test]
fn wide_adds_make_sums_of_pairs() {
    let swap = (0..8_u32).fold(0, |word, place| word | ((place ^ 1) << (8 + 3 * place)));
    let mut words = vec![sop1("s_or_saveexec_b32", SAVED, MINUS_ONE)];
    words.extend(vop3_three("v_cndmask_b32", 1, int(0), vgpr(3), SAVED));
    words.extend(vop3_three("v_cndmask_b32", 2, int(0), vgpr(4), SAVED));
    words.extend([
        vop1("v_mov_b32", 5, DPP8),
        swap | 1,
        vop1("v_mov_b32", 6, DPP8),
        swap | 2,
    ]);
    words.extend(vop3_carry(
        "v_add_co_u32",
        1,
        VCC_LOW,
        [vgpr(1), vgpr(5), 0],
    ));
    words.extend([
        vop2("v_add_co_ci_u32", 7, vgpr(2), 6),
        sop1("s_mov_b32", EXEC_LOW, SAVED),
        sopp("s_endpgm", 0),
    ]);
    let (program, run) = ran(&words, false);
    let Some(Written::Vector(low)) = left_in(&program, &run, 1) else {
        panic!("v1 was written");
    };
    let Some(Written::Vector(high)) = left_in(&program, &run, 7) else {
        panic!("v7 was written");
    };
    for lane in 0..32_u32 {
        let pair = 0b11 << (lane & !1);
        assert_eq!(
            low[lane as usize],
            Held::Lanes {
                term: 0,
                reduction: Some(Reduction::Add),
                lanes: pair,
            },
            "lane {lane}"
        );
        assert_eq!(
            high[lane as usize],
            Held::Wide {
                low: 0,
                high: 1,
                lanes: pair,
            },
            "lane {lane}"
        );
    }
}

/// Spec 12 3.19 simulation step 5, `v_add_f64`: each lane's two dwords put
/// in by `v_cndmask_b32` over VGPRs the section cleared, under the saved
/// mask, each pair of lanes brought together by DPP8 moves of either dword
/// and added as doubles, leaves each lane both dwords of the 64-bit float
/// sum over its pair.
#[test]
fn double_adds_make_sums_of_pairs() {
    let swap = (0..8_u32).fold(0, |word, place| word | ((place ^ 1) << (8 + 3 * place)));
    let mut words = vec![
        sop1("s_or_saveexec_b32", SAVED, MINUS_ONE),
        vop1("v_mov_b32", 1, int(0)),
        vop1("v_mov_b32", 2, int(0)),
    ];
    words.extend(vop3_three("v_cndmask_b32", 1, vgpr(1), vgpr(3), SAVED));
    words.extend(vop3_three("v_cndmask_b32", 2, vgpr(2), vgpr(4), SAVED));
    words.extend([
        vop1("v_mov_b32", 5, DPP8),
        swap | 1,
        vop1("v_mov_b32", 6, DPP8),
        swap | 2,
    ]);
    words.extend(vop3("v_add_f64", 1, vgpr(5), vgpr(1)));
    words.extend([sop1("s_mov_b32", EXEC_LOW, SAVED), sopp("s_endpgm", 0)]);
    let (program, run) = ran(&words, false);
    let Some(Written::Vector(low)) = left_in(&program, &run, 1) else {
        panic!("v1 was written");
    };
    let Some(Written::Vector(high)) = left_in(&program, &run, 2) else {
        panic!("v2 was written");
    };
    for lane in 0..32_u32 {
        let lanes = 0b11 << (lane & !1);
        for (upper, held) in [(false, low[lane as usize]), (true, high[lane as usize])] {
            assert_eq!(
                held,
                Held::Double {
                    low: 0,
                    high: 1,
                    lanes,
                    upper,
                },
                "lane {lane}"
            );
        }
    }
}
