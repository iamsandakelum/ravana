//! The resource trace's behaviour cases, numbered after the spec's.

use std::collections::{BTreeMap, BTreeSet};

use super::{Address, Base, Descriptor, Role, Source, Trace, View, Waterfall, trace};
use crate::encode::{
    LITERAL, built, ds, find, global, input, int, mimg, mubuf, smem, smem_offset, sop1, sop2, sopc,
    sopk, sopp, vgpr, vop1, vop2, vop3, vop3_carry, vopc, written,
};
use crate::front::FrontError;
use crate::front::ir::Program;
use crate::isa::effects::Register;
use crate::lanes::form::LaneForm;
use crate::native::{RootKind, RootParameter, Stage};

/// VCC's low dword.
const VCC_LOW: u32 = 106;

/// EXEC's low dword.
const EXEC_LOW: u32 = 126;

/// The inline constant -1.
const MINUS_ONE: u32 = 193;

/// A root parameter of `kind` at user dword `user_data`, `dwords` long, in
/// root slot `slot`.
fn root(kind: RootKind, user_data: u8, dwords: u32, slot: u8) -> RootParameter {
    RootParameter {
        kind,
        table_offset: 0,
        dwords,
        base_register: 0,
        user_data,
        slot,
    }
}

/// One table at user dword 8.
fn table() -> Vec<RootParameter> {
    vec![root(RootKind::Table, 8, 1, 0)]
}

/// The program form of `words` and its trace as `stage` with `layout`,
/// seen from one lane.
fn traced(
    words: &[u32],
    wave64: bool,
    layout: &[RootParameter],
    stage: Stage,
) -> (Program, Result<Trace, FrontError>) {
    let program = built(words, wave64, 64);
    let lanes = LaneForm::of(&program, &BTreeSet::new(), &BTreeSet::new()).unwrap();
    let found = trace(&program, layout, stage, Some(&lanes));
    (program, found)
}

/// The refusal `what` of a trace.
fn refusal(found: Result<Trace, FrontError>) -> &'static str {
    match found.unwrap_err() {
        FrontError::Refusal { what, .. } => what,
        FrontError::Isa { reason, .. } => panic!("invalid code: {reason}"),
    }
}

/// Table 0 at user dword 8 into s[0:1].
const TABLE_BASE: [u32; 2] = [0xBE80_0308, 0xBE81_0380];

/// Case 43: a load through each of two tables at user dwords 8 and 9 and an
/// `image_sample` of them: the loads count from tables 0 and 1, the
/// resource is the second load from its dword 0 and the sampler the first.
#[test]
fn loads_through_two_tables() {
    let words = [
        &TABLE_BASE[..],
        &smem("s_load_dwordx4", 12, 0, 0),
        &[sop1("s_mov_b32", 2, 9), sop1("s_mov_b32", 3, int(0))],
        &smem("s_load_dwordx8", 16, 2, 0),
        &mimg("image_sample", 0, 0, 16, 12),
        &[sopp("s_endpgm", 0)],
    ]
    .concat();
    let layout = [
        root(RootKind::Table, 8, 1, 0),
        root(RootKind::Table, 9, 1, 1),
    ];
    let (program, found) = traced(&words, false, &layout, Stage::Ps);
    let found = found.unwrap();
    let sampler = find(&program, "s_load_dwordx4", 0);
    let resource = find(&program, "s_load_dwordx8", 0);
    let sample = find(&program, "image_sample", 0);
    let from = |parameter| Address {
        base: Base::Parameter(parameter),
        offset: 0,
        computed: None,
    };
    assert_eq!(
        found.accesses,
        BTreeMap::from([(sampler, from(0)), (resource, from(1))])
    );
    assert_eq!(
        found.descriptors,
        vec![
            Descriptor {
                site: sample,
                role: Role::Resource,
                source: Source::Loaded {
                    load: resource,
                    first: 0
                },
            },
            Descriptor {
                site: sample,
                role: Role::Sampler,
                source: Source::Loaded {
                    load: sampler,
                    first: 0
                },
            },
        ]
    );
}

