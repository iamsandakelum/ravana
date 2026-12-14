//! The tests of heap slots made once. A descriptor of a table entry at a
//! constant byte, read on both sides of a uniform branch, once through
//! the words loaded before the branch and once through the same entry
//! loaded again, gets one handle and one clamp for the program where
//! handles are made once, and one of each on each side as before, read
//! through its table's list or at the table's place in the heap; every
//! lane reads its own on each side, on WARP and on the card, tidied and
//! untidied. `RAVANA_HANDLES_ONCE` at `0` turns it off.

use std::collections::BTreeMap;

use ravana_d3d::BufferView;

use super::LowerInput;
use super::attempt::Attempt;
use super::card::{
    HeapView, Held, LANES, LOADED, STORED, gpus, lane_program, lanes_ran_in_heap, lanes_ran_listed,
    table_program, validated_with,
};
use super::options::{HostFacts, LowerModes, LowerSwitches};
use crate::dxil::op::Operation;
use crate::dxil::{Module, Op, Value};
use crate::emit::binding::{HostWord, WordKind};
use crate::emit::console_signature::ConsoleSignatures;
use crate::emit::switches::lower_switches;
use crate::encode::{int, mubuf, smem, sop1, sopc, sopp, vop1, vop2};
use crate::native::{self, ResourceKind};
use crate::prepare::prepare;

/// The heap slot the table starts at, among the title slots shown.
const TABLE: u32 = 2;

/// The SGPRs the table's address is built in.
const ADDRESS: u32 = 12;

/// The SGPRs the entry is loaded into before the branch.
const BEFORE: u32 = 16;

/// The SGPRs the entry is loaded into again on the branch's second side.
const AGAIN: u32 = 20;

/// The VGPR a lane's byte is made in.
const BYTE: u32 = 14;

/// The host's facts: a capped heap whose null slot is 47 showing 32 title
/// slots, so every view index is clamped.
fn facts() -> HostFacts {
    HostFacts {
        null_slot: 47,
        title_slots: 32,
        ..HostFacts::default()
    }
}

/// The switches with each descriptor's handle made once where `once`.
fn handles(once: bool) -> LowerSwitches {
    LowerSwitches {
        handles_once: once,
        ..LowerSwitches::default()
    }
}

/// The program: the table's entry 0 loaded before a uniform branch on
/// user dword 0; where it is 0 each lane reads its dword through those
/// words and marks it 1, else loads the entry again, reads through that
/// and marks it 2.
fn branched() -> native::Program {
    let read = |descriptor| mubuf("buffer_load_dword", STORED, BYTE, descriptor, int(0), 0);
    let body = [
        vec![
            sop1("s_mov_b32", ADDRESS, 6),
            sop1("s_mov_b32", ADDRESS + 1, int(0)),
            vop2("v_lshlrev_b32", BYTE, int(2), LOADED + 1),
        ],
        smem("s_load_dwordx4", BEFORE, ADDRESS, 0).to_vec(),
        vec![sopc("s_cmp_eq_u32", 0, int(0)), sopp("s_cbranch_scc0", 4)],
        read(BEFORE).to_vec(),
        vec![vop1("v_mov_b32", STORED + 1, int(1)), sopp("s_branch", 5)],
        smem("s_load_dwordx4", AGAIN, ADDRESS, 0).to_vec(),
        read(AGAIN).to_vec(),
        vec![vop1("v_mov_b32", STORED + 1, int(2))],
    ]
    .concat();
    let words = lane_program(&body, &[STORED], None);
    table_program(&words, &[(ResourceKind::Srv, 0, 0)], false)
}

/// The DXIL operation instruction `at` of `module` calls, by its code;
/// none for another instruction.
fn called(module: &Module, at: u32) -> Option<u32> {
    let Op::Call(Value::Function(function), arguments) = &module.instructions[at as usize].op
    else {
        return None;
    };
    module
        .functions
        .get(*function as usize)
        .filter(|function| function.name.starts_with("dx.op."))?;
    arguments
        .first()
        .and_then(|&code| module.int_value(code))
        .and_then(|code| u32::try_from(code).ok())
}

/// The host's facts of [`facts`] with tables read through lists.
fn listed() -> HostFacts {
    HostFacts {
        table_lists: true,
        ..facts()
    }
}

