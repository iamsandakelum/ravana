//! The own-bit loop proof's cases (spec 12 8.9): a light loop over the bits
//! of a wave OR, each lane working only at its own bits, is proven, and its
//! first-lane read's source is alike; every lane working at every bit, the
//! bit number or a count of rounds read after the loop, the bits still to
//! visit read in the body, and an LDS write every lane passes are not. On
//! the card, a light loop over an OR a section takes where not every lane
//! of a console wave of 64 runs counts each lane's own bits.

use super::card::{Around, UAV_VIEW, descriptor, viewing};
use super::halves_tests::{
    DPP, LANE, MINUS_ONE, RESULTS, THREADS, VALUE, WAVE, program, stored, words,
};
use super::own_bits::prove_own_bits;
use crate::encode::{int, sop1, sop2, sopc, sopp, vgpr, vop1, vop2, vop3, vop3_three, vopc};
use crate::front::ir::Value;
use crate::prepare::prepare;

/// The VGPR holding each lane's own bits, the value the section ORs.
const OWN: u32 = 7;

/// The SGPR the section's saved mask stands in.
const SAVED: u32 = 40;

/// The SGPR the wave OR, then the bits still to visit, are held in.
const BITS: u32 = 30;

/// The SGPR the lowest bit's number is put in.
const NUMBER: u32 = 31;

/// The SGPR the lowest bit is made in.
const BIT: u32 = 32;

/// The SGPR `EXEC` is saved in around the body.
const AROUND: u32 = 33;

/// The SGPR a count of rounds is kept in.
const ROUNDS: u32 = 34;

/// The VGPR each lane's test value is made in.
const TESTED: u32 = 3;

/// The VGPR the body adds into.
const WORK: u32 = 8;

/// The VGPR a value is read into after the loop.
const AFTER: u32 = 9;

/// The SGPR code of VCC's low dword.
const VCC_LOW: u32 = 106;

/// The SGPR code of `EXEC`'s low dword.
const EXEC_LOW: u32 = 126;

/// What the light loop's words hold besides the plain loop.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Variant {
    /// The plain light loop.
    #[default]
    Plain,
    /// The body runs in every lane, with no test of the lane's own bit.
    EveryLane,
    /// The bit number is read after the loop.
    NumberAfter,
    /// The bits still to visit are read in the body.
    BitsInBody,
    /// A count of rounds is kept, and read after the loop where `read`.
    Rounds {
        /// Whether the count is read after the loop.
        read: bool,
    },
    /// An LDS write every lane passes stands before the test.
    LdsWrite,
}

/// The words of a compute program of 32 lanes whose lanes hold bits 0 to
/// 3 of their index, a stand-in for a whole-wave section's OR of them, and
/// the light loop over the OR's bits as `variant` says.
fn light_loop(variant: Variant) -> Vec<u32> {
    let mut body = vec![vop2("v_add_nc_u32", WORK, int(1), WORK)];
    if variant == Variant::BitsInBody {
        body.push(vop1("v_mov_b32", AFTER, BITS));
    }
    let tested = if variant == Variant::EveryLane {
        body
    } else {
        let mut tested = vec![
            vop2("v_and_b32", TESTED, BIT, OWN),
            vopc("v_cmp_ne_u32", int(0), TESTED),
            sop1("s_and_saveexec_b32", AROUND, VCC_LOW),
            sopp("s_cbranch_execz", i16::try_from(body.len()).unwrap()),
        ];
        tested.extend(body);
        tested.push(sop2("s_or_b32", EXEC_LOW, EXEC_LOW, AROUND));
        tested
    };
    let mut round = vec![
        sop1("s_ff1_i32_b32", NUMBER, BITS),
        sop2("s_lshl_b32", BIT, int(1), NUMBER),
        sop2("s_andn2_b32", BITS, BITS, BIT),
    ];
    if variant == Variant::LdsWrite {
        round.extend(crate::encode::ds("ds_write_b32", 0, WORK, 0));
    }
    if matches!(variant, Variant::Rounds { .. }) {
        round.push(sop2("s_add_i32", ROUNDS, ROUNDS, int(1)));
    }
    round.extend(tested);
    round.push(sopc("s_cmp_lg_u32", BITS, int(0)));
    let back = -i16::try_from(round.len() + 1).unwrap();
    round.push(sopp("s_cbranch_scc1", back));
    let mut after = Vec::new();
    if variant == Variant::NumberAfter {
        after.push(vop1("v_mov_b32", AFTER, NUMBER));
    }
    if variant == (Variant::Rounds { read: true }) {
        after.push(vop1("v_mov_b32", AFTER, ROUNDS));
    }
    let mut words = descriptor(Around::Plain);
    words.extend([
        vop2("v_and_b32", OWN, int(15), 0),
        sop1("s_mov_b32", SAVED, EXEC_LOW),
        sop1("s_mov_b32", ROUNDS, int(0)),
        vop1("v_mov_b32", WORK, int(0)),
        vop1("v_mov_b32", AFTER, int(0)),
    ]);
    words.extend(vop3("v_readlane_b32", BITS, vgpr(OWN), int(0)));
    words.push(sopc("s_cmp_eq_u32", BITS, int(0)));
    words.push(sopp("s_cbranch_scc1", i16::try_from(round.len()).unwrap()));
    words.extend(round);
    words.extend(after);
    words.extend(crate::encode::mubuf(
        "buffer_store_dword",
        WORK,
        0,
        8,
        int(0),
        0,
    ));
    words.extend(crate::encode::mubuf(
        "buffer_store_dword",
        AFTER,
        0,
        8,
        int(0),
        4,
    ));
    words.push(sopp("s_endpgm", 0));
    words
}

