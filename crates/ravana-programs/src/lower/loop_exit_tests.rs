//! Loops at their limit with AMD's own driver: a loop closing with a jump
//! back from a block one branch alone reaches counts its rounds at that
//! branch, and a lane at the limit leaves by the loop's own exit and goes
//! on after the loop, where in the plain form it ends the program at the
//! closing jump; under the compatibility layer, with the switch at `0` and
//! on other cards the plain form stays; on WARP and the card the lanes cut
//! off store the rounds they made in the one form and nothing in the
//! other.

use super::card::{
    LANES, STORED, UAV_VIEW, gpus, lane_program, lanes_ran, validated_with, viewing,
};
use super::options::{AmdForms, HostFacts, LowerSwitches};
use crate::emit::switches::{LoopLimit, lower_switches};
use crate::encode::{int, sop1, sop2, sopc, sopp, vop1, vop2};
use crate::native;

/// The SGPR counting rounds.
const ROUNDS: u32 = 30;

/// The rounds the loop asks for, past the limit the tests set.
const ASKED: u32 = 40;

/// The rounds a loop makes at the limit the tests set.
const LIMIT: u32 = 16;

/// The root constants: the bound the loop reads in s3.
const CONSTANTS: [u32; 4] = [0, 0, 0, ASKED];

/// The switches with `RAVANA_AMD_LOOP_EXIT` set to `0` where `off`, and a
/// limit of [`LIMIT`] rounds.
fn switches(off: bool) -> LowerSwitches {
    LowerSwitches {
        loop_limit: LoopLimit::parse(Some(&LIMIT.to_string())),
        ..lower_switches(|name| (off && name == "RAVANA_AMD_LOOP_EXIT").then(|| String::from("0")))
    }
}

/// A program counting its rounds into [`STORED`] while its round count is
/// below the bound in s3, its closing jump in a block of its own that only
/// the loop's test reaches, then storing what it counted.
fn latched() -> native::Program {
    let body = [
        vop1("v_mov_b32", STORED, int(0)),
        sop1("s_mov_b32", ROUNDS, int(0)),
        vop2("v_add_nc_u32", STORED, int(1), STORED),
        sop2("s_add_u32", ROUNDS, ROUNDS, int(1)),
        sopc("s_cmp_ge_u32", ROUNDS, 3),
        sopp("s_cbranch_scc1", 1),
        sopp("s_branch", -5),
    ];
    viewing(&lane_program(&body, &[STORED], None), UAV_VIEW, LANES)
}

/// An AMD card run by its own driver, or under the layer where `layered`.
fn amd(layered: bool) -> HostFacts {
    HostFacts {
        amd: true,
        layered,
        ..HostFacts::default()
    }
}

/// With AMD's own driver the loop's lanes cut off at 16 rounds leave by its
/// exit and store 16; with the switch at `0` and on another card they end
/// at the closing jump and store nothing, as one translation; under the
/// layer the switch changes nothing, the layer's own forms given either
/// way.
#[test]
fn lanes_at_the_limit_leave_by_the_loops_exit() {
    let native = latched();
    let folded = validated_with(&native, amd(false), switches(false));
    let plain = validated_with(&native, amd(false), switches(true));
    let layered = validated_with(&native, amd(true), switches(false));
    let layered_plain = validated_with(&native, amd(true), switches(true));
    let other = validated_with(&native, HostFacts::default(), switches(false));
    assert_ne!(folded.finished.container, plain.finished.container);
    assert_eq!(layered.finished.container, layered_plain.finished.container);
    assert_eq!(
        other.finished.container,
        validated_with(&native, HostFacts::default(), switches(true))
            .finished
            .container
    );
    let lanes: Vec<[u32; 4]> = (0..LANES).map(|lane| [lane, 0, 0, 0]).collect();
    for mut gpu in gpus() {
        for (output, stored) in [(&folded, LIMIT), (&plain, 0)] {
            let ran = lanes_ran(&mut gpu, output, CONSTANTS, &lanes, 1);
            for (got, lane) in ran.iter().zip(0..) {
                assert_eq!(got.as_slice(), &[stored, 0, 0, 0], "lane {lane}");
            }
        }
    }
}

/// The form is on by default and off where `RAVANA_AMD_LOOP_EXIT` is `0`.
#[test]
fn the_loop_exit_is_on_unless_switched_off() {
    assert!(switches(false).amd.keeps(AmdForms::LOOP_EXIT));
    assert!(!switches(true).amd.keeps(AmdForms::LOOP_EXIT));
}