/// The calls of `operation` that `native`, lowered untidied for a host of
/// `host` with `switches`, makes.
pub(super) fn calls(
    native: &native::Program,
    (host, switches): (HostFacts, LowerSwitches),
    operation: Operation,
) -> usize {
    let prepared = prepare(native).unwrap();
    let input = LowerInput {
        program: 0,
        native,
        prepared: &prepared,
        signatures: &ConsoleSignatures::default(),
        host,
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
        .filter(|&&at| called(module, at) == Some(operation as u32))
        .count()
}

/// Made once, the entry's handle and its clamp come once for the program,
/// for both sides of the branch and both loads, read at the table's place
/// in the heap or through its list; as before, each side makes its own.
#[test]
fn an_entry_read_in_sibling_blocks_gets_one_handle() {
    let native = branched();
    for host in [facts(), listed()] {
        for (once, made) in [(true, 1), (false, 2)] {
            let told = (host, handles(once));
            let lists = host.table_lists;
            assert_eq!(
                calls(&native, told, Operation::CreateHandleFromHeap),
                made,
                "once {once}, lists {lists}"
            );
            assert_eq!(
                calls(&native, told, Operation::UMin),
                made,
                "once {once}, lists {lists}"
            );
        }
    }
}

/// Each lane reads its own dword of the entry's buffer on the side the
/// user data picks, and marks it with that side, the handle made once or
/// as before.
#[test]
fn an_entry_read_in_sibling_blocks_reads_its_own_view() {
    let native = branched();
    let buffer: Vec<u32> = (0..LANES).map(|dword| 0xA000_0000 | dword).collect();
    let decoy: Vec<u32> = (0..LANES).map(|dword| 0xB000_0000 | dword).collect();
    let views = [(TABLE, &buffer), (TABLE + 1, &decoy)].map(|(slot, held)| HeapView {
        slot,
        writable: false,
        held: Held::Buffer(BufferView::Raw, held),
    });
    let lanes: Vec<[u32; 4]> = (0..LANES).map(|lane| [0, lane, 0, 0]).collect();
    for once in [true, false] {
        let output = validated_with(&native, facts(), handles(once));
        for mut gpu in gpus() {
            for (choice, side) in [(0, 1), (1, 2)] {
                let user_data = [choice, 0, 0, 0, 0, 0, TABLE * 32, 0];
                let ran = lanes_ran_in_heap(&mut gpu, &output, &user_data, (&lanes, 1), &views);
                for (got, lane) in ran.iter().zip(0..) {
                    assert_eq!(
                        got.as_slice(),
                        &[buffer[lane], side, 0, 0],
                        "once {once}, choice {choice}, lane {lane}"
                    );
                }
            }
        }
    }
}

/// Read through its table's list, the entry is the heap slot the list's
/// word names: each lane reads its own dword of the view there on the side
/// the user data picks, and marks it with that side, the handle made once
/// or as before, and the table's own word is never read.
#[test]
fn an_entry_read_through_a_list_in_sibling_blocks_reads_its_own_view() {
    let native = branched();
    let buffer: Vec<u32> = (0..LANES).map(|dword| 0xC000_0000 | dword).collect();
    let decoy: Vec<u32> = (0..LANES).map(|dword| 0xD000_0000 | dword).collect();
    let views = [(TABLE, &decoy), (9, &buffer)].map(|(slot, held)| HeapView {
        slot,
        writable: false,
        held: Held::Buffer(BufferView::Raw, held),
    });
    let lists = [0, 0, 0, 9];
    let lanes: Vec<[u32; 4]> = (0..LANES).map(|lane| [0, lane, 0, 0]).collect();
    for once in [true, false] {
        let output = validated_with(&native, listed(), handles(once));
        let word = |kind| {
            output
                .user_data
                .iter()
                .find(|word| word.kind == kind)
                .map(|word| usize::try_from(word.index).unwrap())
        };
        assert_eq!(word(WordKind::Table), None, "once {once}");
        let list = word(WordKind::Host(HostWord::TableList)).unwrap();
        for mut gpu in gpus() {
            for (choice, side) in [(0, 1), (1, 2)] {
                let mut user_data = vec![0; (list + 1).max(8)];
                user_data[0] = choice;
                user_data[list] = 3 * 32;
                let ran =
                    lanes_ran_listed(&mut gpu, &output, &user_data, (&lanes, 1), (&views, &lists));
                for (got, lane) in ran.iter().zip(0..) {
                    assert_eq!(
                        got.as_slice(),
                        &[buffer[lane], side, 0, 0],
                        "once {once}, choice {choice}, lane {lane}"
                    );
                }
            }
        }
    }
}

/// Handles are made once by default and as before where
/// `RAVANA_HANDLES_ONCE` is `0`.
#[test]
fn handles_are_made_once_unless_switched_off() {
    assert!(LowerSwitches::default().handles_once);
    assert!(lower_switches(|_| None).handles_once);
    let off = lower_switches(|name| (name == "RAVANA_HANDLES_ONCE").then(|| String::from("0")));
    assert!(!off.handles_once);
    let on = lower_switches(|name| (name == "RAVANA_HANDLES_ONCE").then(|| String::from("1")));
    assert!(on.handles_once);
}