/// The proof's answer for the light loop of `variant`: the OR is the value
/// `v_readlane_b32` makes, the source the first `v_and_b32`'s and the mask
/// the copy of `EXEC`'s.
fn proven(variant: Variant) -> Result<usize, &'static str> {
    let native = viewing(&light_loop(variant), UAV_VIEW, 32);
    let prepared = prepare(&native).unwrap();
    let ir = &prepared.program;
    let written = |name: &str| -> Value {
        ir.blocks
            .iter()
            .flat_map(|block| &block.ops)
            .find(|op| op.machine.name() == name)
            .and_then(|op| op.writes.first())
            .map(|&(_, value)| value)
            .unwrap()
    };
    let or = written("v_readlane_b32");
    let source = written("v_and_b32");
    let mask = ir.blocks[0]
        .ops
        .iter()
        .find(|op| {
            op.machine.name() == "s_mov_b32"
                && op
                    .read(crate::isa::effects::Register::scalar(126))
                    .is_some()
        })
        .and_then(|op| op.writes.first())
        .map(|&(_, value)| value)
        .unwrap();
    prove_own_bits(ir, &prepared.lanes, &ir.defs(), (or, source, mask)).map(|bits| bits.header)
}

/// Case 1: the light loop, the body only where the lane's own bits hold the
/// bit, is proven.
#[test]
fn proves_light_loops() {
    proven(Variant::default()).unwrap();
}

/// Case 2: every lane working at every bit is not proven.
#[test]
fn refuses_every_lane_at_every_bit() {
    assert_eq!(
        proven(Variant::EveryLane),
        Err("an own-bit loop whose lanes do not test their own bit")
    );
}

/// Case 3: the bit number read after the loop is not proven.
#[test]
fn refuses_bit_numbers_read_after() {
    assert_eq!(
        proven(Variant::NumberAfter),
        Err("an own-bit loop's value outliving its round")
    );
}

/// Case 4: the bits still to visit read in the body are not proven.
#[test]
fn refuses_bits_read_in_the_body() {
    assert_eq!(
        proven(Variant::BitsInBody),
        Err("an own-bit loop's value outliving its round")
    );
}

/// Case 5: a count of rounds read after the loop is not proven; without
/// that read it is.
#[test]
fn takes_counts_of_rounds_only_unread() {
    assert_eq!(
        proven(Variant::Rounds { read: true }),
        Err("an own-bit loop's value outliving its round")
    );
    assert!(proven(Variant::Rounds { read: false }).is_ok());
}

/// Case 6: an LDS write every lane passes is not proven.
#[test]
fn refuses_lds_writes_every_lane_passes() {
    assert_eq!(
        proven(Variant::LdsWrite),
        Err("an effect outside an own-bit loop's own bits")
    );
}

/// The VGPR a section's OR is made in.
const ORED: u32 = 16;

/// The VGPR the permlane across rows reads into.
const ACROSS: u32 = 17;

/// The VGPR holding each lane's own bits in the card test.
const MINE: u32 = 20;

/// The SGPR pair the section saves `EXEC` in.
const SECTION_SAVED: u32 = 40;

/// The SGPR the upper half's OR is read into.
const UPPER: u32 = 42;

/// The SGPR pair `EXEC` is saved in around the branch.
const BRANCH: u32 = 24;

/// The SGPR pair `EXEC` is saved in around the card test's body.
const LOOP_AROUND: u32 = 48;

/// The source code of DPP8 selects.
const DPP8: u32 = 0xE9;

/// The DPP control of a row mirror.
const ROW_MIRROR: u32 = 0x140;

/// The console lanes below which the card test's branch runs: across both
/// halves of a console wave.
const BELOW: u32 = 40;

/// The DPP8 dword of source `source` with the eight lane selects `selects`.
fn eights(source: u32, selects: [u32; 8]) -> u32 {
    (0..)
        .zip(selects)
        .fold(source, |word, (place, select): (u32, u32)| {
            word | (select << (8 + 3 * place))
        })
}

