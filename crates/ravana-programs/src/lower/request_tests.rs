//! The counts a mesh program's allocation request asks for, found where
//! the console's compiler makes them: root constants each chosen against 1
//! by a mask of `EXEC` or none on whether either is 0, read back from the
//! first lane and sent from the group's first thread, set at the end of
//! the block reading them back; a request of two constants before the
//! body. Counts made of the wave's index, chosen by a compare of the lane,
//! or loaded where the program writes memory may differ in the group;
//! counts added rather than ored, no request and two requests keep the
//! maxima; so do counts no block every thread runs once before the outputs
//! holds: an export before them, a request inside a loop, or a group that
//! may end first. A program setting the counts asked for takes the
//! validator, tidied and untidied, and stores on WARP and the card what it
//! stores with the switch at 0; one keeping its maxima lowers byte for byte
//! as with the switch at 0, and one whose counts have no number the
//! lowering has is lowered again at its maxima.

use super::card::{Around, DESCRIPTOR, USER_WORDS, descriptor, gpus};
use super::exchange_tests::{
    EXEC_LOW, LANE, MINUS_ONE, PLACE, STORED, VCC_LOW, mesh_program, mesh_signatures,
    ran_container_given,
};
use super::group::alike_blocks;
use super::meshes::{CountsSet, FELL_BACK, SWITCHED_OFF};
use super::options::{HostFacts, LowerModes, LowerSwitches};
use super::request::{Count, DIFFER, NO_BLOCK, NOT_ONE, Request, SHAPE, requested};
use super::{LowerInput, LowerOutput, lower_program};
use crate::dxil::tests::signed;
use crate::emit::switches::Optimisation;
use crate::encode::{
    LITERAL, exp, int, mubuf, sop1, sop2, sopc, sopp, vgpr, vop1, vop2, vop3, vop3_three, vopc,
};
use crate::front::ir::{Program, Value};
use crate::isa::effects::Register;
use crate::prepare::{Prepared, prepare};
use crate::stage_io::Meaning;

/// The SGPR root constant 0, the vertices, is copied to.
const VERTICES: u32 = 28;

/// The SGPR root constant 1, the primitives, is copied to.
const PRIMITIVES: u32 = 29;

/// The SGPR the vertices asked for are read back into.
const ASKED_VERTICES: u32 = 30;

/// The SGPR the primitives asked for are read back into.
const ASKED_PRIMITIVES: u32 = 31;

/// The SGPR pair the mask of counts of 0 is made in.
const EMPTY: u32 = 32;

/// The SGPR pair the mask choosing 1 is made in.
const CHOSEN: u32 = 34;

/// The SGPR pair `EXEC` is kept in round the request.
const SAVED: u32 = 36;

/// The SGPR counting a loop's rounds.
const ROUNDS: u32 = 38;

/// The VGPR the vertices asked for are chosen in.
const CHOSE_VERTICES: u32 = 13;

/// The VGPR the primitives asked for are chosen in.
const CHOSE_PRIMITIVES: u32 = 14;

/// The VGPR a load's address is made in.
const ADDRESS: u32 = 15;

/// The VGPR the dword each thread stores is made in.
const KEPT: u32 = 16;

/// The VGPR a mesh program finds its group's first thread in.
const GROUP: u32 = 5;

/// The VGPR the thread's flat id in its group is made in.
const FLAT: u32 = 10;

/// The VGPR the thread's index among all groups is made in.
const THREAD: u32 = 11;

/// The SGPR a mesh program finds its wave's index in, in bits 24 to 27.
const WAVE_INFO: u32 = 3;

/// The SGPR the console wave's index is made in.
const WAVE: u32 = 20;

/// The SGPR the group's first thread is read into.
const BASE: u32 = 24;

/// The SGPR code of M0.
const M0: u32 = 124;

/// The message id of the allocation request.
const ALLOCATION: i16 = 9;

/// The export target of the position.
const POSITION: u32 = 12;

/// The export target of the primitive.
const PRIMITIVE: u32 = 20;

