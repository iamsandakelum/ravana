//! Console waves of 64 lanes in mesh and compute programs on WARP and the
//! card: a first-lane read of a value that differs between lanes, in a
//! block every thread of the group runs once, gives every lane its console
//! wave's lane 0's value, each of a group's two console waves and each group
//! its own, whether the value is made straight or joined after a branch
//! some lanes take; a read inside that branch of a value alike in the lanes
//! there, chosen by a mask of `EXEC` or none on the console wave's SCC,
//! gives each lane its console wave's choice; one of a value that differs
//! there is refused. A compute program's lane read gives the named lane's
//! value and its lane count the lane's place in its console wave. A mesh
//! program's minimum or maximum over each console wave, as its compiler
//! expands one, gives every thread its console wave's on the card, also
//! round a loop every lane runs; a sum there is refused, and so is a
//! reduction in a block not every lane runs.

use ravana_d3d::{Gpu, GraphicsProgram, RootParameter as Root, RootView};

use super::card::{
    Around, DESCRIPTOR, SLOT, UAV_VIEW, USER_WORDS, VIEW_WORD, descriptor, dwords_of, filled, gpus,
    gpus_of_wave, parameter, ran as group_ran, validated_for, viewing,
};
use super::cross::MESH_FIRST_LANE;
use super::options::HostFacts;
use super::pixels::{element, lowered_stage, validated_stage};
use super::sections_tests::reduction;
use crate::dxil::signature::{Interpolation, Semantic};
use crate::dxil::tests::signed;
use crate::emit::binding::ROOT_SPACE;
use crate::emit::console_signature::ConsoleSignatures;
use crate::encode::{
    LITERAL, code, exp, int, mubuf, sop1, sop2, sopc, sopk, sopp, vgpr, vop1, vop2, vop3,
    vop3_three, vopc,
};
use crate::native::{self, Binding, Mesh, ResourceKind, RootKind, Stage, StageIo};

/// The threads of a group: two console waves.
const THREADS: u32 = 128;

/// The groups dispatched.
const GROUPS: u32 = 2;

/// The VGPR a mesh program finds its group's first thread in.
const GROUP: u32 = 5;

/// The VGPR the value read back is made in.
const VALUE: u32 = 6;

/// The VGPR the value read back is stored from.
const STORED: u32 = 7;

/// The VGPR the console lane is made in.
const LANE: u32 = 8;

/// The VGPR the thread's flat id in its group is made in.
const FLAT: u32 = 10;

/// The VGPR the thread's index among all groups is made in.
const THREAD: u32 = 11;

/// The VGPR the thread's byte offset into the results is made in.
const PLACE: u32 = 12;

/// The SGPR a mesh program finds its wave's index in, in bits 24 to 27.
const WAVE_INFO: u32 = 3;

/// The SGPR the console wave's index is made in.
const WAVE: u32 = 20;

/// The SGPR the group's first thread is read into.
const BASE: u32 = 24;

/// The SGPR the first lane's value is read into.
const READ: u32 = 21;

/// The SGPR pair a branch saves `EXEC` in.
const SAVED: u32 = 22;

/// The SGPR pair a mask of `EXEC` or none is chosen in.
const CHOSEN: u32 = 26;

/// The SGPR code of VCC's low dword.
const VCC_LOW: u32 = 106;

/// The SGPR code of `EXEC`'s low dword.
const EXEC_LOW: u32 = 126;

/// The inline constant -1.
const MINUS_ONE: u32 = 193;

/// The export target of the position.
const POSITION: u32 = 12;

/// The export target of the primitive.
const PRIMITIVE: u32 = 20;

/// The export target of render target 0.
const TARGET: u32 = 0;

/// The lanes below which a branch's lanes run it.
const BELOW: u32 = 16;

/// The SGPR a section's reduction is read into.
const REDUCED: u32 = 34;

/// What a falling value starts from, less each thread's index.
const TOP: u32 = 0x1000;

/// The words of a mesh program running `body`, then reading back the
/// first lane of [`VALUE`] and storing it at its offset, as [`framed`]
/// says.
fn mesh_words(body: &[u32]) -> Vec<u32> {
    framed(&[body, &read_back()].concat())
}

/// The words reading back the first lane of [`VALUE`] and storing it at
/// the thread's offset.
fn read_back() -> Vec<u32> {
    [
        vec![
            vop1("v_readfirstlane_b32", READ, vgpr(VALUE)),
            vop1("v_mov_b32", STORED, READ),
        ],
        mubuf("buffer_store_dword", STORED, PLACE, DESCRIPTOR, int(0), 0).to_vec(),
    ]
    .concat()
}

