//! The scalar memory tests. On WARP and on the card, lowered tidied and
//! untidied, every lane stores what scalar buffer loads of one to sixteen
//! dwords read through a root constant buffer and through a root view read
//! raw, at constant and computed bytes, one dword or four a call; and what
//! scalar loads read from the constant table the compiler puts after the
//! code, at constant and computed bytes and past its end. Descriptors
//! loaded from a table make a heap handle where a scalar buffer load uses
//! them, the raw twin's where the host keeps raw twins and the load reads
//! raw, and the table's start is the user word the host fills; the
//! validator takes those programs. What is refused gives its reason.

use super::card::{
    Extra, LANES, STORED, UAV_VIEW, gpus, lane_program, lanes_ran_with, lowered, parameter,
    validated_with, viewing, viewing_with,
};
use super::options::{HostFacts, LowerSwitches};
use super::tests::walked_on;
use crate::emit::binding::{UserWord, WordKind};
use crate::emit::switches::Optimisation;
use crate::encode::{LITERAL, int, smem, smem_offset, sop1, sop2, vop1};
use crate::native::{self, Binding, Dispatch, ResourceKind, RootKind, StageIo};

/// The first of the SGPRs a test builds a descriptor or an address in.
const BUILT: u32 = 12;

/// The first SGPR the loads write.
const LOADS: u32 = 16;

/// The root parameter slot of the further root view or the table.
const EXTRA_SLOT: u8 = 2;

/// The user-data dword the further root view's address or the table's
/// start is in: s6, and s7 for an address's high dword.
const EXTRA_WORD: u8 = 6;

/// Dword 3 of a built descriptor.
const KIND: u32 = 0x1101_4FAC;

/// The inline constant -1.
const MINUS_ONE: u32 = 193;

/// The raw twins' base of a host that keeps them.
const TWINS: u32 = 1 << 21;

/// The dwords of the further root view: each its index in the high half,
/// a mark below.
fn contents() -> Vec<u32> {
    (0..64).map(|index| (index << 16) | 0xBEEF).collect()
}

/// The words building a descriptor in s12 to s15 around the further root
/// view's address in s6 and s7.
fn built() -> Vec<u32> {
    vec![
        sop1("s_mov_b32", BUILT, u32::from(EXTRA_WORD)),
        sop1("s_mov_b32", BUILT + 1, u32::from(EXTRA_WORD) + 1),
        sop1("s_mov_b32", BUILT + 2, MINUS_ONE),
        sop1("s_mov_b32", BUILT + 3, LITERAL),
        KIND,
    ]
}

/// Moves of `count` SGPRs from `from` on into the VGPRs from 6 on.
fn moved(from: u32, count: u32) -> Vec<u32> {
    (0..count)
        .map(|index| vop1("v_mov_b32", STORED + index, from + index))
        .collect()
}

/// The VGPRs from 6 on whose blocks of four hold `dwords` dwords.
fn stored(dwords: usize) -> Vec<u32> {
    (0..dwords.div_ceil(4))
        .map(|block| STORED + 4 * u32::try_from(block).unwrap())
        .collect()
}

/// Checks that every lane of a lane program running `body`, with the root
/// constants `constants` and the root view `extra`, lowered with
/// `switches`, stores `expected` from VGPR 6 on, on WARP and on the card.
fn check(
    body: &[u32],
    constants: [u32; 4],
    extra: Extra<'_>,
    switches: LowerSwitches,
    expected: &[u32],
) {
    let blocks = stored(expected.len());
    let words = lane_program(body, &blocks, None);
    let native = viewing_with(&words, UAV_VIEW, LANES, &[extra]);
    let output = validated_with(&native, HostFacts::default(), switches);
    let lanes = vec![[0; 4]; LANES as usize];
    for mut gpu in gpus() {
        let ran = lanes_ran_with(&mut gpu, &output, constants, &lanes, blocks.len(), &[extra]);
        for got in ran {
            assert_eq!(&got[..expected.len()], expected);
        }
    }
}

