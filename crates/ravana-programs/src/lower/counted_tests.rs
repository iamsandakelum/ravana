//! The tests of dispatches counted in threads: which programs the host
//! dispatches by a count of threads, and on WARP and the card a structure
//! builder's program of 32 threads a group, dispatched as three groups,
//! whose threads past the count leave at once while a count of 0 runs
//! every thread; and on an AMD card the builder's atomics fenced.

use ravana_d3d::BufferView;

use super::LowerOutput;
use super::card::{
    DESCRIPTOR, HeapView, Held, Reached, gpus, groups_ran_reaching, parameter, validated,
    validated_with,
};
use super::counted::counted_width;
use super::options::{AmdForms, HostFacts, LowerSwitches};
use crate::emit::binding::{HostWord, UserWord, WordKind};
use crate::encode::{LITERAL, code, global, int, mubuf, smem, sop1, sop2, sopp, vop1, vop2};
use crate::front::build;
use crate::native::{self, Binding, Dispatch, ResourceKind, RootKind, Stage, StageIo};

/// The threads of a group along X.
const WIDTH: u32 = 32;

/// The code of the null scalar address.
const NULL: u32 = 125;

/// The groups a card case dispatches.
const GROUPS: u32 = 3;

/// The root slot of the program's root view.
const ROOT_SLOT: u8 = 3;

/// The heap slot of the copies' base: the view a page without a copy
/// reads.
const BASE: u32 = 8;

/// The byte of page 1 the root view starts at.
const VIEW_IN_PAGE: u32 = 0x40;

/// The byte page 1 starts at in its copy.
const PAGE_IN_COPY: u32 = 0x100;

/// The fault list's dwords.
const FAULTS: usize = 4096;

/// The bit of `COMPUTE_PGM_RSRC2` that loads the group id's x into the
/// SGPR after the user ones.
const GROUP_X: u32 = 1 << 7;

/// A compute program of `threads` threads a group, in waves of 64 where
/// `wave64`, with a spilled user-data table whose address is in s0 and s1
/// and the group id's x in s2, its one root view at user data 16 a UAV of
/// dwords, running `words`.
fn builder_program(words: &[u32], threads: [u32; 3], wave64: bool) -> native::Program {
    native::Program {
        stage: Stage::Cs,
        wave64,
        vgprs: 8,
        sgprs: 16,
        lds_bytes: 0,
        layout: vec![parameter(RootKind::Descriptor, 16, 2, ROOT_SLOT)],
        bindings: vec![Binding {
            kind: ResourceKind::Uav,
            root: RootKind::Descriptor,
            table_offset: 0,
            lower_bound: 0,
            stride: 4,
            descriptor_dwords: 4,
            user_data: 16,
            slot: ROOT_SLOT,
        }],
        io: StageIo::Compute(Dispatch {
            rsrc2: (2 << 1) | GROUP_X,
            threads,
        }),
        code: code(words),
    }
}

/// The words of a program whose every thread stores its place along X plus
/// one at that dword of its root view, with `barrier` an `s_barrier` before
/// the store.
fn storing_place(barrier: bool) -> Vec<u32> {
    let mut words = vec![
        sop1("s_mov_b32", 6, 0),
        sop2("s_and_b32", 7, 1, LITERAL),
        0xFF,
    ];
    words.extend(smem("s_load_dwordx2", 4, 6, 0));
    words.extend([
        sop1("s_mov_b32", DESCRIPTOR, 4),
        sop1("s_mov_b32", DESCRIPTOR + 1, 5),
        sop1("s_mov_b32", DESCRIPTOR + 2, LITERAL),
        u32::MAX,
        sop1("s_mov_b32", DESCRIPTOR + 3, LITERAL),
        0x1101_4FAC,
        sop2("s_lshl_b32", 3, 2, int(5)),
        vop2("v_add_nc_u32", 1, 3, 0),
        vop2("v_lshlrev_b32", 2, int(2), 1),
        vop2("v_add_nc_u32", 3, int(1), 1),
    ]);
    if barrier {
        words.push(sopp("s_barrier", 0));
    }
    words.extend(mubuf("buffer_store_dword", 3, 2, DESCRIPTOR, int(0), 0));
    words.push(sopp("s_endpgm", 0));
    words
}

/// On an AMD card a memory atomic of the structure builder's programs, a
/// program keeping its root parameters in a user table, comes after a
/// fence of the memory every group writes: another program from the one
/// any other card takes, which the validator passes; with the form's
/// switch off, or without a user table, the program is the plain one.
#[test]
fn an_amd_card_fences_the_builders_atomics() {
    let [head, tail] = global("global_atomic_add", 0, 4, NULL, 0);
    let words = [
        vop2("v_lshlrev_b32", 4, int(2), 0),
        vop1("v_mov_b32", 5, int(0)),
        vop1("v_mov_b32", 3, int(1)),
        head,
        tail | (3 << 8),
        sopp("s_endpgm", 0),
    ];
    let builder = builder_program(&words, [WIDTH, 1, 1], false);
    let amd = HostFacts {
        amd: true,
        ..HostFacts::default()
    };
    let plain = validated_with(&builder, HostFacts::default(), LowerSwitches::default());
    let fenced = validated_with(&builder, amd, LowerSwitches::default());
    assert_ne!(fenced.finished.container, plain.finished.container);
    let left = LowerSwitches {
        amd: AmdForms::ALL.without(AmdForms::BVH_FENCES),
        ..LowerSwitches::default()
    };
    let unfenced = validated_with(&builder, amd, left);
    assert_eq!(unfenced.finished.container, plain.finished.container);
    let mut unspilled = builder;
    unspilled.layout = vec![parameter(RootKind::Descriptor, 4, 2, ROOT_SLOT)];
    unspilled.bindings[0].user_data = 4;
    let other = validated_with(&unspilled, HostFacts::default(), LowerSwitches::default());
    let amd_other = validated_with(&unspilled, amd, LowerSwitches::default());
    assert_eq!(amd_other.finished.container, other.finished.container);
}