/// The words of a mesh program putting its console lane, flat id, index
/// among all groups and byte offset in their VGPRs, running `body`, then
/// exporting a position and a triangle.
fn framed(body: &[u32]) -> Vec<u32> {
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
        body.to_vec(),
        vec![
            vop1("v_mov_b32", 1, int(0)),
            vop1("v_mov_b32", 2, int(0)),
            vop1("v_mov_b32", 3, int(0)),
            vop1("v_mov_b32", 4, LITERAL),
            1.0_f32.to_bits(),
        ],
        exp(POSITION, 0xF, [1, 2, 3, 4], true, false).to_vec(),
        vec![vop1("v_mov_b32", STORED, LITERAL), 1 << 10 | 2 << 20],
        exp(PRIMITIVE, 0x1, [7, 7, 7, 7], true, false).to_vec(),
        vec![sopp("s_endpgm", 0)],
    ]
    .concat()
}

/// A mesh program of [`THREADS`] threads in console waves of 64 lanes
/// running `words`, reading its root view's address in s12 and s13 as a
/// buffer for writing.
fn mesh_program(words: &[u32]) -> native::Program {
    native::Program {
        stage: Stage::Ms,
        wave64: true,
        vgprs: 24,
        sgprs: 40,
        lds_bytes: 0,
        layout: vec![
            parameter(RootKind::Constants, 0, 4, 0),
            parameter(RootKind::Descriptor, VIEW_WORD, 2, SLOT),
        ],
        bindings: vec![Binding {
            kind: ResourceKind::Uav,
            root: RootKind::Descriptor,
            table_offset: 0,
            lower_bound: 0,
            stride: 1,
            descriptor_dwords: 4,
            user_data: VIEW_WORD,
            slot: SLOT,
        }],
        io: StageIo::Mesh(Mesh {
            outputs: Vec::new(),
            clip_control: 0,
            threads: THREADS,
            most_vertices: 3,
            most_primitives: 1,
            topology: 2,
            user_sgprs: 16,
        }),
        code: code(words),
    }
}

/// The signatures of the mesh program: its position.
fn mesh_signatures() -> ConsoleSignatures {
    ConsoleSignatures {
        inputs: Vec::new(),
        outputs: vec![element(
            "SV_Position",
            Semantic::Position,
            Interpolation::Undefined,
        )],
        primitives: Vec::new(),
    }
}

/// A pixel program writing render target 0 and nothing else.
fn quiet_pixel() -> crate::lower::LowerOutput {
    let words = [
        exp(TARGET, 0xF, [1, 1, 1, 1], true, false).to_vec(),
        vec![sopp("s_endpgm", 0)],
    ]
    .concat();
    let native = native::Program {
        stage: Stage::Ps,
        wave64: true,
        vgprs: 16,
        sgprs: 16,
        lds_bytes: 0,
        layout: Vec::new(),
        bindings: Vec::new(),
        io: StageIo::Pixel {
            inputs: Vec::new(),
            input_address: 2,
            shader_control: 0,
            patches: Vec::new(),
        },
        code: code(&words),
    };
    let signatures = ConsoleSignatures {
        inputs: Vec::new(),
        outputs: vec![element(
            "SV_Target",
            Semantic::Target,
            Interpolation::Undefined,
        )],
        primitives: Vec::new(),
    };
    validated_stage(&native, &signatures)
}

/// The dword each thread stores when `body` runs, its first lane read
/// back, in [`GROUPS`] groups, as WARP and the card give them.
fn ran(body: &[u32]) -> Vec<Vec<u32>> {
    ran_words(&mesh_words(body))
}

/// The dword each thread stores, 0 where it stores none, when the mesh
/// program of `words` runs in [`GROUPS`] groups, as WARP and the card give
/// them.
fn ran_words(words: &[u32]) -> Vec<Vec<u32>> {
    ran_on(words, gpus())
}

/// The dword each thread stores, 0 where it stores none, when the mesh
/// program of `words` runs in [`GROUPS`] groups, as each of `gpus` gives
/// them.
fn ran_on(words: &[u32], gpus: Vec<Gpu>) -> Vec<Vec<u32>> {
    let mesh = validated_stage(&mesh_program(words), &mesh_signatures());
    ran_container(&mesh.finished.container, gpus)
}