/// Scalar buffer loads read through a root view of `kind` at constant
/// bytes: four dwords across a row's end, the last two dwords and the
/// first; at bytes the scalar offset adds to: four dwords and one; and
/// sixteen and eight dwords at once. Each is checked with one dword a
/// call and with four.
fn loads_through(kind: ResourceKind) {
    let dwords = contents();
    let extra = Extra {
        kind,
        slot: EXTRA_SLOT,
        user_data: EXTRA_WORD,
        dwords: &dwords,
    };
    let at = |dword: usize| dwords[dword];
    let constant = [
        built(),
        smem("s_buffer_load_dwordx4", LOADS, BUILT, 20).to_vec(),
        smem("s_buffer_load_dwordx2", LOADS + 4, BUILT, 0xF8).to_vec(),
        smem("s_buffer_load_dword", LOADS + 6, BUILT, 0).to_vec(),
        moved(LOADS, 7),
    ]
    .concat();
    let computed = [
        built(),
        smem_offset("s_buffer_load_dwordx4", LOADS, BUILT, 4, 0).to_vec(),
        smem_offset("s_buffer_load_dword", LOADS + 4, BUILT, 0, 1).to_vec(),
        moved(LOADS, 5),
    ]
    .concat();
    let wide = [
        built(),
        smem("s_buffer_load_dwordx16", LOADS, BUILT, 0x40).to_vec(),
        moved(LOADS, 16),
    ]
    .concat();
    let eight = [
        built(),
        smem_offset("s_buffer_load_dwordx8", LOADS, BUILT, 0, 2).to_vec(),
        moved(LOADS, 8),
    ]
    .concat();
    let all = Optimisation::parse(Some("127"));
    for switches in [
        LowerSwitches::default(),
        LowerSwitches {
            optimisation: all,
            ..LowerSwitches::default()
        },
    ] {
        check(
            &constant,
            [0; 4],
            extra,
            switches,
            &[at(5), at(6), at(7), at(8), at(62), at(63), at(0)],
        );
        check(
            &computed,
            [36, 200, 0, 0],
            extra,
            switches,
            &[at(10), at(11), at(12), at(13), at(50)],
        );
        check(&wide, [0; 4], extra, switches, &dwords[16..32]);
        check(&eight, [0, 0, 0x88, 0], extra, switches, &dwords[34..42]);
    }
}

/// Scalar buffer loads through a root constant buffer read its rows.
#[test]
fn scalar_buffer_loads_from_a_root_constant_buffer() {
    loads_through(ResourceKind::Cbv);
}

/// Scalar buffer loads through a root view for reading read raw bytes.
#[test]
fn scalar_buffer_loads_from_a_root_view() {
    loads_through(ResourceKind::Srv);
}

/// Scalar loads from the constant table after the code: four dwords and
/// one at constant bytes, two at a byte root constant 1 adds to, and one
/// past the table's end, which reads its last word.
#[test]
fn loads_from_the_constant_table() {
    let table: Vec<u32> = (0..12).map(|index| 0x7AB1_0000 | index).collect();
    let getpc = sop1("s_getpc_b64", BUILT, 0);
    let body = [
        vec![
            getpc,
            sop2("s_add_u32", BUILT, BUILT, LITERAL),
            0,
            sop2("s_addc_u32", BUILT + 1, BUILT + 1, int(0)),
        ],
        smem("s_load_dwordx4", LOADS, BUILT, 8).to_vec(),
        smem("s_load_dword", LOADS + 4, BUILT, 0).to_vec(),
        smem_offset("s_load_dwordx2", LOADS + 5, BUILT, 4, 1).to_vec(),
        smem("s_load_dword", LOADS + 7, BUILT, 0x1000).to_vec(),
        moved(LOADS, 8),
    ]
    .concat();
    let blocks = stored(8);
    let mut words = lane_program(&body, &blocks, None);
    let at = words.iter().position(|&word| word == getpc).unwrap();
    let start = 4 * words.len();
    words[at + 2] = u32::try_from(start - 4 * (at + 1)).unwrap();
    words.extend(&table);
    let native = viewing(&words, UAV_VIEW, LANES);
    let output = validated_with(&native, HostFacts::default(), LowerSwitches::default());
    let lanes = vec![[0; 4]; LANES as usize];
    let expected = [
        table[2], table[3], table[4], table[5], table[0], table[3], table[4], table[11],
    ];
    for mut gpu in gpus() {
        for got in lanes_ran_with(&mut gpu, &output, [0, 8, 0, 0], &lanes, 2, &[]) {
            assert_eq!(got, expected);
        }
    }
}