/// Case 44: a buffer descriptor built around a root descriptor at user
/// dwords 10 and 11 with bit 20 set in its high dword: built from parameter
/// 0 at offset 0 with bits 0x100000 and dwords 2 and 3 kept; both entry
/// values hold the parameter.
#[test]
fn builds_around_a_root_descriptor() {
    let words = [
        &[
            sop1("s_mov_b32", 0, 10),
            sop2("s_or_b32", 1, 11, LITERAL),
            0x0010_0000,
            sop1("s_mov_b32", 2, MINUS_ONE),
            sop1("s_mov_b32", 3, LITERAL),
            0x1101_4FAC,
        ][..],
        &smem("s_buffer_load_dword", 4, 0, 0),
        &[sopp("s_endpgm", 0)],
    ]
    .concat();
    let layout = [root(RootKind::Descriptor, 10, 2, 0)];
    let (program, found) = traced(&words, false, &layout, Stage::Ps);
    let found = found.unwrap();
    assert_eq!(
        found.descriptors,
        vec![Descriptor {
            site: find(&program, "s_buffer_load_dword", 0),
            role: Role::Resource,
            source: Source::Built {
                address: Address {
                    base: Base::Parameter(0),
                    offset: 0,
                    computed: None
                },
                bits: 0x0010_0000,
                words: [0xFFFF_FFFF, 0x1101_4FAC],
            },
        }]
    );
    assert_eq!(
        found.params,
        BTreeMap::from([
            (input(&program, Register::scalar(10)), (0, 0)),
            (input(&program, Register::scalar(11)), (0, 1)),
        ])
    );
}

/// Case 45: in a mesh program, a resource heap at user dword 10 indexed by
/// a root constant at user dword 6 shifted left by 5: the load counts from
/// the heap with the shift as its computed part and loads the descriptor,
/// with no view; with a table in slot 7 for the heap, one view; with a
/// table for the constant, none.
#[test]
fn views_tables_indexed_by_root_constants() {
    let words = [
        &[
            sop2("s_lshl_b32", 8, 14, int(5)),
            sop1("s_mov_b32", 19, int(0)),
        ][..],
        &smem_offset("s_load_dwordx8", 20, 18, 0, 8),
        &mimg("image_load", 0, 0, 20, 0),
        &[sopp("s_endpgm", 0)],
    ]
    .concat();
    let heap = [
        root(RootKind::Constants, 6, 1, 0),
        root(RootKind::ResourceHeap, 10, 1, 1),
    ];
    let (program, found) = traced(&words, false, &heap, Stage::Ms);
    let found = found.unwrap();
    let load = find(&program, "s_load_dwordx8", 0);
    let shift = written(
        &program,
        find(&program, "s_lshl_b32", 0),
        Register::scalar(8),
    );
    assert_eq!(
        found.accesses.get(&load),
        Some(&Address {
            base: Base::Parameter(1),
            offset: 0,
            computed: Some(shift)
        })
    );
    assert_eq!(
        found.descriptors[0].source,
        Source::Loaded { load, first: 0 }
    );
    assert_eq!(found.views, []);
    let table = [
        root(RootKind::Constants, 6, 1, 0),
        root(RootKind::Table, 10, 1, 7),
    ];
    let (_, found) = traced(&words, false, &table, Stage::Ms);
    assert_eq!(
        found.unwrap().views,
        vec![View {
            table: 7,
            constant: 0,
            dword: 0,
            offset: 0,
            shift: 5
        }]
    );
    let tables = [
        root(RootKind::Table, 6, 1, 0),
        root(RootKind::Table, 10, 1, 7),
    ];
    let (_, found) = traced(&words, false, &tables, Stage::Ms);
    assert_eq!(found.unwrap().views, []);
}

/// Case 46: loads at offsets 0 and 0x10 on the two sides of a branch: a
/// join of the two loads.
#[test]
fn joins_loads_chosen_by_control_flow() {
    let words = [
        &TABLE_BASE[..],
        &[sopc("s_cmp_eq_u32", 9, int(0)), sopp("s_cbranch_scc1", 3)],
        &smem("s_load_dwordx4", 4, 0, 0),
        &[sopp("s_branch", 2)],
        &smem("s_load_dwordx4", 4, 0, 0x10),
        &smem("s_buffer_load_dword", 10, 4, 0),
        &[sopp("s_endpgm", 0)],
    ]
    .concat();
    let (program, found) = traced(&words, false, &table(), Stage::Ps);
    let found = found.unwrap();
    let loaded = |nth| Source::Loaded {
        load: find(&program, "s_load_dwordx4", nth),
        first: 0,
    };
    assert_eq!(
        found.descriptors[0].source,
        Source::Join {
            block: find(&program, "s_buffer_load_dword", 0).block,
            edges: vec![loaded(0), loaded(1)],
        }
    );
}

