//! Marks over small programs: an early-out left out keeps its branch as
//! the mark of a block that only goes on, its region the rest of the
//! program; a skip whose loop a wave with no lane left would go round for
//! ever, kept by the unmarked form, is left out as a mark, the loop's way
//! out of it against the lane's mask; and the unmarked forms keep no mark.

use super::{left, ways};
use crate::encode::{built, int, sop1, sop2, sopp, vgpr, vop1};
use crate::front::forms::{
    without_early_outs, without_early_outs_marked, without_skips, without_skips_marked,
};
use crate::front::ir::{Exit, Program};

/// The names of the instructions of `program`'s block `block`.
fn names(program: &Program, block: usize) -> Vec<&'static str> {
    program.blocks[block]
        .ops
        .iter()
        .map(|op| op.machine.name())
        .collect()
}

/// A program leaving by a branch to a lone `s_endpgm` when no lane is left.
fn leaving_early() -> Program {
    built(
        &[
            sop1("s_and_saveexec_b64", 2, 106),
            sopp("s_cbranch_execz", 2),
            vop1("v_mov_b32", 1, int(1)),
            sopp("s_endpgm", 0),
            sopp("s_endpgm", 0),
        ],
        true,
        4,
    )
}

/// A program skipping, when no lane is left, a loop that goes round for
/// ever with none left.
fn skipping_a_stall() -> Program {
    built(
        &[
            sop1("s_and_saveexec_b64", 2, 106),
            sopp("s_cbranch_execz", 2),
            vop1("v_not_b32", 1, vgpr(1)),
            sopp("s_cbranch_execz", -2),
            sop2("s_or_b64", 126, 126, 2),
            sopp("s_endpgm", 0),
        ],
        true,
        4,
    )
}

/// The early-out left out stays as the last instruction of its block,
/// which jumps on; the mark is found with the rest of the program as its
/// region, an early-out; the unmarked form keeps no mark.
#[test]
fn keeps_early_outs_left_out_as_marks() {
    let program = leaving_early();
    let form = without_early_outs_marked(&program).unwrap();
    assert_eq!(form.blocks[0].exit, Exit::Jump(1));
    assert_eq!(names(&form, 0), ["s_and_saveexec_b64", "s_cbranch_execz"]);
    let found = left(&form);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].block, 0);
    assert!(found[0].ends);
    assert_eq!(found[0].region, [false, true]);
    let plain = without_early_outs(&program).unwrap();
    assert_eq!(left(&plain), []);
}

/// The skip the unmarked form keeps for a loop that would not end is left
/// out as a mark, a skip, its region holding the loop, whose way out goes
/// past the region against the lane's mask.
#[test]
fn leaves_out_skips_whose_loops_a_gone_wave_leaves() {
    let program = skipping_a_stall();
    assert_eq!(without_skips(&program, false), (None, vec![8]));
    let form = without_skips_marked(&program, false).unwrap();
    let found = left(&form);
    assert_eq!(found.len(), 1);
    assert!(!found[0].ends);
    let looping = (0..form.blocks.len())
        .find(|&block| names(&form, block).contains(&"v_not_b32"))
        .unwrap();
    assert!(found[0].region[looping]);
    let way = ways(&form)[looping].unwrap();
    assert!(way.against);
    assert!(!found[0].region[way.to]);
}