/// A program like a lane program running `body`, with a table of the
/// views `bindings` at user dword 6 instead of a further root view, or the
/// view heap when `heap`.
fn tabled(body: &[u32], bindings: &[(ResourceKind, u32)], heap: bool) -> native::Program {
    let words = lane_program(body, &stored(4), None);
    let mut program = viewing(&words, UAV_VIEW, LANES);
    let kind = if heap {
        RootKind::ResourceHeap
    } else {
        RootKind::Table
    };
    program
        .layout
        .push(parameter(kind, EXTRA_WORD, 1, EXTRA_SLOT));
    program
        .bindings
        .extend(bindings.iter().map(|&(kind, table_offset)| Binding {
            kind,
            root: RootKind::Table,
            table_offset,
            lower_bound: 0,
            stride: 0,
            descriptor_dwords: 4,
            user_data: EXTRA_WORD,
            slot: EXTRA_SLOT,
        }));
    program.io = StageIo::Compute(Dispatch {
        rsrc2: 7 << 1,
        threads: [LANES, 1, 1],
    });
    program
}

/// The words loading the descriptor at byte `offset` of the table into
/// s16 to s19 and reading `count` dwords through it from byte 16 on.
fn through_table(offset: u32, count: u32) -> Vec<u32> {
    let name = match count {
        1 => "s_buffer_load_dword",
        _ => "s_buffer_load_dwordx4",
    };
    [
        vec![
            sop1("s_mov_b32", BUILT, u32::from(EXTRA_WORD)),
            sop1("s_mov_b32", BUILT + 1, int(0)),
        ],
        smem("s_load_dwordx4", LOADS, BUILT, offset).to_vec(),
        smem(name, LOADS + 4, LOADS, 16).to_vec(),
        moved(LOADS + 4, count),
    ]
    .concat()
}

/// A descriptor loaded from a table makes a heap handle where a scalar
/// buffer load uses it, from the table's start, which the host fills as a
/// user word: a constant buffer's for a constant buffer entry, a raw
/// buffer's for a view entry, the raw twin's where the host keeps raw
/// twins. The validator takes each program, tidied and untidied.
#[test]
fn descriptors_loaded_from_a_table() {
    let table_word = UserWord {
        index: u32::from(EXTRA_WORD),
        slot: u32::from(EXTRA_SLOT),
        kind: WordKind::Table,
        dword: 0,
    };
    let cases = [
        (ResourceKind::Cbv, 1, HostFacts::default()),
        (ResourceKind::Srv, 4, HostFacts::default()),
        (
            ResourceKind::Srv,
            4,
            HostFacts {
                raw_twins: TWINS,
                ..HostFacts::default()
            },
        ),
    ];
    for (kind, count, host) in cases {
        let native = tabled(&through_table(32, count), &[(kind, 8)], false);
        let output = validated_with(&native, host, LowerSwitches::default());
        assert!(output.user_data.contains(&table_word), "{kind:?}");
        let handles = walked_on(&native, |_, attempt| attempt.heap_handles.len());
        assert_eq!(handles, 1, "{kind:?}");
    }
}

/// What scalar memory refuses, by reason: a load from title memory by
/// address, a descriptor's dwords read as data, and a scalar buffer load
/// through a buffer picked from the heap with no used resource.
#[test]
fn refuses_scalar_memory_it_does_not_take() {
    let table = [
        sop1("s_mov_b32", BUILT, u32::from(EXTRA_WORD)),
        sop1("s_mov_b32", BUILT + 1, int(0)),
    ];
    let by_address = [
        &table[..],
        &smem("s_load_dwordx2", LOADS, BUILT, 0),
        &smem("s_load_dword", LOADS + 2, LOADS, 0),
        &moved(LOADS + 2, 1),
    ]
    .concat();
    let as_data = [
        &table[..],
        &smem("s_load_dwordx4", LOADS, BUILT, 0),
        &moved(LOADS, 1),
    ]
    .concat();
    let cases = [
        (
            tabled(&by_address, &[], false),
            "a scalar load from title memory",
        ),
        (
            tabled(&as_data, &[], false),
            "a descriptor read only as data",
        ),
        (
            tabled(&through_table(0, 1), &[], true),
            "a scalar buffer picked from the heap",
        ),
    ];
    for (native, reason) in cases {
        let refusal = lowered(&native, false).unwrap_err();
        assert_eq!(refusal.reason, reason);
    }
}