/// Case 47: two paths adding offsets to one table in the code and meeting
/// before a global load of a compute program: in the code at offset 0,
/// computed by the join.
#[test]
fn follows_tables_in_the_code_through_joins() {
    let words = [
        &[
            sop1("s_getpc_b64", 0, 0),
            sop1("s_mov_b32", 5, 1),
            vop1("v_mov_b32", 1, int(0)),
            sopc("s_cmp_eq_u32", 2, int(0)),
            sopp("s_cbranch_scc1", 3),
            sop2("s_add_u32", 4, 0, LITERAL),
            0x100,
            sopp("s_branch", 2),
            sop2("s_add_u32", 4, 0, LITERAL),
            0x200,
        ][..],
        &global("global_load_dword", 0, 1, 4, 0),
        &[sopp("s_endpgm", 0)],
    ]
    .concat();
    let (program, found) = traced(&words, false, &[], Stage::Cs);
    let load = find(&program, "global_load_dword", 0);
    let join = program.blocks[load.block]
        .phis
        .iter()
        .find(|phi| phi.register == Register::scalar(4))
        .unwrap()
        .value;
    assert_eq!(
        found.unwrap().accesses.get(&load),
        Some(&Address {
            base: Base::Code,
            offset: 0,
            computed: Some(join)
        })
    );
}

/// Case 47: two paths into two tables in the code meeting before a scalar
/// load: one doubles a lane's index, widens it to 64 bits by its sign,
/// shifts it and adds the first `s_getpc_b64` pair with carry, all in
/// VGPRs, and reads the sum through `v_readfirstlane_b32`; the other does
/// the same to a scalar with the second pair. In the code at offset 0,
/// computed by the join.
#[test]
fn follows_first_lane_reads_of_tables_in_the_code_through_joins() {
    let words = [
        &[
            sop1("s_getpc_b64", 0, 0),
            sop2("s_add_u32", 0, 0, LITERAL),
            0x100,
            sop2("s_addc_u32", 1, 1, int(0)),
            sop1("s_getpc_b64", 2, 0),
            sop2("s_add_u32", 2, 2, LITERAL),
            0x200,
            sop2("s_addc_u32", 3, 3, int(0)),
            sopc("s_cmp_eq_u32", 8, int(0)),
            sopp("s_cbranch_scc1", 11),
            vop2("v_lshlrev_b32", 1, int(1), 0),
            vop2("v_ashrrev_i32", 2, int(31), 1),
        ][..],
        &vop3("v_lshlrev_b64", 1, int(2), vgpr(1)),
        &vop3_carry("v_add_co_u32", 1, 10, [vgpr(1), 0, 0]),
        &vop3_carry("v_add_co_ci_u32", 2, 10, [1, vgpr(2), 10]),
        &[
            vop1("v_readfirstlane_b32", 4, vgpr(1)),
            vop1("v_readfirstlane_b32", 5, vgpr(2)),
            sopp("s_branch", 5),
            sop2("s_lshl_b32", 4, 9, int(1)),
            sop2("s_ashr_i32", 5, 4, int(31)),
            sop2("s_lshl_b64", 4, 4, int(2)),
            sop2("s_add_u32", 4, 4, 2),
            sop2("s_addc_u32", 5, 5, 3),
        ],
        &smem("s_load_dwordx2", 6, 4, 0),
        &[sopp("s_endpgm", 0)],
    ]
    .concat();
    let (program, found) = traced(&words, false, &[], Stage::Cs);
    let load = find(&program, "s_load_dwordx2", 0);
    let join = program.blocks[load.block]
        .phis
        .iter()
        .find(|phi| phi.register == Register::scalar(4))
        .unwrap()
        .value;
    assert_eq!(
        found.unwrap().accesses.get(&load),
        Some(&Address {
            base: Base::Code,
            offset: 0,
            computed: Some(join)
        })
    );
}

/// Case 48: a table in the code indexed by each lane and read through
/// `v_readfirstlane_b32`: in the code at offset 4, computed by the lane's
/// index.
#[test]
fn reads_code_tables_through_the_first_lane() {
    let words = [
        &[
            sop1("s_getpc_b64", 0, 0),
            vop2("v_add_nc_u32", 1, 0, 0),
            vop1("v_readfirstlane_b32", 4, vgpr(1)),
            sop1("s_mov_b32", 5, 1),
        ][..],
        &smem("s_load_dword", 6, 4, 0),
        &[sopp("s_endpgm", 0)],
    ]
    .concat();
    let (program, found) = traced(&words, false, &[], Stage::Cs);
    assert_eq!(
        found
            .unwrap()
            .accesses
            .get(&find(&program, "s_load_dword", 0)),
        Some(&Address {
            base: Base::Code,
            offset: 4,
            computed: Some(input(&program, Register::vector(0)))
        })
    );
}