/// The dword each thread stores, 0 where it stores none, when the mesh
/// program `container` runs in [`GROUPS`] groups, as each of `gpus` gives
/// them.
fn ran_container(container: &[u8], gpus: Vec<Gpu>) -> Vec<Vec<u32>> {
    let pixel = quiet_pixel();
    let parameters = [
        Root::Constants {
            register: 0,
            count: USER_WORDS,
        },
        Root::View {
            kind: RootView::Uav,
            register: u32::from(SLOT),
            space: ROOT_SPACE,
        },
    ];
    let bytes = usize::try_from(4 * THREADS * GROUPS).unwrap();
    gpus.into_iter()
        .map(|mut gpu| {
            let program = GraphicsProgram::mesh(
                &gpu,
                &signed(container),
                &signed(&pixel.finished.container),
                &parameters,
                false,
            )
            .unwrap();
            let buffer = filled(&gpu, &[], bytes);
            let constants = [0; USER_WORDS as usize];
            gpu.run(|commands| {
                commands.use_graphics(&program);
                commands.graphics_root_constants(0, &constants);
                commands.graphics_root_uav(1, &buffer);
                commands.dispatch_mesh([GROUPS, 1, 1], [16, 16]);
            })
            .unwrap();
            dwords_of(&buffer, bytes)
        })
        .collect()
}

/// The index among all groups of the first lane of thread `thread`'s
/// console wave.
const fn first_of(thread: u32) -> u32 {
    thread & !63
}

/// Asserts that every thread of [`GROUPS`] groups of the mesh program
/// `container` stores what `expected` gives it on each GPU whose waves
/// have 32 lanes, naming the GPU and the first threads that do not.
fn stores_as(container: &[u8], expected: impl Fn(u32) -> u32) {
    for (gpu, dwords) in ran_container(container, gpus_of_wave(32))
        .into_iter()
        .enumerate()
    {
        let wrong: Vec<(u32, u32, u32)> = (0..)
            .zip(&dwords)
            .filter(|&(thread, &got)| got != expected(thread))
            .map(|(thread, &got)| (thread, got, expected(thread)))
            .collect();
        assert!(
            wrong.is_empty(),
            "GPU {gpu}: {} threads wrong, (thread, got, expected) {:?}",
            wrong.len(),
            &wrong[..wrong.len().min(12)]
        );
    }
}

/// The words of a branch the lanes below [`BELOW`] take, putting their
/// index among all groups in [`VALUE`] where the others keep 4.
fn branching(inside: &[u32]) -> Vec<u32> {
    let mut words = vec![
        vop1("v_mov_b32", VALUE, int(4)),
        vopc("v_cmp_gt_u32", int(BELOW), LANE),
        sop1("s_and_saveexec_b64", SAVED, VCC_LOW),
    ];
    let skipped = [
        vec![vop1("v_mov_b32", VALUE, vgpr(THREAD))],
        inside.to_vec(),
    ]
    .concat();
    words.push(sopp(
        "s_cbranch_execz",
        i16::try_from(skipped.len()).unwrap(),
    ));
    words.extend(skipped);
    words.push(sop2("s_or_b64", EXEC_LOW, EXEC_LOW, SAVED));
    words
}

/// Each thread's value, three times its index among all groups plus one,
/// read back from its console wave's first lane: every lane reads that of
/// the lowest thread of its console wave.
#[test]
fn mesh_waves_read_their_first_lane() {
    let body = [
        vop2("v_mul_u32_u24", VALUE, int(3), THREAD),
        vop2("v_add_nc_u32", VALUE, int(1), VALUE),
    ];
    for dwords in ran(&body) {
        for (thread, &got) in (0..).zip(&dwords) {
            assert_eq!(got, 3 * first_of(thread) + 1, "thread {thread}");
        }
    }
}

/// A value the lanes below 16 set to their index in a branch and the
/// others keep, read back after the branch joins: every lane reads its
/// console wave's lowest thread's index, which took the branch.
#[test]
fn mesh_waves_read_their_first_lane_after_a_branch() {
    for dwords in ran(&branching(&[])) {
        for (thread, &got) in (0..).zip(&dwords) {
            assert_eq!(got, first_of(thread), "thread {thread}");
        }
    }
}

/// A first-lane read inside the branch, its value kept, takes the host
/// wave's own first lane: only some threads run it, so the group cannot
/// meet there, and the program names that form among those some lane may
/// see differ from the console's.
#[test]
fn takes_first_lanes_read_in_a_branch_from_the_host_wave() {
    let inside = [
        vop1("v_readfirstlane_b32", READ, vgpr(VALUE)),
        vop1("v_mov_b32", VALUE, READ),
    ];
    let words = mesh_words(&branching(&inside));
    let output = validated_stage(&mesh_program(&words), &mesh_signatures());
    assert_eq!(output.finished.inexact, [MESH_FIRST_LANE]);
}

