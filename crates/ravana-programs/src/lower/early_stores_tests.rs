//! A mesh program's outputs stored where their values are made: a position
//! made before a branch some lanes take and exported after it is stored
//! where its channels are made, tidied and untidied, and the validator
//! takes the program; with the switch at 0 it is stored at the export. A
//! position exported twice, or made round a loop holding its export, stays
//! at its export; where the counts the request asks for are set at a
//! block's end, a position made before them stays and one made after them
//! moves. On WARP and the card a program storing its position early stores
//! to its view what it stores with the switch at 0.

use super::card::{Around, DESCRIPTOR, USER_WORDS, descriptor, gpus};
use super::exchange_tests::{
    EXEC_LOW, LANE, MINUS_ONE, PLACE, STORED, mesh_program, mesh_signatures, ran_container_given,
};
use super::meshes::CountsSet;
use super::options::{HostFacts, LowerModes, LowerSwitches};
use super::{LowerInput, LowerOutput, lower_program};
use crate::dxil::tests::signed;
use crate::emit::switches::Optimisation;
use crate::encode::{
    LITERAL, exp, int, mubuf, sop1, sop2, sopc, sopp, vgpr, vop1, vop2, vop3, vop3_three, vopc,
};
use crate::prepare::prepare;

/// The VGPR a mesh program finds its group's first thread in.
const GROUP: u32 = 5;

/// The VGPR the thread's flat id in its group is made in.
const FLAT: u32 = 10;

/// The VGPR the thread's index among all groups is made in.
const THREAD: u32 = 11;

/// The VGPR a branch's lanes work a value out in.
const WORKED: u32 = 13;

/// The SGPR a mesh program finds its wave's index in, in bits 24 to 27.
const WAVE_INFO: u32 = 3;

/// The SGPR the console wave's index is made in.
const WAVE: u32 = 20;

/// The SGPR the group's first thread is read into.
const BASE: u32 = 24;

/// The SGPR pair a branch keeps `EXEC` in.
const SAVED: u32 = 36;

/// The SGPR counting a loop's rounds.
const ROUNDS: u32 = 38;

/// The SGPR code of M0.
const M0: u32 = 124;

/// The message id of the allocation request.
const ALLOCATION: i16 = 9;

/// The export target of the position.
const POSITION: u32 = 12;

/// The export target of the primitive.
const PRIMITIVE: u32 = 20;

/// The words building the root view's descriptor and putting the thread's
/// console lane, flat id, index among all groups and byte offset in their
/// VGPRs.
fn frame() -> Vec<u32> {
    [
        descriptor(Around::Mesh),
        vec![sop2("s_bfe_u32", WAVE, WAVE_INFO, LITERAL), 0x0004_0018],
        vop3("v_mbcnt_lo_u32_b32", LANE, MINUS_ONE, int(0)).to_vec(),
        vop3("v_mbcnt_hi_u32_b32", LANE, MINUS_ONE, vgpr(LANE)).to_vec(),
        vop3_three("v_lshl_add_u32", FLAT, WAVE, int(6), vgpr(LANE)).to_vec(),
        vec![
            vop1("v_readfirstlane_b32", BASE, vgpr(GROUP)),
            vop2("v_add_nc_u32", THREAD, BASE, FLAT),
            vop2("v_lshlrev_b32", PLACE, int(2), THREAD),
        ],
    ]
    .concat()
}

/// The words making a position of the thread's index, 0, 0 and 1.
fn made() -> Vec<u32> {
    vec![
        vop1("v_cvt_f32_u32", 1, vgpr(THREAD)),
        vop1("v_mov_b32", 2, int(0)),
        vop1("v_mov_b32", 3, int(0)),
        vop1("v_mov_b32", 4, LITERAL),
        1.0_f32.to_bits(),
    ]
}

/// The words exporting the position made.
fn exported() -> Vec<u32> {
    exp(POSITION, 0xF, [1, 2, 3, 4], true, false).to_vec()
}

/// The words of a branch the lanes below 16 take, working out a value from
/// the thread's index and storing it at the thread's offset, the others
/// storing nothing.
fn branch() -> Vec<u32> {
    let inside = [
        vec![vop2("v_mul_u32_u24", WORKED, int(3), THREAD)],
        mubuf("buffer_store_dword", WORKED, PLACE, DESCRIPTOR, int(0), 0).to_vec(),
    ]
    .concat();
    [
        vec![
            vopc("v_cmp_gt_u32", int(16), LANE),
            sop1("s_and_saveexec_b64", SAVED, 106),
            sopp("s_cbranch_execz", i16::try_from(inside.len()).unwrap()),
        ],
        inside,
        vec![sop1("s_mov_b64", EXEC_LOW, SAVED)],
    ]
    .concat()
}

/// The words exporting a triangle of vertices 0, 1 and 2, then ending.
fn ending() -> Vec<u32> {
    [
        vec![vop1("v_mov_b32", STORED, LITERAL), 1 << 10 | 2 << 20],
        exp(PRIMITIVE, 0x1, [7, 7, 7, 7], true, false).to_vec(),
        vec![sopp("s_endpgm", 0)],
    ]
    .concat()
}

/// The words of a mesh program making its position, then running the
/// branch, then exporting the position and a triangle.
fn early() -> Vec<u32> {
    [frame(), made(), branch(), exported(), ending()].concat()
}

/// The words copying root constants 0 and 1 to s28 and s29, before the
/// descriptor is built over them.
fn constants() -> Vec<u32> {
    vec![sop1("s_mov_b32", 28, 8), sop1("s_mov_b32", 29, 9)]
}