/// Case 49: a loaded descriptor moved into v10 to v17 and read back by
/// `v_readfirstlane_b32`: loaded by its one load, which VGPRs keep for each
/// lane, with no waterfall.
#[test]
fn keeps_moved_descriptors_per_lane() {
    let mut words = [&TABLE_BASE[..], &smem("s_load_dwordx8", 12, 0, 0)].concat();
    words.extend((0..8).map(|k| vop1("v_mov_b32", 10 + k, 12 + k)));
    words.extend((0..8).map(|k| vop1("v_readfirstlane_b32", 20 + k, vgpr(10 + k))));
    words.extend(mimg("image_load", 0, 0, 20, 0));
    words.push(sopp("s_endpgm", 0));
    let (program, found) = traced(&words, false, &table(), Stage::Ps);
    let found = found.unwrap();
    let load = find(&program, "s_load_dwordx8", 0);
    assert_eq!(
        found.descriptors[0].source,
        Source::Loaded { load, first: 0 }
    );
    assert_eq!(found.lane_copied, vec![load]);
    assert_eq!(found.waterfall, Waterfall::default());
}

/// Case 50: two loads at one first-lane offset: equal addresses, from
/// table 0 at offset 0 with a computed part.
#[test]
fn loads_at_one_first_lane_offset_match() {
    let words = [
        &[vop1("v_readfirstlane_b32", 20, vgpr(0))][..],
        &TABLE_BASE,
        &smem_offset("s_load_dwordx4", 4, 0, 0, 20),
        &smem_offset("s_load_dwordx4", 12, 0, 0, 20),
        &[sopp("s_endpgm", 0)],
    ]
    .concat();
    let (program, found) = traced(&words, false, &table(), Stage::Ps);
    let found = found.unwrap();
    let first = found.accesses[&find(&program, "s_load_dwordx4", 0)];
    let second = found.accesses[&find(&program, "s_load_dwordx4", 1)];
    assert_eq!(first, second);
    assert_eq!((first.base, first.offset), (Base::Parameter(0), 0));
    assert!(first.computed.is_some());
}

/// Two loads, at 0 and 0x10, and `s_cselect_b64` pairs picking between
/// them by one SCC for an `s_buffer_load_dword` at byte 36; `crossed`
/// takes dwords 2 and 3 from the other load.
fn selected_loads(crossed: bool) -> Vec<u32> {
    let (high, low) = if crossed { (14, 6) } else { (6, 14) };
    [
        &TABLE_BASE[..],
        &smem("s_load_dwordx4", 4, 0, 0),
        &smem("s_load_dwordx4", 12, 0, 0x10),
        &[
            sopc("s_cmp_eq_u32", 9, int(0)),
            sop2("s_cselect_b64", 20, 4, 12),
            sop2("s_cselect_b64", 22, high, low),
        ],
        &smem("s_buffer_load_dword", 30, 20, 0),
        &[sopp("s_endpgm", 0)],
    ]
    .concat()
}

/// Case 51: `s_cselect_b64` pairs picking between two loads by one SCC: a
/// select of the load at 0 when set and the load at 0x10 when clear.
#[test]
fn selects_loads_by_scc() {
    let (program, found) = traced(&selected_loads(false), false, &table(), Stage::Ps);
    let loaded = |nth| {
        Box::new(Source::Loaded {
            load: find(&program, "s_load_dwordx4", nth),
            first: 0,
        })
    };
    assert_eq!(
        found.unwrap().descriptors[0].source,
        Source::Select {
            condition: written(&program, find(&program, "s_cmp_eq_u32", 0), Register::SCC),
            set: loaded(0),
            clear: loaded(1),
        }
    );
}

/// A typed buffer descriptor loaded and made raw for byte accesses, its
/// stride cleared with `mask`, for a `buffer_load_dword` at byte 0x3C.
fn made_raw(mask: u32) -> Vec<u32> {
    [
        &TABLE_BASE[..],
        &smem("s_load_dwordx4", 4, 0, 0),
        &[
            sop2("s_and_b32", 13, 5, LITERAL),
            mask,
            sop2("s_bfe_u32", 16, 5, LITERAL),
            0x000E_0010,
            sop2("s_max_u32", 16, 16, int(1)),
            sop2("s_mul_i32", 14, 6, 16),
            sop2("s_and_b32", 15, 7, LITERAL),
            0xCFFF_FFFF,
            sop2("s_or_b32", 15, 15, LITERAL),
            0x3000_0000,
            sop1("s_mov_b32", 12, 4),
        ],
        &mubuf("buffer_load_dword", 0, 1, 12, int(0), 0),
        &[sopp("s_endpgm", 0)],
    ]
    .concat()
}