/// Inside the branch of the lanes below 16, a choice of 9 in console wave 0
/// and 5 in wave 1, by a mask of `EXEC` or none on the wave's SCC, is alike
/// in the lanes there: each reads its own, its console wave's choice, and
/// stores it; the lanes outside store none.
#[test]
fn mesh_regions_read_values_alike_there() {
    let inside = [
        vec![
            sopc("s_cmp_eq_u32", WAVE, int(0)),
            sop2("s_cselect_b64", CHOSEN, EXEC_LOW, int(0)),
        ],
        vop3_three("v_cndmask_b32", VALUE, int(5), int(9), CHOSEN).to_vec(),
        read_back(),
    ]
    .concat();
    for dwords in ran_words(&framed(&branching(&inside))) {
        for (thread, &got) in (0..).zip(&dwords) {
            let expected = match (thread % 64 < BELOW, thread % THREADS < 64) {
                (false, _) => 0,
                (true, true) => 9,
                (true, false) => 5,
            };
            assert_eq!(got, expected, "thread {thread}");
        }
    }
}

/// The lane a compute test's lane read names.
const NAMED: u32 = 37;

/// A compute group of two console waves of 64 lanes, each thread's value
/// three times its id plus one, on a host whose waves have 32: every lane
/// reads its console wave's first lane's and lane 37's values, the halves
/// exchanging them, and counts its own place in its console wave below
/// it.
#[test]
fn compute_waves_read_their_lanes() {
    let words = [
        descriptor(Around::Plain),
        vec![
            vop2("v_mul_u32_u24", VALUE, int(3), 0),
            vop2("v_add_nc_u32", VALUE, int(1), VALUE),
            vop1("v_readfirstlane_b32", READ, vgpr(VALUE)),
        ],
        vop3("v_readlane_b32", READ + 1, vgpr(VALUE), int(NAMED)).to_vec(),
        vop3("v_mbcnt_lo_u32_b32", LANE, MINUS_ONE, int(0)).to_vec(),
        vop3("v_mbcnt_hi_u32_b32", LANE, MINUS_ONE, vgpr(LANE)).to_vec(),
        vec![
            vop1("v_mov_b32", FLAT, READ),
            vop1("v_mov_b32", FLAT + 1, READ + 1),
            vop1("v_mov_b32", FLAT + 2, vgpr(LANE)),
            vop1("v_mov_b32", FLAT + 3, int(0)),
            vop2("v_lshlrev_b32", STORED, int(4), 0),
        ],
        mubuf("buffer_store_dwordx4", FLAT, STORED, DESCRIPTOR, int(0), 0).to_vec(),
        vec![sopp("s_endpgm", 0)],
    ]
    .concat();
    let mut native = viewing(&words, UAV_VIEW, THREADS);
    native.wave64 = true;
    let host = HostFacts {
        widest_wave: 32,
        ..HostFacts::default()
    };
    let output = validated_for(&native, host);
    let start = vec![0; 4 * THREADS as usize];
    for mut gpu in gpus_of_wave(32) {
        let dwords = group_ran(&mut gpu, &output, &[0; 8], &start);
        for (thread, got) in (0..THREADS).zip(dwords.chunks(4)) {
            let first = first_of(thread);
            assert_eq!(
                got,
                [3 * first + 1, 3 * (first + NAMED) + 1, thread & 63, 0],
                "thread {thread}"
            );
        }
    }
}

/// A mesh program asking whether a value is alike in its wave the console
/// compiler's way, to take a scalar path when it is, reads the mask as its
/// host wave's ballot: each thread stores its own value, its index's low
/// bit, whichever path its host wave takes.
#[test]
fn mesh_waves_ask_whether_values_are_alike() {
    let body = [
        vec![
            vop2("v_and_b32", VALUE, int(1), THREAD),
            vop1("v_readfirstlane_b32", READ, vgpr(VALUE)),
            vopc("v_cmp_eq_u32", READ, VALUE),
            sop2("s_xor_b64", CHOSEN, VCC_LOW, EXEC_LOW),
            sop1("s_bcnt1_i32_b64", CHOSEN, CHOSEN),
            sopp("s_cbranch_scc1", 2),
            vop1("v_mov_b32", STORED, READ),
            sopp("s_branch", 1),
            vop1("v_mov_b32", STORED, vgpr(VALUE)),
        ],
        mubuf("buffer_store_dword", STORED, PLACE, DESCRIPTOR, int(0), 0).to_vec(),
    ]
    .concat();
    for dwords in ran_words(&framed(&body)) {
        for (thread, &got) in (0_u32..).zip(&dwords) {
            assert_eq!(got, thread & 1, "thread {thread}");
        }
    }
}

