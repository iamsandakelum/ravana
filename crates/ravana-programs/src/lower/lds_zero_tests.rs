//! The shared memory of a program ruled to zero it starts zeroed: its
//! entry block stores 0 in every dword of it, each thread at its flat id
//! and every step of the group's threads past it, and the group meets
//! before the program's first access; with the switch off, or in any other
//! program, nothing is stored there. On WARP and the card the checkerboard
//! shadow ray tracer's dwords 509 to 512 start as 16-bit +infinity pairs,
//! the sky pass's at 0.

use super::LowerInput;
use super::attempt::Attempt;
use super::card::{
    LANES, LOADED, STORED, UAV_VIEW, gpus, lane_program, lanes_ran, validated_as, viewing,
};
use super::halves_tests::host;
use super::options::{LowerModes, LowerSwitches};
use crate::dxil::{Op, Value};
use crate::emit::console_signature::ConsoleSignatures;
use crate::encode::{LITERAL, ds, int, sopp, vop1};
use crate::prepare::prepare;
use std::collections::BTreeMap;

/// The stores of 0 to shared memory and the barriers in the entry block of
/// a lane program of short key `key` with `lds` bytes of shared memory,
/// lowered with the switch `on`.
fn entry_stores(key: u64, lds: u32, on: bool) -> (usize, usize) {
    let mut native = viewing(
        &lane_program(&[vop1("v_mov_b32", STORED, int(1))], &[STORED], None),
        UAV_VIEW,
        LANES,
    );
    native.lds_bytes = lds;
    let prepared = prepare(&native).unwrap();
    let signatures = ConsoleSignatures::default();
    let input = LowerInput {
        program: key,
        native: &native,
        prepared: &prepared,
        signatures: &signatures,
        host: host(),
        switches: LowerSwitches {
            lds_zero: on,
            ..LowerSwitches::default()
        },
        modes: LowerModes::default(),
    };
    let missing = BTreeMap::new();
    let mut attempt = Attempt::new(&input, &missing, false).unwrap();
    attempt.zero_shared();
    let module = &attempt.out.module;
    let instructions: Vec<u32> = module
        .blocks
        .iter()
        .flat_map(|block| block.instructions.iter().copied())
        .collect();
    let stores = instructions
        .iter()
        .filter(|&&at| matches!(module.instructions[at as usize].op, Op::Store(..)))
        .count();
    let barriers = instructions
        .iter()
        .filter(|&&at| {
            let Op::Call(Value::Function(function), _) = &module.instructions[at as usize].op
            else {
                return false;
            };
            module.functions[*function as usize]
                .name
                .starts_with("dx.op.barrier")
        })
        .count();
    (stores, barriers)
}

/// The short key of the ambient map's sky pass.
const SKY: u64 = 0x070A_5E1B_3F1B_D670;

/// The short key of the checkerboard shadow ray tracer.
const CHECKERBOARD: u64 = 0x559D_9F01_84E1_5FE3;

/// A group of 32 threads of the sky pass with 4 KiB of its own shared
/// memory stores 0 in each of its 1,024 dwords, 32 a step over 32 steps,
/// and meets once, and so does the checkerboard tracer's; one with none,
/// with the switch off, or of any other program, stores nothing and does
/// not meet.
#[test]
fn a_ruled_group_zeroes_its_own_shared_memory_before_reading_it() {
    assert_eq!(entry_stores(SKY, 4096, true), (32, 1));
    assert_eq!(entry_stores(CHECKERBOARD, 4096, true), (32, 1));
    assert_eq!(entry_stores(SKY, 0, true), (0, 0));
    assert_eq!(entry_stores(SKY, 4096, false), (0, 0));
    assert_eq!(entry_stores(0, 4096, true), (0, 0));
    assert_eq!(entry_stores(0x1234_5678_9ABC_DEF0, 4096, true), (0, 0));
}

/// What one lane of a program of key `key` with 4 KiB of its own shared
/// memory reads from dwords 509 to 512 on each card.
fn edge_words(key: u64) -> Vec<Vec<u32>> {
    let body = [
        vec![vop1("v_mov_b32", LOADED, LITERAL), 2036],
        ds("ds_read_b32", STORED, LOADED, 0).to_vec(),
        ds("ds_read_b32", STORED + 1, LOADED, 4).to_vec(),
        ds("ds_read_b32", STORED + 2, LOADED, 8).to_vec(),
        ds("ds_read_b32", STORED + 3, LOADED, 12).to_vec(),
        vec![sopp("s_waitcnt", 0)],
    ]
    .concat();
    let mut native = viewing(&lane_program(&body, &[STORED], None), UAV_VIEW, LANES);
    native.lds_bytes = 4096;
    let output = validated_as(&native, (host(), LowerSwitches::default()), key);
    gpus()
        .into_iter()
        .flat_map(|mut gpu| lanes_ran(&mut gpu, &output, [0; 4], &[[0; 4]], 1))
        .collect()
}

/// The checkerboard shadow ray tracer reads its dwords 509 to 512 as 16-bit
/// +infinity pairs before anything writes them; the sky pass reads 0
/// there.
#[test]
fn the_checkerboard_tracer_starts_its_edge_dwords_at_infinity() {
    for words in edge_words(CHECKERBOARD) {
        assert_eq!(words, [0x7C00_7C00; 4]);
    }
    for words in edge_words(SKY) {
        assert_eq!(words, [0; 4]);
    }
}