/// Case 52: the upscaler's made-raw pattern takes the loaded descriptor;
/// with a stride mask of 0xC000FFFE it is refused as changed after loading
/// at the access.
#[test]
fn takes_descriptors_made_raw() {
    let (program, found) = traced(&made_raw(0xC000_FFFF), false, &table(), Stage::Ps);
    assert_eq!(
        found.unwrap().descriptors[0].source,
        Source::Loaded {
            load: find(&program, "s_load_dwordx4", 0),
            first: 0
        }
    );
    let (_, found) = traced(&made_raw(0xC000_FFFE), false, &table(), Stage::Ps);
    assert_eq!(
        found.unwrap_err(),
        FrontError::Refusal {
            offset: 0x3C,
            what: "changed after loading"
        }
    );
}

/// Case 53: `s_movk_i32`, `s_bfm_b32 12, 12` and `s_mov_b64` of a literal
/// with bit 31 clear make a descriptor of constants.
#[test]
fn moves_constants() {
    let words = [
        &[
            sopk("s_movk_i32", 0, 0xFFFE),
            sop2("s_bfm_b32", 1, int(12), int(12)),
            sop1("s_mov_b64", 2, LITERAL),
            0x1850_0000,
        ][..],
        &smem("s_buffer_load_dword", 4, 0, 0),
        &[sopp("s_endpgm", 0)],
    ]
    .concat();
    let (_, found) = traced(&words, false, &[], Stage::Ps);
    assert_eq!(
        found.unwrap().descriptors[0].source,
        Source::Constant(vec![0xFFFF_FFFE, 0x00FF_F000, 0x1850_0000, 0])
    );
}

/// Case 54: a select mixing dwords of two loads is refused as changed after
/// loading at the access, byte 36.
#[test]
fn refuses_selects_mixing_loads() {
    let (_, found) = traced(&selected_loads(true), false, &table(), Stage::Ps);
    assert_eq!(
        found.unwrap_err(),
        FrontError::Refusal {
            offset: 36,
            what: "changed after loading"
        }
    );
}

/// Case 55: a load from an SGPR pair no root parameter fills is refused in a
/// pixel program at byte 0, and in a compute program reads title memory at
/// the address it holds.
#[test]
fn refuses_addresses_in_other_sgprs() {
    let words = [&smem("s_load_dword", 4, 2, 0)[..], &[sopp("s_endpgm", 0)]].concat();
    let (_, found) = traced(&words, false, &[], Stage::Ps);
    assert_eq!(
        found.unwrap_err(),
        FrontError::Refusal {
            offset: 0,
            what: "an SGPR that is no root parameter"
        }
    );
    let (program, found) = traced(&words, false, &[], Stage::Cs);
    assert_eq!(
        found
            .unwrap()
            .accesses
            .get(&find(&program, "s_load_dword", 0)),
        Some(&Address {
            base: Base::Memory,
            offset: 0,
            computed: None
        })
    );
}

/// The name of mask instruction `stem` for a wave of 64 lanes when
/// `wave64`, else of 32.
fn sized(stem: &str, wave64: bool) -> String {
    format!("{stem}_{}", if wave64 { "b64" } else { "b32" })
}

/// The waterfall over the image descriptor each lane holds in v10 to v17,
/// one instruction to an entry: eight first-lane reads, four 64-bit
/// compares combined by AND in s30, the sample under them with the
/// sampler in s40 to s43, and the other lanes kept for the next pass.
fn image_waterfall(wave64: bool) -> Vec<Vec<u32>> {
    let and = sized("s_and", wave64);
    let mut body: Vec<Vec<u32>> = (0..8)
        .map(|k| vec![vop1("v_readfirstlane_b32", 20 + k, vgpr(10 + k))])
        .collect();
    body.push(vec![vopc("v_cmp_eq_u64", 20, 10)]);
    body.push(vop3("v_cmp_eq_u64", 30, 22, vgpr(12)).to_vec());
    body.push(vec![sop2(&and, 30, VCC_LOW, 30)]);
    body.push(vop3("v_cmp_eq_u64", 32, 24, vgpr(14)).to_vec());
    body.push(vec![sop2(&and, 30, 30, 32)]);
    body.push(vop3("v_cmp_eq_u64", 32, 26, vgpr(16)).to_vec());
    body.push(vec![sop2(&and, 30, 30, 32)]);
    body.push(vec![sop1(&sized("s_and_saveexec", wave64), 32, 30)]);
    body.push(mimg("image_sample", 24, 1, 20, 40).to_vec());
    body.push(vec![sop2(&sized("s_xor", wave64), EXEC_LOW, EXEC_LOW, 32)]);
    body
}