/// The words of a section taking the OR of `value`'s VGPR over every lane
/// of the console wave, the lanes `EXEC` left out taking 0, into the SGPR
/// `read`, as the console's compiler expands a wave OR of 64 lanes.
fn or_section(value: u32, read: u32) -> Vec<u32> {
    let mut words = vec![sop1("s_or_saveexec_b64", SECTION_SAVED, MINUS_ONE)];
    words.extend(vop3_three(
        "v_cndmask_b32",
        ORED,
        int(0),
        vgpr(value),
        SECTION_SAVED,
    ));
    for selects in [
        [1, 0, 3, 2, 5, 4, 7, 6],
        [2, 2, 0, 0, 6, 6, 4, 4],
        [4, 4, 4, 4, 0, 0, 0, 0],
    ] {
        words.extend([vop2("v_or_b32", ORED, DPP8, ORED), eights(ORED, selects)]);
    }
    words.extend([
        vop2("v_or_b32", ORED, DPP, ORED),
        ORED | (ROW_MIRROR << 8) | (1 << 19) | (0xF << 24) | (0xF << 28),
    ]);
    words.extend(vop3_three(
        "v_permlanex16_b32",
        ACROSS,
        vgpr(ORED),
        int(0),
        int(0),
    ));
    words.push(vop2("v_or_b32", ORED, vgpr(ACROSS), ORED));
    words.extend(vop3("v_readlane_b32", UPPER, vgpr(ORED), int(32)));
    words.push(vop2("v_or_b32", ORED, UPPER, ORED));
    words.extend(vop3("v_readlane_b32", read, vgpr(ORED), int(0)));
    words.push(sop1("s_mov_b64", EXEC_LOW, SECTION_SAVED));
    words
}

/// The words of the light loop over the bits of the SGPR `bits`, each lane
/// adding 1 into [`RESULTS`] at each of its own bits in `mine`.
fn counting_loop(bits: u32, mine: u32) -> Vec<u32> {
    let body = [vop2("v_add_nc_u32", RESULTS, int(1), RESULTS)];
    let mut round = vec![
        sop1("s_ff1_i32_b32", NUMBER, bits),
        sop2("s_lshl_b32", BIT, int(1), NUMBER),
        sop2("s_andn2_b32", bits, bits, BIT),
        vop2("v_and_b32", TESTED, BIT, mine),
        vopc("v_cmp_ne_u32", int(0), TESTED),
        sop1("s_and_saveexec_b64", LOOP_AROUND, VCC_LOW),
        sopp("s_cbranch_execz", i16::try_from(body.len()).unwrap()),
    ];
    round.extend(body);
    round.extend([
        sop2("s_or_b64", EXEC_LOW, EXEC_LOW, LOOP_AROUND),
        sopc("s_cmp_lg_u32", bits, int(0)),
    ]);
    let back = -i16::try_from(round.len() + 1).unwrap();
    round.push(sopp("s_cbranch_scc1", back));
    let mut words = vec![
        sopc("s_cmp_eq_u32", bits, int(0)),
        sopp("s_cbranch_scc1", i16::try_from(round.len()).unwrap()),
    ];
    words.extend(round);
    words
}

/// Spec 12 3.25 on the card: in console waves of 64 run as two host waves,
/// the lanes below 40 of each, across both halves, OR their own bits, the
/// low four of three times their thread id plus one, and walk the OR's
/// bits, each counting only its own. The halves cannot meet there, and the
/// own-bit proof lets each host wave's own OR stand: every such lane
/// counts its own bits, as on the console, and the others none.
#[test]
fn light_loops_count_their_own_bits() {
    let inside = [or_section(MINE, BITS), counting_loop(BITS, MINE)].concat();
    let body = [
        vec![
            vop2("v_and_b32", MINE, int(15), VALUE),
            vop1("v_mov_b32", RESULTS, int(0)),
            vop1("v_mov_b32", RESULTS + 1, int(0)),
            vop1("v_mov_b32", RESULTS + 2, int(0)),
            vop1("v_mov_b32", RESULTS + 3, int(0)),
            vopc("v_cmp_gt_u32", int(BELOW), LANE),
            sop1("s_and_saveexec_b64", BRANCH, VCC_LOW),
            sopp("s_cbranch_execz", i16::try_from(inside.len()).unwrap()),
        ],
        inside,
        vec![sop2("s_or_b64", EXEC_LOW, EXEC_LOW, BRANCH)],
    ]
    .concat();
    let native = program(&words(&body), THREADS, 0);
    for found in stored(&native, [0; 4]) {
        for (thread, got) in (0..THREADS).zip(found) {
            let own = (3 * thread + 1) & 15;
            let expected = if thread % WAVE < BELOW {
                own.count_ones()
            } else {
                0
            };
            assert_eq!(got, [expected, 0, 0, 0], "thread {thread}");
        }
    }
}