/// The words copying root constants 0 and 1 to [`VERTICES`] and
/// [`PRIMITIVES`], building the root view's descriptor over them and
/// putting the thread's console lane, flat id, index among all groups and
/// byte offset in their VGPRs.
fn frame() -> Vec<u32> {
    [
        vec![
            sop1("s_mov_b32", VERTICES, 8),
            sop1("s_mov_b32", PRIMITIVES, 9),
        ],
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

/// The words choosing the SGPRs `vertices` and `primitives` each against
/// 1, by the mask `mask`, or where none by one of `EXEC` or none on whether
/// either is 0 read back from the first lane, as the console's compiler
/// does, into VGPRs read back into [`ASKED_VERTICES`] and
/// [`ASKED_PRIMITIVES`].
fn chosen(vertices: u32, primitives: u32, mask: Option<u32>) -> Vec<u32> {
    let mut words = Vec::new();
    let mask = mask.unwrap_or_else(|| {
        words.extend([
            sopc("s_cmp_eq_u32", vertices, int(0)),
            sop2("s_cselect_b64", EMPTY, EXEC_LOW, int(0)),
            sopc("s_cmp_eq_u32", primitives, int(0)),
            sop2("s_cselect_b64", CHOSEN, EXEC_LOW, int(0)),
            sop2("s_or_b64", EMPTY, EMPTY, CHOSEN),
        ]);
        words.extend(vop3_three(
            "v_cndmask_b32",
            CHOSE_VERTICES,
            int(0),
            int(1),
            EMPTY,
        ));
        words.extend([
            vop1("v_readfirstlane_b32", ASKED_VERTICES, vgpr(CHOSE_VERTICES)),
            sop2("s_and_b32", ASKED_VERTICES, int(1), ASKED_VERTICES),
            sopc("s_cmp_eq_u32", ASKED_VERTICES, int(1)),
            sop2("s_cselect_b64", CHOSEN, EXEC_LOW, int(0)),
        ]);
        CHOSEN
    });
    words.extend(vop3_three(
        "v_cndmask_b32",
        CHOSE_VERTICES,
        vertices,
        int(1),
        mask,
    ));
    words.extend(vop3_three(
        "v_cndmask_b32",
        CHOSE_PRIMITIVES,
        primitives,
        int(1),
        mask,
    ));
    words.extend([
        vop1("v_readfirstlane_b32", ASKED_VERTICES, vgpr(CHOSE_VERTICES)),
        vop1(
            "v_readfirstlane_b32",
            ASKED_PRIMITIVES,
            vgpr(CHOSE_PRIMITIVES),
        ),
    ]);
    words
}

/// The words making M0 as the console's compiler does: the primitives
/// asked for shifted up by 12, ored with the vertices.
fn ored() -> Vec<u32> {
    vec![
        sop2("s_lshl_b32", ASKED_PRIMITIVES, ASKED_PRIMITIVES, int(12)),
        sop2("s_or_b32", ASKED_VERTICES, ASKED_PRIMITIVES, ASKED_VERTICES),
    ]
}

/// The words sending the allocation request from the group's first thread,
/// M0 moved from [`ASKED_VERTICES`] once `made` has made it there, `EXEC`
/// kept round it.
fn request(made: &[u32]) -> Vec<u32> {
    let sent = [
        made,
        &[
            sop1("s_mov_b32", M0, ASKED_VERTICES),
            sopp("s_sendmsg", ALLOCATION),
        ],
    ]
    .concat();
    [
        vec![
            sop1("s_mov_b64", SAVED, EXEC_LOW),
            vopc("v_cmpx_eq_u32", int(0), FLAT),
            sopp("s_cbranch_execz", i16::try_from(sent.len()).unwrap()),
        ],
        sent,
        vec![sop1("s_mov_b64", EXEC_LOW, SAVED)],
    ]
    .concat()
}

/// The words exporting a position of 0, 0, 0 and 1.
fn position() -> Vec<u32> {
    [
        vec![
            vop1("v_mov_b32", 1, int(0)),
            vop1("v_mov_b32", 2, int(0)),
            vop1("v_mov_b32", 3, int(0)),
            vop1("v_mov_b32", 4, LITERAL),
            1.0_f32.to_bits(),
        ],
        exp(POSITION, 0xF, [1, 2, 3, 4], true, false).to_vec(),
    ]
    .concat()
}

/// The words storing the asked vertices each thread read back at its
/// offset in the root view.
fn kept() -> Vec<u32> {
    [
        vec![vop1("v_mov_b32", KEPT, ASKED_VERTICES)],
        mubuf("buffer_store_dword", KEPT, PLACE, DESCRIPTOR, int(0), 0).to_vec(),
    ]
    .concat()
}

/// The words exporting a position and a triangle of vertices 0, 1 and 2,
/// then ending.
fn ending() -> Vec<u32> {
    [
        position(),
        vec![vop1("v_mov_b32", STORED, LITERAL), 1 << 10 | 2 << 20],
        exp(PRIMITIVE, 0x1, [7, 7, 7, 7], true, false).to_vec(),
        vec![sopp("s_endpgm", 0)],
    ]
    .concat()
}

/// The words of a mesh program asking for its root constants 0 and 1 as
/// the console's compiler does, storing the vertices read back, then
/// exporting.
fn compiled() -> Vec<u32> {
    [
        frame(),
        chosen(VERTICES, PRIMITIVES, None),
        kept(),
        request(&ored()),
        ending(),
    ]
    .concat()
}

/// The mesh program of `words` readied, with the counts its request asks
/// for and where they are set, or why it keeps its maxima, as the lowering
/// finds them with user data and the group's id alike on entry.
fn asked(words: &[u32]) -> (Result<Request, &'static str>, Prepared) {
    let prepared = prepare(&mesh_program(words)).unwrap();
    let (ir, lanes, trace, io) = (
        &prepared.program,
        &prepared.lanes,
        &prepared.trace,
        &prepared.io,
    );
    let entry = |value: Value| {
        trace.params.contains_key(&value)
            || matches!(
                io.inputs.get(&value),
                Some(Meaning::GroupId(_) | Meaning::MeshGroup)
            )
    };
    let every = alike_blocks(ir, lanes, entry).unwrap();
    let request = requested((ir, &ir.defs()), lanes, io, &every, &entry);
    (request, prepared)
}

/// The value the last first-lane read into SGPR `register` in `ir` makes.
fn read_back(ir: &Program, register: u32) -> Value {
    let register = Register::scalar(u16::try_from(register).unwrap());
    ir.blocks
        .iter()
        .flat_map(|block| &block.ops)
        .filter(|op| op.machine.name() == "v_readfirstlane_b32")
        .filter_map(|op| op.writes.iter().find(|&&(written, _)| written == register))
        .map(|&(_, value)| value)
        .next_back()
        .unwrap()
}

/// The block holding the last first-lane read into SGPR `register` in `ir`.
fn reading_block(ir: &Program, register: u32) -> usize {
    let value = read_back(ir, register);
    ir.blocks
        .iter()
        .position(|block| {
            block
                .ops
                .iter()
                .any(|op| op.writes.iter().any(|&(_, written)| written == value))
        })
        .unwrap()
}

/// The counts the console's compiler asks for are set at the end of the
/// block reading them back, which every thread runs once before the
/// exports; they are the values read back, and the exports' block comes
/// after them.
#[test]
fn sets_counts_the_compiler_asks_for() {
    let (request, prepared) = asked(&compiled());
    let ir = &prepared.program;
    let request = request.unwrap();
    let block = reading_block(ir, ASKED_VERTICES);
    assert_eq!(request.block, Some(block));
    assert_eq!(request.vertices, Count::Made(read_back(ir, ASKED_VERTICES)));
    assert_eq!(
        request.primitives,
        Count::Made(read_back(ir, ASKED_PRIMITIVES))
    );
    let exporting = prepared.io.exports.last().unwrap().site.block;
    assert!(request.after[exporting] && !request.after[block]);
}

/// A request of two constants in M0 sets them before the body, every
/// reached block after them.
#[test]
fn sets_constant_counts_before_the_body() {
    let made = [vec![
        sop1("s_mov_b32", ASKED_VERTICES, LITERAL),
        3 | 1 << 12,
    ]]
    .concat();
    let (request, _) = asked(&[frame(), request(&made), ending()].concat());
    let request = request.unwrap();
    assert_eq!(request.block, None);
    assert_eq!(
        (request.vertices, request.primitives),
        (Count::Fixed(3), Count::Fixed(1))
    );
    assert!(request.after.iter().all(|&after| after));
}

/// Counts made of the wave's index, chosen by a compare of the lane, or
/// loaded from the root view where the program stores to it may differ in
/// the group; loaded where it stores nothing they are alike.
#[test]
fn keeps_maxima_for_counts_that_may_differ() {
    let wave = [
        frame(),
        chosen(WAVE, PRIMITIVES, None),
        request(&ored()),
        ending(),
    ]
    .concat();
    assert_eq!(asked(&wave).0, Err(DIFFER));
    let lane = [
        frame(),
        vec![vopc("v_cmp_gt_u32", int(5), LANE)],
        chosen(VERTICES, PRIMITIVES, Some(VCC_LOW)),
        request(&ored()),
        ending(),
    ]
    .concat();
    assert_eq!(asked(&lane).0, Err(DIFFER));
    let loaded = |stores: bool| {
        [
            frame(),
            vec![vop1("v_mov_b32", ADDRESS, int(0))],
            mubuf("buffer_load_dword", KEPT, ADDRESS, DESCRIPTOR, int(0), 0).to_vec(),
            vec![vop1("v_readfirstlane_b32", VERTICES, vgpr(KEPT))],
            chosen(VERTICES, PRIMITIVES, None),
            if stores { kept() } else { Vec::new() },
            request(&ored()),
            ending(),
        ]
        .concat()
    };
    assert_eq!(asked(&loaded(true)).0, Err(DIFFER));
    assert!(asked(&loaded(false)).0.unwrap().block.is_some());
}

/// Counts added rather than ored are of another shape; a program sending
/// no request, or two, keeps its maxima.
#[test]
fn keeps_maxima_for_other_requests() {
    let added = [
        sop2("s_lshl_b32", ASKED_PRIMITIVES, ASKED_PRIMITIVES, int(12)),
        sop2(
            "s_add_u32",
            ASKED_VERTICES,
            ASKED_PRIMITIVES,
            ASKED_VERTICES,
        ),
    ];
    let program = |made: &[u32], requests: usize| {
        let mut words = [frame(), chosen(VERTICES, PRIMITIVES, None)].concat();
        for _ in 0..requests {
            words.extend(request(made));
        }
        words.extend(ending());
        words
    };
    assert_eq!(asked(&program(&added, 1)).0, Err(SHAPE));
    assert_eq!(asked(&program(&ored(), 0)).0, Err(NOT_ONE));
    assert_eq!(asked(&program(&ored(), 2)).0, Err(NOT_ONE));
}

/// No block every thread runs once before the outputs holds the counts
/// where a position is exported before them, where the request is sent
/// round a loop, and where a group may end before them.
#[test]
fn keeps_maxima_without_a_block_for_the_counts() {
    let exported_first = [
        frame(),
        position(),
        chosen(VERTICES, PRIMITIVES, None),
        request(&ored()),
        ending(),
    ]
    .concat();
    assert_eq!(asked(&exported_first).0, Err(NO_BLOCK));
    let round = [
        chosen(VERTICES, PRIMITIVES, None),
        request(&ored()),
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
    assert_eq!(asked(&looped).0, Err(NO_BLOCK));
    let rest = [
        chosen(VERTICES, PRIMITIVES, None),
        request(&ored()),
        ending(),
    ]
    .concat();
    let ended = [
        frame(),
        vec![
            sopc("s_cmp_eq_u32", VERTICES, int(7)),
            sopp("s_cbranch_scc1", i16::try_from(rest.len()).unwrap()),
        ],
        rest,
        vec![sopp("s_endpgm", 0)],
    ]
    .concat();
    assert_eq!(asked(&ended).0, Err(NO_BLOCK));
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

/// The switches with the outputs stored at their exports, the counts as
/// asked where `counts`, the clean-up passes off where `untidied`.
fn counting(counts: bool, untidied: bool) -> LowerSwitches {
    let mut switches = LowerSwitches {
        mesh_counts: counts,
        early_stores: false,
        ..LowerSwitches::default()
    };
    if untidied {
        switches.optimisation = Optimisation::parse(Some("0"));
    }
    switches
}

/// A program setting the counts its compiler asks for, or two constants,
/// takes the validator tidied and untidied and says how it sets them; with
/// the switch at 0 it sets its maxima, and one whose counts may differ
/// lowers byte for byte as with the switch at 0.
#[test]
fn lowers_with_the_counts_asked_for() {
    for untidied in [false, true] {
        let asked = lowered(&compiled(), counting(true, untidied));
        let maxima = lowered(&compiled(), counting(false, untidied));
        assert_eq!(asked.mesh.counts, Some(CountsSet::Asked));
        assert_eq!(maxima.mesh.counts, Some(CountsSet::Maxima(SWITCHED_OFF)));
        assert_ne!(asked.finished.container, maxima.finished.container);
    }
    let made = [vec![
        sop1("s_mov_b32", ASKED_VERTICES, LITERAL),
        3 | 1 << 12,
    ]]
    .concat();
    let constants = [frame(), request(&made), ending()].concat();
    assert_eq!(
        lowered(&constants, counting(true, false)).mesh.counts,
        Some(CountsSet::Fixed)
    );
    let wave = [
        frame(),
        chosen(WAVE, PRIMITIVES, None),
        request(&ored()),
        ending(),
    ]
    .concat();
    let kept = lowered(&wave, counting(true, false));
    assert_eq!(kept.mesh.counts, Some(CountsSet::Maxima(DIFFER)));
    assert_eq!(
        kept.finished.container,
        lowered(&wave, counting(false, false)).finished.container
    );
}

/// Counts made of the root view's address, alike over the group but with
/// no number the lowering has, are lowered again at the maxima, the
/// validator taking the program.
#[test]
fn falls_back_to_the_maxima() {
    let address = [
        frame(),
        vec![
            sop1("s_mov_b32", VERTICES, DESCRIPTOR),
            sop1("s_mov_b32", PRIMITIVES, DESCRIPTOR + 1),
        ],
        chosen(VERTICES, PRIMITIVES, None),
        request(&ored()),
        ending(),
    ]
    .concat();
    assert!(asked(&address).0.unwrap().block.is_some());
    assert_eq!(
        lowered(&address, counting(true, false)).mesh.counts,
        Some(CountsSet::Maxima(FELL_BACK))
    );
}

/// On WARP and the card, a program setting the counts its compiler asks
/// for, of 3 vertices and 1 primitive, of none and of 2 and 1, stores in
/// every thread of two groups the vertices it read back, as it does with
/// the switch at 0.
#[test]
fn runs_with_the_counts_asked_for() {
    let asked = lowered(&compiled(), counting(true, false));
    let maxima = lowered(&compiled(), counting(false, false));
    for counts in [[3, 1], [0, 0], [2, 1]] {
        let mut constants = [0; USER_WORDS as usize];
        constants[..2].copy_from_slice(&counts);
        let expected = ran_container_given(&maxima.finished.container, gpus(), &constants);
        let got = ran_container_given(&asked.finished.container, gpus(), &constants);
        assert_eq!(got, expected, "{counts:?}");
        let read = if counts.contains(&0) { 1 } else { counts[0] };
        assert!(
            got.iter().flatten().all(|&dword| dword == read),
            "{counts:?}"
        );
    }
}