/// The same waterfall narrowing EXEC by `v_cmpx_eq_u64` and keeping the
/// rest as what was left AND NOT EXEC, by `s_andn2_wrexec` when `folded`.
fn waterfall_by_cmpx(wave64: bool, folded: bool) -> Vec<Vec<u32>> {
    let mut body: Vec<Vec<u32>> = (0..8)
        .map(|k| vec![vop1("v_readfirstlane_b32", 20 + k, vgpr(10 + k))])
        .collect();
    body.push(vec![sop1(&sized("s_mov", wave64), 30, EXEC_LOW)]);
    body.extend((0..4).map(|k| vec![vopc("v_cmpx_eq_u64", 20 + 2 * k, 10 + 2 * k)]));
    body.push(mimg("image_sample", 24, 1, 20, 40).to_vec());
    body.push(vec![if folded {
        sop1(&sized("s_andn2_wrexec", wave64), 30, 30)
    } else {
        sop2(&sized("s_andn2", wave64), EXEC_LOW, 30, EXEC_LOW)
    }]);
    body
}

/// `body` closed into a loop by `s_cbranch_execnz`.
fn looped(body: &[Vec<u32>]) -> Vec<u32> {
    let mut words = body.concat();
    let back = -i16::try_from(words.len() + 1).unwrap();
    words.push(sopp("s_cbranch_execnz", back));
    words
}

/// `entry`, then `body` closed into a loop, EXEC restored from s50 and the
/// end.
fn waterfall_program(entry: &[u32], body: &[Vec<u32>], wave64: bool) -> Vec<u32> {
    let mut words = entry.to_vec();
    words.extend(looped(body));
    words.push(sop1(&sized("s_mov", wave64), EXEC_LOW, 50));
    words.push(sopp("s_endpgm", 0));
    words
}

/// An entry fetching each lane's image descriptor into v10 to v17 with two
/// `global_load_dwordx4` from table 0 at the lane's index times 32,
/// loading the sampler from the table at 0x100 into s40 to s43 and saving
/// EXEC in s50.
fn fetched_entry(wave64: bool) -> Vec<u32> {
    [
        &TABLE_BASE[..],
        &[vop2("v_lshlrev_b32", 2, int(5), 0)],
        &global("global_load_dwordx4", 10, 2, 0, 0),
        &global("global_load_dwordx4", 14, 2, 0, 16),
        &smem("s_load_dwordx4", 40, 0, 0x100),
        &[sop1(&sized("s_mov", wave64), 50, EXEC_LOW)],
    ]
    .concat()
}

/// Case 56: descriptors each lane fetches, sampled in a waterfall of 64-bit
/// compares combined by AND or of `v_cmpx` narrowings, folded or not: the
/// first load from table 0 at offset 0 with a computed part, the sampler
/// loaded, four compares and eight reads proven; in waves of 32 and of 64.
#[test]
fn proves_waterfalls_over_fetched_descriptors() {
    for wave64 in [false, true] {
        let bodies = [
            image_waterfall(wave64),
            waterfall_by_cmpx(wave64, false),
            waterfall_by_cmpx(wave64, true),
        ];
        for body in bodies {
            let words = waterfall_program(&fetched_entry(wave64), &body, wave64);
            let (program, found) = traced(&words, wave64, &table(), Stage::Ps);
            let found = found.unwrap();
            let load = find(&program, "global_load_dwordx4", 0);
            let index = written(
                &program,
                find(&program, "v_lshlrev_b32", 0),
                Register::vector(2),
            );
            assert_eq!(
                found.accesses[&load],
                Address {
                    base: Base::Parameter(0),
                    offset: 0,
                    computed: Some(index)
                }
            );
            assert_eq!(
                found.descriptors[0].source,
                Source::Fetched { load, first: 0 }
            );
            assert_eq!(
                found.descriptors[1].source,
                Source::Loaded {
                    load: find(&program, "s_load_dwordx4", 0),
                    first: 0
                }
            );
            assert_eq!(found.waterfall.compares.len(), 4);
            assert_eq!(found.waterfall.reads.len(), 8);
        }
    }
}

/// An entry loading image descriptors from table 0 at 0 into s60 to s67
/// and at 0x20 into s68 to s75 and the sampler at 0x100 into s40 to s43.
fn two_descriptors() -> Vec<u32> {
    [
        &TABLE_BASE[..],
        &smem("s_load_dwordx8", 60, 0, 0),
        &smem("s_load_dwordx8", 68, 0, 0x20),
        &smem("s_load_dwordx4", 40, 0, 0x100),
    ]
    .concat()
}