/// Whether a host whose widest wave has `widest` lanes dispatches `native`
/// by a count of threads, by its program form.
fn counted_on(native: &native::Program, widest: u32) -> Option<u32> {
    let form = build(&native.code, native.wave64, native.vgprs).unwrap();
    counted_width(native, &form, widest)
}

/// Whether a host of 32-lane waves dispatches `native` by a count of
/// threads.
fn counted(native: &native::Program) -> Option<u32> {
    counted_on(native, 32)
}

/// Spec 11 3.1 step 1 and 3.27: a structure builder's program of a group
/// wider than one thread along X alone, in waves of 32, without a barrier,
/// is dispatched by a count of threads and asks for the count as the host
/// word whose dword is the group width, as is one in waves of 64 on a host
/// of 64-lane waves; a group of one thread, a group with Y or Z, a program
/// in waves of 64 on a host of narrower or unknown waves, one with a
/// barrier, and one without a spilled table are not.
#[test]
fn which_dispatches_are_counted() {
    let words = storing_place(false);
    let plain = builder_program(&words, [WIDTH, 1, 1], false);
    assert_eq!(counted(&plain), Some(WIDTH));
    let output = validated(&plain);
    let asked: Vec<&UserWord> = output
        .user_data
        .iter()
        .filter(|word| word.kind == WordKind::Host(HostWord::DispatchThreads))
        .collect();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].dword, WIDTH);
    for threads in [[1, 1, 1], [WIDTH, 2, 1], [WIDTH, 1, 2]] {
        let native = builder_program(&words, threads, false);
        assert_eq!(counted(&native), None, "{threads:?}");
    }
    let wide = builder_program(&words, [2 * WIDTH, 1, 1], true);
    assert_eq!(counted(&wide), None);
    assert_eq!(counted_on(&wide, 0), None);
    assert_eq!(counted_on(&wide, 64), Some(2 * WIDTH));
    let waiting = builder_program(&storing_place(true), [WIDTH, 1, 1], false);
    assert_eq!(counted(&waiting), None);
    let mut unspilled = plain;
    unspilled.layout = vec![parameter(RootKind::Descriptor, 4, 2, ROOT_SLOT)];
    unspilled.bindings[0].user_data = 4;
    assert_eq!(counted(&unspilled), None);
}

/// The user-data index `output` gives the host word `word`.
fn host_index(output: &LowerOutput, word: HostWord) -> usize {
    let index = output
        .user_data
        .iter()
        .find(|read| read.kind == WordKind::Host(word))
        .unwrap()
        .index;
    usize::try_from(index).unwrap()
}

/// Spec 11 3.27: three groups of 32 threads each store their place along X
/// plus one at that dword of the root view, in title memory; with a count
/// of 70 the threads from 70 on leave at once and their dwords keep what
/// they held, and with a count of 0 every thread stores.
#[test]
fn threads_past_the_count_leave() {
    let output = validated(&builder_program(
        &storing_place(false),
        [WIDTH, 1, 1],
        false,
    ));
    let null = vec![0_u32; 1024];
    let first: Vec<u32> = (0..1024).map(|dword| 0xC100_0000 | dword).collect();
    let views = [(BASE, &null), (BASE + 1, &first)].map(|(slot, dwords)| HeapView {
        slot,
        writable: true,
        held: Held::Buffer(BufferView::Raw, dwords),
    });
    let mut directory = vec![0; 16];
    directory[2..4].copy_from_slice(&[1, PAGE_IN_COPY]);
    let reached = Reached {
        directory: &directory,
        faults: FAULTS,
    };
    let mut user_data = vec![0; 16];
    user_data[host_index(&output, HostWord::CopiesBase)] = BASE;
    user_data[host_index(&output, HostWord::RootAddressLow)] = 0x0001_0000 | VIEW_IN_PAGE;
    let count = host_index(&output, HostWord::DispatchThreads);
    let view = usize::try_from((PAGE_IN_COPY + VIEW_IN_PAGE) / 4).unwrap();
    for mut gpu in gpus() {
        for limit in [70, 0] {
            user_data[count] = limit;
            let held =
                groups_ran_reaching(&mut gpu, &output, &user_data, (&views, reached), GROUPS);
            let copy = &held[1];
            for place in 0..GROUPS * WIDTH {
                let at = view + usize::try_from(place).unwrap();
                let expected = if limit == 0 || place < limit {
                    place + 1
                } else {
                    first[at]
                };
                assert_eq!(copy[at], expected, "count {limit}, thread {place}");
            }
        }
    }
}
