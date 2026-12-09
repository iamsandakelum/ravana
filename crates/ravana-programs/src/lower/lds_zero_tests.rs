//! A compute program's own shared memory starts zeroed: its entry block
//! stores 0 in every dword of it, each thread at its flat id and every step
//! of the group's threads past it, and the group meets before the
//! program's first access; with the switch off nothing is stored there.

use super::LowerInput;
use super::attempt::Attempt;
use super::card::{LANES, STORED, UAV_VIEW, lane_program, viewing};
use super::options::{LowerModes, LowerSwitches};
use crate::dxil::{Op, Value};
use crate::emit::console_signature::ConsoleSignatures;
use crate::encode::{int, vop1};
use crate::prepare::prepare;
use std::collections::BTreeMap;

/// The stores of 0 to shared memory and the barriers in the entry block of
/// a lane program with `lds` bytes of shared memory, lowered with the
/// switch `on`.
fn entry_stores(lds: u32, on: bool) -> (usize, usize) {
    let mut native = viewing(
        &lane_program(&[vop1("v_mov_b32", STORED, int(1))], &[STORED], None),
        UAV_VIEW,
        LANES,
    );
    native.lds_bytes = lds;
    let prepared = prepare(&native).unwrap();
    let signatures = ConsoleSignatures::default();
    let input = LowerInput {
        program: 0,
        native: &native,
        prepared: &prepared,
        signatures: &signatures,
        host: super::halves_tests::host(),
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

/// A group of 32 threads with 4 KiB of its own shared memory stores 0 in
/// each of its 1,024 dwords, 32 a step over 32 steps, and meets once; one
/// with none, or with the switch off, stores nothing and does not meet.
#[test]
fn a_group_zeroes_its_own_shared_memory_before_reading_it() {
    assert_eq!(entry_stores(4096, true), (32, 1));
    assert_eq!(entry_stores(0, true), (0, 0));
    assert_eq!(entry_stores(4096, false), (0, 0));
}