/// Case 56: descriptors picked for each lane by `v_cndmask_b32` between the
/// loads at 0 and 0x20: by the compare's lane mask, the load at 0 where it
/// is set; four compares proven.
#[test]
fn proves_waterfalls_over_picked_descriptors() {
    let mut entry = two_descriptors();
    entry.push(vopc("v_cmp_gt_u32", int(3), 0));
    entry.extend((0..8).map(|k| vop1("v_mov_b32", 30 + k, 60 + k)));
    entry.extend((0..8).map(|k| vop2("v_cndmask_b32", 10 + k, 68 + k, 30 + k)));
    entry.push(sop1("s_mov_b64", 50, EXEC_LOW));
    let words = waterfall_program(&entry, &image_waterfall(true), true);
    let (program, found) = traced(&words, true, &table(), Stage::Ps);
    let found = found.unwrap();
    let loaded = |nth| {
        Box::new(Source::Loaded {
            load: find(&program, "s_load_dwordx8", nth),
            first: 0,
        })
    };
    assert_eq!(
        found.descriptors[0].source,
        Source::Lanes {
            mask: written(
                &program,
                find(&program, "v_cmp_gt_u32", 0),
                Register::scalar(106)
            ),
            set: loaded(0),
            clear: loaded(1),
        }
    );
    assert_eq!(found.waterfall.compares.len(), 4);
}

/// Case 56: the console compiler's form, a `v_cmpx_eq_u32` on a first-lane
/// table offset and `s_andn2_wrexec_b64`: the descriptor loaded at a
/// computed offset, one compare, one read and the load proven.
#[test]
fn proves_waterfalls_over_first_lane_offsets() {
    let entry = [
        &TABLE_BASE[..],
        &[
            vop2("v_lshlrev_b32", 2, int(5), 0),
            sop1("s_mov_b64", 50, EXEC_LOW),
        ],
    ]
    .concat();
    let body = vec![
        vec![vop1("v_readfirstlane_b32", 20, vgpr(2))],
        vec![sop1("s_mov_b64", 30, EXEC_LOW)],
        vec![vopc("v_cmpx_eq_u32", 20, 2)],
        smem_offset("s_load_dwordx8", 60, 0, 0, 20).to_vec(),
        mimg("image_load", 24, 1, 60, 0).to_vec(),
        vec![sop1("s_andn2_wrexec_b64", 30, 30)],
    ];
    let (program, found) = traced(
        &waterfall_program(&entry, &body, true),
        true,
        &table(),
        Stage::Ps,
    );
    let found = found.unwrap();
    let load = find(&program, "s_load_dwordx8", 0);
    let read = written(
        &program,
        find(&program, "v_readfirstlane_b32", 0),
        Register::scalar(20),
    );
    assert_eq!(
        found.descriptors[0].source,
        Source::Loaded { load, first: 0 }
    );
    assert!(found.accesses[&load].computed.is_some());
    assert_eq!(
        found.waterfall,
        Waterfall {
            compares: vec![find(&program, "v_cmpx_eq_u32", 0)],
            reads: vec![read],
            loads: vec![load],
        }
    );
}

/// An entry moving the image descriptor loaded at 0x20 into v10 to v17 in
/// every lane, then the one loaded at 0 in the lanes whose v0 is below 3,
/// branched around when none is if `skip`, and saving EXEC in s50.
fn if_entry(skip: bool) -> Vec<u32> {
    let mut words = two_descriptors();
    words.extend((0..8).map(|k| vop1("v_mov_b32", 10 + k, 68 + k)));
    words.push(vopc("v_cmp_gt_u32", int(3), 0));
    words.push(sop1("s_and_saveexec_b64", 34, VCC_LOW));
    if skip {
        words.push(sopp("s_cbranch_execz", 8));
    }
    words.extend((0..8).map(|k| vop1("v_mov_b32", 10 + k, 60 + k)));
    words.push(sop2("s_or_b64", EXEC_LOW, EXEC_LOW, 34));
    words.push(sop1("s_mov_b64", 50, EXEC_LOW));
    words
}

/// Case 56: descriptors set for each lane on the two edges of a join: a
/// lane join of the load at 0x20 over the skipping edge and the load at 0
/// over the other; four compares proven.
#[test]
fn proves_waterfalls_over_joined_descriptors() {
    let words = waterfall_program(&if_entry(true), &image_waterfall(true), true);
    let (program, found) = traced(&words, true, &table(), Stage::Ps);
    let found = found.unwrap();
    let loaded = |nth| {
        Some(Source::Loaded {
            load: find(&program, "s_load_dwordx8", nth),
            first: 0,
        })
    };
    assert_eq!(
        found.descriptors[0].source,
        Source::LaneJoin {
            block: find(&program, "s_or_b64", 0).block,
            edges: vec![loaded(1), loaded(0)],
        }
    );
    assert_eq!(found.waterfall.compares.len(), 4);
}