/// The words putting in [`VALUE`] each thread's index among all groups, or
/// [`TOP`] less it where `falling`, reducing it by `operation` over the
/// console wave, the lanes `EXEC` leaves out taking `identity`, as its
/// compiler does, and storing the reduction.
fn reducing(operation: &str, falling: bool, identity: u32) -> Vec<u32> {
    let value = if falling {
        vec![vop2("v_sub_nc_u32", VALUE, LITERAL, THREAD), TOP]
    } else {
        vec![vop1("v_mov_b32", VALUE, vgpr(THREAD))]
    };
    [
        value,
        reduction(operation, VALUE, identity, REDUCED),
        vec![vop1("v_mov_b32", STORED, REDUCED)],
        mubuf("buffer_store_dword", STORED, PLACE, DESCRIPTOR, int(0), 0).to_vec(),
    ]
    .concat()
}

/// Spec 11 3.13.2: a mesh program's unsigned minima and maxima over each
/// console wave of 64 lanes, as its compiler expands them, by DPP8, a row
/// mirror, a permlane across rows and a lane read across halves, each half
/// taken over its host wave and exchanged through the memory the group
/// shares, give every thread of both console waves of each group its
/// console wave's, whether it lies in the lower half or the upper.
#[test]
fn mesh_waves_reduce_their_console_waves() {
    let cases = [
        ("v_min_u32", false, u32::MAX),
        ("v_min_u32", true, u32::MAX),
        ("v_max_u32", false, 0),
        ("v_max_u32", true, 0),
    ];
    for (operation, falling, identity) in cases {
        let words = framed(&reducing(operation, falling, identity));
        for dwords in ran_on(&words, gpus_of_wave(32)) {
            for (thread, &got) in (0..).zip(&dwords) {
                let first = first_of(thread);
                let values =
                    (first..first + 64).map(|other| if falling { TOP - other } else { other });
                let expected = if operation == "v_min_u32" {
                    values.min()
                } else {
                    values.max()
                };
                assert_eq!(
                    Some(got),
                    expected,
                    "{operation} falling {falling}, thread {thread}"
                );
            }
        }
    }
}

/// Spec 11 3.13.2 step 2: a mesh program's sum over the console wave is
/// refused, as only minima and maxima are taken there.
#[test]
fn refuses_mesh_wave_sums() {
    let words = framed(&reducing("v_add_nc_u32", false, 0));
    let refusal = lowered_stage(&mesh_program(&words), &mesh_signatures()).unwrap_err();
    assert_eq!(refusal.reason, "a wave reduction in a mesh shader");
}

/// Spec 11 3.13.2 step 8: a mesh program's minimum over the console wave
/// inside a branch only some threads take is refused, as the group cannot
/// meet there to exchange the halves'.
#[test]
fn refuses_mesh_reductions_where_not_every_thread_runs() {
    let words = framed(&branching(&reducing("v_min_u32", false, u32::MAX)));
    let refusal = lowered_stage(&mesh_program(&words), &mesh_signatures()).unwrap_err();
    assert_eq!(refusal.reason, "a wave reduction where not every lane runs");
}

/// The SGPR a loop counts its rounds down in.
const ROUNDS: u32 = 36;

/// Spec 11 3.14.5 for mesh programs: a minimum over the console wave
/// inside a loop every lane goes round twice, each round adding 1 to each
/// thread's value, exchanges its halves' at a meeting of the two each
/// round: every thread stores its console wave's minimum after the second.
#[test]
fn mesh_waves_reduce_round_a_loop() {
    let round = [
        reduction("v_min_u32", VALUE, u32::MAX, REDUCED),
        vec![
            vop2("v_add_nc_u32", VALUE, int(1), VALUE),
            sop2("s_sub_u32", ROUNDS, ROUNDS, int(1)),
            sopc("s_cmp_lg_u32", ROUNDS, int(0)),
        ],
    ]
    .concat();
    let back = -i16::try_from(round.len() + 1).unwrap();
    let body = [
        vec![
            vop2("v_sub_nc_u32", VALUE, LITERAL, THREAD),
            TOP,
            sopk("s_movk_i32", ROUNDS, 2),
        ],
        round,
        vec![
            sopp("s_cbranch_scc1", back),
            vop1("v_mov_b32", STORED, REDUCED),
        ],
        mubuf("buffer_store_dword", STORED, PLACE, DESCRIPTOR, int(0), 0).to_vec(),
    ]
    .concat();
    for dwords in ran_on(&framed(&body), gpus_of_wave(32)) {
        for (thread, &got) in (0..).zip(&dwords) {
            let last = first_of(thread) + 63;
            assert_eq!(got, TOP - last + 1, "thread {thread}");
        }
    }
}

