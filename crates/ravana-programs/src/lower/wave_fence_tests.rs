//! A console wave one host wave holds keeps the order of its lanes' LDS
//! accesses: a program of 32-lane console waves in a group of 32 threads,
//! one host wave, writes its value to its own LDS dword and reads its
//! neighbour's with no barrier between, as the console's lanes in step
//! may. With the fences each access whose order matters takes a fence of
//! the memory the group shares, and every lane reads its neighbour's value
//! on every card; a barrier of the title's own between the two orders them
//! already, and neither takes one.

use std::collections::BTreeMap;

use super::LowerInput;
use super::attempt::Attempt;
use super::card::{gpus_of_wave, ran, validated_with};
use super::halves_tests::{RESULTS, VALUE, host, program, shared, words};
use super::lds::SHARED_FENCE;
use super::options::{LowerModes, LowerSwitches};
use crate::dxil::op::Operation;
use crate::dxil::{Op, Value};
use crate::emit::console_signature::ConsoleSignatures;
use crate::encode::{int, sopp, vop1, vop2};
use crate::native;
use crate::prepare::prepare;

/// The threads of the group, one console wave of 32 lanes.
const THREADS: u32 = 32;

/// The VGPR holding the thread's own LDS byte.
const OWN: u32 = 9;

/// The VGPR holding its neighbour's LDS byte.
const NEIGHBOUR: u32 = 12;

/// The runs each form makes on each card.
const RUNS: usize = 20;

/// The program: each thread writes its value at its own dword and reads
/// the dword of the thread beside it, the lane whose number differs in
/// its lowest bit, with the title's barrier between where `barrier`.
fn exchanging(barrier: bool) -> native::Program {
    let between = if barrier {
        vec![sopp("s_waitcnt", 0), sopp("s_barrier", 0)]
    } else {
        Vec::new()
    };
    let body = [
        vec![vop2("v_lshlrev_b32", OWN, int(2), 0)],
        shared("ds_write_b32", 0, OWN, VALUE).to_vec(),
        between,
        vec![
            vop2("v_xor_b32", NEIGHBOUR, int(1), 0),
            vop2("v_lshlrev_b32", NEIGHBOUR, int(2), NEIGHBOUR),
        ],
        shared("ds_read_b32", RESULTS, NEIGHBOUR, 0).to_vec(),
        vec![
            sopp("s_waitcnt", 0),
            vop1("v_mov_b32", RESULTS + 1, int(0)),
            vop1("v_mov_b32", RESULTS + 2, int(0)),
            vop1("v_mov_b32", RESULTS + 3, int(0)),
        ],
    ]
    .concat();
    let mut native = program(&words(&body), THREADS, 4 * THREADS);
    native.wave64 = false;
    native
}

/// The switches with the fences on where `fenced`.
fn fences(fenced: bool) -> LowerSwitches {
    LowerSwitches {
        lds_wave_fence: fenced,
        ..LowerSwitches::default()
    }
}

/// The barriers that only fence the memory the group shares in `native`
/// lowered with `switches`, untidied.
fn shared_fences(native: &native::Program, switches: LowerSwitches) -> usize {
    let prepared = prepare(native).unwrap();
    let input = LowerInput {
        program: 0,
        native,
        prepared: &prepared,
        signatures: &ConsoleSignatures::default(),
        host: host(),
        switches,
        modes: LowerModes::default(),
    };
    let missing = BTreeMap::new();
    let mut attempt = Attempt::new(&input, &missing, false).unwrap();
    attempt.walk().unwrap();
    let module = &attempt.out.module;
    module
        .blocks
        .iter()
        .flat_map(|block| &block.instructions)
        .filter(|&&at| {
            let Op::Call(Value::Function(_), arguments) = &module.instructions[at as usize].op
            else {
                return false;
            };
            let code = arguments.first().and_then(|&code| module.int_value(code));
            let mode = arguments.get(1).and_then(|&mode| module.int_value(mode));
            code == Some(i64::from(Operation::Barrier as u32))
                && mode == Some(i64::from(SHARED_FENCE))
        })
        .count()
}

/// What each thread reads in each of [`RUNS`] runs of `native` lowered
/// with `switches` on each card whose waves have 32 lanes.
fn read(native: &native::Program, switches: LowerSwitches) -> Vec<Vec<u32>> {
    let output = validated_with(native, host(), switches);
    let start = vec![0; 4 * THREADS as usize];
    gpus_of_wave(32)
        .into_iter()
        .flat_map(|mut gpu| {
            (0..RUNS)
                .map(|_| {
                    ran(&mut gpu, &output, &[0; 8], &start)
                        .chunks(4)
                        .map(|chunk| chunk[0])
                        .collect()
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// With the fences on, the write and the read each take one, and every
/// lane reads its neighbour's value on every card in every run; with them
/// off neither takes one.
#[test]
fn a_wave_held_whole_fences_its_lds_exchange() {
    let native = exchanging(false);
    assert_eq!(shared_fences(&native, fences(true)), 2);
    assert_eq!(shared_fences(&native, fences(false)), 0);
    for got in read(&native, fences(true)) {
        for (thread, value) in (0..THREADS).zip(got) {
            assert_eq!(value, 3 * (thread ^ 1) + 1, "thread {thread}");
        }
    }
}

/// The title's own barrier between the write and the read orders them,
/// so neither takes a fence, and every lane reads its neighbour's value.
#[test]
fn accesses_a_barrier_orders_take_no_fence() {
    let native = exchanging(true);
    assert_eq!(shared_fences(&native, fences(true)), 0);
    for got in read(&native, fences(true)) {
        for (thread, value) in (0..THREADS).zip(got) {
            assert_eq!(value, 3 * (thread ^ 1) + 1, "thread {thread}");
        }
    }
}