/// The words sending, from the group's first thread, a request for the
/// vertices and primitives copied from root constants 0 and 1, read back
/// from the first lane of VGPRs holding them, `EXEC` kept round it.
fn requested() -> Vec<u32> {
    let sent = [
        sop2("s_lshl_b32", 31, 31, int(12)),
        sop2("s_or_b32", 30, 31, 30),
        sop1("s_mov_b32", M0, 30),
        sopp("s_sendmsg", ALLOCATION),
    ];
    [
        vec![
            vop1("v_mov_b32", 14, 28),
            vop1("v_mov_b32", 15, 29),
            vop1("v_readfirstlane_b32", 30, vgpr(14)),
            vop1("v_readfirstlane_b32", 31, vgpr(15)),
            sop1("s_mov_b64", SAVED, EXEC_LOW),
            vopc("v_cmpx_eq_u32", int(0), FLAT),
            sopp("s_cbranch_execz", i16::try_from(sent.len()).unwrap()),
        ],
        sent.to_vec(),
        vec![sop1("s_mov_b64", EXEC_LOW, SAVED)],
    ]
    .concat()
}

/// `words` as a mesh program lowered with `switches`, its translation
/// taken by the validator.
fn lowered(words: &[u32], switches: LowerSwitches) -> LowerOutput {
    let native = mesh_program(words);
    let prepared = prepare(&native).unwrap();
    let output = lower_program(&LowerInput {
        program: 0,
        native: &native,
        prepared: &prepared,
        signatures: &mesh_signatures(),
        host: HostFacts::default(),
        switches,
        modes: LowerModes::default(),
    })
    .unwrap();
    assert_eq!(
        signed(&output.finished.container),
        output.finished.container
    );
    output
}

/// The switches with the outputs stored early where `early` and the counts
/// as asked where `counts`, the clean-up passes off where `untidied`.
fn storing(early: bool, counts: bool, untidied: bool) -> LowerSwitches {
    let mut switches = LowerSwitches {
        early_stores: early,
        mesh_counts: counts,
        ..LowerSwitches::default()
    };
    if untidied {
        switches.optimisation = Optimisation::parse(Some("0"));
    }
    switches
}

/// A position made before a branch and exported after it is stored where
/// its four channels are made, tidied and untidied; with the switch at 0 it
/// is stored at the export.
#[test]
fn stores_outputs_where_made() {
    for untidied in [false, true] {
        let moved = lowered(&early(), storing(true, true, untidied));
        let kept = lowered(&early(), storing(false, true, untidied));
        assert_eq!(moved.mesh.stored_early, [4, 4]);
        assert_eq!(kept.mesh.stored_early, [0, 0]);
        assert_ne!(moved.finished.container, kept.finished.container);
    }
}

/// A position exported twice, and one made round a loop holding its
/// export, stays at its export.
#[test]
fn keeps_outputs_written_twice_or_round_a_loop() {
    let twice = [frame(), made(), exported(), branch(), exported(), ending()].concat();
    assert_eq!(
        lowered(&twice, storing(true, true, false))
            .mesh
            .stored_early,
        [0, 8]
    );
    let round = [
        made(),
        exported(),
        vec![
            sop2("s_sub_u32", ROUNDS, ROUNDS, int(1)),
            sopc("s_cmp_lg_u32", ROUNDS, int(0)),
        ],
    ]
    .concat();
    let back = -i16::try_from(round.len() + 1).unwrap();
    let looped = [
        frame(),
        vec![sop1("s_mov_b32", ROUNDS, int(2))],
        round,
        vec![sopp("s_cbranch_scc1", back)],
        ending(),
    ]
    .concat();
    assert_eq!(
        lowered(&looped, storing(true, true, false))
            .mesh
            .stored_early,
        [0, 4]
    );
}

/// Where the counts its request asks for are set at the end of the block
/// reading them back, a position made in that block stays at its export
/// and one made after it moves; with the counts at their maxima both move.
#[test]
fn stores_early_only_after_the_counts() {
    let before = [
        constants(),
        frame(),
        made(),
        requested(),
        branch(),
        exported(),
        ending(),
    ]
    .concat();
    let after = [
        constants(),
        frame(),
        requested(),
        made(),
        branch(),
        exported(),
        ending(),
    ]
    .concat();
    let made = |words: &[u32], counts: bool| lowered(words, storing(true, counts, false)).mesh;
    for (words, stored) in [(&before, [0, 4]), (&after, [4, 4])] {
        let mesh = made(words, true);
        assert_eq!(mesh.counts, Some(CountsSet::Asked));
        assert_eq!(mesh.stored_early, stored);
    }
    assert_eq!(made(&before, false).stored_early, [4, 4]);
}

/// On WARP and the card, a program storing its position where it is made
/// stores to its view what it stores with the switch at 0.
#[test]
fn runs_with_outputs_stored_early() {
    let moved = lowered(&early(), storing(true, true, false));
    let kept = lowered(&early(), storing(false, true, false));
    let constants = [0; USER_WORDS as usize];
    let expected = ran_container_given(&kept.finished.container, gpus(), &constants);
    assert_eq!(
        ran_container_given(&moved.finished.container, gpus(), &constants),
        expected
    );
    let threads: Vec<u32> = (0..256)
        .map(|thread| if thread % 64 < 16 { 3 * thread } else { 0 })
        .collect();
    assert!(expected.iter().all(|stored| *stored == threads));
}