/// The VGPR holding the rounds a thread has left to go round a loop.
const TO_GO: u32 = 13;

/// The words putting in [`VALUE`] each thread's index among all groups and
/// going round a loop, the lanes of the lower half of each console wave
/// leaving after one round and those of the upper half after two, that
/// reduces the value by an unsigned minimum over the console wave each
/// round; after it each thread stores the last round's minimum.
fn leaving_loop() -> Vec<u32> {
    let round = [
        reduction("v_min_u32", VALUE, u32::MAX, REDUCED),
        vec![
            vop2("v_subrev_nc_u32", TO_GO, int(1), TO_GO),
            vopc("v_cmp_ne_u32", int(0), TO_GO),
            sop2("s_and_b64", EXEC_LOW, EXEC_LOW, VCC_LOW),
        ],
    ]
    .concat();
    let back = -i16::try_from(round.len() + 1).unwrap();
    [
        vec![
            vop1("v_mov_b32", VALUE, vgpr(THREAD)),
            vop2("v_lshrrev_b32", TO_GO, int(5), LANE),
            vop2("v_add_nc_u32", TO_GO, int(1), TO_GO),
            sop1("s_mov_b64", SAVED, EXEC_LOW),
        ],
        round,
        vec![
            sopp("s_cbranch_execnz", back),
            sop1("s_mov_b64", EXEC_LOW, SAVED),
            vop1("v_mov_b32", STORED, REDUCED),
        ],
        mubuf("buffer_store_dword", STORED, PLACE, DESCRIPTOR, int(0), 0).to_vec(),
    ]
    .concat()
}

/// Spec 11 3.14.11 with pair meetings: a mesh program's minimum over the
/// console wave in [`leaving_loop`] is refused, "a wave reduction where not
/// every lane runs", as the lower half would not come to the second
/// round's meeting.
#[test]
fn refuses_mesh_reductions_round_a_loop_a_half_leaves() {
    let refusal =
        lowered_stage(&mesh_program(&framed(&leaving_loop())), &mesh_signatures()).unwrap_err();
    assert_eq!(refusal.reason, "a wave reduction where not every lane runs");
}

/// Spec 11 3.12.7 for mesh programs: a first-lane read inside a loop every
/// lane goes round twice, each round adding 1 to each thread's value,
/// exchanges its halves' first lanes at a meeting of the two each round:
/// every thread stores its console wave's first lane's value after the
/// second, and the program names no inexact form.
#[test]
fn mesh_waves_read_their_first_lane_round_a_loop() {
    let round = [
        vop1("v_readfirstlane_b32", READ, vgpr(VALUE)),
        vop2("v_add_nc_u32", VALUE, int(1), VALUE),
        sop2("s_sub_u32", ROUNDS, ROUNDS, int(1)),
        sopc("s_cmp_lg_u32", ROUNDS, int(0)),
    ];
    let back = -i16::try_from(round.len() + 1).unwrap();
    let body = [
        vec![
            vop2("v_mul_u32_u24", VALUE, int(3), THREAD),
            vop2("v_add_nc_u32", VALUE, int(1), VALUE),
            sopk("s_movk_i32", ROUNDS, 2),
        ],
        round.to_vec(),
        vec![
            sopp("s_cbranch_scc1", back),
            vop1("v_mov_b32", STORED, READ),
        ],
        mubuf("buffer_store_dword", STORED, PLACE, DESCRIPTOR, int(0), 0).to_vec(),
    ]
    .concat();
    let words = framed(&body);
    let output = validated_stage(&mesh_program(&words), &mesh_signatures());
    assert_eq!(output.finished.inexact, [] as [&str; 0]);
    for dwords in ran_on(&words, gpus_of_wave(32)) {
        for (thread, &got) in (0..).zip(&dwords) {
            assert_eq!(got, 3 * first_of(thread) + 2, "thread {thread}");
        }
    }
}

/// The words of a branch every lane takes, on a scalar the first-lane read
/// of each thread's index among all groups gives, running `inside`.
fn on_a_first_lane(inside: &[u32]) -> Vec<u32> {
    [
        vec![
            vop1("v_readfirstlane_b32", READ, vgpr(THREAD)),
            sopc("s_cmp_lg_u32", READ, int(1)),
            sopp("s_cbranch_scc0", i16::try_from(inside.len()).unwrap()),
        ],
        inside.to_vec(),
    ]
    .concat()
}