/// Case 57: waterfalls refused: with no branch back, a compare left out, no
/// lanes retried, EXEC narrowed further, the reads before the loop, the
/// access after it, words from the local data share or changed in the
/// loop, words some lanes keep from before, and a join without the lanes'
/// paths.
#[test]
fn refuses_waterfalls_that_do_not_hold() {
    let refused = |words: &[u32]| refusal(traced(words, true, &table(), Stage::Ps).1);
    let entry = fetched_entry(true);
    let mut body = image_waterfall(true);
    body.push(vec![sopp("s_nop", 0)]);
    let mut words = entry.clone();
    words.extend(body.concat());
    words.push(sopp("s_endpgm", 0));
    assert_eq!(refused(&words), "outside a waterfall loop");
    let mut body = image_waterfall(true);
    body.drain(13..15);
    assert_eq!(
        refused(&waterfall_program(&entry, &body, true)),
        "compares do not select the access's lanes"
    );
    let mut body = image_waterfall(true);
    body[17] = vec![sop1("s_mov_b64", EXEC_LOW, int(0))];
    assert_eq!(
        refused(&waterfall_program(&entry, &body, true)),
        "retry does not keep the lanes still waiting"
    );
    let mut body = image_waterfall(true);
    body.insert(16, vec![vopc("v_cmpx_gt_u32", int(3), 0)]);
    assert_eq!(
        refused(&waterfall_program(&entry, &body, true)),
        "compares do not select the access's lanes"
    );
    let mut body = image_waterfall(true);
    let reads: Vec<u32> = body.drain(..8).flatten().collect();
    let early = [&entry[..], &reads].concat();
    assert_eq!(
        refused(&waterfall_program(&early, &body, true)),
        "nested in another or split over blocks"
    );
    let mut body = image_waterfall(true);
    let sample = body.remove(16);
    let mut words = entry.clone();
    words.extend(looped(&body));
    words.extend(sample);
    words.push(sopp("s_endpgm", 0));
    assert_eq!(refused(&words), "outside a waterfall loop");
    let shared = [
        &TABLE_BASE[..],
        &[vop2("v_lshlrev_b32", 2, int(5), 0)],
        &ds("ds_read_b128", 10, 2, 0),
        &ds("ds_read_b128", 14, 2, 16),
        &smem("s_load_dwordx4", 40, 0, 0x100),
        &[sop1("s_mov_b64", 50, EXEC_LOW)],
    ]
    .concat();
    assert_eq!(
        refused(&waterfall_program(&shared, &image_waterfall(true), true)),
        "per-lane words from an LDS read"
    );
    let mut body = image_waterfall(true);
    body.push(vec![vop2("v_add_nc_u32", 10, int(1), 10)]);
    assert_eq!(
        refused(&waterfall_program(&entry, &body, true)),
        "a phi at a loop header"
    );
    assert_eq!(
        refused(&waterfall_program(
            &if_entry(false),
            &image_waterfall(true),
            true
        )),
        "written where some lanes may keep the old one"
    );
    let program = built(
        &waterfall_program(&if_entry(true), &image_waterfall(true), true),
        true,
        64,
    );
    assert_eq!(
        refusal(trace(&program, &table(), Stage::Ps, None)),
        "without the lanes' paths"
    );
}

/// Case 58: a sample after a skip taken when no lane passes a `v_cmpx`,
/// the skipped region zeroing the sampler words: the sample is guarded, and
/// the sampler is the constant zeros, the skipping edge carrying no lane
/// that samples.
#[test]
fn leaves_out_edges_no_sampling_lane_takes() {
    let words = [
        &TABLE_BASE[..],
        &smem("s_load_dwordx8", 20, 0, 0),
        &[
            vopc("v_cmpx_gt_u32", int(3), 0),
            sopp("s_cbranch_execz", 4),
            sop1("s_mov_b32", 40, int(0)),
            sop1("s_mov_b32", 41, int(0)),
            sop1("s_mov_b32", 42, int(0)),
            sop1("s_mov_b32", 43, int(0)),
        ],
        &mimg("image_sample", 24, 1, 20, 40),
        &[sopp("s_endpgm", 0)],
    ]
    .concat();
    let program = built(&words, true, 64);
    let lanes = LaneForm::of(&program, &BTreeSet::new(), &BTreeSet::new()).unwrap();
    let sample = find(&program, "image_sample", 0);
    assert!(lanes.guards[sample.block][sample.op].is_some());
    let found = trace(&program, &table(), Stage::Ps, Some(&lanes)).unwrap();
    assert_eq!(found.descriptors[1].source, Source::Constant(vec![0; 4]));
}
