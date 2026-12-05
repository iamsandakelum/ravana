//! Dispatches past the card's 65,535 groups along X, folded by the host
//! into rows of equal length along Y, on WARP and the card: every group the
//! console asked for runs once with its own id, the groups past them leave,
//! and a dispatch the host did not fold keeps the host's ids.

use super::LowerOutput;
use super::card::{
    Around, DESCRIPTOR, UAV_VIEW, descriptor, gpus, rows_ran, validated_with, viewing,
};
use super::fold::ROW;
use super::options::{HostFacts, LowerSwitches};
use crate::emit::binding::{HostWord, WordKind};
use crate::encode::{LITERAL, int, mubuf, sopp, vop1, vop2};
use crate::native::{self, Dispatch, StageIo};

/// The bits of `COMPUTE_PGM_RSRC2` that load the group id's x and y into
/// the two SGPRs after the six user ones.
const GROUP_XY: u32 = (1 << 7) | (1 << 8);

/// What each group adds for each step of its id along Y.
const STEP: u32 = 1000;

/// A program of one thread a group that adds 1 plus 1,000 times its group's
/// y to the dword of its root view at its group's x, the group id's x in
/// s6 and y in s7.
fn marking() -> native::Program {
    let words = [
        descriptor(Around::Plain),
        vec![
            vop1("v_mov_b32", 1, 6),
            vop2("v_lshlrev_b32", 2, int(2), 1),
            vop1("v_mov_b32", 3, 7),
            vop2("v_mul_u32_u24", 3, LITERAL, 3),
            STEP,
            vop2("v_add_nc_u32", 3, int(1), 3),
        ],
        mubuf("buffer_atomic_add", 3, 2, DESCRIPTOR, int(0), 0).to_vec(),
        vec![sopp("s_endpgm", 0)],
    ]
    .concat();
    let mut native = viewing(&words, UAV_VIEW, 1);
    native.io = StageIo::Compute(Dispatch {
        rsrc2: (6 << 1) | GROUP_XY,
        threads: [1, 1, 1],
    });
    native
}

/// The marking program lowered with folded dispatches taken, or not.
fn lowered(fold_groups: bool) -> LowerOutput {
    let switches = LowerSwitches {
        fold_groups,
        ..LowerSwitches::default()
    };
    validated_with(&marking(), HostFacts::default(), switches)
}

/// The user-data index of the folded dispatch's host word in `output`.
fn fold_index(output: &LowerOutput) -> Option<usize> {
    output
        .user_data
        .iter()
        .find(|word| word.kind == WordKind::Host(HostWord::DispatchFold))
        .and_then(|word| usize::try_from(word.index).ok())
}

/// Dispatches of 100,000 and of 200,001 groups along X, folded into two
/// rows of 50,000 and four of 50,001: every group asked for adds 1 once at
/// its own x, its y read as 0, and the groups of the last row past the
/// groups asked for add nothing.
#[test]
fn folded_dispatches_run_every_group_once() {
    let output = lowered(true);
    let fold = fold_index(&output).unwrap();
    for asked in [100_000_u32, 200_001] {
        let rows = asked.div_ceil(ROW);
        let length = asked.div_ceil(rows);
        let mut user_data = vec![0; 16];
        user_data[fold] = asked;
        let start = vec![0; usize::try_from(length * rows).unwrap()];
        for mut gpu in gpus() {
            let marks = rows_ran(&mut gpu, &output, &user_data, &start, (length, rows));
            for (x, &mark) in (0..).zip(&marks) {
                let expected = u32::from(x < asked);
                assert_eq!(mark, expected, "group {x} of {asked}");
            }
        }
    }
}

/// A dispatch the host did not fold, its host word 0, keeps the host's ids:
/// five groups along X and three along Y each add at their own x, with
/// their own y.
#[test]
fn unfolded_dispatches_keep_their_ids() {
    let output = lowered(true);
    let fold = fold_index(&output).unwrap();
    let mut user_data = vec![0; 16];
    user_data[fold] = 0;
    for mut gpu in gpus() {
        let marks = rows_ran(&mut gpu, &output, &user_data, &[0; 8], (5, 3));
        let row = 3 + STEP * (1 + 2);
        assert_eq!(marks, [row, row, row, row, row, 0, 0, 0]);
    }
}

/// With the switch off, a program reading its group's id asks for no host
/// word of a folded dispatch.
#[test]
fn folds_only_where_the_switch_asks() {
    assert_eq!(fold_index(&lowered(false)), None);
    assert!(fold_index(&lowered(true)).is_some());
}