/// Spec 11 3.14.11 for mesh programs: a minimum over the console wave
/// inside a branch on a scalar a first-lane read gives is refused, "a wave
/// reduction where not every lane runs": the branch may go each console
/// wave's own way, and a mesh workgroup's warps run such a branch's region
/// one after another, so the halves could not meet inside it.
#[test]
fn refuses_mesh_reductions_in_a_branch_on_a_first_lane() {
    let words = framed(&on_a_first_lane(&reducing("v_min_u32", false, u32::MAX)));
    let refusal = lowered_stage(&mesh_program(&words), &mesh_signatures()).unwrap_err();
    assert_eq!(refusal.reason, "a wave reduction where not every lane runs");
}

/// Spec 11 3.14.11 for mesh programs: a first-lane read inside a branch on
/// a scalar a first-lane read gives takes the host wave's own first lane,
/// named inexact, as the halves meet only where every thread of the group
/// runs alike.
#[test]
fn takes_first_lanes_in_a_branch_on_a_first_lane_from_the_host_wave() {
    let inside = [
        vec![
            vop1("v_readfirstlane_b32", REDUCED, vgpr(THREAD)),
            vop1("v_mov_b32", STORED, REDUCED),
        ],
        mubuf("buffer_store_dword", STORED, PLACE, DESCRIPTOR, int(0), 0).to_vec(),
    ]
    .concat();
    let words = framed(&on_a_first_lane(&inside));
    let output = validated_stage(&mesh_program(&words), &mesh_signatures());
    assert_eq!(output.finished.inexact, [MESH_FIRST_LANE]);
}

/// The VGPR holding a waterfall lane's first key.
const FIRST_KEY: u32 = 9;

/// The VGPR holding the place of a waterfall lane's next key.
const NEXT: u32 = 13;

/// The VGPR a waterfall lane's work adds up in.
const SUM: u32 = 14;

/// The VGPR holding how many keys a waterfall lane walks.
const KEYS: u32 = 15;

/// The VGPR holding a waterfall lane's key this round.
const KEY: u32 = 19;

/// The SGPR pair holding the waterfall lanes still waiting.
const WAITING: u32 = 28;

/// The SGPR pair a waterfall round keeps `EXEC` in while it takes the
/// lanes whose key is the minimum.
const ROUND: u32 = 26;

/// The SGPR pair holding `EXEC` before the waterfall.
const BEFORE: u32 = 36;

/// The SGPR a waterfall round's minimum is read into.
const MINIMUM: u32 = 34;

/// The SGPR a waterfall round's work makes its scalar in.
const SCALAR: u32 = 35;

/// What a waterfall does besides its work, to break what makes it run per
/// host wave as on the console.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Breaking {
    /// Nothing.
    Nothing,
    /// Every waiting lane adds 1 to its sum each round, so that the sum
    /// counts the rounds.
    EveryRound,
    /// The last round's minimum is stored after the waterfall.
    Minimum,
}

/// The words of a minimum waterfall: lane `l` of the console wave walks the
/// keys from `l & 1` up by 4, `(l & 3) + 1` of them; each round takes the
/// minimum of the waiting lanes' keys, leaves when it is all ones, and in
/// the lanes whose key it is adds twice it plus one to their sum, from a
/// scalar made of it, and moves them to their next key, those left without
/// one no longer waiting; the waterfall ends when no lane waits, and every
/// thread then stores its sum, or what `breaking` says.
fn waterfall(breaking: Breaking) -> Vec<u32> {
    let mut round = vec![
        vop2("v_lshlrev_b32", KEY, int(2), NEXT),
        vop2("v_add_nc_u32", KEY, vgpr(FIRST_KEY), KEY),
    ];
    if breaking == Breaking::EveryRound {
        round.push(vop2("v_add_nc_u32", SUM, int(1), SUM));
    }
    round.extend(reduction("v_min_u32", KEY, u32::MAX, MINIMUM));
    round.push(sopc("s_cmp_eq_u32", MINIMUM, MINUS_ONE));
    let matched = [
        sop2("s_lshl_b32", SCALAR, MINIMUM, int(1)),
        sop2("s_add_u32", SCALAR, SCALAR, int(1)),
        vop2("v_add_nc_u32", SUM, SCALAR, SUM),
        vop2("v_add_nc_u32", NEXT, int(1), NEXT),
    ];
    let taking = [
        sop1("s_mov_b64", ROUND, EXEC_LOW),
        vopc("v_cmpx_eq_u32", MINIMUM, KEY),
        sopp("s_cbranch_execz", i16::try_from(matched.len()).unwrap()),
    ];
    let next = [
        sop1("s_mov_b64", EXEC_LOW, ROUND),
        vopc("v_cmpx_le_u32", vgpr(KEYS), NEXT),
        sop2("s_andn2_b64", WAITING, WAITING, EXEC_LOW),
        sop1("s_mov_b64", EXEC_LOW, WAITING),
    ];
    let to_end = taking.len() + matched.len() + next.len() + 1;
    let mut body = round;
    body.push(sopp("s_cbranch_scc1", i16::try_from(to_end).unwrap()));
    body.extend(taking);
    body.extend(matched);
    body.extend(next);
    body.push(sopp(
        "s_cbranch_execnz",
        -i16::try_from(body.len() + 1).unwrap(),
    ));
    let stored = if breaking == Breaking::Minimum {
        vop1("v_mov_b32", STORED, MINIMUM)
    } else {
        vop1("v_mov_b32", STORED, vgpr(SUM))
    };
    [
        vec![
            vop2("v_and_b32", FIRST_KEY, int(1), LANE),
            vop2("v_and_b32", KEYS, int(3), LANE),
            vop2("v_add_nc_u32", KEYS, int(1), KEYS),
            vop1("v_mov_b32", NEXT, int(0)),
            vop1("v_mov_b32", SUM, int(0)),
            sop1("s_mov_b64", BEFORE, EXEC_LOW),
            sop1("s_mov_b64", WAITING, EXEC_LOW),
        ],
        body,
        vec![sop1("s_mov_b64", EXEC_LOW, BEFORE), stored],
        mubuf("buffer_store_dword", STORED, PLACE, DESCRIPTOR, int(0), 0).to_vec(),
    ]
    .concat()
}

/// What each lane of a console wave of 64 sums in [`waterfall`], by lane,
/// run as the console runs it: each round over the waiting lanes of the
/// whole wave, the minimum of their keys taken and twice it plus one added
/// to the sums of the lanes holding it, which move on.
fn waterfall_sums() -> Vec<u32> {
    let lanes = 64_usize;
    let first = |lane: usize| u32::try_from(lane & 1).unwrap();
    let keys = |lane: usize| u32::try_from((lane & 3) + 1).unwrap();
    let mut next = vec![0_u32; lanes];
    let mut sum = vec![0_u32; lanes];
    let mut waiting = vec![true; lanes];
    while waiting.contains(&true) {
        let key: Vec<u32> = (0..lanes)
            .map(|lane| first(lane) + 4 * next[lane])
            .collect();
        let minimum = (0..lanes)
            .filter(|&lane| waiting[lane])
            .map(|lane| key[lane])
            .min()
            .unwrap();
        for lane in 0..lanes {
            if waiting[lane] && key[lane] == minimum {
                sum[lane] += 2 * minimum + 1;
                next[lane] += 1;
                waiting[lane] = next[lane] < keys(lane);
            }
        }
    }
    sum
}

/// Spec 11 3.14.8 for mesh programs: a minimum waterfall in a loop the
/// group may not run alike takes each round's minimum over the host wave,
/// with no meeting and named exact, and every thread on the card stores
/// the sum a console wave of 64 running the same program gives its lane.
#[test]
fn takes_mesh_waterfall_minima_per_host_wave() {
    let output = validated_stage(
        &mesh_program(&framed(&waterfall(Breaking::Nothing))),
        &mesh_signatures(),
    );
    assert_eq!(output.finished.inexact, [] as [&str; 0]);
    let sums = waterfall_sums();
    stores_as(&output.finished.container, |thread| {
        sums[usize::try_from(thread % 64).unwrap()]
    });
}

/// Spec 11 3.14.8 for mesh programs: a waterfall whose waiting lanes add
/// to their sums every round, so that the sums count the rounds, or whose
/// last minimum is stored after it, is no minimum waterfall, and its
/// minimum is refused as one where not every lane runs.
#[test]
fn refuses_mesh_waterfalls_that_count_rounds_or_keep_the_minimum() {
    for breaking in [Breaking::EveryRound, Breaking::Minimum] {
        let words = framed(&waterfall(breaking));
        let refusal = lowered_stage(&mesh_program(&words), &mesh_signatures()).unwrap_err();
        assert_eq!(refusal.reason, "a wave reduction where not every lane runs");
    }
}
